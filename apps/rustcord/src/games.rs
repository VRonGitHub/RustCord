//! Running game detection (Settings → Registered Games, off by default), as in
//! Discord's desktop app: the programs running on this computer are matched
//! against Discord's list of detectable games and the games added in
//! Settings → Registered Games, and the game found shows as "Playing …" in
//! your presence (when Share my activity is on).
//!
//! Discord's list is the one its apps download (Discord web as well, though
//! a browser can't see programs): `detectables/games-v1.json` from Discord's
//! CDN, asked for again at most once a day, with its ETag. Discord web never
//! asks the API for `/applications/detectable`, and neither does RustCord.
//! RustCord keeps Steam app numbers and this system's executables in a small
//! file in the cache folder, and looks at the running programs every
//! [`SCAN_EVERY`] on a thread of its own. The same look tells Streamer Mode
//! when OBS or another streaming program runs (Discord's "Automatically
//! enable Streamer Mode"). While detection is off there is no thread,
//! no download and no file written.
//! Linux also keeps Windows executables for games running under Wine or Proton.

#[path = "steam_games.rs"]
mod steam_games;

use crate::play_time::{PlayTime, Reports};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::{mpsc, Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Where Discord's apps download the list from.
pub const LIST_URL: &str = "https://cdn.discordapp.com/detectables/games-v1.json";
/// The most of it that is read (it is a few megabytes).
pub const LIST_MAX_BYTES: usize = 64 << 20;
/// How long a downloaded list is used before it's asked for again (Discord's
/// `detectableGamesTtl`).
const LIST_TTL: Duration = Duration::from_secs(24 * 60 * 60);
/// A download that didn't arrive is asked for again after this long.
const LIST_RETRY: Duration = Duration::from_secs(60 * 60);
/// How often the running programs are looked at.
const SCAN_EVERY: Duration = Duration::from_secs(15);
/// How often a running game's play time is written down.
const SAVE_EVERY: Duration = Duration::from_secs(2 * 60);
/// The cache folder's copy of the list (including Steam app numbers).
const LIST_FILE: &str = "detectable-games.tsv";
/// The config folder's Registered Games.
const GAMES_FILE: &str = "games.json";
/// The list file's first line starts with this.
const LIST_HEADER: &str = "RustCord detectable games v2";

/// Discord's names for the systems whose executables are kept from the
/// list, this system's own first. On Linux the Windows ones too, for the
/// Windows games run by Wine or Proton.
const SYSTEMS: &[&str] = if cfg!(windows) {
    &["win32"]
} else if cfg!(target_os = "macos") {
    &["darwin"]
} else {
    &["linux", "win32"]
};

/// The game being played now.
#[derive(Clone, Debug, PartialEq)]
pub struct Playing {
    pub name: String,
    /// Discord's ID for the game, when it's in Discord's list.
    pub application_id: Option<String>,
    /// The program's file name, lowercase.
    pub exe: String,
    /// Its folder's name and the file name ("win64/game.exe", lowercase): all
    /// of its path Discord is ever told (see `crate::play_time`).
    pub exe_path: String,
    /// Its process for Toggle Screen Share, or u32::MAX when only
    /// Steam's app number is known and no window can be identified.
    pub pid: u32,
    /// When RustCord first saw it running (Unix milliseconds).
    pub since_ms: u64,
}

impl Playing {
    /// The game as a presence activity, as Discord's desktop app sends a
    /// detected game: "Playing <name>", since when, and its application.
    pub fn activity(&self) -> serde_json::Value {
        let mut a = serde_json::json!({ "type": 0, "name": self.name, "timestamps": { "start": self.since_ms } });
        if let Some(id) = &self.application_id {
            a["application_id"] = id.clone().into();
        }
        a
    }
}

/// A game in Registered Games: added by hand ("Add it!"), or one of
/// Discord's list that was detected here.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Registered {
    /// The program's file name, lowercase ("mygame.exe").
    pub exe: String,
    /// The name it shows as ("Playing My Game").
    pub name: String,
    /// Discord's ID for it, when it's in Discord's list (such a game is
    /// matched by the list, and this entry only holds its switch).
    pub application_id: Option<String>,
    /// Not detected (its switch in Registered Games is off).
    pub off: bool,
}

/// The Registered Games, from the config folder (none when there's no file).
fn load_registered() -> Vec<Registered> {
    let Some(path) = crate::paths::config_dir().map(|d| d.join(GAMES_FILE)) else { return Vec::new() };
    std::fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

/// Save the Registered Games (after a change).
fn save_registered(games: &[Registered]) {
    let Some(dir) = crate::paths::config_dir() else { return };
    if let Ok(json) = serde_json::to_vec_pretty(games) {
        let _ = write_replacing(&dir.join(GAMES_FILE), &json);
    }
}

/// Write a file whole, through a temporary one, so a crash never leaves half of it.
pub(crate) fn write_replacing(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    let partial = path.with_extension("partial");
    let written = std::fs::write(&partial, bytes).and_then(|()| std::fs::rename(&partial, path));
    if let Err(e) = &written {
        let _ = std::fs::remove_file(&partial);
        log::warn!("games: couldn't write {} ({e})", path.display());
    }
    written
}

fn unix_now() -> Duration {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default()
}

// ---- Discord's list ---------------------------------------------------------

/// Discord's list, as RustCord keeps it: the games in one text, a
/// line each ("id\tname\tsteam ids\texecutable\t…", the executables lowercase with `/`
/// between folders), and the executables sorted by file name.
#[derive(Debug, Default)]
struct Catalog {
    text: String,
    exes: Vec<Exe>,
    /// Steam app numbers and the starts of their lines, sorted by number.
    steam: Vec<(u32, u32)>,
    games: usize,
}

/// An executable in [`Catalog::text`]: where it is, and where its game's line starts.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Exe {
    at: u32,
    len: u32,
    line: u32,
    wine: bool,
}

/// The part of a list entry RustCord reads (the rest is skipped unread).
#[derive(Deserialize)]
struct Detectable {
    id: String,
    name: String,
    #[serde(default)]
    executables: Vec<Executable>,
    #[serde(default)]
    third_party_skus: Vec<StoreApp>,
}

#[derive(Deserialize)]
struct StoreApp {
    distributor: String,
    id: Option<String>,
    sku: Option<String>,
}

#[derive(Deserialize)]
struct Executable {
    #[serde(default)]
    os: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    is_launcher: bool,
    /// Needed on the program's command line, which RustCord doesn't read:
    /// such an executable is left out rather than matched too often.
    #[serde(default)]
    arguments: Option<String>,
}

/// An executable's file name (after its last `/`).
fn file_name(exe: &str) -> &str {
    exe.rsplit('/').next().unwrap_or(exe)
}

/// A program's path in the list's form: lowercase, `/` between folders.
fn list_form(path: &str) -> String {
    path.to_lowercase().replace('\\', "/")
}

/// The process (as [`Playing::pid`] has it) whose window a Go Live window
/// source (`window:<handle>`) shows.
#[cfg(windows)]
pub fn window_pid(source_id: &str) -> Option<u32> {
    use windows_sys::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;
    let handle = source_id.strip_prefix("window:")?.parse::<u64>().ok()?;
    let mut pid = 0u32;
    // SAFETY: only asks which process owns the window; a window that has
    // gone since gives 0.
    unsafe { GetWindowThreadProcessId(handle as usize as _, &mut pid) };
    (pid != 0).then_some(pid)
}

