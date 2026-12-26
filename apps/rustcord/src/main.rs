#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod ansi;
mod accounts;
mod activity_rpc;
mod activity_view;
mod apex;
mod app;
mod app_links;
mod box_map;
mod cache;
mod channels;
mod clipboard;
mod i18n;
mod import;
mod keybinds;
mod music_rich_presence;
mod quest_video;
mod registry;
mod release_notes;
mod rgb;
mod rpc;
mod rtc_regions;
mod soundcloud;
mod saved;
mod sensitive;
mod social_watch;
mod tabs;
mod tray;
mod read_markers;
mod typing_signal;
mod voice_call;
mod voice_message;
mod camera;
mod checkout_view;
mod golive;
mod golive_upload;
mod audio;
mod autostart;
mod backdrop;
mod backend;
mod better_sessions;
mod browser_locale;
mod browser_login;
mod compress;
mod dates;
mod decompress;
mod demo;
mod demo_shop;
mod demo_mods;
mod desktop_icon;
mod diagnostics;
mod discord_fonts;
mod emoji;
mod emoji_data;
mod emoticons;
mod event_series;
mod features;
mod file_links;
mod games;
mod live_picture;
mod login_view;
mod captcha_view;
#[cfg(feature = "memprof")]
mod memprof;
mod embed_view;
mod video_player;
mod net_images;
mod overlay;
mod lottie;
mod palette;
mod paths;
mod petpet;
mod presence;
mod qr;
mod shortcodes;
mod spellcheck;
mod gifts;
mod hibernate;
mod highlight;
mod invites;
mod hotkey;
#[cfg(target_os = "linux")]
mod desktop_shortcuts;
#[cfg(target_os = "linux")]
mod linux;
mod markdown;
mod member_search;
mod media_copy;
mod store;
mod subscriptions;
mod streamer;
mod style;
mod system_messages;
mod svg;
mod system_fonts;
mod theme_files;
mod time_query;
mod translate;
mod ui;
mod updater;
mod video;
mod wallpaper_filter;
mod window_frame;
mod window_buttons;
mod window_place;
#[cfg(windows)]
mod window_resize;

const MIN_WINDOW_SIZE: [f32; 2] = [940.0, 560.0];

use eframe::egui;

/// mimalloc hands freed memory back to Windows (the default heap mostly
/// keeps it), so the big burst while loading 100+ servers doesn't stay
/// resident for the rest of the session.
#[cfg(not(feature = "memprof"))]
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;
#[cfg(feature = "memprof")]
#[global_allocator]
static GLOBAL: memprof::Prof = memprof::Prof;

/// Window / taskbar icon: the one picked in Settings (the .exe gets the blurple "R" from rustcord.rc).
#[cfg(not(any(windows, target_os = "macos")))]
fn app_icon() -> egui::IconData {
    features::saved_app_icon(paths::config_dir().as_deref()).icon_data()
}

// Keep the bundle's RustCord.icns in the Dock; on Windows `set_app_icon`
// has the right sizes ready-made, where eframe takes 60 ms of every start to
// scale one down. An empty icon tells eframe to leave it alone, while omitting
// the icon installs eframe's default.
#[cfg(any(windows, target_os = "macos"))]
fn app_icon() -> egui::IconData {
    egui::IconData::default()
}

