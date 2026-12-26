//! Settings → Import: brings plugins, their settings, themes, and what Discord
//! keeps only on this computer (volumes, mutes, notification and accessibility
//! choices…) over from Vesktop, Vencord, their relatives, or Discord itself.
//!
//! It works in two steps. [`load`] reads the other app's files, which are never
//! written to; [`changes`] compares them with RustCord and lists what would be
//! different, each a [`Change`] that can be left out and taken back. Three
//! rules keep an import from losing anything:
//!  - a setting still at Discord's default there says nothing about what its
//!    owner wants, so it isn't a change;
//!  - lists (pinned chats, volumes, mutes, searches) are added to, never
//!    replaced;
//!  - a file that is missing, empty or damaged is said to be, and changes
//!    nothing.

pub mod leveldb;

use crate::features::{LocalPrefs, PICKER_AS_CHAT};
use crate::voice_call::VoicePrefs;
use discord::model::Id;
use rencord::{vencord, Rencord, SettingKind, SettingValue};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

/// The entries of Discord's Local Storage an import looks at.
const STORES: &[&str] = &[
    "AccessibilityStore",
    "MediaEngineStore",
    "notifications",
    "StreamerModeStore",
    "SelectedChannelStore",
    "SearchStore",
    "ThemeStore",
    "TTSStore",
    "UnsyncedUserSettingsStore",
    "resizable-sidebar-width-2",
];

/// An app on this computer that settings can come from.
#[derive(Clone, Debug, PartialEq)]
pub struct Source {
    pub name: &'static str,
    /// The folder with Vencord's `settings` and `themes`.
    mods: Option<PathBuf>,
    /// Vesktop's own settings file.
    app: Option<PathBuf>,
    /// Discord's Local Storage.
    storage: Option<PathBuf>,
}

/// (name, folder of the mod, whether the app is its own Discord, Flatpak's id).
const APPS: &[(&str, &str, bool, &str)] = &[
    ("Vesktop", "vesktop", true, "dev.vencord.Vesktop"),
    ("Equibop", "equibop", true, "org.equicord.equibop"),
    ("Vencord", "Vencord", false, "com.discordapp.Discord"),
    ("Equicord", "Equicord", false, "com.discordapp.Discord"),
];
const LEVELDB: &str = "Local Storage/leveldb";

/// The apps found on this computer, Vesktop first.
pub fn sources() -> Vec<Source> {
    let Some(dirs) = directories::BaseDirs::new() else { return Vec::new() };
    let flatpak = cfg!(target_os = "linux").then(|| dirs.home_dir().join(".var/app"));
    sources_in(dirs.config_dir(), flatpak.as_deref())
}

fn sources_in(config: &Path, flatpak: Option<&Path>) -> Vec<Source> {
    let discord = |config: &Path| ["discord", "discordptb", "discordcanary"].iter().map(|d| config.join(d).join(LEVELDB)).find(|d| d.is_dir());
    let mut out: Vec<Source> = Vec::new();
    for (name, folder, own, id) in APPS {
        for config in [Some(config.to_path_buf()), flatpak.map(|f| f.join(id).join("config"))].into_iter().flatten() {
            let mods = config.join(folder);
            if !mods.join("settings/settings.json").is_file() {
                continue;
            }
            let storage = if *own { Some(mods.join("sessionData").join(LEVELDB)).filter(|d| d.is_dir()) } else { discord(&config) };
            let app = Some(mods.join("settings.json")).filter(|_| *own);
            out.push(Source { name, mods: Some(mods), app, storage });
        }
    }
    // Discord without a mod: what it keeps on this computer is worth having too.
    for config in [Some(config.to_path_buf()), flatpak.map(|f| f.join("com.discordapp.Discord/config"))].into_iter().flatten() {
        if let Some(storage) = discord(&config).filter(|d| !out.iter().any(|s| s.storage.as_ref() == Some(d))) {
            out.push(Source { name: "Discord", mods: None, app: None, storage: Some(storage) });
        }
    }
    out
}

