//! RustCord's own settings, its themes and its plugins. What belongs to the
//! Discord account (status, profile, notifications of a server) is in
//! `account`; what isn't here is reached through RustCord's window.

use crate::app::RustCord;
use crate::features::LocalPrefs;
use crate::i18n::{tr, trf};
use crate::mcp::schema::{may, need, Does, Kind, Tool};
use crate::mcp::server::{Answer, Call, Reply};
use crate::mcp::{text, Ask};
use rencord::{SettingDef, SettingKind, SettingValue};
use serde_json::{json, Value};
use std::fmt::Write;
use std::time::Duration;

/// The plugin AI apps come in through: only its user changes it.
const OWN_PLUGIN: &str = rencord::plugins::mcp_server::ID;
/// How much of a theme or QuickCSS is taken and shown.
const CSS: usize = 40_000;

/// Where a setting is kept.
#[derive(Clone, Copy, Debug)]
enum Kept {
    /// In prefs.json, under this name.
    Prefs(&'static str),
    /// In voice.json, under this name.
    Voice(&'static str),
    /// In a way of its own (see `own` and `set_own`).
    Own,
}

/// What a setting can be.
#[derive(Clone, Copy, Debug)]
enum Takes {
    Flag,
    /// A whole number, from and to.
    Number(i64, i64),
    /// The same, kept as a hundredth of it (100 is 1.0).
    Percent(i64, i64),
    /// One of these words, kept as its place among them.
    Place(&'static [&'static str]),
    /// One of these words, kept as the second one.
    Word(&'static [(&'static str, &'static str)]),
    Text(&'static str),
}

struct Setting {
    name: &'static str,
    /// As its page calls it.
    label: &'static str,
    takes: Takes,
    kept: Kept,
    about: &'static str,
}

const fn prefs(name: &'static str, label: &'static str, takes: Takes, about: &'static str) -> Setting {
    Setting { name, label, takes, kept: Kept::Prefs(name), about }
}

const fn voice(name: &'static str, label: &'static str, takes: Takes, about: &'static str) -> Setting {
    Setting { name, label, takes, kept: Kept::Voice(name), about }
}

const fn own(name: &'static str, label: &'static str, takes: Takes, about: &'static str) -> Setting {
    Setting { name, label, takes, kept: Kept::Own, about }
}

const fn named(mut setting: Setting, kept: Kept) -> Setting {
    setting.kept = kept;
    setting
}

use Takes::{Flag, Number, Percent, Place, Word};

static SETTINGS: &[Setting] = &[
    // How it looks.
    own("theme", "Theme", Word(&[("light", "light"), ("ash", "ash"), ("dark", "dark"), ("onyx", "onyx")]), ""),
    own("quick_css", "QuickCSS", Takes::Text("CSS"), "Changes the theme's colours and fonts; ask for it by its name to see which variables count."),
    own("theme_source", "Theme from a file or a link", Takes::Text("an https link to a .css file, a path, or nothing"), "A Vencord or BetterDiscord theme."),
    named(prefs("zoom", "Zoom Level", Percent(50, 200), "In percent."), Kept::Prefs("zoom")),
    prefs("chat_font_size", "Text size in chat", Number(12, 24), ""),
    prefs("group_spacing", "Space Between Message Groups", Number(0, 24), ""),
    prefs("ui_density", "UI Density", Place(&["compact", "default", "spacious"]), ""),
    prefs("compact_chat", "Chat Message Display: Compact", Flag, "Time, name and text on one line."),
    prefs("compact_avatars", "Show user avatars", Flag, "In the compact chat."),
    prefs("corners", "Rounded Corners", Number(0, 200), "In percent of Discord's."),
    prefs("ui_theme", "UI Theme", Word(&[("classic", "classic"), ("macos", "macos"), ("horizontal", "horizontal")]), "macos: see-through, with a Dock. horizontal: the server list along the top."),
    prefs("member_list_side", "Side of the member list", Word(&[("left", "left"), ("right", "right")]), ""),
    prefs("show_members", "Member list", Flag, "Shown beside a server's chat."),
    prefs("show_dm_profile", "Profile beside a direct message", Flag, ""),
    prefs("window_transparency", "Window Transparency", Number(0, 100), "In percent; 0 is off."),
    prefs("window_blur", "Blur what is behind", Flag, "With the window see-through."),
    prefs("saturation", "Saturation", Percent(0, 100), "Of the colours, in percent."),
    prefs("high_contrast", "High Contrast Mode", Flag, ""),
    prefs("role_colors", "Role Colours", Place(&["names", "dots", "hidden"]), ""),
    prefs("profile_themes", "Show other users' profile themes", Flag, ""),
    prefs("show_banners", "Profile Banners", Flag, "On everybody's profile."),
    prefs("show_decorations", "Avatar Decorations", Flag, "On everybody's avatar."),
    prefs("show_nameplates", "Nameplates", Flag, ""),
    prefs("show_effects", "Profile Effects", Flag, ""),
    prefs("show_frames", "Profile Frames", Flag, ""),
    prefs("usage_in_title", "Show this in the title bar", Flag, "How much processor, memory and graphics card RustCord uses."),
    prefs("name_styles", "Display Name Styles", Flag, "People's own fonts and effects for their names."),
    prefs("underline_links", "Always underline links", Flag, ""),
    prefs("switch_icons", "Show on/off indicators", Flag, "In switches."),
    prefs("emoji_style", "Emoji Style", Word(&[("discord", "Discord"), ("apple", "Apple"), ("google", "Google"), ("microsoft", "Microsoft"), ("facebook", "Facebook")]), ""),
    prefs("home_shows_icon", "Show the app icon on the Home button", Flag, ""),
    prefs("reduced_motion", "Reduced Motion", Flag, ""),
    prefs("open_animations", "Open and close animations", Flag, ""),
    prefs("high_performance", "High Performance Mode", Flag, "Nothing animates."),
    prefs("battery_saver", "Battery Saver", Flag, "High Performance Mode by itself while the computer runs on its battery."),
    own("language", "Language", Takes::Text("a locale such as en-US, de, pt-BR"), "Of the Discord account, which RustCord follows."),
    prefs("time_format", "Time format", Place(&["auto", "12-hour", "24-hour"]), ""),
    // Writing.
    prefs("send_button", "Show send message button", Flag, ""),
    prefs("send_goes_down", "Scroll down when you send a message", Flag, "Off: the chat stays where it is, with a button for the new messages."),
    prefs("ctrl_enter_send", "Ctrl + Enter sends", Flag, "Enter is then a new line."),
    prefs("spellcheck", "Spellcheck", Flag, ""),
    prefs("typing_animation", "Typing animation", Place(&["off", "bounce", "wave", "ripple", "shake", "pop", "drop"]), "How letters move in the message box."),
    prefs("image_descriptions", "Show image descriptions", Flag, ""),
    // What it says and when.
    prefs("desktop_notifications", "Desktop Notifications", Flag, ""),
    prefs("unread_badge", "Unread Message Badge", Flag, "On the app's icon."),
    prefs("taskbar_flashing", "Taskbar Flashing", Flag, ""),
    prefs("sound_message", "Sound: a new message", Flag, ""),
    prefs("sound_current_channel", "Sound: a message in the open channel", Flag, ""),
    prefs("sound_ring", "Sound: an incoming call", Flag, ""),
    prefs("sounds_off", "Disable All Notification Sounds", Flag, ""),
    prefs("notification_volume", "Notification Volume", Number(0, 100), ""),
    prefs("tts_notifications", "Speak all messages out loud", Place(&["never", "current_channel", "all_channels"]), ""),
    prefs("toast_seconds", "Minimum notification duration", Number(3, 20), "In seconds, for RustCord's own notices."),
    own("quiet_mode", "Quiet Mode", Takes::Text("on, off, or for how many minutes"), "No notifications and no sounds here, while the status stays as it is."),
    // Privacy.
    own("streamer_mode", "Streamer Mode", Flag, "Hides what others shouldn't see on a stream."),
    prefs("streamer_hide_personal", "Streamer Mode hides personal information", Flag, ""),
    prefs("streamer_hide_invites", "Streamer Mode hides invite links", Flag, ""),
    prefs("streamer_no_sounds", "Streamer Mode turns off sounds", Flag, ""),
    prefs("streamer_no_notifications", "Streamer Mode turns off notifications", Flag, ""),
    // The app.
    prefs("minimize_to_tray", "Minimize RustCord to System Tray", Flag, "Closing the window keeps it running."),
    prefs("start_minimized", "Start RustCord minimized", Flag, ""),
    prefs("game_mode", "Game Mode", Word(&[("off", "off"), ("blank", "blank"), ("text", "text")]), "While a game is open. blank: the window draws nothing. text: one chat as plain text."),
    prefs("show_whats_new", "Show what's new after an update", Flag, ""),
    prefs("announce_updates", "Announce new versions", Flag, ""),
    // Calls.
    own("input_device", "Input Device", Takes::Text("a name, or default"), "The microphone."),
    own("output_device", "Output Device", Takes::Text("a name, or default"), "The speakers."),
    voice("input_volume", "Microphone Volume", Number(0, 100), ""),
    voice("output_volume", "Speaker Volume", Number(0, 200), ""),
    voice("voices_volume", "Volume of voices", Number(0, 200), ""),
    voice("streams_volume", "Volume of streams", Number(0, 200), ""),
    voice("default_user_volume", "Volume of people you haven't set", Number(0, 200), ""),
    voice("soundboard_volume", "Soundboard Volume", Number(0, 100), ""),
    own("noise_suppression", "Noise Suppression", Flag, ""),
    voice("echo_cancellation", "Echo Cancellation", Flag, "Counts with the input profile Custom."),
    voice("automatic_gain_control", "Automatic Gain Control", Flag, "Counts with the input profile Custom."),
    voice("push_to_talk", "Push to Talk", Flag, "The key is picked in Settings → Voice & Video."),
    voice("stream_attenuation", "Stream Attenuation", Flag, "Streams get quieter while somebody talks."),
    voice("stream_attenuation_strength", "Stream Attenuation strength", Number(0, 100), ""),
    named(voice("call_sounds", "Voice chimes", Flag, "Somebody joins or leaves, mute and the like."), Kept::Voice("sounds")),
    voice("leave_when_alone", "Leave calls when alone", Flag, ""),
    voice("mirror_camera", "Mirror my own camera", Flag, ""),
    voice("always_preview_video", "Always preview video", Flag, "Before the camera turns on."),
    voice("warn_before_switch", "Switch Voice Channel Warning", Flag, ""),
    voice("video_hardware_acceleration", "Video Hardware Acceleration", Flag, ""),
    voice("game_overlay", "Game Overlay", Flag, ""),
];

/// Settings that protect something: RustCord asks before one of these goes off.
const GUARDS: &[&str] = &["streamer_mode", "streamer_hide_personal", "streamer_hide_invites", "streamer_no_sounds", "streamer_no_notifications", "push_to_talk"];
/// These change the theme's colours.
const COLORS: &[&str] = &["ui_theme", "saturation", "high_contrast", "window_transparency", "window_blur"];

pub static GET_SETTINGS: Tool = Tool {
    name: "get_settings",
    title: "Look at RustCord's settings",
    about: "Lists RustCord's own settings or its plugins, each with its value and what it can be. With the exact name of one in `search` you get all of it: a plugin's own settings, the whole QuickCSS with the variables that count. Settings that aren't here are on RustCord's settings pages: open_in_rustcord shows them.",
    does: Does::Looks,
    discord: false,
    fields: &[
        may("what", Kind::OneOf(&["settings", "plugins"]), "`settings` if left out."),
        may("search", Kind::Text(100), "Only those with these words in their name or description, or the exact name of one."),
    ],
};

pub async fn get_settings(call: Call) -> Answer {
    let args = call.args.clone();
    call.tries(move |app| {
        let search = args.text("search").trim().to_lowercase();
        if let Some(i) = plugin_at(app, &search) {
            return Ok(plugin_whole(app, i).into());
        }
        if args.text("what") == "plugins" {
            return plugins(app, &search).map(Reply::from);
        }
        settings(app, &search).map(Reply::from)
    })
    .await
}

fn settings(app: &RustCord, search: &str) -> Result<String, String> {
    let kept = Files::of(app);
    if let Some(s) = SETTINGS.iter().find(|s| s.name == search) {
        let mut out = line(app, &kept, s, true);
        if s.name == "quick_css" {
            out.push_str(&css_help(app));
        }
        return Ok(out);
    }
    let words: Vec<&str> = search.split_whitespace().collect();
    let fits = |s: &Setting| {
        let all = format!("{} {} {}", s.name, s.label, s.about).to_lowercase();
        words.iter().all(|w| all.contains(w))
    };
    let lines: Vec<String> = SETTINGS.iter().filter(|s| fits(s)).map(|s| line(app, &kept, s, false)).collect();
    if lines.is_empty() {
        return Err(format!("No setting here has \"{search}\" in it. There may be one on RustCord's settings pages, or a plugin: what: plugins."));
    }
    Ok(format!("RustCord's settings (change_settings changes them):\n{}", lines.join("\n")))
}

/// The two files most settings are in, as they are now.
struct Files {
    prefs: Value,
    voice: Value,
}

impl Files {
    fn of(app: &RustCord) -> Self {
        Files { prefs: serde_json::to_value(&app.prefs).unwrap_or_default(), voice: serde_json::to_value(&app.voice_ui.prefs).unwrap_or_default() }
    }
}

/// "zoom = 100 (50–200) – Zoom Level: In percent."
fn line(app: &RustCord, kept: &Files, s: &Setting, whole: bool) -> String {
    let mut value = value(app, kept, s);
    if !whole && value.chars().count() > 120 {
        value = format!("{} characters", value.chars().count());
    }
    let takes = match s.takes {
        Flag => "on, off".to_owned(),
        Number(from, to) | Percent(from, to) => format!("{from}–{to}"),
        Place(words) => words.join(", "),
        Word(words) => words.iter().map(|(word, _)| *word).collect::<Vec<_>>().join(", "),
        Takes::Text(what) => what.to_owned(),
    };
    let about = if s.about.is_empty() { String::new() } else { format!(": {}", s.about) };
    format!("{} = {} ({takes}) – {}{about}", s.name, if value.is_empty() { "nothing" } else { &value }, s.label)
}

/// A setting's value as `change_settings` takes it.
fn value(app: &RustCord, files: &Files, s: &Setting) -> String {
    let kept = match s.kept {
        Kept::Prefs(field) => &files.prefs[field],
        Kept::Voice(field) => &files.voice[field],
        Kept::Own => return own_value(app, s.name),
    };
    match s.takes {
        Flag => on_off(kept.as_bool() == Some(true)).into(),
        Number(..) => (kept.as_f64().unwrap_or_default().round() as i64).to_string(),
        Percent(..) => ((kept.as_f64().unwrap_or_default() * 100.0).round() as i64).to_string(),
        Place(words) => words.get(kept.as_u64().unwrap_or_default() as usize).or(words.first()).copied().unwrap_or_default().into(),
        Word(words) => words.iter().find(|(_, k)| kept == k).map_or_else(|| kept.as_str().unwrap_or_default().to_owned(), |(word, _)| (*word).to_owned()),
        Takes::Text(_) => kept.as_str().unwrap_or_default().to_owned(),
    }
}

fn on_off(on: bool) -> &'static str {
    if on { "on" } else { "off" }
}

fn own_value(app: &RustCord, name: &str) -> String {
    let device = |input: bool| {
        let p = &app.voice_ui.prefs;
        let (id, name) = if input { (&p.input_device, &p.input_name) } else { (&p.output_device, &p.output_name) };
        if id.is_none() { "default".to_owned() } else { name.clone().unwrap_or_else(|| "one that isn't connected".into()) }
    };
    match name {
        "theme" => match app.rencord.theme.base.as_str() {
            "" => "dark".into(),
            base => base.to_owned(),
        },
        "quick_css" => app.rencord.theme.quick_css.clone(),
        "theme_source" => app.rencord.theme.source.clone().unwrap_or_default(),
        "language" => crate::i18n::locale().to_string(),
        "quiet_mode" => match app.prefs.quiet.quiet_until(chrono::Local::now()) {
            None => "off".into(),
            Some(None) => "on".into(),
            Some(Some(until)) => format!("on until {}", until.format("%Y-%m-%d %H:%M")),
        },
        "streamer_mode" => on_off(app.prefs.streaming()).into(),
        "noise_suppression" => on_off(app.voice_ui.prefs.voice_isolation).into(),
        "input_device" => device(true),
        "output_device" => device(false),
        _ => String::new(),
    }
}

/// What QuickCSS can say that RustCord draws, and what became of it.
fn css_help(app: &RustCord) -> String {
    let mut out = String::from("\n\nRustCord draws its own window: of CSS it takes the colours in these variables (on :root), fonts, a wallpaper, and the background and colour of Discord's best-known classes.");
    for (_, label, variables) in rencord::theme::SLOTS {
        if let Some(first) = variables.first() {
            let _ = write!(out, "\n{first} – {label}");
        }
    }
    out.push_str(&understood(app));
    out
}

/// What the theme and QuickCSS in use came to.
fn understood(app: &RustCord) -> String {
    let Some(report) = &app.theme_report else { return String::new() };
    let mut out = format!("\n\nNow in use: {} colours from a theme or QuickCSS.", report.mapped.len());
    for w in report.warnings.iter().take(20) {
        let _ = write!(out, "\n- {}", text::cut(w, 200));
    }
    if !app.theme_status.is_empty() {
        let _ = write!(out, "\nThe theme: {}", app.theme_status);
    }
    out
}

fn plugin_at(app: &RustCord, name: &str) -> Option<usize> {
    app.rencord.entries().iter().position(|e| e.is_called(name))
}

fn plugins(app: &RustCord, search: &str) -> Result<String, String> {
    let words: Vec<&str> = search.split_whitespace().collect();
    let fits = |e: &&rencord::Entry| {
        let all = format!("{} {} {}", e.meta.name, e.title, e.meta.description).to_lowercase();
        words.iter().all(|w| all.contains(w))
    };
    let (on, off): (Vec<_>, Vec<_>) = app.rencord.entries().iter().filter(fits).partition(|e| e.on());
    if on.is_empty() && off.is_empty() {
        return Err(format!("No plugin has \"{search}\" in its name or description."));
    }
    // (Without a search the ones that are off are only named: there are many.)
    let told = |e: &&rencord::Entry| format!("- {}{}: {}", e.meta.id, if e.settings.defs().is_empty() { "" } else { " (has settings)" }, text::cut(e.meta.description, 160));
    let mut out = format!("On:\n{}", on.iter().map(told).collect::<Vec<_>>().join("\n"));
    if on.is_empty() {
        out = "On: none.".into();
    }
    if off.is_empty() {
        return Ok(out);
    }
    if words.is_empty() {
        let _ = write!(out, "\n\nOff: {}.\nSearch for words to read what they do.", off.iter().map(|e| e.meta.id).collect::<Vec<_>>().join(", "));
    } else {
        let _ = write!(out, "\n\nOff:\n{}", off.iter().map(told).collect::<Vec<_>>().join("\n"));
    }
    Ok(out)
}

fn plugin_whole(app: &RustCord, i: usize) -> String {
    let e = &app.rencord.entries()[i];
    let mut out = format!("The plugin {} is {}. {}", e.meta.id, on_off(e.on()), e.meta.description);
    if let Some(why) = &e.crashed {
        let _ = write!(out, "\nIt stopped by itself: {}", text::cut(why, 300));
    }
    if e.meta.id == OWN_PLUGIN {
        out.push_str("\nIt is the one you come in through. Only your user changes it: Settings → Rencord Plugins → McpServer.");
        return out;
    }
    let defs = e.settings.defs();
    if defs.is_empty() {
        out.push_str("\nIt has no settings of its own.");
        return out;
    }
    let _ = write!(out, "\nIts settings, for change_settings as \"{}.name\":", e.meta.id);
    for d in defs {
        let value = match e.settings.get(d.key) {
            SettingValue::Bool(on) => on_off(on).to_owned(),
            SettingValue::Number(n) => n.to_string(),
            SettingValue::Text(t) => text::cut(&t, 1_000),
        };
        let takes = match &d.kind {
            SettingKind::Bool { .. } => "on, off".to_owned(),
            SettingKind::Text { .. } => "text".into(),
            SettingKind::Number { min, max, .. } => format!("{min}–{max}"),
            SettingKind::Select { options, .. } => options.iter().map(|(v, _)| *v).collect::<Vec<_>>().join(", "),
            SettingKind::Button => {
                let _ = write!(out, "\n- {} (a button: on presses it) – {}. {}", d.key, d.label, d.description);
                continue;
            }
        };
        let _ = write!(out, "\n- {} = {} ({takes}) – {}. {}", d.key, if value.is_empty() { "nothing" } else { &value }, d.label, d.description);
    }
    out
}

static CHANGE: &[crate::mcp::schema::Field] = &[
    need("name", Kind::Text(100), "A setting from get_settings, a plugin to switch on or off (\"ShowMeYourName\"), or a plugin's setting (\"MessageSelect.pause\")."),
    need("value", Kind::Value(CSS), "What it becomes: on or off, a number, one of its words, or text."),
];

pub static CHANGE_SETTINGS: Tool = Tool {
    name: "change_settings",
    title: "Change RustCord's settings",
    about: "Changes RustCord's own settings and plugins, for your user alone. The answer says what each was before, so that you can set it back. RustCord asks your user about plugins, themes from the internet, and before something that protects their privacy is turned off.",
    does: Does::Sets,
    discord: false,
    fields: &[need("changes", Kind::List(&Kind::Object(CHANGE), 30), "What to change, one after the other.")],
};

/// What one change comes to, looked up before any is made.
enum Change {
    Setting(&'static Setting, String),
    Switch(usize, &'static str, bool),
    Plugin(usize, &'static str, &'static str, SettingValue),
}

/// What the question about a change says.
struct Told {
    words: String,
    plugin: bool,
}

pub async fn change_settings(call: Call) -> Answer {
    call.may_change().await?;
    let asked: Vec<(String, String)> = call.args.items("changes").iter().map(|c| (c.text("name").trim().to_owned(), c.text("value").to_owned())).collect();
    if asked.is_empty() {
        return Err("`changes` is empty.".into());
    }
    let (changes, told) = call
        .tries(move |app| {
            let mut changes = Vec::new();
            let mut told = Vec::new();
            let mut wrong = Vec::new();
            for (name, value) in &asked {
                match read(app, name, value) {
                    Ok(change) => {
                        told.extend(asks(app, &change));
                        changes.push(change);
                    }
                    Err(e) => wrong.push(format!("- {name}: {e}")),
                }
            }
            if wrong.is_empty() { Ok((changes, told)) } else { Err(format!("Nothing was changed, because of these:\n{}", wrong.join("\n"))) }
        })
        .await?;
    if !told.is_empty() {
        let plugins_only = told.iter().all(|t| t.plugin);
        let app = &call.name;
        let ask = Ask {
            title: if plugins_only { trf("Let {app} change your plugins?", &[("app", app)]) } else { trf("Let {app} change these settings?", &[("app", app)]) },
            text: told.iter().map(|t| t.words.as_str()).collect::<Vec<_>>().join("\n"),
            rest: plugins_only.then(|| ("plugins".into(), trf("Don't ask again about plugins while {app} is open", &[("app", app)]))),
            danger: false,
        };
        call.may_do(ask).await?;
    }
    // (Microphones and speakers are listed off the UI thread.)
    let devices = changes.iter().any(|c| matches!(c, Change::Setting(s, v) if s.name.ends_with("put_device") && !is_default(v)));
    let devices = if devices { Some(tokio::task::spawn_blocking(::voice::audio_devices).await.map_err(|e| e.to_string())?) } else { None };
    let themed = changes.iter().any(|c| matches!(c, Change::Setting(s, _) if matches!(s.name, "quick_css" | "theme_source")));
    let lines = call
        .ui(move |app| {
            let mut lines = Vec::new();
            let mut colors = false;
            for change in &changes {
                let (name, before) = now(app, change);
                let done = make(app, change, devices.as_ref());
                colors |= matches!(change, Change::Setting(s, _) if COLORS.contains(&s.name));
                lines.push(match done {
                    Ok(()) => {
                        let (_, after) = now(app, change);
                        if before == after { format!("- {name} stays {}", short(&after)) } else { format!("- {name}: {} → {}", short(&before), short(&after)) }
                    }
                    Err(e) => format!("- {name}: not changed. {e}"),
                });
            }
            if colors {
                app.apply_theme();
            }
            lines
        })
        .await?;
    let mut out = format!("Done:\n{}", lines.join("\n"));
    if themed {
        // (A theme from the internet takes a moment to come.)
        let loading = |app: &mut RustCord| app.theme_status.as_str() != trf("Loading {src}…", &[("src", &app.theme_input)]);
        call.until(Duration::from_secs(15), move |app| loading(app).then_some(())).await?;
        out.push_str(&call.ui(|app| understood(app)).await?);
    }
    Ok(Reply::from(out).about(lines.join("\n")))
}

/// A value for a list: long texts only by their size.
fn short(value: &str) -> String {
    match value.chars().count() {
        0 => "nothing".into(),
        1..=120 => value.to_owned(),
        n => format!("{n} characters"),
    }
}

fn is_default(value: &str) -> bool {
    matches!(value.trim().to_lowercase().as_str(), "" | "default")
}

fn read_flag(value: &str) -> Result<bool, String> {
    match value.trim().to_lowercase().as_str() {
        "on" | "true" | "yes" | "1" => Ok(true),
        "off" | "false" | "no" | "0" => Ok(false),
        _ => Err("it takes on or off.".into()),
    }
}

/// The change as it will be made, or what is wrong with it.
fn read(app: &RustCord, name: &str, value: &str) -> Result<Change, String> {
    if let Some(s) = SETTINGS.iter().find(|s| s.name.eq_ignore_ascii_case(name)) {
        // (Read once here, so that nothing is asked or changed for a wrong one.)
        match s.takes {
            Takes::Text(_) => {}
            _ => drop(as_kept(s.takes, value)?),
        }
        if s.name == "quiet_mode" {
            quiet_for(value)?;
        }
        if s.name == "language" && !crate::ui::settings::is_locale(value.trim()) {
            return Err("there is no such language. It takes a locale such as en-US, de or pt-BR.".into());
        }
        return Ok(Change::Setting(s, value.to_owned()));
    }
    let (plugin, key) = name.split_once('.').map_or((name, None), |(p, k)| (p, Some(k)));
    let Some(i) = plugin_at(app, plugin) else {
        return Err("there is no setting and no plugin with this name. get_settings lists them.".into());
    };
    let e = &app.rencord.entries()[i];
    if e.meta.id == OWN_PLUGIN {
        return Err("AI apps can't change the plugin they come in through. Only your user does, under Settings → Rencord Plugins → McpServer.".into());
    }
    let Some(key) = key else {
        return read_flag(value).map(|on| Change::Switch(i, e.meta.id, on));
    };
    let Some(def) = e.settings.defs().iter().find(|d| d.key.eq_ignore_ascii_case(key)) else {
        let known: Vec<&str> = e.settings.defs().iter().map(|d| d.key).collect();
        return Err(format!("{} has no setting \"{key}\" (there are: {}).", e.meta.id, if known.is_empty() { "none".into() } else { known.join(", ") }));
    };
    Ok(Change::Plugin(i, e.meta.id, def.key, for_plugin(def, value)?))
}

fn for_plugin(def: &SettingDef, value: &str) -> Result<SettingValue, String> {
    Ok(match &def.kind {
        SettingKind::Bool { .. } | SettingKind::Button => SettingValue::Bool(read_flag(value)?),
        SettingKind::Text { .. } => SettingValue::Text(value.to_owned()),
        SettingKind::Number { min, max, .. } => match value.trim().parse::<f64>() {
            Ok(n) if (*min..=*max).contains(&n) => SettingValue::Number(n),
            _ => return Err(format!("it takes a number from {min} to {max}.")),
        },
        SettingKind::Select { options, .. } => {
            let is = value.trim();
            match options.iter().find(|(v, label)| v.eq_ignore_ascii_case(is) || label.eq_ignore_ascii_case(is)) {
                Some((v, _)) => SettingValue::Text((*v).to_owned()),
                None => return Err(format!("it takes one of: {}.", options.iter().map(|(v, _)| *v).collect::<Vec<_>>().join(", "))),
            }
        }
    })
}

/// `value` as the settings' files keep it.
fn as_kept(takes: Takes, value: &str) -> Result<Value, String> {
    let number = |from: i64, to: i64| match value.trim().trim_end_matches('%').trim().parse::<f64>() {
        Ok(n) if n >= from as f64 && n <= to as f64 => Ok(n.round() as i64),
        _ => Err(format!("it takes a number from {from} to {to}.")),
    };
    let word = |w: &str| w.eq_ignore_ascii_case(value.trim());
    Ok(match takes {
        Flag => json!(read_flag(value)?),
        Number(from, to) => json!(number(from, to)?),
        Percent(from, to) => json!(number(from, to)? as f64 / 100.0),
        Place(words) => json!(words.iter().position(|w| word(w)).ok_or_else(|| format!("it takes one of: {}.", words.join(", ")))?),
        Word(words) => match words.iter().find(|(w, _)| word(w)) {
            Some((_, kept)) => json!(kept),
            None => return Err(format!("it takes one of: {}.", words.iter().map(|(w, _)| *w).collect::<Vec<_>>().join(", "))),
        },
        Takes::Text(_) => json!(value),
    })
}

/// For how long Quiet Mode goes on: None is off, Some(None) until it's turned off.
fn quiet_for(value: &str) -> Result<Option<Option<i64>>, String> {
    if let Ok(on) = read_flag(value) {
        // ("1" is a minute here, not "on".)
        if value.trim().parse::<i64>().is_err() {
            return Ok(on.then_some(None));
        }
    }
    match value.trim().parse::<i64>() {
        Ok(0) => Ok(None),
        Ok(minutes @ 1..=10_080) => Ok(Some(Some(minutes * 60))),
        _ => Err("it takes on, off, or for how many minutes (a week at most).".into()),
    }
}

/// CSS that has something loaded from the internet, or is there itself.
fn from_the_internet(css: &str) -> bool {
    let css = css.to_lowercase();
    ["http:", "https:", "url(", "@import", "//"].iter().any(|s| css.contains(s))
}

/// The line of RustCord's question about a change, if it asks about it.
fn asks(app: &RustCord, change: &Change) -> Option<Told> {
    let yes_no = |on: bool| tr(if on { "On" } else { "Off" });
    match change {
        Change::Switch(i, id, on) => (app.rencord.entries()[*i].on() != *on).then(|| Told { words: format!("{id}: {}", yes_no(*on)), plugin: true }),
        Change::Plugin(i, id, key, value) => {
            let def = app.rencord.entries()[*i].settings.defs().iter().find(|d| d.key == *key)?;
            let value = match value {
                SettingValue::Bool(on) => yes_no(*on).to_owned(),
                SettingValue::Number(n) => n.to_string(),
                SettingValue::Text(t) => text::cut(t, 200),
            };
            Some(Told { words: format!("{id} – {}: {value}", tr(def.label)), plugin: true })
        }
        Change::Setting(s, value) => {
            let words = match s.name {
                name if GUARDS.contains(&name) && read_flag(value) == Ok(false) => yes_no(false).to_owned(),
                "theme_source" if from_the_internet(value) => text::cut(value.trim(), 300),
                // (The addresses in it are what counts.)
                "quick_css" if from_the_internet(value) => text::cut(value.trim(), 600),
                _ => return None,
            };
            Some(Told { words: format!("{}: {words}", tr(s.label)), plugin: false })
        }
    }
}

/// What a change is about, and its value now.
fn now(app: &RustCord, change: &Change) -> (String, String) {
    match change {
        Change::Setting(s, _) => (s.name.into(), value(app, &Files::of(app), s)),
        Change::Switch(i, id, _) => ((*id).into(), on_off(app.rencord.entries()[*i].on()).into()),
        Change::Plugin(i, id, key, _) => {
            let value = match app.rencord.entries()[*i].settings.get(key) {
                SettingValue::Bool(on) => on_off(on).to_owned(),
                SettingValue::Number(n) => n.to_string(),
                SettingValue::Text(t) => t,
            };
            (format!("{id}.{key}"), value)
        }
    }
}

fn make(app: &mut RustCord, change: &Change, devices: Option<&::voice::AudioDevices>) -> Result<(), String> {
    match change {
        Change::Switch(i, _, on) => {
            app.switch_plugin(*i, *on);
            Ok(())
        }
        Change::Plugin(i, _, key, value) => {
            app.set_plugin(*i, key, value.clone());
            Ok(())
        }
        Change::Setting(s, value) => match s.kept {
            Kept::Prefs(field) => {
                app.prefs = with_pref(&app.prefs, field, as_kept(s.takes, value)?)?;
                app.save_prefs();
                match s.name {
                    "zoom" => crate::features::apply_zoom(&app.ctx, app.prefs.zoom),
                    "emoji_style" => crate::emoji::set_style(app.prefs.emoji_style),
                    "window_transparency" => app.sync_glass(),
                    "home_shows_icon" => crate::ui::home_button::show_icon(&app.ctx, app.prefs.home_shows_icon.then(|| app.prefs.app_icon.spec())),
                    _ => {}
                }
                Ok(())
            }
            Kept::Voice(field) => {
                app.voice_ui.prefs = with_field(&app.voice_ui.prefs, field, as_kept(s.takes, value)?)?;
                app.voice_ui.changed();
                Ok(())
            }
            Kept::Own => set_own(app, s, value, devices),
        },
    }
}

/// `all` with `field` set to `value`, as its file would be read.
fn with_field<T: serde::Serialize + serde::de::DeserializeOwned>(all: &T, field: &str, value: Value) -> Result<T, String> {
    let mut kept = serde_json::to_value(all).map_err(|e| e.to_string())?;
    kept[field] = value;
    serde_json::from_value(kept).map_err(|e| format!("RustCord couldn't take it: {e}"))
}

/// The same for the settings that aren't all in their file.
fn with_pref(prefs: &LocalPrefs, field: &str, value: Value) -> Result<LocalPrefs, String> {
    let mut new: LocalPrefs = with_field(prefs, field, value)?;
    (new.streamer_mode_for_stream, new.hour24) = (prefs.streamer_mode_for_stream, prefs.hour24);
    // (What follows the system's own choice stops doing so, as on the pages.)
    match field {
        "reduced_motion" => new.reduced_motion_sync = false,
        "high_contrast" => new.contrast_sync = false,
        _ => {}
    }
    Ok(new)
}

fn set_own(app: &mut RustCord, s: &Setting, value: &str, devices: Option<&::voice::AudioDevices>) -> Result<(), String> {
    match s.name {
        "theme" => {
            let kept = as_kept(s.takes, value)?;
            app.pick_base_theme(kept.as_str().unwrap_or("dark"));
        }
        "quick_css" => {
            app.quick_css_input = value.to_owned();
            app.save_quick_css();
        }
        "theme_source" if value.trim().is_empty() => app.clear_theme(),
        "theme_source" => {
            let source = value.trim().trim_matches('"');
            if !source.contains("://") && !source.to_lowercase().ends_with(".css") {
                return Err("a theme on this computer is a .css file.".into());
            }
            app.load_theme_source(source.to_owned());
        }
        "language" => app.set_discord_setting("locale", json!(value.trim())),
        "quiet_mode" => {
            let now = chrono::Local::now();
            match quiet_for(value)? {
                Some(seconds) => app.prefs.quiet.turn_on(now, seconds),
                None => app.prefs.quiet.turn_off(now),
            }
            app.save_prefs();
        }
        "streamer_mode" => app.set_streamer_mode(read_flag(value)?),
        "noise_suppression" => app.voice_ui.set_voice_isolation(read_flag(value)?),
        "input_device" | "output_device" => {
            let input = s.name == "input_device";
            if is_default(value) {
                app.voice_ui.choose_device(input, None, None);
                return Ok(());
            }
            let list = devices.map(|d| if input { &d.inputs } else { &d.outputs }).ok_or("the devices couldn't be listed.")?;
            let wanted = value.trim().to_lowercase();
            let exact = list.iter().find(|d| d.name.to_lowercase() == wanted);
            let close: Vec<_> = list.iter().filter(|d| d.name.to_lowercase().contains(&wanted)).collect();
            let device = match (exact, close.as_slice()) {
                (Some(d), _) => d,
                (None, [d]) => *d,
                _ => return Err(format!("there are: {}.", list.iter().map(|d| d.name.as_str()).collect::<Vec<_>>().join("; "))),
            };
            app.voice_ui.choose_device(input, Some(device.id.clone()), Some(device.name.clone()));
        }
        _ => return Err("RustCord doesn't know how to change it.".into()),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::voice_call::VoicePrefs;

    /// A setting whose field is gone or renamed would be read as off and
    /// written nowhere.
    #[test]
    fn every_setting_is_one_of_rustcords() {
        let files = (serde_json::to_value(LocalPrefs::default()).unwrap(), serde_json::to_value(VoicePrefs::default()).unwrap());
        let mut names = std::collections::HashSet::new();
        for s in SETTINGS {
            assert!(names.insert(s.name), "{} is there twice", s.name);
            let (file, field) = match s.kept {
                Kept::Prefs(f) => (&files.0, f),
                Kept::Voice(f) => (&files.1, f),
                Kept::Own => continue,
            };
            let kept = file.get(field).unwrap_or_else(|| panic!("{}: there is no {field}", s.name));
            let fits = match s.takes {
                Flag => kept.is_boolean(),
                Number(..) | Percent(..) => kept.is_number(),
                // (The clock isn't there until one is chosen.)
                Place(_) => kept.is_number() || kept.is_null(),
                Word(words) => words.iter().any(|(_, k)| kept == k),
                Takes::Text(_) => kept.is_string(),
            };
            assert!(fits, "{}: {kept}", s.name);
        }
        for name in GUARDS.iter().chain(COLORS) {
            assert!(names.contains(name), "{name}");
        }
    }

    #[test]
    fn every_value_goes_in_and_comes_out_again() {
        let (mut prefs, mut voice) = (LocalPrefs::default(), VoicePrefs::default());
        for s in SETTINGS {
            let values: Vec<String> = match s.takes {
                Flag => vec!["on".into(), "off".into()],
                Number(from, to) | Percent(from, to) => vec![from.to_string(), to.to_string()],
                Place(words) => words.iter().map(|w| (*w).to_owned()).collect(),
                Word(words) => words.iter().map(|(w, _)| (*w).to_owned()).collect(),
                Takes::Text(_) => continue,
            };
            for v in values {
                let kept = as_kept(s.takes, &v).unwrap();
                let now = match s.kept {
                    Kept::Prefs(f) => {
                        prefs = with_pref(&prefs, f, kept.clone()).unwrap();
                        serde_json::to_value(&prefs).unwrap()[f].clone()
                    }
                    Kept::Voice(f) => {
                        voice = with_field(&voice, f, kept.clone()).unwrap();
                        serde_json::to_value(&voice).unwrap()[f].clone()
                    }
                    Kept::Own => continue,
                };
                let same = match (now.as_f64(), kept.as_f64()) {
                    (Some(a), Some(b)) => (a - b).abs() < 0.001,
                    _ => now == kept,
                };
                assert!(same, "{} = {v}: {now}, not {kept}", s.name);
            }
        }
    }

    #[test]
    fn wrong_values_are_refused() {
        assert!(as_kept(Number(12, 24), "40").unwrap_err().contains("12 to 24"));
        assert!(as_kept(Percent(50, 200), "big").is_err());
        assert!(as_kept(Flag, "maybe").is_err());
        assert!(as_kept(Place(&["off", "wave"]), "fly").unwrap_err().contains("off, wave"));
        assert_eq!(as_kept(Percent(50, 200), "125%"), Ok(json!(1.25)));
        assert_eq!((quiet_for("off"), quiet_for("on"), quiet_for("1"), quiet_for("0")), (Ok(None), Ok(Some(None)), Ok(Some(Some(60))), Ok(None)));
        assert!(quiet_for("a while").is_err());
    }

    #[test]
    fn css_from_the_internet_is_noticed() {
        for css in ["@import url(https://x.y/z.css);", "a { background: URL('data:x') }", "@IMPORT 'x.css'", "https://x.y/z.css", ".a { background-image: image-set('//x.y/z.png' 1x) }"] {
            assert!(from_the_internet(css), "{css}");
        }
        assert!(!from_the_internet(":root { --background-primary: #101014; }"));
    }
}
