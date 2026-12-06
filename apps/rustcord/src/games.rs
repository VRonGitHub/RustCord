//! Automatic running-game detection (via Discord's `/applications/detectable`
//! catalog) and user-managed Registered Games (`<config>/games.json`).
//!
//! Periodically snapshots running OS processes on a background thread, matches
//! executables against Discord's detectable database plus any manually added
//! games, and reports the active game so RustCord can publish `"Playing …"`
//! presence and allow toggling/renaming/adding games in Settings.

use discord::model::DetectableApp;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const SCAN_INTERVAL: Duration = Duration::from_secs(6);
const DB_REFRESH_SECS: u64 = 24 * 60 * 60;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RegisteredGame {
    /// Normalized executable key (filename, or relative suffix when disambiguated).
    pub exe_key: String,
    /// Display name shown in profile presence and Settings.
    pub name: String,
    /// Official Discord application ID when known.
    pub app_id: Option<String>,
    /// Whether automatic detection for this game is enabled.
    pub enabled: bool,
    /// Unix seconds when last seen running.
    pub last_played_unix: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GamesConfig {
    pub games: Vec<RegisteredGame>,
}

impl GamesConfig {
    fn path() -> Option<PathBuf> {
        Some(directories::ProjectDirs::from("dev", "RustCord", "RustCord")?.config_dir().join("games.json"))
    }

    pub fn load() -> Self {
        let Some(p) = Self::path() else { return Self::default() };
        let Ok(text) = std::fs::read_to_string(p) else { return Self::default() };
        serde_json::from_str(&text).unwrap_or_default()
    }

    pub fn save(&self) {
        let Some(p) = Self::path() else { return };
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let Ok(json) = serde_json::to_string_pretty(self) else { return };
        let tmp = p.with_extension("json.tmp");
        if std::fs::write(&tmp, json).is_ok() {
            let _ = std::fs::rename(&tmp, &p);
        }
    }

    /// Find an entry matching a process executable key or filename.
    pub fn find_for_process(&self, proc: &RunningProcess) -> Option<&RegisteredGame> {
        self.games.iter().find(|g| matches_pattern(&g.exe_key, &proc.path_lower, &proc.exe_lower))
    }

    pub fn upsert(&mut self, game: RegisteredGame) {
        if let Some(existing) = self.games.iter_mut().find(|g| g.exe_key.eq_ignore_ascii_case(&game.exe_key)) {
            existing.name = game.name;
            if game.app_id.is_some() {
                existing.app_id = game.app_id;
            }
            existing.enabled = game.enabled;
            if game.last_played_unix > existing.last_played_unix {
                existing.last_played_unix = game.last_played_unix;
            }
        } else {
            self.games.push(game);
        }
        self.save();
    }

    pub fn set_enabled(&mut self, exe_key: &str, enabled: bool) {
        if let Some(g) = self.games.iter_mut().find(|g| g.exe_key.eq_ignore_ascii_case(exe_key)) {
            g.enabled = enabled;
            self.save();
        }
    }

    pub fn remove(&mut self, exe_key: &str) {
        let before = self.games.len();
        self.games.retain(|g| !g.exe_key.eq_ignore_ascii_case(exe_key));
        if self.games.len() != before {
            self.save();
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunningProcess {
    pub pid: u32,
    /// Human-readable executable stem or filename (for the "Add it!" picker).
    pub label: String,
    /// Full normalized path in lowercase with `/` separators (empty if inaccessible).
    pub path_lower: String,
    /// Lowercase filename (e.g. `"geometrydash.exe"`).
    pub exe_lower: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DetectedGame {
    pub exe_key: String,
    pub app_id: Option<String>,
    pub name: String,
    pub started_ms: u64,
}

impl DetectedGame {
    /// Convert to Discord Gateway activity JSON (`type: 0` = Playing).
    pub fn to_gateway(&self) -> serde_json::Value {
        let mut v = serde_json::json!({
            "type": 0,
            "name": self.name,
            "timestamps": { "start": self.started_ms },
        });
        if let Some(id) = &self.app_id {
            v["application_id"] = serde_json::json!(id);
        }
        v
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct CachedDetectable {
    updated_unix: u64,
    apps: Vec<DetectableApp>,
}

fn db_cache_path() -> Option<PathBuf> {
    Some(directories::ProjectDirs::from("dev", "RustCord", "RustCord")?.cache_dir().join("detectable-games-v1.json"))
}

pub fn now_unix() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

pub fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// Load the cached `/applications/detectable` catalog and report whether a refresh is due.
pub fn load_cached_db() -> (Vec<DetectableApp>, bool) {
    let Some(p) = db_cache_path() else { return (Vec::new(), true) };
    let Ok(bytes) = std::fs::read(&p) else { return (Vec::new(), true) };
    let Ok(cached) = serde_json::from_slice::<CachedDetectable>(&bytes) else { return (Vec::new(), true) };
    let stale = now_unix().saturating_sub(cached.updated_unix) >= DB_REFRESH_SECS || cached.apps.is_empty();
    (cached.apps, stale)
}

pub fn save_cached_db(apps: &[DetectableApp]) {
    let Some(p) = db_cache_path() else { return };
    if let Some(dir) = p.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let payload = CachedDetectable { updated_unix: now_unix(), apps: apps.to_vec() };
    let Ok(bytes) = serde_json::to_vec(&payload) else { return };
    let tmp = p.with_extension("json.tmp");
    if std::fs::write(&tmp, bytes).is_ok() {
        let _ = std::fs::rename(&tmp, &p);
    }
}

#[derive(Clone, Debug)]
struct IndexEntry {
    app_id: String,
    name: String,
    pattern: String,
}

#[derive(Clone, Default)]
pub struct DetectableIndex {
    entries: Vec<IndexEntry>,
    by_filename: HashMap<String, Vec<usize>>,
}

pub fn current_os_tag() -> &'static str {
    if cfg!(windows) {
        "win32"
    } else if cfg!(target_os = "macos") {
        "darwin"
    } else {
        "linux"
    }
}

fn normalize_pattern(raw: &str) -> String {
    raw.trim().trim_start_matches(['>', '/', '\\']).replace('\\', "/").to_lowercase()
}

fn matches_pattern(pattern: &str, path_lower: &str, exe_lower: &str) -> bool {
    if pattern.is_empty() || exe_lower.is_empty() {
        return false;
    }
    if pattern.contains('/') {
        if !path_lower.is_empty() {
            path_lower == pattern || path_lower.ends_with(&format!("/{pattern}"))
        } else {
            pattern.rsplit('/').next() == Some(exe_lower)
        }
    } else {
        exe_lower == pattern
    }
}

impl DetectableIndex {
    pub fn build(apps: &[DetectableApp], os_tag: &str) -> Self {
        let mut entries = Vec::new();
        let mut by_filename: HashMap<String, Vec<usize>> = HashMap::new();
        for app in apps {
            if app.name.is_empty() {
                continue;
            }
            for exec in &app.executables {
                if exec.is_launcher || exec.os != os_tag {
                    continue;
                }
                let pattern = normalize_pattern(&exec.name);
                if pattern.is_empty() {
                    continue;
                }
                let fname = pattern.rsplit('/').next().unwrap_or(&pattern).to_string();
                let idx = entries.len();
                entries.push(IndexEntry {
                    app_id: app.id.to_string(),
                    name: app.name.clone(),
                    pattern,
                });
                by_filename.entry(fname).or_default().push(idx);
            }
        }
        // Prefer more specific multi-segment path patterns over bare filename matches.
        for list in by_filename.values_mut() {
            list.sort_by(|&a, &b| {
                let sa = entries[a].pattern.contains('/');
                let sb = entries[b].pattern.contains('/');
                sb.cmp(&sa).then_with(|| entries[b].pattern.len().cmp(&entries[a].pattern.len()))
            });
        }
        Self { entries, by_filename }
    }

    fn match_process(&self, proc: &RunningProcess) -> Option<&IndexEntry> {
        let candidates = self.by_filename.get(&proc.exe_lower)?;
        candidates
            .iter()
            .map(|&i| &self.entries[i])
            .find(|e| matches_pattern(&e.pattern, &proc.path_lower, &proc.exe_lower))
    }
}

pub fn pick_running_game(procs: &[RunningProcess], index: &DetectableIndex, config: &GamesConfig) -> Option<(String, Option<String>, String)> {
    // 1. User-registered overrides take precedence (allows renaming, disabling, or custom exes).
    for proc in procs {
        if let Some(reg) = config.find_for_process(proc) {
            if reg.enabled {
                return Some((reg.exe_key.clone(), reg.app_id.clone(), reg.name.clone()));
            }
            continue;
        }
    }
    // 2. Otherwise match against Discord's detectable catalog, skipping entries the user turned off.
    for proc in procs {
        if let Some(reg) = config.find_for_process(proc) {
            if !reg.enabled {
                continue;
            }
        }
        if let Some(hit) = index.match_process(proc) {
            return Some((hit.pattern.clone(), Some(hit.app_id.clone()), hit.name.clone()));
        }
    }
    None
}

/// Snapshot updated by the background process scanner.
pub struct ScanUpdate {
    pub detected: Option<(String, Option<String>, String)>,
    pub processes: Option<Vec<RunningProcess>>,
}

/// Manages local game detection state and background process scanning.
pub struct GameTracker {
    pub config: GamesConfig,
    pub index_len: usize,
    pub current: Option<DetectedGame>,
    pub processes: Vec<RunningProcess>,
    shared: Arc<Mutex<(Arc<DetectableIndex>, GamesConfig)>>,
    want_processes: Arc<AtomicBool>,
    rx: Receiver<ScanUpdate>,
    wake_tx: Sender<()>,
}

impl GameTracker {
    pub fn start(ctx: &eframe::egui::Context) -> Self {
        let config = GamesConfig::load();
        let index = Arc::new(DetectableIndex::default());
        let shared = Arc::new(Mutex::new((index, config.clone())));
        let want_processes = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel();
        let (wake_tx, wake_rx) = mpsc::channel();
        let shared_bg = shared.clone();
        let want_bg = want_processes.clone();
        let ctx = ctx.clone();
        std::thread::Builder::new()
            .name("rustcord-games".into())
            .spawn(move || {
                let mut last_detected: Option<(String, Option<String>, String)> = None;
                loop {
                    let (idx, cfg) = {
                        let g = shared_bg.lock().expect("games lock");
                        (g.0.clone(), g.1.clone())
                    };
                    let want_procs = want_bg.swap(false, Ordering::AcqRel);
                    let (detected, processes) = scan_os(&idx, &cfg, want_procs);
                    if detected != last_detected || processes.is_some() {
                        last_detected = detected.clone();
                        if tx.send(ScanUpdate { detected, processes }).is_err() {
                            break;
                        }
                        ctx.request_repaint();
                    }
                    let _ = wake_rx.recv_timeout(SCAN_INTERVAL);
                }
            })
            .ok();
        Self {
            config,
            index_len: 0,
            current: None,
            processes: Vec::new(),
            shared,
            want_processes,
            rx,
            wake_tx,
        }
    }

    pub fn set_database(&mut self, apps: &[DetectableApp]) {
        let idx = Arc::new(DetectableIndex::build(apps, current_os_tag()));
        self.index_len = idx.entries.len();
        if let Ok(mut g) = self.shared.lock() {
            g.0 = idx;
        }
        let _ = self.wake_tx.send(());
    }

    pub fn sync_config(&self) {
        self.update_shared_config(true);
    }

    fn update_shared_config(&self, wake: bool) {
        if let Ok(mut g) = self.shared.lock() {
            g.1 = self.config.clone();
        }
        if wake {
            let _ = self.wake_tx.send(());
        }
    }

    pub fn refresh_now(&self) {
        self.want_processes.store(true, Ordering::Release);
        let _ = self.wake_tx.send(());
    }

    /// Drain scanner updates; returns `true` when `current` changed.
    pub fn poll(&mut self) -> bool {
        let mut latest = None;
        while let Ok(u) = self.rx.try_recv() {
            latest = Some(u);
        }
        let Some(u) = latest else { return false };
        if let Some(procs) = u.processes {
            self.processes = procs;
        }

        let changed = match (&self.current, &u.detected) {
            (None, None) => false,
            (Some(a), Some((key, id, name))) => &a.exe_key != key || &a.app_id != id || &a.name != name,
            _ => true,
        };
        if !changed {
            return false;
        }

        if let Some((exe_key, app_id, name)) = u.detected {
            let started_ms = self
                .current
                .as_ref()
                .filter(|c| c.exe_key.eq_ignore_ascii_case(&exe_key))
                .map_or_else(now_ms, |c| c.started_ms);
            self.config.upsert(RegisteredGame {
                exe_key: exe_key.clone(),
                name: name.clone(),
                app_id: app_id.clone(),
                enabled: true,
                last_played_unix: now_unix(),
            });
            self.update_shared_config(false);
            self.current = Some(DetectedGame { exe_key, app_id, name, started_ms });
        } else {
            self.current = None;
        }
        true
    }
}

fn is_ignored_exe(exe_lower: &str, own_exe: &str) -> bool {
    const IGNORED: &[&str] = &[
        "system",
        "idle",
        "registry",
        "smss.exe",
        "csrss.exe",
        "wininit.exe",
        "services.exe",
        "lsass.exe",
        "svchost.exe",
        "fontdrvhost.exe",
        "dwm.exe",
        "winlogon.exe",
        "conhost.exe",
        "runtimebroker.exe",
        "dllhost.exe",
        "sihost.exe",
        "taskhostw.exe",
        "explorer.exe",
        "searchhost.exe",
        "searchindexer.exe",
        "startmenuexperiencehost.exe",
        "shellexperiencehost.exe",
        "applicationframehost.exe",
        "lockapp.exe",
        "ctfmon.exe",
        "audiodg.exe",
        "spoolsv.exe",
        "wudfhost.exe",
        "dashost.exe",
        "smartscreen.exe",
        "securityhealthservice.exe",
        "msmpeng.exe",
        "rustcord.exe",
        "rustcord",
        "discord.exe",
        "discord",
        "cmd.exe",
        "powershell.exe",
        "pwsh.exe",
        "windowsterminal.exe",
        "taskmgr.exe",
        "regedit.exe",
        "mmc.exe",
        "msiexec.exe",
        "chrome.exe",
        "msedge.exe",
        "firefox.exe",
        "brave.exe",
        "opera.exe",
        "vivaldi.exe",
        "code.exe",
        "devenv.exe",
        "cursor.exe",
        "antigravity.exe",
        "steamwebhelper.exe",
        "epicwebhelper.exe",
        "crashpad_handler.exe",
        "webview2",
        "msedgewebview2.exe",
    ];
    exe_lower.is_empty() || (!own_exe.is_empty() && exe_lower == own_exe) || IGNORED.contains(&exe_lower)
}

fn own_exe_lower() -> String {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_lowercase()))
        .unwrap_or_default()
}

fn pretty_label(exe_name: &str) -> String {
    let stem = exe_name.strip_suffix(".exe").or_else(|| exe_name.strip_suffix(".EXE")).unwrap_or(exe_name);
    stem.to_string()
}

fn needs_full_path(exe_lower: &str, index: &DetectableIndex, config: &GamesConfig) -> bool {
    config.games.iter().any(|g| g.exe_key.contains('/') && g.exe_key.rsplit('/').next() == Some(exe_lower))
        || index
            .by_filename
            .get(exe_lower)
            .is_some_and(|ids| ids.iter().any(|&i| index.entries[i].pattern.contains('/')))
}

/// Fast OS process scan: resolves full paths only for executables whose name
/// matches a multi-segment pattern, avoiding ~250 `OpenProcess` calls on idle ticks.
fn scan_os(index: &DetectableIndex, config: &GamesConfig, collect_picker: bool) -> (Option<(String, Option<String>, String)>, Option<Vec<RunningProcess>>) {
    let own = own_exe_lower();
    let raw = enumerate_os_processes();
    let mut candidates = Vec::new();
    let mut picker = Vec::new();
    let mut seen_picker = HashSet::new();
    let mut seen_cand = HashSet::new();

    for (pid, raw_name, full_opt) in raw {
        let exe_name = full_opt.rsplit(['\\', '/']).next().filter(|s| !s.is_empty()).unwrap_or(&raw_name);
        let exe_lower = exe_name.to_lowercase();
        if is_ignored_exe(&exe_lower, &own) {
            continue;
        }
        let is_reg = config.games.iter().any(|g| g.exe_key.rsplit('/').next() == Some(exe_lower.as_str()));
        let in_db = index.by_filename.contains_key(&exe_lower);
        if is_reg || in_db {
            let full = if !full_opt.is_empty() {
                full_opt.clone()
            } else if needs_full_path(&exe_lower, index, config) {
                query_process_path(pid)
            } else {
                String::new()
            };
            let path_lower = full.replace('\\', "/").to_lowercase();
            let dedup = if path_lower.is_empty() { exe_lower.clone() } else { path_lower.clone() };
            if seen_cand.insert(dedup) {
                candidates.push(RunningProcess {
                    pid,
                    label: pretty_label(exe_name),
                    path_lower,
                    exe_lower: exe_lower.clone(),
                });
            }
        }
        if collect_picker && seen_picker.insert(exe_lower.clone()) {
            picker.push(RunningProcess {
                pid,
                label: pretty_label(exe_name),
                path_lower: full_opt.replace('\\', "/").to_lowercase(),
                exe_lower,
            });
        }
    }

    let detected = pick_running_game(&candidates, index, config);
    let out_picker = if collect_picker {
        picker.sort_by(|a, b| a.label.to_lowercase().cmp(&b.label.to_lowercase()));
        Some(picker)
    } else {
        None
    };
    (detected, out_picker)
}

#[cfg(windows)]
fn query_process_path(pid: u32) -> String {
    #[link(name = "kernel32")]
    extern "system" {
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> isize;
        fn QueryFullProcessImageNameW(process: isize, flags: u32, name: *mut u16, size: *mut u32) -> i32;
        fn CloseHandle(handle: isize) -> i32;
    }
    unsafe {
        let h = OpenProcess(0x1000, 0, pid);
        if h == 0 {
            return String::new();
        }
        let mut buf = [0u16; 512];
        let mut n = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut n);
        CloseHandle(h);
        if ok != 0 && n > 0 {
            String::from_utf16_lossy(&buf[..n as usize])
        } else {
            String::new()
        }
    }
}

#[cfg(windows)]
fn enumerate_os_processes() -> Vec<(u32, String, String)> {
    #[repr(C)]
    struct Entry {
        size: u32,
        usage: u32,
        pid: u32,
        default_heap: usize,
        module: u32,
        threads: u32,
        parent: u32,
        priority: i32,
        flags: u32,
        exe: [u16; 260],
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn CreateToolhelp32Snapshot(flags: u32, pid: u32) -> isize;
        fn Process32FirstW(snapshot: isize, entry: *mut Entry) -> i32;
        fn Process32NextW(snapshot: isize, entry: *mut Entry) -> i32;
        fn CloseHandle(handle: isize) -> i32;
    }
    let mut out = Vec::new();
    unsafe {
        let snap = CreateToolhelp32Snapshot(2, 0);
        if snap == -1 {
            return out;
        }
        let mut e: Entry = std::mem::zeroed();
        e.size = std::mem::size_of::<Entry>() as u32;
        let mut more = Process32FirstW(snap, &mut e);
        while more != 0 {
            if e.pid > 4 {
                let len = e.exe.iter().position(|c| *c == 0).unwrap_or(e.exe.len());
                out.push((e.pid, String::from_utf16_lossy(&e.exe[..len]), String::new()));
            }
            more = Process32NextW(snap, &mut e);
        }
        CloseHandle(snap);
    }
    out
}

#[cfg(target_os = "linux")]
fn query_process_path(pid: u32) -> String {
    std::fs::read_link(format!("/proc/{pid}/exe")).ok().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default()
}

#[cfg(target_os = "linux")]
fn enumerate_os_processes() -> Vec<(u32, String, String)> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir("/proc") else { return out };
    for entry in rd.flatten() {
        let Some(pid) = entry.file_name().to_str().and_then(|s| s.parse::<u32>().ok()) else { continue };
        let comm = std::fs::read_to_string(entry.path().join("comm")).map(|s| s.trim().to_string()).unwrap_or_default();
        if !comm.is_empty() && !comm.starts_with("kworker") {
            out.push((pid, comm, String::new()));
        }
    }
    out
}

#[cfg(target_os = "macos")]
fn query_process_path(_pid: u32) -> String {
    String::new()
}

#[cfg(target_os = "macos")]
fn enumerate_os_processes() -> Vec<(u32, String, String)> {
    let Ok(out) = std::process::Command::new("ps").args(["-axo", "pid=,comm="]).output() else {
        return Vec::new();
    };
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|line| {
            let line = line.trim();
            let (pid_s, cmd) = line.split_once(char::is_whitespace)?;
            let pid = pid_s.trim().parse::<u32>().ok()?;
            let cmd = cmd.trim();
            if cmd.starts_with("/System/") || cmd.starts_with("/usr/libexec/") || cmd.starts_with("/sbin/") {
                return None;
            }
            let name = cmd.rsplit('/').next().unwrap_or(cmd).to_string();
            Some((pid, name, cmd.to_string()))
        })
        .collect()
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
fn enumerate_os_processes() -> Vec<(u32, String, String)> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;
    use discord::model::{DetectableExecutable, Id};

    fn sample_apps() -> Vec<DetectableApp> {
        vec![
            DetectableApp {
                id: Id(111),
                name: "Launcher Only".into(),
                icon_hash: None,
                executables: vec![DetectableExecutable { name: "launcher.exe".into(), os: "win32".into(), is_launcher: true }],
            },
            DetectableApp {
                id: Id(222),
                name: "Generic Game".into(),
                icon_hash: None,
                executables: vec![DetectableExecutable { name: "game.exe".into(), os: "win32".into(), is_launcher: false }],
            },
            DetectableApp {
                id: Id(333),
                name: "Specific Studio Game".into(),
                icon_hash: None,
                executables: vec![DetectableExecutable { name: "win64/game.exe".into(), os: "win32".into(), is_launcher: false }],
            },
            DetectableApp {
                id: Id(444),
                name: "Geometry Dash".into(),
                icon_hash: None,
                executables: vec![DetectableExecutable { name: "GeometryDash.exe".into(), os: "win32".into(), is_launcher: false }],
            },
        ]
    }

    #[test]
    fn skips_launchers_and_prefers_specific_path_suffix() {
        let index = DetectableIndex::build(&sample_apps(), "win32");
        let launcher_proc = RunningProcess {
            pid: 10,
            label: "launcher".into(),
            path_lower: "c:/games/launcher.exe".into(),
            exe_lower: "launcher.exe".into(),
        };
        assert!(pick_running_game(&[launcher_proc], &index, &GamesConfig::default()).is_none());

        let specific_proc = RunningProcess {
            pid: 11,
            label: "game".into(),
            path_lower: "d:/steamlibrary/steamapps/common/studio/win64/game.exe".into(),
            exe_lower: "game.exe".into(),
        };
        let hit = pick_running_game(&[specific_proc], &index, &GamesConfig::default()).unwrap();
        assert_eq!(hit.1.as_deref(), Some("333"));
        assert_eq!(hit.2, "Specific Studio Game");
    }

    #[test]
    fn registered_override_can_disable_rename_or_add_custom_game() {
        let index = DetectableIndex::build(&sample_apps(), "win32");
        // Elevated/anti-cheat game where full path is unavailable still matches by exe_lower.
        let gd = RunningProcess {
            pid: 12,
            label: "GeometryDash".into(),
            path_lower: String::new(),
            exe_lower: "geometrydash.exe".into(),
        };
        let hit = pick_running_game(&[gd.clone()], &index, &GamesConfig::default()).unwrap();
        assert_eq!(hit.2, "Geometry Dash");

        // Turning off detection hides it from presence.
        let mut cfg = GamesConfig {
            games: vec![RegisteredGame {
                exe_key: "geometrydash.exe".into(),
                name: "Geometry Dash".into(),
                app_id: Some("444".into()),
                enabled: false,
                last_played_unix: 100,
            }],
        };
        assert!(pick_running_game(&[gd.clone()], &index, &cfg).is_none());

        // Custom manually-added executable works with custom name and no app_id.
        cfg.games.push(RegisteredGame {
            exe_key: "myindie.exe".into(),
            name: "My Indie Game".into(),
            app_id: None,
            enabled: true,
            last_played_unix: 200,
        });
        let custom = RunningProcess {
            pid: 13,
            label: "myindie".into(),
            path_lower: "c:/games/myindie.exe".into(),
            exe_lower: "myindie.exe".into(),
        };
        let hit = pick_running_game(&[gd, custom], &index, &cfg).unwrap();
        assert_eq!(hit.1, None);
        assert_eq!(hit.2, "My Indie Game");
    }
}
