//! Rencord's OpenInApp: hands a web link to the app it belongs to.

use crate::app::RustCord;
use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_CLASSES_ROOT, RRF_RT_ANY};
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

impl RustCord {
    /// Open `link` in its app. `false` when the plugin is off, or the link
    /// has no app or it isn't installed: the browser takes it then.
    pub(crate) fn open_app_link(&self, link: &str) -> bool {
        use rencord::plugins::open_in_app::{app_uri, ID};
        self.rencord.enabled(ID).and_then(|p| app_uri(link, &p.settings)).is_some_and(|uri| launch(&uri))
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

/// Whether a program takes `scheme` links. Without one Windows would offer
/// to look for an app in its store.
fn registered(scheme: &str) -> bool {
    let (key, value) = (wide(scheme), wide("URL Protocol"));
    unsafe { RegGetValueW(HKEY_CLASSES_ROOT, key.as_ptr(), value.as_ptr(), RRF_RT_ANY, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut()) == 0 }
}

fn launch(uri: &str) -> bool {
    if !uri.split_once(':').is_some_and(|(scheme, _)| registered(scheme)) {
        return false;
    }
    let (verb, file) = (wide("open"), wide(uri));
    // (More than 32 is a success; that is all its "handle" says.)
    unsafe { ShellExecuteW(std::ptr::null_mut(), verb.as_ptr(), file.as_ptr(), std::ptr::null(), std::ptr::null(), SW_SHOWNORMAL) as isize > 32 }
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_registered_schemes_are_launched() {
        assert!(super::registered("http"));
        assert!(!super::registered("rustcord-no-such-scheme"));
        assert!(!super::launch("rustcord-no-such-scheme:1"));
    }
}
