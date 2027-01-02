//! Connecting an AI app to RustCord: RustCord goes into the app's own list of
//! MCP servers, so that nobody has to edit a file by hand. Claude Code and
//! Codex have a command for that, which is what runs here; Claude's desktop
//! app only has a file.

use eframe::egui::Context;
use serde_json::{json, Value};
use std::ffi::OsStr;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::time::{Duration, Instant};

/// What RustCord is called in their lists.
const NAME: &str = "rustcord";
/// How long one of their commands may take.
const TAKES: Duration = Duration::from_secs(40);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AiApp {
    ClaudeCode,
    /// Claude's desktop app.
    Claude,
    Codex,
}

/// Whether an AI app has RustCord in its list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Has {
    /// The app isn't on this computer.
    NoApp,
    No,
    Yes,
    /// A RustCord in another place than this one.
    Another,
}

impl AiApp {
    pub const ALL: [Self; 3] = [Self::ClaudeCode, Self::Claude, Self::Codex];

    pub fn name(self) -> &'static str {
        match self {
            Self::ClaudeCode => "Claude Code",
            Self::Claude => "Claude",
            Self::Codex => "Codex",
        }
    }

    /// The program its list has for RustCord. None: the app isn't here.
    fn listed(self) -> Option<Option<String>> {
        match self {
            Self::ClaudeCode => {
                program("claude")?;
                let file = folder("CLAUDE_CONFIG_DIR").or_else(home)?.join(".claude.json");
                Some(std::fs::read_to_string(file).ok().and_then(|text| in_json(&text)))
            }
            Self::Codex => {
                program("codex")?;
                let file = folder("CODEX_HOME").or_else(|| Some(home()?.join(".codex")))?.join("config.toml");
                Some(std::fs::read_to_string(file).ok().and_then(|text| in_toml(&text)))
            }
            Self::Claude => {
                let files = claude_files();
                (!files.is_empty()).then(|| files.iter().find_map(|f| in_json(&std::fs::read_to_string(f).ok()?)))
            }
        }
    }

    fn has(self, exe: &Path) -> Has {
        match self.listed() {
            None => Has::NoApp,
            Some(None) => Has::No,
            Some(Some(listed)) if same(&listed, exe) => Has::Yes,
            Some(Some(_)) => Has::Another,
        }
    }

    /// Puts RustCord into its list, or takes it out.
    fn set(self, on: bool, exe: &Path) -> Result<(), String> {
        let missing = || format!("{} isn't on this computer", self.name());
        let args = |args: &[&'static str]| args.iter().map(|a| OsStr::new(*a)).collect::<Vec<_>>();
        match self {
            Self::ClaudeCode => {
                let claude = program("claude").ok_or_else(missing)?;
                // (It refuses a name that is there already.)
                if self.listed().flatten().is_some() {
                    run(&claude, &args(&["mcp", "remove", "--scope", "user", NAME]))?;
                }
                if on {
                    let mut add = args(&["mcp", "add", "--scope", "user", NAME, "--"]);
                    add.extend([exe.as_os_str(), OsStr::new("--mcp")]);
                    run(&claude, &add)?;
                }
                Ok(())
            }
            Self::Codex => {
                let codex = program("codex").ok_or_else(missing)?;
                if !on {
                    return run(&codex, &args(&["mcp", "remove", NAME]));
                }
                let mut add = args(&["mcp", "add", NAME, "--"]);
                add.extend([exe.as_os_str(), OsStr::new("--mcp")]);
                run(&codex, &add)
            }
            Self::Claude => {
                let files = claude_files();
                // (A new file in one of its folders would hide the one in the
                // other, so one is only made where there is none at all.)
                let there: Vec<&PathBuf> = files.iter().filter(|f| f.is_file()).collect();
                let lists = if there.is_empty() { vec![files.first().ok_or_else(missing)?] } else { there };
                lists.iter().try_for_each(|file| write(file, on.then(|| entry(exe))))
            }
        }
    }
}

/// What AI apps without a button here need: the setup most of them take.
pub fn copied() -> Option<String> {
    serde_json::to_string_pretty(&json!({ "mcpServers": { NAME: entry(&exe()?) } })).ok()
}

