//! Links that other programs take: Rencord's OpenInApp hands a web link to
//! the app it belongs to, and a game is started to join a friend's party
//! ([`crate::game_join`]).

use crate::app::RustCord;
impl RustCord {
    /// Only called for approved web links. Handler discovery and opening an
    /// app can both block, so keep even the browser fallback on the worker.
    pub(crate) fn open_app_link(&self, link: &str) -> bool {
        use rencord::plugins::open_in_app::{app_uri, ID};
        let Some(uri) = self
            .rencord
            .enabled(ID)
            .and_then(|p| app_uri(link, &p.settings))
        else {
            return false;
        };
        let link = link.to_owned();
        std::thread::Builder::new()
            .name("open-app".into())
            .spawn(move || {
                if !launch(&uri) {
                    open(&link);
                }
            })
            .is_ok()
    }
}

/// Opens a game's link or its launcher's, on a thread of its own.
pub fn start(uri: String) {
    let opened = std::thread::Builder::new().name("open-app".into()).spawn(move || {
        if !launch(&uri) {
            log::warn!("nothing opens {}: links", uri.split(':').next().unwrap_or_default());
        }
    });
    if let Err(e) = opened {
        log::warn!("couldn't open a game's link: {e}");
    }
}

/// Whether the game of this application can be started: the library games
/// talk to Discord with registers a link for it. Can take a moment.
pub fn starts_game(app: discord::model::Id) -> bool {
    takes(&format!("discord-{app}"))
}

#[cfg(windows)]
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

/// Whether a program takes `scheme` links. Without one Windows would offer
/// to look for an app in its store.
#[cfg(windows)]
fn takes(scheme: &str) -> bool {
    use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_CLASSES_ROOT, RRF_RT_ANY};
    let (key, value) = (wide(scheme), wide("URL Protocol"));
    unsafe {
        RegGetValueW(
            HKEY_CLASSES_ROOT,
            key.as_ptr(),
            value.as_ptr(),
            RRF_RT_ANY,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        ) == 0
    }
}

#[cfg(target_os = "linux")]
fn takes(scheme: &str) -> bool {
    let handler = crate::linux::desktop_command("xdg-mime")
        .args(["query", "default", &format!("x-scheme-handler/{scheme}")])
        .output();
    handler.is_ok_and(|out| {
        out.status.success() && out.stdout.iter().any(|b| !b.is_ascii_whitespace())
    })
}

#[cfg(target_os = "macos")]
fn takes(scheme: &str) -> bool {
    use objc2_app_kit::NSWorkspace;
    use objc2_foundation::{NSString, NSURL};
    NSURL::URLWithString(&NSString::from_str(&format!("{scheme}://")))
        .is_some_and(|url| NSWorkspace::sharedWorkspace().URLForApplicationToOpenURL(&url).is_some())
}

fn launch(uri: &str) -> bool {
    uri.split_once(':').is_some_and(|(scheme, _)| takes(scheme)) && open(uri)
}

/// The page of the system's settings that decides whether programs may use
/// the microphone (Windows and macOS).
pub fn microphone_privacy() {
    let page = if cfg!(windows) { "ms-settings:privacy-microphone" } else { "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone" };
    if !open(page) {
        log::warn!("couldn't open the system's microphone settings");
    }
}

/// The permission to hear a shortcut while another app has the keyboard.
#[cfg(target_os = "macos")]
pub fn input_monitoring() {
    open("x-apple.systempreferences:com.apple.preference.security?Privacy_ListenEvent");
}

#[cfg(target_os = "linux")]
fn open(uri: &str) -> bool {
    run(crate::linux::desktop_command("xdg-open"), uri)
}

#[cfg(target_os = "macos")]
fn open(uri: &str) -> bool {
    run(std::process::Command::new("/usr/bin/open"), uri)
}

#[cfg(unix)]
fn run(mut command: std::process::Command, uri: &str) -> bool {
    use std::process::Stdio;
    command
        .arg(uri)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

#[cfg(windows)]
fn open(uri: &str) -> bool {
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let (verb, file) = (wide("open"), wide(uri));
    // (More than 32 is a success; that is all its "handle" says.)
    unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            file.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        ) as isize
            > 32
    }
}

#[cfg(all(test, windows))]
mod tests {
    #[test]
    fn only_registered_schemes_are_launched() {
        assert!(super::takes("http"));
        assert!(!super::takes("rustcord-no-such-scheme"));
        assert!(!super::launch("rustcord-no-such-scheme:1"));
    }
}