#[cfg(target_os = "macos")]
pub fn window_pid(source_id: &str) -> Option<u32> {
    voice::window_process(source_id)
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn window_pid(_: &str) -> Option<u32> {
    None
}

/// One process's program, as game detection names it: its file name (lower
/// case; for a Windows program Wine runs, that program's) and its path.
/// For the game overlay, about the app in front.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub fn program_of(pid: u32) -> Option<(String, String)> {
    let p = os::process(pid)?;
    Some((p.name, p.path?))
}

/// Whether `path` (in the list's form) is `exe`: it ends with it, at a folder boundary.
fn path_is(path: &str, exe: &str) -> bool {
    path.len() >= exe.len() && path.ends_with(exe) && (path.len() == exe.len() || path.as_bytes()[path.len() - exe.len() - 1] == b'/')
}

/// Names and executables become one line of the list file: no tabs or line breaks in them.
fn tsv_field(s: &str) -> String {
    s.replace(['\t', '\r', '\n'], " ")
}

impl Catalog {
    /// Discord's list (its JSON), keeping this system's games and Steam's: entries are
    /// read one at a time, so the whole list is never held parsed.
    fn from_discord(json: &[u8]) -> serde_json::Result<Self> {
        struct Entries<'a>(&'a mut Catalog);
        impl<'de> serde::de::Visitor<'de> for Entries<'_> {
            type Value = ();
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("Discord's list of detectable games")
            }
            fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
                while let Some(game) = seq.next_element::<Detectable>()? {
                    self.0.add(game);
                }
                Ok(())
            }
        }
        let mut catalog = Catalog::default();
        let mut de = serde_json::Deserializer::from_slice(json);
        serde::Deserializer::deserialize_seq(&mut de, Entries(&mut catalog))?;
        de.end()?;
        catalog.text.shrink_to_fit();
        catalog.sort();
        Ok(catalog)
    }

    fn add(&mut self, game: Detectable) {
        let line = self.text.len() as u32;
        let mut exes = game.executables.iter().filter(|e| SYSTEMS.contains(&e.os.as_str()) && !e.is_launcher && e.arguments.is_none() && !e.name.is_empty()).peekable();
        let mut steam = game.third_party_skus.iter().filter(|s| s.distributor == "steam").filter_map(|s| {
            let id = s.id.as_deref().and_then(|v| v.parse().ok()).or_else(|| s.sku.as_deref()?.parse().ok())?;
            steam_games::game(id, &game.name).then_some(id)
        }).peekable();
        if exes.peek().is_none() && steam.peek().is_none() { return; }
        self.text.push_str(&tsv_field(&game.id));
        self.text.push('\t');
        self.text.push_str(&tsv_field(&game.name));
        self.text.push('\t');
        for (i, id) in steam.enumerate() {
            if i != 0 { self.text.push(','); }
            self.text.push_str(&id.to_string());
            self.steam.push((id, line));
        }
        for e in exes {
            self.text.push('\t');
            // Linux stores both platforms. Keep their provenance on disk too.
            let wine = cfg!(target_os = "linux") && e.os == "win32";
            if cfg!(target_os = "linux") {
                self.text.push(if wine { 'w' } else { 'l' });
            }
            let at = self.text.len();
            self.text.push_str(&tsv_field(&list_form(&e.name)));
            self.exes.push(Exe { at: at as u32, len: (self.text.len() - at) as u32, line, wine });
        }
        self.text.push('\n');
        self.games += 1;
    }

    fn by_steam(&self, id: u32) -> Option<(&str, &str)> {
        let at = self.steam.partition_point(|&(app, _)| app < id);
        let &(_, line) = self.steam.get(at).filter(|&&(app, _)| app == id)?;
        self.identity(line)
    }

    fn identity(&self, line: u32) -> Option<(&str, &str)> {
        let mut fields = self.text.get(line as usize..)?.splitn(3, '\t');
        Some((fields.next()?, fields.next()?))
    }

    fn exe(&self, e: &Exe) -> &str {
        &self.text[e.at as usize..(e.at + e.len) as usize]
    }

    fn sort(&mut self) {
        let mut exes = std::mem::take(&mut self.exes);
        exes.sort_by(|a, b| file_name(self.exe(a)).cmp(file_name(self.exe(b))));
        exes.shrink_to_fit();
        self.exes = exes;
        self.steam.sort_unstable();
        self.steam.dedup();
        self.steam.shrink_to_fit();
    }

    /// The list file: a first line (header, ETag, when it was downloaded,
    /// whose executables it holds), then the games.
    fn to_tsv(&self, etag: Option<&str>, fetched: u64) -> String {
        format!("{LIST_HEADER}\t{}\t{fetched}\t{}\n{}", tsv_field(etag.unwrap_or("")), SYSTEMS.join(","), self.text)
    }

    /// The list file back: the list, its ETag, and when it was downloaded
    /// (Unix seconds). A file holding other systems' executables than
    /// [`SYSTEMS`] reads as nothing, so the whole list is downloaded again.
    fn from_tsv(mut file: String) -> Option<(Self, Option<String>, u64)> {
        let head_len = file.find('\n')? + 1;
        let head: String = file.drain(..head_len).collect();
        let mut head = head.trim_end().split('\t');
        if head.next()? != LIST_HEADER {
            return None;
        }
        let etag = head.next().filter(|e| !e.is_empty()).map(String::from);
        let fetched = head.next()?.parse().ok()?;
        if !head.next()?.split(',').eq(SYSTEMS.iter().copied()) {
            return None;
        }
        let mut catalog = Catalog { text: file, ..Default::default() };
        let mut line = 0;
        for l in catalog.text.split_inclusive('\n') {
            let mut at = line;
            let before = catalog.exes.len() + catalog.steam.len();
            for (i, field) in l.trim_end_matches('\n').split('\t').enumerate() {
                if i == 2 && !field.is_empty() {
                    for id in field.split(',') {
                        catalog.steam.push((id.parse().ok()?, line as u32));
                    }
                } else if i >= 3 && !field.is_empty() {
                    let (wine, exe) = if cfg!(target_os = "linux") {
                        match field.as_bytes().first()? {
                            b'w' => (true, field.get(1..)?),
                            b'l' => (false, field.get(1..)?),
                            _ => return None,
                        }
                    } else {
                        (false, field)
                    };
                    let start = at + field.len() - exe.len();
                    catalog.exes.push(Exe { at: start as u32, len: exe.len() as u32, line: line as u32, wine });
                }
                at += field.len() + 1;
            }
            catalog.games += usize::from(catalog.exes.len() + catalog.steam.len() > before);
            line += l.len();
        }
        catalog.sort();
        Some((catalog, etag, fetched))
    }

    fn len(&self) -> usize {
        self.games
    }

    /// The game a running program is, (Discord's ID, name): by its file name
    /// (lowercase), asking for its whole path (in the list's form) only when
    /// an executable of that name names folders too.
    fn find(&self, wine: bool, name: &str, path: &mut impl FnMut() -> Option<String>) -> Option<(&str, &str)> {
        let from = self.exes.partition_point(|e| file_name(self.exe(e)) < name);
        let mut full: Option<Option<String>> = None;
        for e in self.exes[from..].iter().take_while(|e| file_name(self.exe(e)) == name) {
            if e.wine != wine { continue; }
            let exe = self.exe(e);
            if exe.len() == name.len() || full.get_or_insert_with(&mut *path).as_deref().is_some_and(|p| path_is(p, exe)) {
                return self.identity(e.line);
            }
        }
        None
    }
}

/// The cache folder's copy of the list.
fn list_path() -> Option<PathBuf> {
    crate::paths::cache_dir().map(|d| d.join(LIST_FILE))
}

fn read_list(path: &std::path::Path) -> Option<String> {
    use std::io::Read;
    let mut text = String::new();
    std::fs::File::open(path).ok()?.take(LIST_MAX_BYTES as u64 + 1).read_to_string(&mut text).ok()?;
    (text.len() <= LIST_MAX_BYTES).then_some(text)
}

