//! RustCord's desktop binary: a thin shell around the library (src/lib.rs),
//! which holds every module, the shared start-up and the desktop run itself.
//! Android doesn't use this file — the APK loads the library's `android_main`
//! (see src/lib.rs) instead.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() -> eframe::Result<()> {
    rustcord::run()
}
