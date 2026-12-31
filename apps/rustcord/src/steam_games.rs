//! Steam's running app number, read on the game detection thread.

use super::{Catalog, Process};

/// Steam can leave its last game in the registry when it crashes.
pub(super) fn client(processes: &[Process], users: impl Fn(u32) -> bool) -> bool {
    processes.iter().any(|p| !p.wine && matches!(p.name.as_str(), "steam" | "steam.exe" | "steam_osx") && users(p.pid))
}

/// Discord lists some software alongside games. Leave Steam's tools,
/// compatibility layers and music out of the Steam index.
pub(super) fn game(id: u32, name: &str) -> bool {
    if matches!(id, 0 | 7 | 90 | 228980 | 1070560 | 1391110 | 1628350 | 1493710) {
        return false;
    }
    let name = name.to_ascii_lowercase();
    !name.starts_with("steam linux runtime") && !name.starts_with("steamworks common")
        && name != "proton" && !name.starts_with("proton ") && !name.contains("soundtrack")
        && !name.ends_with(" dedicated server") && !name.ends_with(" sdk")
        && !name.ends_with(" tool") && !name.ends_with(" tools")
}

/// Whether a path below a library's `steamapps/common/` (lowercase, with `/`)
/// is a game's, not one of the tools and runtimes that are there as well.
#[cfg(target_os = "linux")]
fn game_folder(path: &str) -> bool {
    let tools = ["proton ", "steamlinuxruntime", "steamworks shared/", "steamvr/", "steam controller configs/"];
    !tools.iter().any(|tool| path.starts_with(tool))
}

/// Whether the program at `path` is one of the game with this number: it runs
/// from the folder that Steam's note about the game names, which lies beside
/// the games' folders. (Other programs run from there too: Wallpaper Engine
/// does so all day.)
pub(super) fn installed_in(path: &str, app: u32) -> bool {
    use std::io::Read;
    const COMMON: &str = "/steamapps/common/";
    let path = path.replace('\\', "/");
    // (Lowercase in ASCII only: the places stay the same.)
    let Some(at) = path.to_ascii_lowercase().find(COMMON) else { return false };
    let notes = path.get(..at + "/steamapps/".len());
    let Some((notes, (folder, _))) = notes.zip(path.get(at + COMMON.len()..).and_then(|p| p.split_once('/'))) else { return false };
    let mut note = String::new();
    let read = std::fs::File::open(format!("{notes}appmanifest_{app}.acf")).is_ok_and(|file| file.take(1 << 20).read_to_string(&mut note).is_ok());
    read && vdf_value(&note, "installdir").is_some_and(|dir| dir.to_lowercase() == folder.to_lowercase())
}

#[derive(Default)]
pub(super) struct Steam {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    cached: Option<(std::path::PathBuf, std::time::SystemTime, Option<u32>)>,
}

impl Steam {
    /// The app number and, when Steam identifies it, the game's process.
    pub(super) fn running<'a>(&mut self, processes: &'a [Process], catalog: &Catalog) -> Option<(u32, Option<&'a Process>)> {
        if catalog.steam.is_empty() || !client(processes, super::os::users) {
            return None;
        }
        #[cfg(target_os = "linux")]
        for p in processes {
            // Only look at games in Steam libraries. Proton's own processes
            // inherit the same environment as the game.
            let Some(path) = &p.path else { continue };
            if !p.wine && !path.contains("/steamapps/common/") { continue; }
            let form = super::list_form(path);
            if !form.split_once("/steamapps/common/").is_some_and(|(_, game)| game_folder(game)) {
                continue;
            }
            if let Some(id) = process_app(p.pid).filter(|&id| catalog.by_steam(id).is_some()) {
                return Some((id, Some(p)));
            }
        }
        self.registry().map(|id| (id, None))
    }

    #[cfg(windows)]
    fn registry(&self) -> Option<u32> {
        use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
        let key = windows_sys::w!("Software\\Valve\\Steam");
        let name = windows_sys::w!("RunningAppID");
        let mut id = 0u32;
        let mut size = 4u32;
        // SAFETY: both strings are NUL-terminated and the DWORD buffer
        // has the four bytes supplied to Windows.
        let read = unsafe { RegGetValueW(HKEY_CURRENT_USER, key, name, RRF_RT_REG_DWORD, std::ptr::null_mut(), (&mut id as *mut u32).cast(), &mut size) };
        (read == 0 && size == 4 && id != 0).then_some(id)
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn registry(&mut self) -> Option<u32> {
        use std::io::Read;
        const LIMIT: u64 = 2 << 20;
        let home = std::path::PathBuf::from(std::env::var_os("HOME")?);
        #[cfg(target_os = "linux")]
        let paths = [".steam/registry.vdf", ".steam/steam/registry.vdf", ".var/app/com.valvesoftware.Steam/.steam/registry.vdf"];
        #[cfg(target_os = "macos")]
        let paths = ["Library/Application Support/Steam/registry.vdf"];
        let (path, modified) = paths.into_iter().filter_map(|relative| {
            let path = home.join(relative);
            let meta = path.metadata().ok()?;
            if !meta.is_file() || meta.len() > LIMIT { return None; }
            Some((path, meta.modified().ok()?))
        }).max_by_key(|(_, time)| *time)?;
        if let Some((last, time, id)) = &self.cached {
            if last == &path && *time == modified { return *id; }
        }
        let mut text = String::new();
        std::fs::File::open(&path).ok()?.take(LIMIT + 1).read_to_string(&mut text).ok()?;
        let id = if text.len() <= LIMIT as usize { running_app(&text) } else { None };
        self.cached = Some((path, modified, id));
        id
    }

    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    fn registry(&self) -> Option<u32> {
        None
    }
}