/// The saved list, its ETag and when it was downloaded (nothing saved: an empty list, never).
fn load_list() -> (Catalog, Option<String>, u64) {
    let file = list_path().and_then(|p| read_list(&p));
    file.and_then(Catalog::from_tsv).unwrap_or_default()
}

/// Discord's answer to the list request: the new list (saved in the cache
/// folder) or, when it hasn't changed (304), the saved one kept another day.
/// Runs on a blocking thread: the list is several megabytes of JSON.
pub fn save_list(answer: Option<(&[u8], Option<&str>)>) -> Result<usize, String> {
    let path = list_path().ok_or("no cache folder")?;
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let fetched = unix_now().as_secs();
    let (catalog, etag) = match answer {
        Some((json, etag)) => (Catalog::from_discord(json).map_err(|e| format!("Discord's list didn't read: {e}"))?, etag.map(String::from)),
        // (Not changed, but the saved list is gone, say the cache folder was
        // cleared: nothing to keep. The next try asks without the ETag.)
        None => {
            let (catalog, etag, _) = read_list(&path).and_then(Catalog::from_tsv).ok_or("the saved list is gone")?;
            (catalog, etag)
        }
    };
    // (A list that couldn't be saved is a failed try: asked for again an
    // hour later, not at once.)
    write_replacing(&path, catalog.to_tsv(etag.as_deref(), fetched).as_bytes()).map_err(|e| format!("couldn't save the list: {e}"))?;
    let games = catalog.len();
    drop(catalog);
    crate::diagnostics::release_this_threads_memory();
    Ok(games)
}

// ---- The running programs -----------------------------------------------------

/// A running program.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Program {
    /// Its file name as it is, without the extension (a name to start from).
    pub title: String,
    /// Its file name, lowercase.
    pub exe: String,
}

/// One running process: its file name (lowercase), and how to get its path.
struct Process {
    wine: bool,
    name: String,
    /// The path, when listing the processes gave it.
    path: Option<String>,
    pid: u32,
}

impl Process {
    fn listed<'a>(&self, catalog: &'a Catalog) -> Option<(&'a str, &'a str)> {
        catalog.find(self.wine, &self.name, &mut || {
            self.full_path()
        })
    }

    /// Its path in the list's form, where it can be told.
    fn full_path(&self) -> Option<String> {
        self.path.as_deref().map(list_form).or_else(|| os::path(self.pid).map(|s| list_form(&s)))
    }

    /// Whether it is a program of the Steam game with this number.
    fn of_steam_app(&self, app: u32) -> bool {
        self.path.clone().or_else(|| os::path(self.pid)).is_some_and(|path| steam_games::installed_in(&path, app))
    }

    /// The last folder of its path, and its name (see [`Playing::exe_path`]).
    fn short_path(&self) -> String {
        let path = self.full_path().unwrap_or_else(|| self.name.clone());
        let from = path.rmatch_indices('/').nth(1).map_or(0, |(at, _)| at + 1);
        path.get(from..).unwrap_or_default().to_string()
    }
}

/// Whether the game was switched off in Registered Games.
fn switched_off(games: &[Registered], exe: &str, application_id: Option<&str>) -> bool {
    games.iter().any(|g| g.off && if g.application_id.is_some() { g.application_id.as_deref() == application_id } else { g.exe == exe })
}

/// The game running now: the one already playing while it runs, else the
/// first program that is a game added by hand or one in Discord's list.
/// `users` tells whether a process (by its ID) is the user's own: a
/// service of the same name is never the game in the list (Intel's
/// `LMS.exe` is "Last Man Standing" there).
fn scan(processes: &[Process], catalog: &Catalog, games: &[Registered], before: Option<&Playing>, users: impl Fn(u32) -> bool, steam: Option<(u32, Option<&Process>)>) -> Option<Playing> {
    let mut found = scan_programs(processes, catalog, games, before, &users);
    let listed = steam.and_then(|(app, process)| {
        let (id, name) = catalog.by_steam(app)?;
        if found.as_ref().is_some_and(|g| g.application_id.as_deref() == Some(id)) { return None; }
        Some((app, process, id, name))
    });
    if let Some((app, process, id, name)) = listed {
        // Its process: the one Steam named, a program of that game in
        // Discord's list, or one that runs from the game's folder.
        let matched = process
            .or_else(|| processes.iter().find(|p| p.listed(catalog).is_some_and(|(other, _)| other == id) && users(p.pid)))
            .or_else(|| processes.iter().find(|p| p.of_steam_app(app) && users(p.pid)));
        if let Some(p) = matched {
            if games.iter().any(|g| g.application_id.is_none() && g.exe == p.name) {
                return found;
            }
        }
        if games.iter().any(|g| g.off && g.application_id.as_deref() == Some(id)) {
            // Avoid reporting the disabled game under a mistaken
            // executable match when Steam can't identify its PID.
            return found.filter(|g| g.application_id.is_none() || matched.is_some_and(|p| p.pid != g.pid));
        }
        found = Some(Playing {
            name: name.to_string(), application_id: Some(id.to_string()),
            exe: matched.map_or_else(|| format!("steam://run/{app}"), |p| p.name.clone()),
            exe_path: matched.map(Process::short_path).unwrap_or_default(),
            pid: matched.map_or(u32::MAX, |p| p.pid), since_ms: unix_now().as_millis() as u64,
        });
    }
    if let (Some(now), Some(last)) = (&mut found, before) {
        if now.application_id.is_some() && now.application_id == last.application_id {
            now.since_ms = last.since_ms;
        }
    }
    found
}

fn scan_programs(processes: &[Process], catalog: &Catalog, games: &[Registered], before: Option<&Playing>, users: impl Fn(u32) -> bool) -> Option<Playing> {
    // The game still running: its own process, or (when that one closed)
    // another of the same program.
    if let Some(b) = before.filter(|b| !switched_off(games, &b.exe, b.application_id.as_deref())) {
        // A namesake on another platform (or in another folder) must
        // not inherit a game that has just exited.
        let same = |p: &&Process| p.name == b.exe && b.application_id.as_deref().is_none_or(|id| {
            p.listed(catalog).is_some_and(|(found, _)| found == id)
        });
        let mine = processes.iter().find(|p| p.pid == b.pid && same(p)).or_else(|| processes.iter().find(same));
        if let Some(p) = mine {
            return Some(Playing { pid: p.pid, ..b.clone() });
        }
    }
    let since_ms = unix_now().as_millis() as u64;
    for p in processes {
        if let Some(g) = games.iter().find(|g| g.application_id.is_none() && g.exe == p.name) {
            if g.off {
                continue;
            }
            return Some(Playing { name: g.name.clone(), application_id: None, exe: p.name.clone(), exe_path: p.short_path(), pid: p.pid, since_ms });
        }
        if let Some((id, name)) = p.listed(catalog) {
            if switched_off(games, &p.name, Some(id)) || !users(p.pid) {
                continue;
            }
            return Some(Playing { name: name.to_string(), application_id: Some(id.to_string()), exe: p.name.clone(), exe_path: p.short_path(), pid: p.pid, since_ms });
        }
    }
    None
}

/// Whether a process is one of `tools` (`crate::streamer::STREAMER_TOOLS`):
/// by its file name, and the folder before it where a tool names one; a
/// macOS app by its bundle among the path's folders.
fn is_streamer_tool(tools: &[&str], p: &Process) -> bool {
    tools.iter().any(|tool| {
        if tool.ends_with(".app") {
            p.path.as_deref().is_some_and(|path| path.split('/').any(|part| part.eq_ignore_ascii_case(tool)))
        } else if file_name(tool) != p.name {
            false
        } else if tool.contains('/') {
            p.path.clone().or_else(|| os::path(p.pid)).is_some_and(|path| path_is(&list_form(&path), tool))
        } else {
            true
        }
    })
}

