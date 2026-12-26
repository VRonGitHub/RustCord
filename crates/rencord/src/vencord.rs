//! Vencord's settings, read as RustCord's: which plugins are on, what each is
//! set to, and what RustCord has no plugin for. Used by RustCord's Import page
//! and by the `from_vencord` example.
//!
//! Only names, keys and values of a settings file are compared here; nothing
//! of Vencord itself is used.

use crate::{plugins, PluginConfig, SettingDef, SettingKind, SettingValue};
use serde_json::Value;
use std::collections::BTreeMap;

/// RustCord plugin ← the Vencord plugin it stands in for, where the names differ.
const RENAMED: &[(&str, &str)] = &[("ServerDetails", "ServerInfo"), ("ViewProfilePicture", "ViewIcons")];

/// (RustCord plugin, RustCord key, Vencord key), where the keys differ.
const KEYS: &[(&str, &str, &str)] = &[
    ("NoBlockedMessages", "alsoHideIgnored", "applyToIgnoredUsers"),
    ("SilentTyping", "ignoreChannels", "showTypingIn"),
    ("Translate", "auto_translate", "autoTranslate"),
    ("Translate", "target", "receivedOutput"),
    ("Translate", "source", "receivedInput"),
    ("Translate", "send_target", "sentOutput"),
    ("Translate", "send_source", "sentInput"),
];

/// (RustCord plugin, key, Vencord value, RustCord value) for selects Vencord
/// stores in its own encoding: an enum's index, or ShowTimeoutDuration's
/// "ssalggnikool" for inline.
const VALUES: &[(&str, &str, &str, &str)] = &[
    ("BetterFolders", "showFolderIcon", "0", "Never"),
    ("BetterFolders", "showFolderIcon", "1", "Always"),
    ("BetterFolders", "showFolderIcon", "2", "MoreThanOneFolderExpanded"),
    ("ShowTimeoutDuration", "displayStyle", "ssalggnikool", "inline"),
    ("PinDMs", "pinOrder", "0", "LastMessage"),
    ("PinDMs", "pinOrder", "1", "Custom"),
    ("TypingIndicator", "indicatorMode", "1", "dots"),
    ("TypingIndicator", "indicatorMode", "2", "avatars"),
    ("TypingIndicator", "indicatorMode", "3", "both"),
];

/// (RustCord plugin, RustCord key, Vencord key) for data RustCord keeps as
/// Vencord does, as JSON text under a key its settings page doesn't show.
const DATA: &[(&str, &str, &str)] = &[("PinDMs", "categories", "userBasedCategoryList")];

/// (RustCord plugin, key, value) where RustCord's default isn't what Vencord
/// does, for a plugin that comes from there.
const LIKE_VENCORD: &[(&str, &str, bool)] = &[("Translate", "below", true)];

/// Vencord plugins nobody misses here: its own plumbing, repairs to Discord's
/// web page (RustCord isn't one), and what RustCord does by itself.
const NOT_NEEDED: &[&str] = &[
    // Its own plumbing.
    "BetterSettings", "CrashHandler", "Experiments", "Settings", "SupportHelper",
    // Repairs to the web page.
    "ConcatenatedComponentExtractor", "ConsoleJanitor", "ConsoleShortcuts", "DisableDeepLinks", "FixDiscordCss", "NoTrack", "ReactErrorDecoder", "StartupTimings", "WebContextMenus", "WebScreenShareFixes",
    // Ctrl + T, Ctrl + Tab, Ctrl + 1 to 9 and the rest work without a plugin.
    "WebKeybinds",
    // Music videos are only blocked on Discord's own address.
    "FixYoutubeEmbeds",
];

/// One RustCord plugin as it is in Vencord.
#[derive(Clone, Debug, PartialEq)]
pub struct Plugin {
    pub id: &'static str,
    /// What Vencord calls it.
    pub vencord: &'static str,
    pub enabled: bool,
    pub settings: BTreeMap<String, SettingValue>,
    /// Settings RustCord's plugin has too, but not with Vencord's value: left
    /// as they are.
    pub unfit: Vec<String>,
}

/// A Vencord `settings.json`, as far as RustCord can follow it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Settings {
    pub plugins: Vec<Plugin>,
    /// Plugins switched on in Vencord that RustCord doesn't have, by name.
    pub missing: Vec<String>,
    pub quick_css: bool,
    /// Theme files switched on (names in Vencord's `themes` folder).
    pub themes: Vec<String>,
    /// Links of online themes, switched on by being listed.
    pub theme_links: Vec<String>,
}