/// A game's own "Running" flag isn't the client's RunningAppID.
#[cfg(any(target_os = "linux", target_os = "macos", test))]
fn running_app(text: &str) -> Option<u32> {
    vdf_value(text, "RunningAppID")?.parse().ok().filter(|&id| id != 0)
}

/// The first value of this name in one of Steam's files. Reads quoted VDF
/// tokens, skipping comments and escaped quotes inside values.
fn vdf_value<'a>(mut text: &'a str, name: &str) -> Option<&'a str> {
    text = text.trim_start_matches('\u{feff}');
    let mut key = true;
    let mut wanted = false;
    loop {
        text = text.trim_start();
        if let Some(comment) = text.strip_prefix("//") {
            text = comment.split_once('\n')?.1;
            continue;
        }
        if text.starts_with(['{', '}']) {
            key = true;
            wanted = false;
            text = text.get(1..)?;
            continue;
        }
        text = text.strip_prefix('"')?;
        let mut escaped = false;
        let end = text.bytes().position(|b| {
            if escaped { escaped = false; return false; }
            escaped = b == b'\\';
            b == b'"'
        })?;
        let token = text.get(..end)?;
        if wanted {
            return Some(token);
        }
        wanted = key && token.eq_ignore_ascii_case(name);
        key = !key;
        text = text.get(end + 1..)?;
    }
}

#[cfg(target_os = "linux")]
fn process_app(pid: u32) -> Option<u32> {
    use std::io::Read;
    let mut bytes = Vec::new();
    std::fs::File::open(format!("/proc/{pid}/environ")).ok()?.take(65536).read_to_end(&mut bytes).ok()?;
    environment_app(&bytes)
}

#[cfg(any(target_os = "linux", test))]
fn environment_app(bytes: &[u8]) -> Option<u32> {
    bytes.split_inclusive(|&b| b == 0).find_map(|field| {
        let field = field.strip_suffix(&[0])?;
        let value = field.strip_prefix(b"SteamAppId=").or_else(|| field.strip_prefix(b"SteamGameId="))?;
        std::str::from_utf8(value).ok()?.parse().ok().filter(|&id| id != 0)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steam_registry() {
        let vdf = r#""Registry" { "HKCU" { "Software" { "Valve" { "Steam" {
            // "RunningAppID" "1"
            "Path" "a\"quoted\" path"
            "Apps" { "123" { "Running" "1" } }
            "RunningAppID"    "570"
        } } } } }"#;
        assert_eq!(running_app(vdf), Some(570));
        for bad in ["0", "-1", "4294967296", "abc", ""] {
            assert_eq!(running_app(&format!(r#""RunningAppID" "{bad}""#)), None);
        }
        assert_eq!(running_app(r#""RunningAppID" "57"#), None);
        assert_eq!(running_app(r#""Apps" { "570" { "Running" "1" } }"#), None);
    }

    #[test]
    fn steam_environment() {
        assert_eq!(environment_app(b"PATH=/bin\0SteamAppId=570\0"), Some(570));
        assert_eq!(environment_app(b"SteamAppId=0\0SteamGameId=730\0"), Some(730));
        assert_eq!(environment_app(b"NotSteamAppId=570\0SteamGameId=123"), None);
    }
}