/// Folders whose programs are the system's own, never games (in the list's form).
fn system_folders() -> Vec<String> {
    if cfg!(windows) {
        std::env::var("SystemRoot").map(|root| vec![format!("{}/", list_form(&root))]).unwrap_or_default()
    } else if cfg!(target_os = "macos") {
        ["/system/", "/usr/libexec/", "/usr/sbin/", "/sbin/"].map(String::from).to_vec()
    } else {
        // (`c:/windows/`: Wine's own Windows programs, seen by their Windows paths.)
        ["/usr/sbin/", "/sbin/", "/usr/libexec/", "/usr/lib/systemd/", "/lib/systemd/", "c:/windows/"].map(String::from).to_vec()
    }
}

/// The running programs, each once, by name (for "Add it!"): the system's
/// own and the ones whose path can't be read (protected ones) left out.
fn programs() -> Vec<Program> {
    let system = system_folders();
    let mut out: Vec<Program> = os::processes()
        .into_iter()
        .filter_map(|p| {
            let path = p.path.or_else(|| os::path(p.pid))?;
            let form = list_form(&path);
            if p.name.is_empty() || system.iter().any(|s| form.starts_with(s.as_str())) {
                return None;
            }
            // (The file name as it is, for a name to start from.)
            let shown = file_name(&path.replace('\\', "/")).to_string();
            let title = shown.rsplit_once('.').map_or(shown.as_str(), |(stem, _)| stem).to_string();
            Some(Program { title, exe: p.name })
        })
        .collect();
    out.sort_by(|a, b| a.title.to_lowercase().cmp(&b.title.to_lowercase()).then_with(|| a.exe.cmp(&b.exe)));
    out.dedup_by(|a, b| a.exe == b.exe);
    out
}

/// Whether a program is Wine's loader (what `/proc/<pid>/exe` names for
/// every Windows program Wine or Proton runs).
#[cfg(any(target_os = "linux", test))]
fn is_wine_loader(name: &str) -> bool {
    matches!(name, "wine" | "wine64" | "wine-preloader" | "wine64-preloader")
}

/// The Windows program a process of Wine's loader runs, (its file name,
/// lowercase; its path), from the process's command line: Wine puts the
/// program's path first, as it was started (`C:\…`, `Z:\…` or a Unix path),
/// then the arguments, each ended by a NUL. None while the loader's own
/// path is still first (the process is starting) and when there's nothing.
#[cfg(any(target_os = "linux", test))]
fn wine_program(cmdline: &[u8]) -> Option<(String, String)> {
    let end = cmdline.iter().take(4096).position(|&b| b == 0)?;
    let path = String::from_utf8_lossy(cmdline.get(..end)?).into_owned();
    let form = list_form(&path);
    let name = file_name(&form);
    if name.is_empty() || is_wine_loader(name) || form.starts_with("c:/windows/")
        || form.contains("/drive_c/windows/") || form.contains("/dosdevices/c:/windows/")
        || matches!(name.strip_suffix(".exe").unwrap_or(name),
            "start" | "winedevice" | "services" | "explorer" | "plugplay" | "rpcss" | "svchost"
            | "conhost" | "wineboot" | "winemenubuilder" | "wineserver" | "winedbg" | "winecfg"
            | "rundll32" | "regsvr32" | "tabtip" | "wineconsole" | "winemenubuilder64" | "winepath"
            | "installinf-x86" | "installinf-x86_64" | "msiexec" | "cmd" | "regedit")
    {
        return None;
    }
    Some((name.to_owned(), path))
}

#[cfg(any(target_os = "linux", test))]
fn read_wine_program(mut input: impl std::io::Read) -> Option<(String, String)> {
    let mut buf = [0; 4096];
    let mut used = 0;
    while used < buf.len() {
        let tail = buf.get_mut(used..)?;
        let n = input.read(tail).ok()?;
        if n == 0 { break; }
        used += n;
        if tail.get(..n)?.contains(&0) {
            return wine_program(buf.get(..used)?);
        }
    }
    None
}

/// The processes of the program `name` (in lowercase), but this one.
#[cfg(windows)]
pub fn running(name: &str) -> Vec<u32> {
    os::processes().into_iter().filter(|p| p.name == name).map(|p| p.pid).collect()
}

#[cfg(windows)]
mod os {
    use super::Process;
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS};
    use windows_sys::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION};

    /// The running processes by file name (Windows gives no paths here).
    pub fn processes() -> Vec<Process> {
        let me = std::process::id();
        let mut out = Vec::new();
        // SAFETY: a process snapshot (TH32CS_SNAPPROCESS) walked with a
        // correctly sized entry, then closed.
        unsafe {
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snap == INVALID_HANDLE_VALUE {
                return out;
            }
            let mut e: PROCESSENTRY32W = std::mem::zeroed();
            e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
            let mut more = Process32FirstW(snap, &mut e);
            while more != 0 {
                if e.th32ProcessID != 0 && e.th32ProcessID != me {
                    let len = e.szExeFile.iter().position(|c| *c == 0).unwrap_or(e.szExeFile.len());
                    out.push(Process { wine: false, name: String::from_utf16_lossy(&e.szExeFile[..len]).to_lowercase(), path: None, pid: e.th32ProcessID });
                }
                more = Process32NextW(snap, &mut e);
            }
            CloseHandle(snap);
        }
        out
    }

    /// A process's whole path (asked for only when a game's executable
    /// names folders, and for "Add it!").
    pub fn path(pid: u32) -> Option<String> {
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        // SAFETY: the handle is checked, used for this query only, and
        // closed; Windows is told the buffer's size and writes `len` back.
        let ok = unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if h.is_null() {
                return None;
            }
            let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut len) != 0;
            CloseHandle(h);
            ok
        };
        ok.then(|| String::from_utf16_lossy(&buf[..(len as usize).min(buf.len())]))
    }

    /// Whether a process runs in this user's session (asked only of a game
    /// found in the list): Windows' services run in session 0, and one that
    /// can't be looked at isn't a program this user started.
    pub fn users(pid: u32) -> bool {
        use windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId;
        use windows_sys::Win32::System::Threading::GetCurrentProcessId;
        let (mut mine, mut theirs) = (0u32, 0u32);
        // SAFETY: each call only writes the session ID it's given room for.
        unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut mine) != 0 && ProcessIdToSessionId(pid, &mut theirs) != 0 && mine == theirs }
    }
}

#[cfg(target_os = "linux")]
mod os {
    use super::Process;

    /// The running processes this user may look at, with their paths
    /// (`/proc/<pid>/exe`; for a Windows program run by Wine, its Windows path).
    pub fn processes() -> Vec<Process> {
        let me = std::process::id();
        let Ok(dir) = std::fs::read_dir("/proc") else { return Vec::new() };
        dir.flatten().filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok()).filter(|&pid| pid != me).filter_map(process).collect()
    }

    pub fn process(pid: u32) -> Option<Process> {
        let path = std::fs::read_link(format!("/proc/{pid}/exe")).ok()?.to_string_lossy().into_owned();
        // (A program replaced while running reads "… (deleted)".)
        let path = path.strip_suffix(" (deleted)").unwrap_or(&path).to_string();
        let name = super::file_name(&path);
        // Every Windows program Wine runs is Wine's loader here: the
        // one it runs is on its command line, read for these only.
        if super::is_wine_loader(name) {
            let file = std::fs::File::open(format!("/proc/{pid}/cmdline")).ok()?;
            let (name, path) = super::read_wine_program(file)?;
            return Some(Process { wine: true, name, path: Some(path), pid });
        }
        Some(Process { wine: false, name: name.to_lowercase(), path: Some(path), pid })
    }

    pub fn path(_pid: u32) -> Option<String> {
        None
    }

    /// (Only this user's processes are listed: another user's `exe` can't be read.)
    pub fn users(_pid: u32) -> bool {
        true
    }
}