fn strings(v: &Value) -> Vec<String> {
    v.as_array().into_iter().flatten().filter_map(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect()
}

/// `value` as `def`'s kind of setting, if it is one RustCord's plugin takes.
fn convert(id: &str, def: &SettingDef, value: &Value) -> Option<SettingValue> {
    let raw = value.as_str().map_or_else(|| value.to_string(), String::from);
    let renamed = VALUES.iter().find(|(p, k, from, _)| *p == id && *k == def.key && *from == raw).map(|(_, _, _, to)| *to);
    let text = renamed.or_else(|| value.as_str());
    match &def.kind {
        SettingKind::Bool { .. } => value.as_bool().map(SettingValue::Bool),
        SettingKind::Number { min, max, .. } => value.as_f64().filter(|n| n >= min && n <= max).map(SettingValue::Number),
        SettingKind::Text { .. } => text.map(|t| SettingValue::Text(t.to_string())),
        SettingKind::Select { options, .. } => text.filter(|t| options.iter().any(|(o, _)| o == t)).map(|t| SettingValue::Text(t.to_string())),
        // (Clicked, not kept.)
        SettingKind::Button => None,
    }
}

/// Read a Vencord settings file. An error says what is wrong with it; a file
/// without a single plugin RustCord knows is one, so that an empty or strange
/// file is never taken for "everything off".
pub fn read(json: &str) -> Result<Settings, String> {
    let file: Value = serde_json::from_str(json).map_err(|e| format!("it isn't a settings file ({e})"))?;
    let theirs = file["plugins"].as_object().ok_or("it has no list of plugins")?;
    let mut out = Settings {
        quick_css: file["useQuickCss"].as_bool().unwrap_or(false),
        themes: strings(&file["enabledThemes"]),
        theme_links: strings(&file["enabledThemeLinks"]),
        ..Default::default()
    };
    if out.theme_links.is_empty() && file.get("enabledThemeLinks").is_none() {
        out.theme_links = strings(&file["themeLinks"]);
    }
    for plugin in plugins::builtin() {
        let id = plugin.meta().id;
        let vencord = RENAMED.iter().find(|(r, _)| *r == id).map_or(id, |(_, v)| *v);
        let Some(theirs) = theirs.get(vencord).and_then(Value::as_object) else { continue };
        let Some(enabled) = theirs.get("enabled").and_then(Value::as_bool) else { continue };
        let mut found = Plugin { id, vencord, enabled, settings: BTreeMap::new(), unfit: Vec::new() };
        for def in plugin.settings() {
            let key = KEYS.iter().find(|(p, r, _)| *p == id && *r == def.key).map_or(def.key, |(_, _, v)| *v);
            let Some(value) = theirs.get(key).filter(|v| !v.is_null()) else { continue };
            match convert(id, &def, value) {
                Some(v) => {
                    found.settings.insert(def.key.to_string(), v);
                }
                None => found.unfit.push(key.to_string()),
            }
        }
        for (_, key, theirs_key) in DATA.iter().filter(|(p, _, _)| *p == id) {
            match theirs.get(*theirs_key) {
                Some(v @ Value::Object(map)) if !map.is_empty() => {
                    found.settings.insert(key.to_string(), SettingValue::Text(v.to_string()));
                }
                Some(Value::Object(_) | Value::Null) | None => {}
                Some(_) => found.unfit.push(theirs_key.to_string()),
            }
        }
        for (_, key, value) in LIKE_VENCORD.iter().filter(|(p, _, _)| *p == id) {
            found.settings.entry(key.to_string()).or_insert(SettingValue::Bool(*value));
        }
        out.plugins.push(found);
    }
    if out.plugins.is_empty() {
        return Err("none of its plugins are ones RustCord knows".into());
    }
    out.missing = theirs
        .iter()
        .filter(|(name, v)| v["enabled"] == true && !NOT_NEEDED.contains(&name.as_str()) && !name.ends_with("API") && !out.plugins.iter().any(|p| p.vencord == name.as_str()))
        .map(|(name, _)| name.clone())
        .collect();
    out.missing.sort_by_key(|n| n.to_lowercase());
    Ok(out)
}

impl Settings {
    /// The plugins as RustCord's own file keeps them.
    pub fn config(&self) -> BTreeMap<String, PluginConfig> {
        self.plugins.iter().map(|p| (p.id.to_string(), PluginConfig { enabled: p.enabled, settings: p.settings.clone(), state: None })).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn plugin(read: &Settings, id: &str) -> Plugin {
        read.plugins.iter().find(|p| p.id == id).unwrap_or_else(|| panic!("{id} wasn't read")).clone()
    }

    #[test]
    fn plugins_come_over_with_their_settings() {
        let file = json!({ "plugins": {
            "MemberCount": { "enabled": false },
            "ShowTimeoutDuration": { "enabled": true, "displayStyle": "ssalggnikool" },
            "ServerInfo": { "enabled": true },
            "PinDMs": { "enabled": true, "pinOrder": 1, "userBasedCategoryList": { "1": [{ "id": "a" }] } },
            "NoBlockedMessages": { "enabled": true, "applyToIgnoredUsers": false },
            "TypingIndicator": { "enabled": true, "indicatorMode": 3 },
            "WebKeybinds": { "enabled": true },
            "FixYoutubeEmbeds": { "enabled": true },
        }});
        let read = read(&file.to_string()).unwrap();
        assert!(!plugin(&read, "MemberCount").enabled);
        assert_eq!(plugin(&read, "ShowTimeoutDuration").settings["displayStyle"], SettingValue::Text("inline".into()), "Vencord's own word for it");
        assert_eq!(plugin(&read, "ServerDetails").vencord, "ServerInfo", "another name here");
        let pins = plugin(&read, "PinDMs");
        assert_eq!(pins.settings["pinOrder"], SettingValue::Text("Custom".into()));
        assert_eq!(pins.settings["categories"], SettingValue::Text(r#"{"1":[{"id":"a"}]}"#.into()));
        assert_eq!(plugin(&read, "NoBlockedMessages").settings["alsoHideIgnored"], SettingValue::Bool(false), "another key here");
        assert_eq!(plugin(&read, "TypingIndicator").settings["indicatorMode"], SettingValue::Text("both".into()));
        assert!(read.missing.is_empty(), "{:?}", read.missing);
    }

    #[test]
    fn what_doesnt_fit_is_named_and_left_alone() {
        let file = json!({ "plugins": {
            "ShowTimeoutDuration": { "enabled": true, "displayStyle": "sideways" },
            "PinDMs": { "enabled": true, "userBasedCategoryList": "not a list", "pinOrder": null },
            "NoSuchPlugin": { "enabled": true }, "AlsoUnknown": { "enabled": false },
            "BadgeAPI": { "enabled": true }, "NoTrack": { "enabled": true },
        }});
        let read = read(&file.to_string()).unwrap();
        let timeout = plugin(&read, "ShowTimeoutDuration");
        assert_eq!((timeout.unfit.as_slice(), timeout.settings.is_empty()), (["displayStyle".to_string()].as_slice(), true));
        assert_eq!(plugin(&read, "PinDMs").unfit, ["userBasedCategoryList"], "pinned chats are never replaced by something else");
        assert_eq!(read.missing, ["NoSuchPlugin"], "only what's on, and not Vencord's own plumbing");
    }

    #[test]
    fn an_empty_or_strange_file_is_an_error_not_everything_off() {
        for file in ["", "{}", "[]", "null", r#"{"plugins":{}}"#, r#"{"plugins":[]}"#, r#"{"plugins":{"MemberCount":{}}}"#, r#"{"plugins":{"Nope":{"enabled":true}}}"#] {
            assert!(read(file).is_err(), "{file:?}");
        }
    }

    #[test]
    fn themes_that_are_on() {
        let on = |v: Value| {
            let mut file = json!({ "plugins": { "MemberCount": { "enabled": true } } });
            file.as_object_mut().unwrap().extend(v.as_object().unwrap().clone());
            let r = read(&file.to_string()).unwrap();
            (r.quick_css, r.themes, r.theme_links)
        };
        assert_eq!(on(json!({})), (false, vec![], vec![]));
        assert_eq!(on(json!({ "useQuickCss": true, "enabledThemes": ["a.css"], "themeLinks": ["https://x/y.css", " "] })), (true, vec!["a.css".into()], vec!["https://x/y.css".into()]));
        assert_eq!(on(json!({ "themeLinks": ["https://x/off.css"], "enabledThemeLinks": [] })).2, Vec::<String>::new(), "listed, but switched off");
    }

    /// Every name in the tables is one of RustCord's plugins and settings.
    #[test]
    fn the_tables_name_real_plugins() {
        let all = plugins::builtin();
        let has = |id: &str, key: &str| all.iter().find(|p| p.meta().id == id).is_some_and(|p| p.settings().iter().any(|d| d.key == key));
        for (id, _) in RENAMED {
            assert!(all.iter().any(|p| p.meta().id == *id), "{id}");
        }
        for (id, key, _) in KEYS {
            assert!(has(id, key), "{id}.{key}");
        }
        for (id, key, _, to) in VALUES {
            let def = all.iter().find(|p| p.meta().id == *id).unwrap().settings().into_iter().find(|d| d.key == *key).unwrap();
            assert!(matches!(&def.kind, SettingKind::Select { options, .. } if options.iter().any(|(o, _)| o == to)), "{id}.{key} = {to}");
        }
        for (id, key, _) in LIKE_VENCORD {
            assert!(has(id, key), "{id}.{key}");
        }
    }
}
