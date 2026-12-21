//! Turns a Vencord `settings.json` into a `rencord.json`: every RustCord plugin
//! Vencord also has (same name, or a near equivalent below) switched on or off
//! as it is there, with each setting whose key, type and value RustCord's
//! plugin also takes. The result goes to stdout, a report to stderr.
//!
//! ```sh
//! cargo run -p rencord --example from_vencord -- ~/.config/vesktop/settings/settings.json \
//!     ~/.config/vesktop/settings/quickCss.css > rencord.preview.json
//! ```

use rencord::{plugins, SettingKind};
use serde_json::{json, Map, Value};
use std::process::ExitCode;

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
];

/// (RustCord plugin, RustCord key, Vencord key) for data RustCord keeps as
/// Vencord does, as JSON text under a key its settings page doesn't show.
const DATA: &[(&str, &str, &str)] = &[("PinDMs", "categories", "userBasedCategoryList")];

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(settings_path) = args.first() else {
        eprintln!("usage: from_vencord <vencord settings.json> [quickCss.css]");
        return ExitCode::from(2);
    };
    let vencord: Value = match std::fs::read_to_string(settings_path).map_err(|e| e.to_string()).and_then(|s| serde_json::from_str(&s).map_err(|e| e.to_string())) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("couldn't read {settings_path}: {e}");
            return ExitCode::FAILURE;
        }
    };
    let quick_css = match args.get(1) {
        Some(p) if vencord["useQuickCss"].as_bool().unwrap_or(false) => match std::fs::read_to_string(p) {
            Ok(css) => css,
            Err(e) => {
                eprintln!("couldn't read {p}: {e}");
                return ExitCode::FAILURE;
            }
        },
        _ => String::new(),
    };
    let Some(vplugins) = vencord["plugins"].as_object() else {
        eprintln!("expected a Vencord settings file with a plugins object");
        return ExitCode::FAILURE;
    };

    let mut out = Map::new();
    let mut used = std::collections::HashSet::new();
    for plugin in plugins::builtin() {
        let meta = plugin.meta();
        let vname = RENAMED.iter().find(|(r, _)| *r == meta.id).map_or(meta.id, |(_, v)| *v);
        let Some(vp) = vplugins.get(vname).and_then(Value::as_object) else { continue };
        used.insert(vname);
        let Some(enabled) = vp.get("enabled").and_then(Value::as_bool) else {
            eprintln!("{vname}: no on/off state, skipped");
            continue;
        };
        let mut settings = Map::new();
        for def in plugin.settings() {
            let vkey = KEYS.iter().find(|(p, r, _)| *p == meta.id && *r == def.key).map_or(def.key, |(_, _, v)| *v);
            let Some(v) = vp.get(vkey) else { continue };
            let raw = v.as_str().map_or_else(|| v.to_string(), String::from);
            let mapped = VALUES.iter().find(|(p, k, from, _)| *p == meta.id && *k == def.key && *from == raw).map(|(_, _, _, to)| Value::from(*to));
            let v = mapped.as_ref().unwrap_or(v);
            let converted = match &def.kind {
                SettingKind::Bool { .. } => v.as_bool().map(Value::from),
                SettingKind::Number { min, max, .. } => v.as_f64().filter(|n| n >= min && n <= max).map(Value::from),
                SettingKind::Text { .. } => v.as_str().map(Value::from),
                SettingKind::Select { options, .. } => v.as_str().filter(|s| options.iter().any(|(o, _)| o == s)).map(Value::from),
            };
            match converted {
                Some(c) => {
                    settings.insert(def.key.to_string(), c);
                }
                None => eprintln!("  {}: setting {vkey} doesn't fit RustCord's {}; left at its default", meta.id, def.key),
            }
        }
        for (_, key, vkey) in DATA.iter().filter(|(p, _, _)| *p == meta.id) {
            match vp.get(*vkey) {
                Some(v @ Value::Object(_)) => {
                    settings.insert(key.to_string(), Value::from(v.to_string()));
                }
                Some(_) => {
                    eprintln!("{}: {vkey} isn't an object; refusing to discard saved data", meta.id);
                    return ExitCode::FAILURE;
                }
                None => {}
            }
        }
        if meta.id == "Translate" && !settings.contains_key("below") {
            settings.insert("below".to_string(), Value::Bool(true));
        }
        let note = if vname != meta.id { format!(" (Vencord's {vname})") } else { String::new() };
        eprintln!("{} {}{note}: {} setting(s)", if enabled { "on " } else { "off" }, meta.id, settings.len());
        out.insert(meta.id.to_string(), json!({ "enabled": enabled, "settings": settings }));
    }

    if out.is_empty() {
        eprintln!("no compatible plugin settings found");
        return ExitCode::FAILURE;
    }
    let mut missing: Vec<&String> = vplugins
        .iter()
        .filter(|(name, v)| v["enabled"].as_bool() == Some(true) && !used.contains(name.as_str()))
        .map(|(name, _)| name)
        .collect();
    missing.sort();
    eprintln!("on in Vencord, not in RustCord ({}): {}", missing.len(), missing.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", "));

    let config = json!({ "plugins": out, "theme": { "source": null, "quick_css": quick_css, "base": "" } });
    // RustCord starts from defaults if rencord.json doesn't parse as its own
    // types, so check that it does.
    let parsed = serde_json::from_value::<std::collections::BTreeMap<String, rencord::PluginConfig>>(config["plugins"].clone())
        .map_err(|e| format!("plugins: {e}"))
        .and_then(|p| serde_json::from_value::<rencord::ThemeConfig>(config["theme"].clone()).map(|_| p).map_err(|e| format!("theme: {e}")));
    match parsed {
        Ok(p) if p.len() == out.len() => {}
        Ok(p) => {
            eprintln!("the config read back has {} plugins instead of {}", p.len(), out.len());
            return ExitCode::FAILURE;
        }
        Err(e) => {
            eprintln!("RustCord couldn't read the config this made ({e})");
            return ExitCode::FAILURE;
        }
    }
    match serde_json::to_string_pretty(&config) {
        Ok(s) => {
            println!("{s}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("couldn't write the config: {e}");
            ExitCode::FAILURE
        }
    }
}