#[cfg(target_os = "macos")]
mod os {
    use super::Process;

    /// The running processes this user may look at, with their paths
    /// (libproc: no program is started for it).
    pub fn processes() -> Vec<Process> {
        let me = std::process::id();
        // SAFETY: a null buffer asks for the count only.
        let count = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) };
        if count <= 0 {
            return Vec::new();
        }
        // Room for processes started in between.
        let mut pids = vec![0 as libc::pid_t; count as usize + 64];
        let bytes = (pids.len() * std::mem::size_of::<libc::pid_t>()) as libc::c_int;
        // SAFETY: the buffer is `bytes` long and libproc is told so.
        let n = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast(), bytes) };
        pids.truncate(n.max(0) as usize);
        pids.into_iter().filter(|&p| p > 0 && p as u32 != me).filter_map(|pid| process(pid as u32)).collect()
    }

    pub fn process(pid: u32) -> Option<Process> {
        let mut buf = [0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
        // SAFETY: the buffer is PROC_PIDPATHINFO_MAXSIZE bytes and libproc is told so.
        let len = unsafe { libc::proc_pidpath(pid as libc::c_int, buf.as_mut_ptr().cast(), buf.len() as u32) };
        let path = String::from_utf8_lossy(buf.get(..usize::try_from(len).ok().filter(|n| *n > 0)?)?).into_owned();
        Some(Process { wine: false, name: super::file_name(&path).to_lowercase(), path: Some(path), pid })
    }

    pub fn path(_pid: u32) -> Option<String> {
        None
    }

    /// Whether a process (asked only of a game found in the list) is this
    /// user's: the system's daemons run as other users.
    pub fn users(pid: u32) -> bool {
        // SAFETY: a zeroed plain C struct, filled by libproc, which is told its size.
        let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
        let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
        // SAFETY: as above; `getuid` can't fail.
        unsafe { libc::proc_pidinfo(pid as libc::c_int, libc::PROC_PIDTBSDINFO, 0, (&mut info as *mut libc::proc_bsdinfo).cast(), size) == size && info.pbi_uid == libc::getuid() }
    }
}

/// Elsewhere: no programs are seen.
#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
mod os {
    use super::Process;

    pub fn processes() -> Vec<Process> {
        Vec::new()
    }

    pub fn path(_pid: u32) -> Option<String> {
        None
    }

    pub fn users(_pid: u32) -> bool {
        true
    }
}

// ---- The detection thread ---------------------------------------------------------

/// What RustCord asks the detection thread.
enum Ask {
    /// The Registered Games changed.
    Games(Vec<Registered>),
    /// Discord's list was downloaded again (or found unchanged): read it.
    Reload,
    /// List the running programs (for "Add it!").
    Programs,
    /// Forget when and how long a game was played (its ID in Discord's list,
    /// its program).
    Forget(Option<String>, String),
}

/// What the detection thread tells RustCord.
enum Report {
    /// The game being played now changed (None: none).
    Playing(Option<Playing>),
    /// Discord's list is missing or a day old: download it (sending this ETag).
    ListDue(Option<String>),
    /// The running programs.
    Programs(Vec<Program>),
    /// A streaming program (OBS, XSplit…) started running, or the last one
    /// quit.
    StreamerTools(bool),
    /// The game is still being played: its time was saved.
    StillPlaying,
}

/// The detection thread, while the experiment is on. Dropping it ends the thread.
struct Detector {
    asks: mpsc::Sender<Ask>,
    reports: mpsc::Receiver<Report>,
}

impl Detector {
    fn start(games: Vec<Registered>, times: Arc<Mutex<PlayTime>>, ctx: eframe::egui::Context) -> Option<Self> {
        let (asks, asked) = mpsc::channel();
        let (report, reports) = mpsc::channel();
        let tell = move |r: Report| {
            let _ = report.send(r);
            ctx.request_repaint();
        };
        std::thread::Builder::new().name("game detection".into()).spawn(move || run(&asked, tell, games, &times)).ok()?;
        Some(Self { asks, reports })
    }

    fn ask(&self, ask: Ask) {
        let _ = self.asks.send(ask);
    }
}

/// The play times, whatever happened to another thread that held them.
pub fn lock(times: &Mutex<PlayTime>) -> MutexGuard<'_, PlayTime> {
    times.lock().unwrap_or_else(PoisonError::into_inner)
}