fn main() -> eframe::Result<()> {
    // Desktop shortcuts must never start a new session or replace the running one.
    #[cfg(target_os = "linux")]
    if let Some(word) = std::env::args().skip(1).find_map(|arg| linux::voice_shortcut(&arg)) {
        if !app::single_instance() || !linux::ask_other_to_toggle(word) {
            eprintln!("No running RustCord instance acknowledged the voice shortcut.");
            std::process::exit(1);
        }
        return Ok(());
    }
    // Before anything (the log, the saved accounts) is written there.
    cache::make_folders_private();
    #[cfg(target_os = "linux")]
    linux::prefer_x11();
    // The uninstaller's "delete my saved login": end every saved session at
    // Discord and forget it, with no window.
    if std::env::args().any(|a| a == "--logout-all") {
        accounts::log_out_all();
        return Ok(());
    }
    // Launched again while RustCord runs (a pinned taskbar shortcut while
    // it sits in the tray, or during a call): the running one shows its
    // window and this launch ends, as Discord does, before it starts a log
    // of its own over the running one's (#343). A restart, an update, sign-in
    // or a demo, test window or developer build replaces it or runs beside
    // it as before (see `app::single_instance` and
    // `diagnostics::close_other_instances`).
    #[cfg(windows)]
    if app::single_instance()
        && !std::env::args().any(|a| a == app::REPLACE_RUNNING)
        && !autostart::started_minimized()
        && tray::ask_other_to_show()
    {
        return Ok(());
    }
    #[cfg(target_os = "linux")]
    let open_uri = std::env::args().skip(1).find(|a| ui::leaving::discord_uri_to_web(a).is_some());
    #[cfg(target_os = "linux")]
    if app::single_instance()
        && !std::env::args().any(|a| a == app::REPLACE_RUNNING)
        && (open_uri.is_some() || !autostart::started_minimized())
    {
        let handled = match open_uri.as_deref() {
            Some(uri) => linux::ask_other_to_open(uri),
            None => linux::ask_other_to_show(),
        };
        if handled {
            return Ok(());
        }
    }
    #[cfg(target_os = "linux")]
    if let Some(uri) = open_uri {
        linux::queue_open_uri(uri);
    }
    diagnostics::tune_allocator();
    diagnostics::init();
    #[cfg(target_os = "linux")]
    linux::init();
    diagnostics::close_other_instances();
    diagnostics::idle::start();
    i18n::init();
    let demo = std::env::args().any(|a| a == "--demo");
    if std::env::args().any(|a| a == app::OPENGL) {
        eframe::OPENGL.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    // The graphics card, the network thread and the saved login's session
    // start now, while the window and the fonts are being set up.
    eframe::prepare();
    let backend = backend::Backend::spawn(demo);
    let launch = app::Launch::begin(&backend, demo);

    let viewport = egui::ViewportBuilder::default()
        .with_title(if demo { "RustCord (demo)" } else { "RustCord" })
        // Linux: matches rustcord.desktop, so the dock shows RustCord's icon.
        .with_app_id("rustcord")
        .with_inner_size([1280.0, 800.0])
        .with_min_inner_size(MIN_WINDOW_SIZE)
        .with_icon(app_icon())
        // Started at sign-in with "Start RustCord minimized": shown without
        // taking the focus, on its way to the tray (see `RustCord::update`).
        .with_active(!autostart::started_minimized());
    #[cfg(target_os = "linux")]
    let viewport = window_place::restore(viewport, demo);
    // Discord's desktop app draws its own title bar. On macOS it keeps the
    // window's traffic lights, over the left end of that bar. On Windows it
    // can be Windows' own instead (see window_frame.rs).
    #[cfg(not(target_os = "macos"))]
    let viewport = viewport.with_decorations(cfg!(windows) && features::windows_title_bar(paths::config_dir().as_deref()));
    #[cfg(target_os = "macos")]
    let viewport = viewport.with_fullsize_content_view(true).with_titlebar_shown(false).with_title_shown(false);
    // (Windows' can turn see-through at any time, see backdrop.rs.)
    #[cfg(not(windows))]
    let viewport = {
        let clear = features::window_transparency_on(paths::config_dir().as_deref());
        backdrop::MADE_TRANSPARENT.store(clear, std::sync::atomic::Ordering::Relaxed);
        viewport.with_transparent(clear)
    };
    let options = eframe::NativeOptions { viewport, ..Default::default() };
    // Dev aid: RUSTCORD_DEV_DISPLAY_HZ=200 paces frames as on a 200 Hz
    // screen, whatever screen the (test) window is on.
    if let Some(hz) = diagnostics::dev_var("RUSTCORD_DEV_DISPLAY_HZ").ok().and_then(|v| v.parse().ok()) {
        eframe::DISPLAY_HZ.store(hz, std::sync::atomic::Ordering::Relaxed);
    }
    // Dev aid: RUSTCORD_DEV_CPU_SHAPES=1 builds every shape's edges on the CPU,
    // as egui does, for comparing looks and speed with the GPU's.
    if diagnostics::dev_var_os("RUSTCORD_DEV_CPU_SHAPES").is_some() {
        eframe::egui_glow::painter::CPU_SHAPES.store(true, std::sync::atomic::Ordering::Relaxed);
    }

    let started = std::time::Instant::now();
    let result = eframe::run_native(
        "RustCord",
        options,
        Box::new(move |cc| {
            #[cfg(target_os = "linux")]
            {
                linux::keep_x_errors_apart(cc);
                linux::wake_on_quit_request(&cc.egui_ctx);
            }
            #[cfg(target_os = "macos")]
            tray::add_edit_menu();
            Ok(Box::new(app::RustCord::new(cc, demo, backend, launch)))
        }),
    );
    // No icon left behind in the notification area.
    tray::remove();
    match &result {
        Ok(()) => log::info!("RustCord exited normally (window closed)"),
        Err(e) => log::error!("RustCord exited with an error: {e}"),
    }
    // The graphics driver was updated or restarted: a new RustCord starts with
    // the new one. Twice in a minute, and OpenGL gets to try.
    if matches!(result, Err(eframe::Error::GraphicsCardLost)) {
        let again = started.elapsed() < std::time::Duration::from_secs(60);
        let more: &[&str] = if again { &[app::OPENGL] } else { &[] };
        match std::env::current_exe().and_then(|exe| app::start_successor(exe, more)) {
            Ok(()) => return Ok(()),
            Err(e) => log::error!("couldn't start again: {e}"),
        }
    }
    result
}