/// What an app's files say.
#[derive(Default)]
pub struct Found {
    plugins: vencord::Settings,
    quick_css: String,
    /// The theme files switched on.
    themes: Vec<PathBuf>,
    app: Value,
    stores: HashMap<String, Value>,
    /// What couldn't be read, in words.
    pub problems: Vec<String>,
}

/// Read `source`'s files (off the UI thread: Local Storage is a few MB).
pub fn load(source: &Source) -> Found {
    let mut out = Found::default();
    let mut problem = |what: &str, e: String| {
        log::warn!("import from {}: {what}: {e}", source.name);
        out.problems.push(crate::i18n::trf("{what} couldn't be read: {error}", &[("what", &crate::i18n::tr(what)), ("error", &e)]));
    };
    let text = |p: PathBuf| std::fs::read_to_string(p).map_err(|e| e.to_string());
    if let Some(dir) = &source.mods {
        match text(dir.join("settings/settings.json")).and_then(|s| vencord::read(&s)) {
            Ok(p) => out.plugins = p,
            Err(e) => problem("Plugins", e),
        }
        if out.plugins.quick_css {
            match std::fs::read_to_string(dir.join("settings/quickCss.css")) {
                Ok(css) => out.quick_css = css,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => problem("QuickCSS", e.to_string()),
            }
        }
        // (Names from a settings file: only ever a file right in the folder.)
        let folder = dir.join("themes");
        out.themes = out.plugins.themes.iter().filter(|n| Path::new(n).file_name().is_some_and(|f| f == n.as_str())).map(|n| folder.join(n)).filter(|p| p.is_file()).collect();
    }
    if let Some(app) = source.app.as_ref().filter(|p| p.is_file()) {
        match text(app.clone()).and_then(|s| serde_json::from_str(&s).map_err(|e| e.to_string())) {
            Ok(v) => out.app = v,
            Err(e) => problem("App settings", e),
        }
    }
    if let Some(dir) = &source.storage {
        match leveldb::read(dir, STORES) {
            Ok(stores) => out.stores = stores.into_iter().filter_map(|(k, v)| Some((k, serde_json::from_str(&v).ok()?))).collect(),
            Err(e) => problem("Discord's settings", e.to_string()),
        }
    }
    out
}

impl Source {
    /// Where it keeps its settings, to tell two of a name apart.
    pub fn place(&self) -> String {
        self.mods.as_ref().or(self.storage.as_ref()).map(|p| p.display().to_string()).unwrap_or_default()
    }
}

impl Found {
    /// Plugins on there that RustCord doesn't have.
    pub fn missing(&self) -> &[String] {
        &self.plugins.missing
    }