fn run(asked: &mpsc::Receiver<Ask>, tell: impl Fn(Report), mut games: Vec<Registered>, times: &Mutex<PlayTime>) {
    *lock(times) = PlayTime::load();
    let (mut looked_at, mut saved_at) = (Instant::now(), Instant::now());
    let (mut catalog, mut etag, mut fetched) = load_list();
    let can_save = list_path().is_some();
    let mut asked_for_list: Option<Instant> = None;
    let mut playing: Option<Playing> = None;
    let mut looked = false;
    let mut streaming = false;
    let mut steam = steam_games::Steam::default();
    loop {
        // Discord's list, once a day (a download that didn't come is asked
        // for again an hour later).
        let old = unix_now().saturating_sub(Duration::from_secs(fetched)) >= LIST_TTL;
        if can_save && old && asked_for_list.is_none_or(|at| at.elapsed() >= LIST_RETRY) {
            asked_for_list = Some(Instant::now());
            // (The ETag only with the list still saved: the cache folder may
            // have been cleared since, and "not changed" would leave nothing.)
            let saved = list_path().is_some_and(|p| p.is_file());
            tell(Report::ListDue(etag.clone().filter(|_| saved)));
        }
        let processes = os::processes();
        let now = scan(&processes, &catalog, &games, playing.as_ref(), os::users, steam.running(&processes, &catalog));
        // How long it was played: the time since the last look, unless the
        // computer slept in between.
        let since = std::mem::replace(&mut looked_at, Instant::now()).elapsed();
        if let Some(p) = &now {
            let same = playing.as_ref().is_some_and(|before| before.application_id == p.application_id && (p.application_id.is_some() || before.exe == p.exe));
            let time = if same && since < SCAN_EVERY * 3 { since } else { Duration::ZERO };
            lock(times).played(p, time, chrono::Local::now());
        }
        // (The first look is told even when it finds nothing.)
        let first = !std::mem::replace(&mut looked, true);
        if first || now != playing {
            if playing.is_some() || now.is_some() {
                lock(times).save();
                saved_at = Instant::now();
            }
            playing = now;
            tell(Report::Playing(playing.clone()));
        } else if playing.is_some() && saved_at.elapsed() >= SAVE_EVERY {
            lock(times).save();
            saved_at = Instant::now();
            tell(Report::StillPlaying);
        }
        // The same look serves Streamer Mode's automatic switch.
        let tools = processes.iter().any(|p| is_streamer_tool(crate::streamer::STREAMER_TOOLS, p));
        if tools != streaming {
            streaming = tools;
            tell(Report::StreamerTools(tools));
        }
        match asked.recv_timeout(SCAN_EVERY) {
            Ok(Ask::Games(g)) => games = g,
            Ok(Ask::Reload) => {
                (catalog, etag, fetched) = load_list();
                asked_for_list = None;
                crate::diagnostics::release_this_threads_memory();
            }
            Ok(Ask::Programs) => tell(Report::Programs(programs())),
            Ok(Ask::Forget(application_id, exe)) => {
                let mut times = lock(times);
                times.forget(application_id.as_deref(), &exe);
                times.save();
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    if playing.is_some() {
        lock(times).save();
    }
}

// ---- In the app -------------------------------------------------------------------

/// Game detection's side in the app: the thread while the experiment is
/// on, and what it found.
#[derive(Default)]
pub struct Games {
    detector: Option<Detector>,
    /// Detection was started (the experiment is on).
    pub on: bool,
    pub registered: Vec<Registered>,
    pub playing: Option<Playing>,
    /// The thread has looked at least once: with no game above, none runs.
    pub looked: bool,
    /// The running programs for "Add it!" (None until the thread answers).
    pub programs: Option<Vec<Program>>,
    /// "Add it!" is open: the program picked, and the name typed.
    pub adding: Option<(Option<String>, String)>,
    /// The detected game last put in your presence (None: nothing yet this session).
    pub sent: Option<Option<serde_json::Value>>,
    /// When and how long each game was played here.
    pub times: Arc<Mutex<PlayTime>>,
    /// What Discord was told of it, for Recent Activity.
    pub reports: Reports,
}

/// What [`Games::poll`] found.
#[derive(Default)]
pub struct Polled {
    /// The game being played changed.
    pub playing: bool,
    /// Discord's list is due: download it, sending this ETag.
    pub list_due: Option<Option<String>>,
    /// A streaming program started running (true) or the last one quit.
    pub streamer_tools: Option<bool>,
}

impl Games {
    pub fn enabled(opted_in: bool, demo: bool) -> bool {
        opted_in && !demo
    }

    pub fn start(&mut self, ctx: &eframe::egui::Context) {
        self.on = true;
        self.registered = load_registered();
        self.detector = Detector::start(self.registered.clone(), self.times.clone(), ctx.clone());
    }

    /// Forget when and how long a game was played.
    pub fn forget(&self, application_id: Option<&str>, exe: &str) {
        lock(&self.times).forget(application_id, exe);
        if let Some(d) = &self.detector {
            d.ask(Ask::Forget(application_id.map(String::from), exe.to_string()));
        }
    }

    /// Switched off: the thread ends, and the game it found is forgotten
    /// (what went into your presence is kept, to be cleared).
    pub fn stop(&mut self) {
        *self = Self { sent: self.sent.take(), ..Self::default() };
    }

    /// What the thread said since the last look.
    pub fn poll(&mut self) -> Polled {
        let mut out = Polled::default();
        let Some(d) = &self.detector else { return out };
        for r in d.reports.try_iter() {
            match r {
                Report::Playing(p) => {
                    self.playing = p;
                    self.looked = true;
                    out.playing = true;
                }
                Report::ListDue(etag) => out.list_due = Some(etag),
                Report::Programs(p) => self.programs = Some(p),
                Report::StreamerTools(on) => out.streamer_tools = Some(on),
                Report::StillPlaying => {}
            }
        }
        // A game of Discord's list played here for the first time joins
        // Registered Games, where it can be switched off (as in Discord's app).
        if let Some(p) = self.playing.as_ref().filter(|_| out.playing) {
            if p.application_id.is_some() && !self.registered.iter().any(|g| g.application_id == p.application_id) {
                self.registered.insert(0, Registered { exe: p.exe.clone(), name: p.name.clone(), application_id: p.application_id.clone(), off: false });
                self.changed();
            }
        }
        out
    }

    /// The Registered Games changed: saved, and the thread told.
    pub fn changed(&mut self) {
        save_registered(&self.registered);
        if let Some(d) = &self.detector {
            d.ask(Ask::Games(self.registered.clone()));
        }
    }

    /// Discord's list was saved again: the thread reads it.
    pub fn list_saved(&self) {
        if let Some(d) = &self.detector {
            d.ask(Ask::Reload);
        }
    }

    /// "Add it!": the running programs are listed.
    pub fn ask_programs(&mut self) {
        self.programs = None;
        if let Some(d) = &self.detector {
            d.ask(Ask::Programs);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST: &str = r#"[
        {"id": "1", "name": "Solo Game", "aliases": ["Solo"], "executables": [
            {"os": "win32", "name": "solo.exe", "is_launcher": false},
            {"os": "linux", "name": "solo", "is_launcher": false},
            {"os": "darwin", "name": "solo.app/contents/macos/solo", "is_launcher": false}]},
        {"id": "2", "name": "Deep Game", "executables": [
            {"os": "win32", "name": "deep/bin/game.exe", "is_launcher": false},
            {"os": "linux", "name": "deep/bin/game", "is_launcher": false},
            {"os": "darwin", "name": "deep/bin/game", "is_launcher": false}]},
        {"id": "3", "name": "A Launcher", "executables": [
            {"os": "win32", "name": "launcher.exe", "is_launcher": true},
            {"os": "linux", "name": "launcher", "is_launcher": true},
            {"os": "darwin", "name": "launcher", "is_launcher": true}]},
        {"id": "4", "name": "Picky Game", "executables": [
            {"os": "win32", "name": "game.exe", "is_launcher": false, "arguments": "--picky"},
            {"os": "linux", "name": "game", "is_launcher": false, "arguments": "--picky"},
            {"os": "darwin", "name": "game", "is_launcher": false, "arguments": "--picky"}]},
        {"id": "5", "name": "Elsewhere", "executables": [{"os": "nintendo", "name": "x.exe"}]}
    ]"#;

    fn exe(name: &str) -> String {
        if cfg!(windows) {
            format!("{name}.exe")
        } else {
            name.to_string()
        }
    }

    /// The list keeps this system's games (on Linux with their Windows
    /// executables too), launchers and argument-only executables left out,
    /// and matches by file name, a folder-naming executable by its path's
    /// end only.
    #[test]
    fn the_list_matches_programs() {
        let catalog = Catalog::from_discord(LIST.as_bytes()).unwrap();
        assert_eq!(catalog.len(), 2, "{catalog:?}");
        assert_eq!(catalog.exes.len(), if cfg!(target_os = "linux") { 4 } else { 2 }, "{catalog:?}");
        let no_path = &mut || None;
        assert_eq!(catalog.find(cfg!(target_os = "linux"), "solo.exe", no_path).is_some(), !cfg!(target_os = "macos"));
        if cfg!(target_os = "macos") {
            let mut solo = || Some("/applications/solo.app/contents/macos/solo".to_string());
            assert_eq!(catalog.find(false, "solo", &mut solo), Some(("1", "Solo Game")));
        } else {
            assert_eq!(catalog.find(false, &exe("solo"), no_path), Some(("1", "Solo Game")));
        }
        assert_eq!(catalog.find(false, &exe("launcher"), no_path), None);
        // "game" names folders: the path decides.
        assert_eq!(catalog.find(false, &exe("game"), no_path), None);
        let mut deep = || Some(format!("c:/games/deep/bin/{}", exe("game")));
        assert_eq!(catalog.find(false, &exe("game"), &mut deep), Some(("2", "Deep Game")));
        let mut elsewhere = || Some(format!("c:/games/notdeep/bin/{}", exe("game")));
        assert_eq!(catalog.find(false, &exe("game"), &mut elsewhere), None);
        assert!(path_is("c:/x/deep/bin/game.exe", "deep/bin/game.exe"));
        assert!(!path_is("c:/x/undeep/bin/game.exe", "deep/bin/game.exe"));
        assert_eq!(list_form(r"C:\Games\Deep\Bin\Game.exe"), "c:/games/deep/bin/game.exe");
    }

    /// The list file reads back as it was written, ETag and age included,
    /// and a file that isn't one reads as nothing.
    #[test]
    fn the_list_file_reads_back() {
        let catalog = Catalog::from_discord(LIST.as_bytes()).unwrap();
        let tsv = catalog.to_tsv(Some("\"abc\""), 1_700_000_000);
        let (back, etag, fetched) = Catalog::from_tsv(tsv).expect("a list file");
        assert_eq!((&back.text, &back.exes, back.games, etag.as_deref(), fetched), (&catalog.text, &catalog.exes, 2, Some("\"abc\""), 1_700_000_000));
        assert!(Catalog::from_tsv("something else\t1\t2\n".into()).is_none());
        assert!(Catalog::from_discord(b"{\"not\": \"a list\"}").is_err());
    }

    /// A list without Steam numbers must be downloaded again without its ETag.
    #[test]
    fn an_older_list_file_is_downloaded_again() {
        let older = format!("RustCord detectable games\t\"abc\"\t1700000000\t{}\n1\tSolo Game\tsolo\n", SYSTEMS.join(","));
        assert!(Catalog::from_tsv(older).is_none());
        assert!(Catalog::from_tsv(format!("{LIST_HEADER}\t\"abc\"\t1700000000\tnintendo\n")).is_none());
    }

    #[test]
    fn steam_numbers_survive_the_cache_without_an_executable() {
        let json = br#"[
            {"id":"1","name":"Dota 2","third_party_skus":[{"distributor":"steam","id":"570"},{"distributor":"steam","sku":"571"},{"distributor":"xbox","id":"123"}]},
            {"id":"2","name":"Steamworks Common Redistributables","third_party_skus":[{"distributor":"steam","id":"228980"}]},
            {"id":"3","name":"Game Soundtrack","third_party_skus":[{"distributor":"steam","id":"222"}]},
            {"id":"4","name":"Proton Experimental","third_party_skus":[{"distributor":"steam","id":"333"}]},
            {"id":"5","name":"Other","third_party_skus":[{"distributor":"steam","id":"bad"}]}
        ]"#;
        let list = Catalog::from_discord(json).unwrap();
        let (catalog, _, _) = Catalog::from_tsv(list.to_tsv(None, 1)).unwrap();
        assert_eq!(catalog.len(), 1);
        assert_eq!(catalog.steam, list.steam);
        assert_eq!(catalog.by_steam(570), Some(("1", "Dota 2")));
        assert_eq!(catalog.by_steam(571), catalog.by_steam(570));
        for id in [0, 123, 222, 333, 228980] { assert_eq!(catalog.by_steam(id), None); }
        let game = scan(&[], &catalog, &[], None, |_| true, Some((570, None))).unwrap();
        assert_eq!(game.application_id.as_deref(), Some("1"));
        assert_eq!(game.pid, u32::MAX);
        assert_eq!(scan(&[], &catalog, &[], Some(&game), |_| true, None), None);
        let off = Registered { application_id: Some("1".into()), off: true, ..Default::default() };
        assert_eq!(scan(&[], &catalog, &[off], Some(&game), |_| true, Some((570, None))), None);
    }

    #[test]
    fn steam_and_the_program_are_one_game() {
        let json = br#"[{"id":"1","name":"Dota 2","third_party_skus":[{"distributor":"steam","id":"570"}],
            "executables":[{"os":"win32","name":"dota2"},{"os":"linux","name":"dota2"},{"os":"darwin","name":"dota2"}]}]"#;
        let list = Catalog::from_discord(json).unwrap();
        let (catalog, _, _) = Catalog::from_tsv(list.to_tsv(None, 1)).unwrap();
        let process = |name: &str| Process { wine: false, name: name.into(), path: None, pid: 42 };
        let programs = [process("dota2")];
        let mut first = scan(&[], &catalog, &[], None, |_| true, Some((570, None))).unwrap();
        first.since_ms = 7;
        let both = scan(&programs, &catalog, &[], Some(&first), |_| true, Some((570, None))).unwrap();
        assert_eq!(both.activity(), first.activity());
        assert_eq!((both.pid, both.exe.as_str()), (42, "dota2"));
        assert_eq!(scan(&programs, &catalog, &[], Some(&both), |_| true, None), Some(both.clone()));
        let renamed = [process("other")];
        let by_pid = scan(&renamed, &catalog, &[], Some(&both), |_| true, Some((570, renamed.first()))).unwrap();
        assert_eq!(by_pid.activity(), first.activity());
        assert_eq!(by_pid.exe, "other");
        // Known by its number alone, among other programs from Steam's library.
        let library = std::env::temp_dir().join(format!("rustcord-steam-{}", std::process::id()));
        std::fs::create_dir_all(library.join("SteamApps")).unwrap();
        for (app, folder) in [(431960, "wallpaper_engine"), (570, "Dota 2 Beta")] {
            let note = format!(r#""AppState" {{ "appid" "{app}" "name" "Something" "installdir" "{folder}" "InstalledDepots" {{ }} }}"#);
            std::fs::write(library.join(format!("SteamApps/appmanifest_{app}.acf")), note).unwrap();
        }
        let at = |pid: u32, name: &str, path: &str| Process { wine: false, name: name.into(), path: Some(library.join("SteamApps/common").join(path).to_string_lossy().into_owned()), pid };
        let programs = [
            at(41, "wallpaper64.exe", "wallpaper_engine/wallpaper64.exe"),
            at(43, "game.exe", "dota 2 beta/game.exe"),
        ];
        let found = scan(&programs, &catalog, &[], None, |_| true, Some((570, None))).unwrap();
        let alone = scan(&programs[..1], &catalog, &[], None, |_| true, Some((570, None))).unwrap();
        let _ = std::fs::remove_dir_all(&library);
        assert_eq!((found.exe.as_str(), found.exe_path.as_str(), found.pid), ("game.exe", "dota 2 beta/game.exe", 43));
        assert_eq!((alone.exe.as_str(), alone.pid), ("steam://run/570", u32::MAX));
        assert!(!steam_games::client(&programs, |_| true));
        assert!(!steam_games::client(&[process("steam.exe")], |_| false));
        assert!(steam_games::client(&[process("steam_osx")], |_| true));
    }

    /// A process of Wine's loader is the Windows program first on its
    /// command line (as Wine 9, Wine 11 and Proton show them), or still the
    /// loader while the loader's own path is first.
    #[test]
    fn wine_processes_are_their_windows_program() {
        let unix = b"/home/u/My Games/Game Folder/Win64/Game.exe\0-some\0arg\0\0\0\0";
        assert_eq!(wine_program(unix), Some(("game.exe".into(), "/home/u/My Games/Game Folder/Win64/Game.exe".into())));
        let windows = b"Z:\\home\\u\\My Games\\Game Folder\\Other\\Child.exe\0-some\0arg\0\0\0";
        assert_eq!(wine_program(windows), Some(("child.exe".into(), r"Z:\home\u\My Games\Game Folder\Other\Child.exe".into())));
        let own = b"C:\\windows\\system32\\explorer.exe\0/desktop\0\0\0";
        assert_eq!(wine_program(own), None);
        assert_eq!(wine_program(b"start.exe\0/exec\0/home/u/Game.exe\0"), None);
        assert_eq!(wine_program(b"C:\\Games\\Last.exe"), None);
        let accented = "/home/u/Jeu é/Accent.exe\0\0".as_bytes();
        assert_eq!(wine_program(accented), Some(("accent.exe".into(), "/home/u/Jeu é/Accent.exe".into())));
        assert_eq!(wine_program(b"/home/u/Jeu \xe9/Latin.exe\0"), Some(("latin.exe".into(), "/home/u/Jeu \u{fffd}/Latin.exe".into())));
        // Starting: the loader's path (or the preloader's), then the program.
        assert_eq!(wine_program(b"/usr/lib/wine/wine64\0C:\\windows\\system32\\services.exe\0"), None);
        assert_eq!(wine_program(b"/opt/wine-stable/lib/wine/i386-unix/wine\0/home/u/Game.exe\0-some\0arg\0\0"), None);
        assert_eq!(wine_program(b"/opt/proton/files/lib/wine/i386-unix/wine64-preloader\0/opt/proton/files/lib/wine/i386-unix/wine64\0C:\\windows\\system32\\tabtip.exe\0"), None);
        assert_eq!(wine_program(b""), None);
        assert_eq!(wine_program(b"\0\0"), None);
        assert!(is_wine_loader("wine64-preloader") && !is_wine_loader("wineserver"));
    }

    /// On Linux a Windows game run by Wine or Proton is found in the list by
    /// the program Wine runs, a folder-naming executable by its Windows path.
    #[test]
    fn wine_games_match_the_list() {
        let list = br#"[{"id": "9", "name": "Counter-Strike 2", "executables": [{"os": "win32", "name": "win64/cs2.exe", "is_launcher": false}]}]"#;
        let catalog = Catalog::from_discord(list).unwrap();
        assert_eq!(catalog.len(), usize::from(!cfg!(target_os = "macos")));
        let cmdline = b"Z:\\home\\u\\Steam\\steamapps\\common\\Counter-Strike Global Offensive\\game\\bin\\win64\\cs2.exe\0-steam\0\0\0";
        let (name, path) = wine_program(cmdline).unwrap();
        let mut path = || Some(list_form(&path));
        let found = catalog.find(cfg!(target_os = "linux"), &name, &mut path);
        assert_eq!(found, (!cfg!(target_os = "macos")).then_some(("9", "Counter-Strike 2")));
        let mut elsewhere = || Some("z:/home/u/games/cs2.exe".to_string());
        assert_eq!(catalog.find(cfg!(target_os = "linux"), "cs2.exe", &mut elsewhere), None);
    }

    #[test]
    fn bounded_first_argument_and_helpers() {
        let mut input = std::io::Cursor::new(vec![b'x'; 9000]);
        assert!(read_wine_program(&mut input).is_none());
        assert_eq!(input.position(), 4096);
        assert_eq!(read_wine_program(&b"game.exe\0-other\0"[..]).unwrap().0, "game.exe");
        for helper in ["START.EXE", "winedevice.exe", "services.exe", "explorer.exe", "plugplay.exe",
            "rpcss.exe", "svchost.exe", "conhost.exe", "wineboot", "winemenubuilder.exe"] {
            assert!(wine_program(format!("{helper}\0").as_bytes()).is_none());
        }
        assert!(wine_program(b"/prefix/drive_c/Windows/system32/other.exe\0").is_none());
        assert!(wine_program(b"C:\\windows\\system32\\other.exe\0").is_none());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn same_name_different_platforms_after_cache_reload() {
        let json = br#"[{"id":"1","name":"Native","executables":[{"os":"linux","name":"game.exe"}]},
            {"id":"2","name":"Wine","executables":[{"os":"win32","name":"game.exe"}]}]"#;
        let tsv = Catalog::from_discord(json).unwrap().to_tsv(None, 1);
        let (catalog, _, _) = Catalog::from_tsv(tsv).unwrap();
        let process = |wine| Process { wine, name: "game.exe".into(), path: None, pid: 1 };
        let first = scan(&[process(true)], &catalog, &[], None, |_| true, None).unwrap();
        assert_eq!(first.name, "Wine");
        assert_eq!(scan(&[process(false)], &catalog, &[], Some(&first), |_| true, None).unwrap().name, "Native");
    }

    /// A service that shares a listed game's file name (Intel's `LMS.exe`
    /// and "Last Man Standing") isn't played; the user's own program is.
    #[test]
    fn services_are_never_the_listed_game() {
        let json = br#"[{"id":"1","name":"Last Man Standing","executables":[{"os":"win32","name":"lms.exe"},{"os":"linux","name":"lms.exe"},{"os":"darwin","name":"lms.exe"}]}]"#;
        let catalog = Catalog::from_discord(json).unwrap();
        let process = |pid| Process { wine: false, name: "lms.exe".into(), path: None, pid };
        let users = |pid| pid != 7;
        assert_eq!(scan(&[process(7)], &catalog, &[], None, users, None), None);
        assert_eq!(scan(&[process(7), process(8)], &catalog, &[], None, users, None).map(|p| p.pid), Some(8));
    }

    #[test]
    fn stopping_detection_drops_pending_streamer_reports() {
        assert!(!Games::enabled(false, false));
        assert!(!Games::enabled(true, true));
        assert!(Games::enabled(true, false));
        let (asks, asked) = mpsc::channel();
        let (report, reports) = mpsc::channel();
        let mut games = Games { on: true, detector: Some(Detector { asks, reports }), ..Default::default() };
        report.send(Report::StreamerTools(true)).unwrap();
        assert_eq!(games.poll().streamer_tools, Some(true));
        report.send(Report::StreamerTools(false)).unwrap();
        games.stop();
        games.ask_programs();
        assert!(!games.on && games.detector.is_none());
        assert_eq!(games.poll().streamer_tools, None);
        assert!(matches!(asked.try_recv(), Err(mpsc::TryRecvError::Disconnected)));
    }

    /// Streaming programs are known by their file name, the folder before
    /// it where one is named, or (macOS) their app bundle.
    #[test]
    fn streaming_programs_are_found() {
        let tools = ["obs/obs.exe", "obs64.exe", "obs.app"];
        let process = |name: &str, path: Option<&str>| Process { wine: false, name: name.into(), path: path.map(String::from), pid: 0 };
        assert!(is_streamer_tool(&tools, &process("obs64.exe", None)));
        assert!(is_streamer_tool(&tools, &process("obs.exe", Some("C:\\Program Files\\OBS\\obs.exe"))));
        assert!(!is_streamer_tool(&tools, &process("obs.exe", Some("C:\\Games\\Other\\obs.exe"))), "another program with that name");
        assert!(is_streamer_tool(&tools, &process("obs", Some("/Applications/OBS.app/Contents/MacOS/obs"))));
        assert!(!is_streamer_tool(&tools, &process("obs", Some("/usr/local/bin/obs"))));
        assert!(!is_streamer_tool(&tools, &process("game.exe", None)));
    }

    /// A game switched off stays undetected: one added by hand by its
    /// program, one of Discord's list by its ID.
    #[test]
    fn switched_off_games_are_skipped() {
        let by_hand = Registered { exe: "mine.exe".into(), name: "Mine".into(), application_id: None, off: true };
        let listed = Registered { exe: "game.exe".into(), name: "Deep Game".into(), application_id: Some("2".into()), off: true };
        let games = [by_hand, listed];
        assert!(switched_off(&games, "mine.exe", None));
        assert!(switched_off(&games, "other.exe", Some("2")));
        assert!(!switched_off(&games, "game.exe", Some("3")), "another game with the same program name");
        assert!(!switched_off(&games, "solo.exe", None));
    }

    /// A detected game goes out as Discord's desktop app sends one.
    #[test]
    fn a_game_is_an_activity() {
        let p = Playing { name: "Deep Game".into(), application_id: Some("2".into()), exe: "game.exe".into(), exe_path: "bin/game.exe".into(), pid: 7, since_ms: 5 };
        assert_eq!(p.activity(), serde_json::json!({ "type": 0, "name": "Deep Game", "application_id": "2", "timestamps": { "start": 5 } }));
        let own = Playing { application_id: None, ..p };
        assert!(own.activity().get("application_id").is_none());
    }
}