fn entry(exe: &Path) -> Value {
    json!({ "command": exe.to_string_lossy(), "args": ["--mcp"] })
}

/// The program AI apps start.
fn exe() -> Option<PathBuf> {
    // (An AppImage's own is only there while it runs.)
    if let Some(image) = folder("APPIMAGE") {
        return Some(image);
    }
    let exe = std::env::current_exe().ok()?;
    // (Linux says so of a program that was updated while it was open.)
    Some(match exe.to_str().and_then(|e| e.strip_suffix(" (deleted)")) {
        Some(replaced) => replaced.into(),
        None => exe,
    })
}

fn same(listed: &str, exe: &Path) -> bool {
    let plain = |p: &str| if cfg!(windows) { p.replace('/', "\\").to_lowercase() } else { p.to_owned() };
    plain(listed) == plain(&exe.to_string_lossy())
}

fn home() -> Option<PathBuf> {
    Some(directories::BaseDirs::new()?.home_dir().to_owned())
}

/// A path from the environment.
fn folder(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).map(PathBuf::from).filter(|p| p.is_absolute())
}

/// Where programs are looked for: what the system says, and where the AI
/// apps install themselves, which a program that was started from a menu or
/// before them doesn't know.
fn folders() -> Vec<PathBuf> {
    let mut all: Vec<PathBuf> = std::env::var_os("PATH").map(|path| std::env::split_paths(&path).collect()).unwrap_or_default();
    if let Some(home) = home() {
        all.extend([".local/bin", ".claude/local", ".npm-global/bin", ".bun/bin", ".volta/bin", ".cargo/bin"].map(|d| home.join(d)));
    }
    if cfg!(windows) {
        all.extend(folder("APPDATA").map(|d| d.join("npm")));
        all.extend(folder("LOCALAPPDATA").map(|d| d.join(r"Programs\OpenAI\Codex\bin")));
    } else {
        all.extend(["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin"].map(PathBuf::from));
    }
    all.retain(|d| d.is_absolute());
    all
}

fn program(name: &str) -> Option<PathBuf> {
    let files = if cfg!(windows) { vec![format!("{name}.exe"), format!("{name}.cmd")] } else { vec![name.to_owned()] };
    folders().iter().flat_map(|d| files.iter().map(move |f| d.join(f))).find(|f| f.is_file())
}

/// Runs an AI app's own command, without a window for it.
fn run(program: &Path, args: &[&OsStr]) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    let mut command = crate::linux::desktop_command(program);
    #[cfg(not(target_os = "linux"))]
    let mut command = std::process::Command::new(program);
    command.args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
    if let Some(home) = home() {
        command.current_dir(home);
    }
    // (Some of them need Node, which may only be where they are.)
    if let Ok(path) = std::env::join_paths(folders()) {
        command.env("PATH", path);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = command.spawn().map_err(|e| e.to_string())?;
    let end = Instant::now() + TAKES;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < end => std::thread::sleep(Duration::from_millis(60)),
            _ => {
                let _ = child.kill();
                return Err("it took too long".into());
            }
        }
    };
    if status.success() {
        return Ok(());
    }
    let mut said = String::new();
    if let Some(mut errors) = child.stderr.take() {
        let _ = errors.read_to_string(&mut said);
    }
    Err(said.lines().rev().map(str::trim).find(|l| !l.is_empty()).map_or_else(|| status.to_string(), |l| super::text::short(l, 200)))
}

/// The files with the list of Claude's desktop app, for each way it is
/// installed here. None: it isn't.
fn claude_files() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    #[cfg(windows)]
    {
        // (Windows keeps the files of an app that came as a package apart.)
        let packages = folder("LOCALAPPDATA").and_then(|d| std::fs::read_dir(d.join("Packages")).ok());
        let claude = packages.into_iter().flatten().flatten().filter(|p| p.file_name().to_string_lossy().starts_with("Claude_"));
        dirs.extend(claude.map(|p| p.path().join(r"LocalCache\Roaming\Claude")));
        dirs.extend(folder("APPDATA").map(|d| d.join("Claude")));
    }
    #[cfg(not(windows))]
    dirs.extend(directories::BaseDirs::new().map(|d| d.config_dir().join("Claude")));
    dirs.retain(|d| d.is_dir());
    dirs.iter().map(|d| d.join("claude_desktop_config.json")).collect()
}