    /// A store's contents: Discord keeps most of them under `_state`.
    fn store(&self, name: &str) -> &Value {
        let v = self.stores.get(name).unwrap_or(&Value::Null);
        v.get("_state").unwrap_or(v)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Group {
    Plugins,
    Themes,
    People,
    Settings,
    Places,
}

impl Group {
    pub const ALL: [Group; 5] = [Group::Plugins, Group::Themes, Group::People, Group::Settings, Group::Places];

    pub fn title(self) -> &'static str {
        match self {
            Group::Plugins => "Plugins and their settings",
            Group::Themes => "Themes and QuickCSS",
            Group::People => "Volumes and mutes",
            Group::Settings => "Discord's settings",
            Group::Places => "Where you were",
        }
    }
}

/// One thing to write. Doing it gives back the edit that undoes it.
#[derive(Clone, Debug, PartialEq)]
pub enum Edit {
    Plugin(&'static str, bool),
    /// None: as it was before it was ever set.
    Setting(&'static str, String, Option<SettingValue>),
    QuickCss(String),
    /// A theme file to copy in and wear, a link, or none.
    Theme(Option<String>),
    ThemeBase(String),
    /// A field of `prefs.json`, by its name there.
    Pref(&'static str, Value),
    /// A field of `voice.json`.
    Voice(&'static str, Value),
    LastChannels(HashMap<Option<Id>, Id>),
    Searches(Vec<(Id, Vec<String>)>),
}

#[derive(Clone, Debug)]
pub struct Change {
    pub group: Group,
    /// What it is about ("TypingTweaks", "Text size in chat").
    pub what: String,
    /// The setting of it, for a plugin's.
    pub detail: String,
    /// What it is now and what it becomes, in words. For something added to
    /// (volumes, searches) `now` is empty.
    pub now: String,
    pub then: String,
    /// Ticked.
    pub on: bool,
    pub edit: Edit,
}

/// RustCord as it is.
pub struct Now<'a> {
    pub rencord: &'a Rencord,
    pub prefs: &'a LocalPrefs,
    pub voice: &'a VoicePrefs,
    pub me: Option<Id>,
    pub last_channel: &'a HashMap<Option<Id>, Id>,
    pub searches: &'a [(Id, Vec<String>)],
}

fn switch(on: bool) -> String {
    crate::i18n::tr(if on { "On" } else { "Off" }).to_string()
}

/// A list's pinned chats merged: RustCord's, then what only the other has.
/// (`{account: [{id, name, channels: […]}]}`, as PinDMs keeps them.)
fn merge_pins(ours: &str, theirs: &str) -> Option<String> {
    type Lists = BTreeMap<String, Vec<Value>>;
    let theirs: Lists = serde_json::from_str(theirs).ok()?;
    let mut out: Lists = if ours.trim().is_empty() { Lists::new() } else { serde_json::from_str(ours).ok()? };
    let before = out.clone();
    for (account, lists) in theirs {
        let mine = out.entry(account).or_default();
        let mut pinned: HashSet<String> = mine.iter().flat_map(|c| c["channels"].as_array().into_iter().flatten()).filter_map(Value::as_str).map(String::from).collect();
        for mut list in lists {
            let fresh: Vec<Value> = list["channels"].as_array()?.iter().filter(|c| c.as_str().is_some_and(|c| pinned.insert(c.to_string()))).cloned().collect();
            match mine.iter_mut().find(|c| c["id"] == list["id"]) {
                Some(have) => have["channels"].as_array_mut()?.extend(fresh),
                None => {
                    list["channels"] = Value::Array(fresh);
                    mine.push(list);
                }
            }
        }
    }
    (out != before).then(|| serde_json::to_string(&out).ok()).flatten()
}

fn plugin_changes(found: &Found, now: &Now, out: &mut Vec<Change>) {
    for p in &found.plugins.plugins {
        let Some(e) = now.rencord.entries().iter().find(|e| e.meta.id == p.id) else { continue };
        let mut add = |detail: String, now: String, then: String, edit| out.push(Change { group: Group::Plugins, what: e.meta.name.to_string(), detail, now, then, on: true, edit });
        if e.enabled != p.enabled {
            add(String::new(), switch(e.enabled), switch(p.enabled), Edit::Plugin(p.id, p.enabled));
        }
        for (key, value) in &p.settings {
            let Some(def) = e.settings.defs().iter().find(|d| d.key == key) else {
                // Data no settings page shows: PinDMs' lists.
                let SettingValue::Text(theirs) = value else { continue };
                if let Some(merged) = merge_pins(&e.settings.values().get(key).map_or_else(String::new, |_| e.settings.text(key)), theirs) {
                    add(crate::i18n::tr("Pinned chats").to_string(), String::new(), crate::i18n::tr("Added to yours").to_string(), Edit::Setting(p.id, key.clone(), Some(SettingValue::Text(merged))));
                }
                continue;
            };
            let current = e.settings.get(key);
            if current == *value {
                continue;
            }
            let words = |v: &SettingValue| match (v, &def.kind) {
                (SettingValue::Bool(b), _) => switch(*b),
                (SettingValue::Text(t), SettingKind::Select { options, .. }) => crate::i18n::tr(options.iter().find(|(o, _)| o == t).map_or(t.as_str(), |(_, label)| label)).to_string(),
                (SettingValue::Text(t), _) if t.is_empty() => crate::i18n::tr("None").to_string(),
                (SettingValue::Text(t), _) => t.clone(),
                (SettingValue::Number(n), _) => n.to_string(),
            };
            add(crate::i18n::tr(def.label).to_string(), words(&current), words(value), Edit::Setting(p.id, key.clone(), Some(value.clone())));
        }
    }
}

/// `ours` with `theirs` under it, unless it is in there already.
fn merge_css(ours: &str, theirs: &str) -> Option<String> {
    let (mine, new) = (ours.trim(), theirs.trim());
    if new.is_empty() || mine.contains(new) {
        return None;
    }
    Some(if mine.is_empty() { theirs.to_string() } else { format!("{mine}\n\n{new}\n") })
}

fn theme_changes(found: &Found, now: &Now, out: &mut Vec<Change>) {
    let theme = &now.rencord.theme;
    let mut add = |what: &str, now: String, then: String, edit| out.push(Change { group: Group::Themes, what: crate::i18n::tr(what).to_string(), detail: String::new(), now, then, on: true, edit });
    if let Some(css) = merge_css(&theme.quick_css, &found.quick_css) {
        let then = if theme.quick_css.trim().is_empty() { "Copied over" } else { "Added to yours" };
        add("QuickCSS", String::new(), crate::i18n::tr(then).to_string(), Edit::QuickCss(css));
    }
    // RustCord wears one theme at a time: the first that is on.
    let file = |p: &str| Path::new(p).file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
    let none = || crate::i18n::tr("None").to_string();
    let theirs = found.themes.first().map(|p| p.to_string_lossy().into_owned()).or_else(|| found.plugins.theme_links.iter().find(|l| l.starts_with("https://")).cloned());
    if let Some(theirs) = theirs.filter(|t| theme.source.as_deref().is_none_or(|s| s != t && (t.starts_with("https://") || file(s) != file(t)))) {
        add("Theme", theme.source.as_deref().map_or_else(none, file), file(&theirs), Edit::Theme(Some(theirs)));
    }
    let base = match found.store("ThemeStore")["theme"].as_str() {
        Some("midnight") => "onyx",
        Some("dark") => "ash",
        Some("light") => "light",
        _ => return,
    };
    if theme.base != base {
        let name = |b: &str| crate::i18n::tr(if b == "light" { "Light" } else { crate::style::PRESETS.iter().find(|(id, _)| *id == b).map_or("Dark", |(_, name)| name) }).to_string();
        add("Appearance", name(&theme.base), name(base), Edit::ThemeBase(base.to_string()));
    }
}

/// `{"<id>": …}` as (id, value).
fn by_id(v: &Value) -> impl Iterator<Item = (u64, &Value)> {
    v.as_object().into_iter().flatten().filter_map(|(k, v)| Some((k.parse().ok()?, v)))
}

fn voice_changes(found: &Found, now: &Now, out: &mut Vec<Change>) {
    let media = found.store("MediaEngineStore");
    let (call, stream) = (&media["default"], &media["stream"]);
    // Volumes: Discord keeps how loud, RustCord where the slider is.
    let slider = |v: &Value| v.as_f64().filter(|v| (0.0..=1000.0).contains(v)).map(|v| crate::audio::gain_slider(v as f32 / 100.0).round());
    let mut volumes = |theirs: &Value, ours: &HashMap<u64, f32>, what: &str, key: &'static str| {
        let fresh: Vec<(u64, f32)> = by_id(theirs)
            .filter_map(|(id, v)| Some((id, slider(v)?)))
            .filter(|(id, v)| (ours.get(id).copied().unwrap_or(100.0) - v).abs() >= 1.0)
            .collect();
        if fresh.is_empty() {
            return;
        }
        let mut merged = ours.clone();
        merged.extend(fresh.iter().copied());
        out.push(Change { group: Group::People, what: crate::i18n::tr(what).to_string(), detail: String::new(), now: String::new(), then: people(fresh.len()), on: true, edit: Edit::Voice(key, json!(merged)) });
    };
    volumes(&call["localVolumes"], &now.voice.user_volumes, "User Volume", "user_volumes");
    volumes(&stream["localVolumes"], &now.voice.stream_volumes, "Stream Volume", "stream_volumes");
    let mut sets = |theirs: &Value, ours: &HashSet<u64>, what: &str, key: &'static str| {
        let fresh: Vec<u64> = by_id(theirs).filter(|(id, on)| **on == true && !ours.contains(id)).map(|(id, _)| id).collect();
        if !fresh.is_empty() {
            let merged: HashSet<u64> = ours.iter().copied().chain(fresh.iter().copied()).collect();
            out.push(Change { group: Group::People, what: crate::i18n::tr(what).to_string(), detail: String::new(), now: String::new(), then: people(fresh.len()), on: true, edit: Edit::Voice(key, json!(merged)) });
        }
    };
    sets(&call["localMutes"], &now.voice.local_mutes, "Muted for you", "local_mutes");
    sets(&call["disabledLocalVideos"], &now.voice.disabled_videos, "Video disabled", "disabled_videos");

    let mut set = |what: &str, now: String, then: String, edits: Vec<(&'static str, Value)>| {
        for (i, (key, value)) in edits.into_iter().enumerate() {
            // (A second field that belongs to the first follows it, unlisted.)
            let what = if i == 0 { crate::i18n::tr(what).to_string() } else { String::new() };
            out.push(Change { group: Group::Settings, what, detail: String::new(), now: now.clone(), then: then.clone(), on: true, edit: Edit::Voice(key, value) });
        }
    };
    for (theirs, ours, what, key) in [("inputVolume", now.voice.input_volume, "Input Volume", "input_volume"), ("outputVolume", now.voice.output_volume, "Output Volume", "output_volume")] {
        if let Some(v) = slider(&call[theirs]).filter(|v| *v != 100.0 && (v - ours).abs() >= 1.0) {
            set(what, format!("{ours:.0}%"), format!("{v:.0}%"), vec![(key, json!(v))]);
        }
    }
    // Discord's sensitivity counts only while it isn't found automatically.
    let mode = &call["modeOptions"];
    if let Some(db) = mode["threshold"].as_f64().filter(|_| mode["autoThreshold"] == false).map(|db| db.clamp(-70.0, 0.0) as f32) {
        let auto = now.voice.auto_sensitivity();
        if auto || (now.voice.input_sensitivity - db).abs() >= 1.0 {
            let was = if auto { crate::i18n::tr("Automatic").to_string() } else { format!("{:.0} dB", now.voice.input_sensitivity) };
            set("Input Sensitivity", was, format!("{db:.0} dB"), vec![("input_sensitivity", json!(db)), ("automatic_sensitivity", json!(false))]);
        }
    }
}

fn people(n: usize) -> String {
    crate::i18n::trf(if n == 1 { "{n} person" } else { "{n} people" }, &[("n", &n)])
}

/// (store, field, prefs.json field, name, Discord's default, how its value
/// reads in RustCord).
type Field = (&'static str, &'static str, &'static str, &'static str, Value, fn(&Value) -> Option<Value>);

fn same(v: &Value) -> Option<Value> {
    v.as_bool().map(Value::from)
}

fn not(v: &Value) -> Option<Value> {
    v.as_bool().map(|b| json!(!b))
}

fn within<const MIN: i32, const MAX: i32>(v: &Value) -> Option<Value> {
    v.as_f64().filter(|n| (MIN as f64..=MAX as f64).contains(n)).map(Value::from)
}

fn fields() -> Vec<Field> {
    let (access, notes, streamer) = ("AccessibilityStore", "notifications", "StreamerModeStore");
    vec![
        (access, "fontSize", "chat_font_size", "Text size in chat", json!(16), within::<12, 24>),
        (access, "messageGroupSpacing", "group_spacing", "Space Between Message Groups", json!(16), within::<0, 24>),
        (access, "alwaysShowLinkDecorations", "underline_links", "Always underline links", json!(false), same),
        (access, "saturation", "saturation", "Saturation", json!(1), within::<0, 1>),
        (access, "desaturateUserColors", "saturation_custom", "Apply saturation setting to custom colours", json!(false), same),
        (access, "roleStyle", "role_colors", "Role Colours", json!("username"), |v| ["username", "dot", "hidden"].iter().position(|s| *v == **s).map(|n| json!(n))),
        (access, "displayNameStylesEnabled", "name_styles", "Display Name Styles", json!(true), same),
        (access, "submitButtonEnabled", "send_button", "Show send message button", json!(false), same),
        (access, "syncProfileThemeWithUserTheme", "profile_theme_sync", "Apply theme to other users' profiles", json!(false), same),
        (access, "switchIconsEnabled", "switch_icons", "Show on/off indicators", json!(false), same),
        (access, "minToastDurationMs", "toast_seconds", "Minimum notification duration", json!(3000), |v| v.as_u64().map(|ms| json!((ms / 1000).clamp(3, 20)))),
        (access, "prefersReducedMotion", "reduced_motion", "Enable Reduced Motion", json!("auto"), |v| v.as_str().map(|s| json!(s == "reduce"))),
        (notes, "desktopType", "desktop_notifications", "Enable Desktop Notifications", json!("ALL"), |v| v.as_str().map(|s| json!(s != "NEVER"))),
        (notes, "disableAllSounds", "sounds_off", "Disable All Notification Sounds", json!(false), same),
        (notes, "disableUnreadBadge", "unread_badge", "Enable Unread Message Badge", json!(false), not),
        (notes, "taskbarFlash", "taskbar_flashing", "Enable Taskbar Flashing", json!(true), same),
        (notes, "notifyMessagesInSelectedChannel", "sound_current_channel", "New Message in the channel I'm currently reading", json!(false), same),
        (notes, "ttsType", "tts_notifications", "Speak all messages out loud", json!("NEVER"), |v| ["NEVER", "SELECTED_CHANNEL", "ALL_CHANNELS"].iter().position(|s| *v == **s).map(|n| json!(n))),
        (streamer, "autoToggle", "streamer_auto", "Automatically enable Streamer Mode if OBS or XSplit are running", json!(true), same),
        (streamer, "hidePersonalInformation", "streamer_hide_personal", "Hide my personal information, such as email, connected accounts and notes", json!(true), same),
        (streamer, "hideInstantInvites", "streamer_hide_invites", "Hide invite links to Discord servers", json!(true), same),
        (streamer, "disableSounds", "streamer_no_sounds", "Disable all sound effects", json!(true), same),
        (streamer, "disableNotifications", "streamer_no_notifications", "Disable notifications", json!(true), same),
        ("TTSStore", "speechRate", "tts_rate", "Text-to-Speech Rate", json!(1), |v| v.as_f64().filter(|r| *r > 0.0).map(|r| json!((10.0 * r.ln() / 3f64.ln()).round().clamp(-10.0, 10.0) as i32))),
        // Vesktop's own.
        ("", "minimizeToTray", "minimize_to_tray", "Minimize RustCord to System Tray", json!(true), same),
        ("", "autoStartMinimized", "start_minimized", "Start RustCord minimized", json!(false), same),
        ("", "appBadge", "unread_badge", "Enable Unread Message Badge", json!(true), same),
    ]
}

/// Equal, with 16 and 16.0 the same number.
fn equal(a: &Value, b: &Value) -> bool {
    a == b || matches!((a.as_f64(), b.as_f64()), (Some(a), Some(b)) if (a - b).abs() < 1e-3)
}

fn setting_changes(found: &Found, now: &Now, out: &mut Vec<Change>) -> Result<(), serde_json::Error> {
    let prefs = serde_json::to_value(now.prefs)?;
    let words = |key: &str, v: &Value| match (key, v) {
        (_, Value::Bool(b)) => switch(*b),
        ("role_colors", v) => crate::i18n::tr(["Show role colours in names", "Show role colours next to names", "Don't show role colours"][v.as_u64().unwrap_or(0).min(2) as usize]).to_string(),
        ("tts_notifications", v) => crate::i18n::tr(["Never", "Only for currently selected channel", "For all channels"][v.as_u64().unwrap_or(0).min(2) as usize]).to_string(),
        ("saturation", v) => format!("{:.0}%", v.as_f64().unwrap_or(1.0) * 100.0),
        ("toast_seconds", v) => crate::i18n::trf("{n} seconds", &[("n", v)]),
        ("chat_font_size" | "group_spacing" | "sidebar_width", v) => format!("{:.0}px", v.as_f64().unwrap_or(0.0)),
        (_, v) => v.to_string(),
    };
    let mut add = |key: &'static str, what: &str, value: Value| {
        if !equal(&prefs[key], &value) && !out.iter().any(|c| matches!(c.edit, Edit::Pref(k, _) if k == key)) {
            out.push(Change { group: Group::Settings, what: crate::i18n::tr(what).to_string(), detail: String::new(), now: words(key, &prefs[key]), then: words(key, &value), on: true, edit: Edit::Pref(key, value) });
        }
    };
    let me = now.me.map(|m| m.to_string()).unwrap_or_default();
    for (store, field, key, what, default, read) in fields() {
        let store = match store {
            "" => &found.app,
            // (Kept for each account.)
            "StreamerModeStore" => &found.store(store)[&me],
            s => found.store(s),
        };
        if let Some(value) = store.get(field).filter(|v| !v.is_null() && !equal(v, &default)).and_then(read) {
            add(key, what, value);
        }
    }
    let width = found.store("resizable-sidebar-width-2").as_f64();
    if let Some(w) = width.filter(|w| *w > 0.0).map(|w| (w as f32).clamp(crate::ui::SIDEBAR_MIN, crate::ui::SIDEBAR_MAX).round()) {
        if w != crate::ui::SIDEBAR_DEFAULT {
            add("sidebar_width", "Channel list width", json!(w));
        }
    }
    // The GIF picker's width: "max" (the chat's) or a number.
    let picker = &found.store("UnsyncedUserSettingsStore")["expressionPickerWidth"];
    let wide = if *picker == "max" { Some(PICKER_AS_CHAT) } else { picker.as_f64().map(|w| w as f32).filter(|w| *w > 498.0) };
    let have = now.prefs.picker_size;
    if let Some(w) = wide.filter(|w| have.is_none_or(|h| h[0] != *w)) {
        let size = |w: Option<f32>| match w {
            None => crate::i18n::tr("Default").to_string(),
            Some(w) if w >= PICKER_AS_CHAT => crate::i18n::tr("As Wide as the Chat").to_string(),
            Some(w) => format!("{w:.0}px"),
        };
        out.push(Change {
            group: Group::Settings,
            what: crate::i18n::tr("GIF picker width").to_string(),
            detail: String::new(),
            now: size(have.map(|h| h[0])),
            then: size(Some(w)),
            on: true,
            edit: Edit::Pref("picker_size", json!([w, have.map_or(crate::ui::PICKER_HEIGHT, |h| h[1])])),
        });
    }
    // Sounds switched off one by one, by Discord's names, which are RustCord's.
    let off: Vec<&str> = found.store("notifications")["disabledSounds"].as_array().into_iter().flatten().filter_map(Value::as_str).filter(|s| !now.prefs.muted_cues.iter().any(|m| m == s)).collect();
    if !off.is_empty() {
        let all: Vec<&str> = now.prefs.muted_cues.iter().map(String::as_str).chain(off.iter().copied()).collect();
        let then = crate::i18n::trf("{n} more off", &[("n", &off.len())]);
        out.push(Change { group: Group::Settings, what: crate::i18n::tr("Sounds").to_string(), detail: String::new(), now: String::new(), then, on: true, edit: Edit::Pref("muted_cues", json!(all)) });
    }
    Ok(())
}

fn place_changes(found: &Found, now: &Now, out: &mut Vec<Change>) {
    let mut add = |what: &str, then: String, edit| out.push(Change { group: Group::Places, what: crate::i18n::tr(what).to_string(), detail: String::new(), now: String::new(), then, on: true, edit });
    let id = |v: &Value| v.as_str().and_then(|s| s.parse::<u64>().ok()).filter(|n| *n > 0).map(Id);
    // Where you were in a server RustCord hasn't opened yet.
    let fresh: HashMap<Option<Id>, Id> = by_id(&found.store("SelectedChannelStore")["mostRecentSelectedTextChannelIds"])
        .filter_map(|(guild, channel)| Some((Some(Id(guild)), id(channel)?)))
        .filter(|(guild, _)| guild.is_some_and(|g| g.0 > 0) && !now.last_channel.contains_key(guild))
        .collect();
    if !fresh.is_empty() {
        let then = crate::i18n::trf(if fresh.len() == 1 { "{n} server" } else { "{n} servers" }, &[("n", &fresh.len())]);
        let mut all = now.last_channel.clone();
        all.extend(fresh);
        add("Last open channels", then, Edit::LastChannels(all));
    }
    let mut all = now.searches.to_vec();
    let mut n = 0;
    for (place, list) in by_id(&found.store("SearchStore")["history"]) {
        for words in list.as_array().into_iter().flatten().filter_map(Value::as_str).filter(|w| !w.trim().is_empty()) {
            let at = all.iter().position(|(p, _)| p.0 == place).unwrap_or_else(|| {
                all.push((Id(place), Vec::new()));
                all.len() - 1
            });
            if !all[at].1.iter().any(|w| w == words) {
                all[at].1.push(words.to_string());
                n += 1;
            }
        }
    }
    all.retain(|(_, l)| !l.is_empty());
    if n > 0 {
        add("Searches", crate::i18n::trf("{n} more", &[("n", &n)]), Edit::Searches(all));
    }
}

/// Everything `found` has that RustCord has differently.
pub fn changes(found: &Found, now: &Now) -> Vec<Change> {
    let mut out = Vec::new();
    plugin_changes(found, now, &mut out);
    theme_changes(found, now, &mut out);
    voice_changes(found, now, &mut out);
    if let Err(e) = setting_changes(found, now, &mut out) {
        log::error!("import: RustCord's own settings couldn't be compared: {e}");
    }
    place_changes(found, now, &mut out);
    out.sort_by_key(|c| c.group);
    out
}

/// `settings` with `key` set to `value`, and what was there. An error (a value
/// that isn't one of the field's) changes nothing.
pub fn with_field<T: serde::Serialize + serde::de::DeserializeOwned>(settings: &T, key: &str, value: &Value) -> Result<(T, Value), String> {
    let mut all = serde_json::to_value(settings).map_err(|e| e.to_string())?;
    let field = all.get_mut(key).ok_or_else(|| format!("there is no {key}"))?;
    let before = std::mem::replace(field, value.clone());
    Ok((serde_json::from_value(all).map_err(|e| format!("{key}: {e}"))?, before))
}

#[cfg(test)]
mod tests;
