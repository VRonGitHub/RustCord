//! What RustCord needs on Linux that Windows does by itself.
//!
//! The embedded web pages (Discord's login page, captchas, media players) are
//! WebKitGTK views. wry places them inside RustCord's window through X11, so
//! RustCord runs as an X11 window (XWayland on a Wayland desktop), and GTK has
//! to be started on the UI thread and given its events every frame.

use std::sync::atomic::{AtomicBool, Ordering};

static GTK_READY: AtomicBool = AtomicBool::new(false);

static FORCED_X11: AtomicBool = AtomicBool::new(false);

/// First thing in `main`, before any other thread exists (changing the
/// environment isn't safe once one does): winit and GTK pick Wayland when they
/// can, and the child web views need X11.
pub fn prefer_x11() {
    if std::env::var_os("WAYLAND_DISPLAY").is_some() && std::env::var_os("DISPLAY").is_some() {
        std::env::remove_var("WAYLAND_DISPLAY");
        std::env::set_var("GDK_BACKEND", "x11");
        FORCED_X11.store(true, Ordering::Relaxed);
    }
    // WebKitGTK's DMA-BUF renderer leaves a GLXBadWindow error behind when the
    // login page opens; Xlib's error handler is process-wide, so winit picks it
    // up on its next check and panics (#15). Seen on NVIDIA and Intel. Users
    // can still opt back in by setting the variable themselves.
    if std::env::var_os("WEBKIT_DISABLE_DMABUF_RENDERER").is_none() {
        std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1");
    }
}

/// Before the window exists, on the UI thread: start GTK. Without it (no
/// display, libraries missing) everything but the embedded pages still works.
pub fn init() {
    if FORCED_X11.load(Ordering::Relaxed) {
        log::info!("linux: running as an X11 window (XWayland), for the embedded web pages");
    }
    match gtk::init() {
        Ok(()) => GTK_READY.store(true, Ordering::Relaxed),
        Err(e) => log::warn!("linux: GTK didn't start ({e}); Discord's login page and web players are unavailable"),
    }
}

/// `Err` with a message for the person when web pages can't be shown.
pub fn web_pages_available() -> Result<(), String> {
    if GTK_READY.load(Ordering::Relaxed) {
        Ok(())
    } else {
        Err("Web pages need GTK and WebKitGTK (webkit2gtk 4.1), which couldn't be started.".into())
    }
}

/// Each frame: hand GTK its pending events. While a web page is open the
/// window keeps drawing (about 60 times a second) so the page stays live.
pub fn pump(ctx: &eframe::egui::Context, web_page_open: bool) {
    if !GTK_READY.load(Ordering::Relaxed) {
        return;
    }
    while gtk::events_pending() {
        gtk::main_iteration_do(false);
    }
    if web_page_open {
        ctx.request_repaint_after(std::time::Duration::from_millis(16));
    }
}

/// Open a folder in the file manager.
pub fn open_folder(dir: &std::path::Path) {
    let _ = std::process::Command::new("xdg-open").arg(dir).spawn();
}