fn in_json(text: &str) -> Option<String> {
    let all: Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
    all["mcpServers"][NAME]["command"].as_str().map(str::to_owned)
}

/// The `command` under `[mcp_servers.rustcord]`.
fn in_toml(text: &str) -> Option<String> {
    let mut lines = text.lines().map(str::trim);
    lines.find(|l| l.strip_prefix("[mcp_servers.").and_then(|l| l.split(']').next()).is_some_and(|name| name.trim_matches(['"', '\'']) == NAME))?;
    let value = lines.take_while(|l| !l.starts_with('[')).find_map(|l| l.strip_prefix("command")?.trim_start().strip_prefix('='))?.trim();
    match value.strip_prefix('\'') {
        Some(literal) => literal.split('\'').next().map(str::to_owned),
        // (Such a string is written as in JSON, and a comment may follow.)
        None => serde_json::Deserializer::from_str(value).into_iter::<String>().next()?.ok(),
    }
}

/// Puts RustCord's `entry` into the list in `file`, or takes it out, and
/// leaves the rest as it is.
fn write(file: &Path, entry: Option<Value>) -> Result<(), String> {
    let text = match std::fs::read_to_string(file) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e.to_string()),
    };
    let text = with(&text, entry)?;
    // (A half-written file would cost Claude its whole setup.)
    let new = file.with_extension("rustcord-new");
    std::fs::write(&new, text).and_then(|()| std::fs::rename(&new, file)).map_err(|e| {
        let _ = std::fs::remove_file(&new);
        e.to_string()
    })
}

fn with(text: &str, entry: Option<Value>) -> Result<String, String> {
    let text = text.trim_start_matches('\u{feff}').trim();
    let mut all: Value = if text.is_empty() { json!({}) } else { serde_json::from_str(text).map_err(|e| format!("its settings can't be read ({e})"))? };
    let odd = "its settings aren't as expected";
    let servers = all.as_object_mut().ok_or(odd)?.entry("mcpServers").or_insert_with(|| json!({})).as_object_mut().ok_or(odd)?;
    match entry {
        Some(entry) => servers.insert(NAME.into(), entry),
        None => servers.shift_remove(NAME),
    };
    serde_json::to_string_pretty(&all).map_err(|e| e.to_string())
}

/// What the plugin's window knows of the AI apps on this computer. Looking
/// and changing takes a moment, so both happen on a thread of their own.
#[derive(Default)]
pub struct Setup {
    /// In the order of [`AiApp::ALL`]. None: not looked yet.
    pub has: Option<[Has; 3]>,
    /// The one that is being connected (or not any more).
    pub changing: Option<(AiApp, bool)>,
    at_work: Option<Receiver<([Has; 3], Result<(), String>)>>,
    /// The one connected last: it knows RustCord once it is started again.
    pub fresh: Option<AiApp>,
}

impl Setup {
    /// While the plugin's window is open. Gives back why an app couldn't be
    /// connected.
    pub fn poll(&mut self, ctx: &Context) -> Option<(AiApp, String)> {
        let Some(work) = &self.at_work else {
            if self.has.is_none() {
                self.start(ctx, None);
            }
            return None;
        };
        let (has, result) = match work.try_recv() {
            Ok(told) => told,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => (self.has.unwrap_or([Has::NoApp; 3]), Ok(())),
        };
        self.at_work = None;
        self.has = Some(has);
        let (app, on) = self.changing.take()?;
        self.fresh = (on && result.is_ok()).then_some(app);
        result.err().map(|why| (app, why))
    }

    pub fn change(&mut self, ctx: &Context, app: AiApp, on: bool) {
        if self.changing.is_none() {
            self.start(ctx, Some((app, on)));
        }
    }

    fn start(&mut self, ctx: &Context, change: Option<(AiApp, bool)>) {
        let Some(exe) = exe() else {
            self.has = Some([Has::NoApp; 3]);
            return;
        };
        let (tell, told) = channel();
        let ctx = ctx.clone();
        let work = move || {
            let result = change.map_or(Ok(()), |(app, on)| app.set(on, &exe));
            match (&result, change) {
                (Ok(()), Some((app, on))) => log::info!("mcp: {} {}", app.name(), if on { "has RustCord in its list" } else { "no longer has RustCord in its list" }),
                (Err(why), Some((app, _))) => log::warn!("mcp: {} couldn't be set up: {why}", app.name()),
                _ => {}
            }
            let _ = tell.send((AiApp::ALL.map(|app| app.has(&exe)), result));
            ctx.request_repaint();
        };
        if std::thread::Builder::new().name("rustcord-mcp-setup".into()).spawn(work).is_ok() {
            self.changing = change;
            self.at_work = Some(told);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rustcord_goes_into_a_list_and_out_of_it_and_the_rest_stays() {
        let before = "\u{feff}{\n  \"theme\": \"dark\",\n  \"mcpServers\": { \"files\": { \"command\": \"npx\" } },\n  \"about\": 1\n}";
        let exe = Path::new("/opt/rustcord");
        let now = with(before, Some(entry(exe))).unwrap();
        assert_eq!(in_json(&now).as_deref(), Some("/opt/rustcord"));
        let all: Value = serde_json::from_str(&now).unwrap();
        assert_eq!(all["mcpServers"]["files"]["command"], "npx");
        assert_eq!(all.as_object().unwrap().keys().collect::<Vec<_>>(), ["theme", "mcpServers", "about"]);
        let gone = with(&now, None).unwrap();
        assert_eq!(in_json(&gone), None);
        assert_eq!(serde_json::from_str::<Value>(&gone).unwrap(), serde_json::from_str::<Value>(before.trim_start_matches('\u{feff}')).unwrap());
        // An empty file is a new one, one that can't be read stays as it is.
        assert!(in_json(&with("", Some(entry(exe))).unwrap()).is_some());
        for odd in ["{ not json", "[]", "{\"mcpServers\": 3}"] {
            assert!(with(odd, Some(entry(exe))).is_err(), "{odd}");
        }
    }

    #[test]
    fn a_file_is_replaced_whole() {
        let dir = std::env::temp_dir().join(format!("rustcord-mcp-setup-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("claude_desktop_config.json");
        write(&file, Some(entry(Path::new("/a")))).unwrap();
        write(&file, Some(entry(Path::new("/b")))).unwrap();
        assert_eq!(in_json(&std::fs::read_to_string(&file).unwrap()).as_deref(), Some("/b"));
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn codex_s_list_is_read() {
        let list = |line: &str| format!("model = \"gpt\"\n[mcp_servers.other]\ncommand = \"npx\"\n\n[mcp_servers.rustcord]\nargs = [\"--mcp\"]\n{line}\n[mcp_servers.rustcord.env]\ncommand = \"no\"\n");
        assert_eq!(in_toml(&list(r#"command = "C:\\RustCord\\rustcord.exe" # mine"#)).as_deref(), Some(r"C:\RustCord\rustcord.exe"));
        assert_eq!(in_toml(&list(r"command = 'C:\RustCord\rustcord.exe'")).as_deref(), Some(r"C:\RustCord\rustcord.exe"));
        assert_eq!(in_toml(&list("")), None);
        assert_eq!(in_toml("[mcp_servers.other]\ncommand = \"npx\"\n"), None);
    }

    #[test]
    fn the_same_program_is_known_however_it_is_written() {
        assert!(same("/opt/rustcord", Path::new("/opt/rustcord")));
        assert!(!same("/opt/rustcord-old", Path::new("/opt/rustcord")));
        assert_eq!(same(r"c:/RUSTCORD/rustcord.exe", Path::new(r"C:\RustCord\rustcord.exe")), cfg!(windows));
        let copied: Value = serde_json::from_str(&copied().unwrap()).unwrap();
        assert_eq!(copied["mcpServers"]["rustcord"]["args"], json!(["--mcp"]));
    }
}
