//! Bringing plugins over from Vencord and the clients built on it. Their settings file, or a
//! backup made there, says which plugins are on: the ones RustCord has too can be switched on
//! with the same settings. Nothing is ever written there.

use crate::plugins::{custom_rpc, mcp_server, pin_dms, translate};
use crate::profiles::{allowed, fits};
use crate::{Entry, Rencord, SettingDef, SettingKind, SettingValue};
use discord::model::Id;
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Vencord and the clients built on it, each with its folder where programs keep their settings.
const CLIENTS: [(&str, &str); 4] = [("Vencord", "Vencord"), ("Vesktop", "vesktop"), ("Equicord", "Equicord"), ("Equibop", "equibop")];
/// Those in a Flatpak (Linux), each with its folder in the home folder.
const FLATPAKS: [(&str, &str); 3] = [
    ("Vencord", ".var/app/com.discordapp.Discord/config/Vencord"),
    ("Vesktop", ".var/app/dev.vencord.Vesktop/config/vesktop"),
    ("Equibop", ".var/app/io.github.equicord.equibop/config/equibop"),
];

/// Where their settings files would be: `config` is the folder programs keep theirs in, `home`
/// the one Flatpaks are looked for in.
pub fn places(config: &Path, home: Option<&Path>) -> Vec<(&'static str, PathBuf)> {
    let file = |folder: PathBuf| folder.join("settings").join("settings.json");
    let usual = CLIENTS.iter().map(|(name, folder)| (*name, file(config.join(folder))));
    let flatpaks = FLATPAKS.iter().filter_map(|(name, folder)| Some((*name, file(home?.join(folder)))));
    usual.chain(flatpaks).collect()
}

/// The plugins in one of their settings files, or in a backup, which holds that file one level down.
pub(crate) fn plugins(mut file: Value) -> Option<Map<String, Value>> {
    let inner = file.get_mut("settings").filter(|s| s.get("plugins").is_some()).map(Value::take);
    match inner.unwrap_or(file).get_mut("plugins")?.take() {
        Value::Object(plugins) => Some(plugins),
        _ => None,
    }
}

/// The plugins somebody has there, with their settings.
pub struct Theirs(Map<String, Value>);

impl Theirs {
    pub fn read(json: &str) -> Option<Self> {
        plugins(serde_json::from_str(json).ok()?).map(Self)
    }

    fn on(&self) -> impl Iterator<Item = (&str, &Map<String, Value>)> {
        self.0.iter().filter_map(|(name, p)| Some((name.as_str(), p.as_object()?))).filter(|(_, p)| p.get("enabled") == Some(&Value::Bool(true)))
    }
}

/// What a plugin is switched on with.
pub type Settings = BTreeMap<String, SettingValue>;

/// What they have there, seen from here. Plugins of RustCord's by their place in [`Rencord::entries`].
#[derive(Debug, Default)]
pub struct Found {
    /// On there and off here, with the settings to take over.
    pub new: Vec<(usize, Settings)>,
    /// On in both: these stay as they are here.
    pub on: Vec<usize>,
    /// On there, and RustCord has none like it: their names.
    pub missing: Vec<String>,
}

/// Plugins with another name here.
const ALIKE: [(&str, &str); 2] = [("ServerInfo", "ServerDetails"), ("ViewIcons", "ViewProfilePicture")];

/// Settings with another name: the plugin, RustCord's name and theirs.
const RENAMED: [(&str, &str, &str); 10] = [
    ("ImageZoom", "nearest", "nearestNeighbour"),
    ("ImageZoom", "remember", "saveZoomValues"),
    ("NewGuildSettings", "channels", "showAllChannels"),
    ("NewGuildSettings", "level", "messages"),
    ("NewGuildSettings", "mute", "guild"),
    ("NewGuildSettings", "roles", "role"),
    ("NoBlockedMessages", "alsoHideIgnored", "applyToIgnoredUsers"),
    ("SilentTyping", "ignoreChannels", "showTypingIn"),
    ("Translate", translate::AUTO_TRANSLATE, "autoTranslate"),
    ("VolumeBooster", "highestVolume", "multiplier"),
];

/// Choices kept in other words: the plugin, RustCord's name for the setting, their value and RustCord's.
const CHOICES: [(&str, &str, &str, &str); 32] = [
    ("AnonymiseFileNames", "method", "0", "random"),
    ("AnonymiseFileNames", "method", "1", "consistent"),
    ("AnonymiseFileNames", "method", "2", "timestamp"),
    ("BetterFolders", "showFolderIcon", "0", "Never"),
    ("BetterFolders", "showFolderIcon", "1", "Always"),
    ("BetterFolders", "showFolderIcon", "2", "MoreThanOneFolderExpanded"),
    ("CustomRPC", "timestampMode", "0", "none"),
    ("CustomRPC", "timestampMode", "1", "now"),
    ("CustomRPC", "timestampMode", "2", "time"),
    ("CustomRPC", "timestampMode", "3", "custom"),
    ("CustomRPC", "type", "0", "playing"),
    ("CustomRPC", "type", "1", "streaming"),
    ("CustomRPC", "type", "2", "listening"),
    ("CustomRPC", "type", "3", "watching"),
    ("CustomRPC", "type", "5", "competing"),
    ("NewGuildSettings", "level", "3", "default"),
    ("PinDMs", "pinOrder", "0", "LastMessage"),
    ("PinDMs", "pinOrder", "1", "Custom"),
    ("ServerListIndicators", "mode", "1", "servers"),
    ("ServerListIndicators", "mode", "2", "friends"),
    ("ServerListIndicators", "mode", "3", "both"),
    ("ShowMeYourName", "mode", "nick", "nick-user"),
    ("ShowTimeoutDuration", "displayStyle", "ssalggnikool", "inline"),
    // (How many times louder than Discord's 200%.)
    ("VolumeBooster", "highestVolume", "1", "300"),
    ("VolumeBooster", "highestVolume", "1.5", "300"),
    ("VolumeBooster", "highestVolume", "2", "400"),
    ("VolumeBooster", "highestVolume", "2.5", "500"),
    ("VolumeBooster", "highestVolume", "3", "500"),
    ("VolumeBooster", "highestVolume", "3.5", "500"),
    ("VolumeBooster", "highestVolume", "4", "500"),
    ("VolumeBooster", "highestVolume", "4.5", "500"),
    ("VolumeBooster", "highestVolume", "5", "500"),
];

/// Plugins that only mean something in Discord's web page, so nobody misses them here.
fn only_there(name: &str) -> bool {
    const NAMES: [&str; 18] = [
        "BetterSettings",
        "BlockPhoenix",
        "ConcatenatedComponentExtractor",
        "CrashHandler",
        "DevCompanion",
        "DisableDeepLinks",
        "F8Break",
        "FixCodeblockGap",
        "FixDiscordCss",
        "NoDevtoolsWarning",
        "NoTrack",
        "ReactErrorDecoder",
        "Settings",
        "StartupTimings",
        "SupportHelper",
        "ThemeAttributes",
        "VencordToolbox",
        "VesktopPatches",
    ];
    name.ends_with("API") || name.starts_with("Web") || name.starts_with("Console") || NAMES.contains(&name)
}

/// Their value as one for `def`, if there is such a thing. (Whether it fits is checked after this.)
fn converted(plugin: &str, def: &SettingDef, theirs: &Value) -> Option<SettingValue> {
    let text = match theirs {
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => s.clone(),
        _ => return None,
    };
    let narrator = plugin == "VcNarrator";
    Some(match &def.kind {
        SettingKind::Bool { .. } => SettingValue::Bool(theirs.as_bool()?),
        SettingKind::Number { min, max, .. } => {
            // (The narrator's volume goes up to 1 there.)
            let whole = if narrator { 100.0 } else { 1.0 };
            SettingValue::Number((text.parse::<f64>().ok()? * whole).clamp(*min, *max))
        }
        SettingKind::Select { .. } => {
            let here = CHOICES.iter().find(|(p, key, there, _)| *p == plugin && *key == def.key && *there == text);
            SettingValue::Text(here.map_or(text, |(.., here)| (*here).to_owned()))
        }
        SettingKind::Text { .. } if narrator => {
            let said = ["{{USER}}", "{{DISPLAY_NAME}}", "{{NICKNAME}}"].iter().fold(text, |said, name| said.replace(name, "{user}"));
            // (It can't say the channel's name here.)
            (!said.contains("{{")).then_some(SettingValue::Text(said))?
        }
        SettingKind::Text { .. } => SettingValue::Text(text),
        SettingKind::Button => return None,
    })
}

/// TextReplace's rules, one on each line here. Left out are the ones that can't be written so, or
/// would replace more than there: with spaces at an end, a condition or a line break.
fn text_rules(theirs: &Map<String, Value>) -> Option<String> {
    let line = |rule: &Value| {
        let text = |key| rule.get(key).and_then(Value::as_str).unwrap_or_default();
        let (find, replace) = (text("find"), text("replace"));
        let whole = |s: &str| s.trim() == s && !s.contains(['\n', '\r']);
        let fits = !find.is_empty() && !find.contains("=>") && !find.starts_with("//") && whole(find) && whole(replace) && !replace.contains(r"\n") && text("onlyIfIncludes").is_empty();
        fits.then(|| format!("{find} => {replace}"))
    };
    let lines: Vec<String> = theirs.get("stringRules")?.as_array()?.iter().filter_map(line).collect();
    (!lines.is_empty()).then(|| lines.join("\n"))
}

/// Their settings for a plugin of RustCord's. `own`: the file is from this computer. Out of one
/// somebody picked come no keys and no texts, as with plugin profiles: it may be anybody's.
fn taken(e: &Entry, theirs: &Map<String, Value>, me: Option<Id>, own: bool) -> Settings {
    let id = e.meta.id;
    // (CustomRPC has several profiles there: the one in use.)
    let profile = (id == custom_rpc::ID).then(|| theirs.get("profiles")?.as_array()).flatten().and_then(|all| {
        let used = theirs.get("selectedProfileId").and_then(|used| all.iter().find(|p| p.get("id") == Some(used)));
        used.or(all.first())
    });
    let mut settings: Settings = e
        .settings
        .defs()
        .iter()
        .filter_map(|def| {
            let key = RENAMED.iter().find(|(p, ours, _)| *p == id && *ours == def.key).map_or(def.key, |(.., theirs)| theirs);
            let value = profile.and_then(|p| p.get(key)).or_else(|| theirs.get(key))?;
            let value = converted(id, def, value)?;
            let may = if own { fits(def, &value, false) } else { allowed(def, &value, true) };
            may.then(|| (def.key.to_owned(), value))
        })
        .collect();
    if !own {
        return settings;
    }
    if id == "TextReplace" {
        settings.extend(text_rules(theirs).map(|rules| ("rules".to_owned(), SettingValue::Text(rules))));
    }
    if id == pin_dms::ID {
        settings.extend(me.and_then(|me| Some(pin_dms::stored(me, &pin_dms::vencords(theirs, me)?))));
    }
    settings
}

impl Rencord {
    /// What `theirs` would bring over. `own`: it's from this computer, not from a file somebody picked.
    pub fn from_vencord(&self, theirs: &Theirs, own: bool) -> Found {
        let mut found = Found::default();
        for (name, settings) in theirs.on() {
            let same = |e: &Entry| e.meta.id != mcp_server::ID && (e.meta.vencord_equivalent == Some(name) || ALIKE.contains(&(name, e.meta.id)));
            match self.entries.iter().position(same) {
                Some(i) if self.entries[i].on() => found.on.push(i),
                Some(i) => found.new.push((i, taken(&self.entries[i], settings, self.me, own))),
                None if only_there(name) => {}
                None => found.missing.push(name.to_owned()),
            }
        }
        found.new.sort_by_key(|(i, _)| self.entries[*i].title.to_lowercase());
        found.on.sort_by_key(|i| self.entries[*i].title.to_lowercase());
        found.missing.sort_by_key(|name| name.to_lowercase());
        found
    }

    /// Switch plugins on with these settings, saved as one change.
    pub fn switch_on(&mut self, picked: Vec<(usize, Settings)>) {
        for (i, settings) in picked {
            if let Some(e) = self.entries.get_mut(i) {
                e.put(self.me, self.paused, true, settings);
            }
        }
        self.save();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(r: &Rencord, plugins: &str, own: bool) -> Found {
        r.from_vencord(&Theirs::read(&format!(r#"{{"plugins": {plugins}}}"#)).unwrap(), own)
    }

    fn text(s: &str) -> SettingValue {
        SettingValue::Text(s.into())
    }

    /// The settings `theirs` gives the plugin it names.
    fn settings(theirs: &str, own: bool) -> Settings {
        let mut r = Rencord::load(None);
        r.set_me(Some(Id(7)));
        let mut new = found(&r, theirs, own).new;
        assert_eq!(new.len(), 1, "{theirs}");
        new.remove(0).1
    }

    #[test]
    fn a_plugin_that_is_on_there_goes_on_here() {
        let mut r = Rencord::load(None);
        let at = |r: &Rencord, id: &str| r.entries().iter().position(|e| e.meta.id == id).unwrap();
        r.set_enabled(at(&r, "CallTimer"), true);
        let theirs = r#"{"CallTimer": {"enabled": true, "format": "human"}, "MemberCount": {"enabled": true, "toolTip": false},
            "ServerInfo": {"enabled": true}, "Unindent": {"enabled": false}, "ShowConnections": {"enabled": true}, "PetPet": {"enabled": 1},
            "CommandsAPI": {"enabled": true}, "NoTrack": {"enabled": true}, "WebKeybinds": {"enabled": true}, "McpServer": {"enabled": true}}"#;
        let found = found(&r, theirs, true);
        assert_eq!(found.new.iter().map(|(i, _)| *i).collect::<Vec<_>>(), [at(&r, "MemberCount"), at(&r, "ServerDetails")]);
        assert_eq!(found.on, [at(&r, "CallTimer")]);
        assert_eq!(found.missing, ["McpServer", "ShowConnections"]);
        let count = at(&r, "MemberCount");
        r.switch_on(found.new);
        assert!(r.entries()[count].enabled && !r.entries()[count].settings.bool("toolTip"));
        assert_eq!(r.entries()[at(&r, "CallTimer")].settings.text("format"), "stopwatch");
        assert!(!r.entries()[at(&r, mcp_server::ID)].on());
    }

    #[test]
    fn a_backup_is_read_like_the_file() {
        let plugins = r#""plugins": {"Unindent": {"enabled": true}}"#;
        for file in [format!("{{{plugins}}}"), format!(r#"{{"settings": {{{plugins}}}, "quickCss": ""}}"#)] {
            assert_eq!(Theirs::read(&file).unwrap().on().count(), 1);
        }
        for other in ["", "[]", "{}", r#"{"plugins": []}"#, r#"{"settings": {}}"#, r#"{"settings": 1, "plugins": 2}"#] {
            assert!(Theirs::read(other).is_none(), "{other}");
        }
    }

    #[test]
    fn settings_with_other_names_and_values_mean_the_same() {
        let number = SettingValue::Number;
        let zoom = settings(r#"{"ImageZoom": {"enabled": true, "zoom": 40, "size": 300.5, "nearestNeighbour": true, "saveZoomValues": true, "invertScroll": true}}"#, true);
        assert_eq!(zoom["zoom"], number(16.0));
        assert_eq!((&zoom["size"], &zoom["nearest"], &zoom["remember"]), (&number(300.5), &SettingValue::Bool(true), &SettingValue::Bool(true)));
        for (theirs, key, here) in [
            (r#"{"AnonymiseFileNames": {"enabled": true, "method": 2}}"#, "method", "timestamp"),
            (r#"{"BetterFolders": {"enabled": true, "showFolderIcon": 2}}"#, "showFolderIcon", "MoreThanOneFolderExpanded"),
            (r#"{"FakeNitro": {"enabled": true, "emojiSize": 96}}"#, "emojiSize", "96"),
            (r#"{"NewGuildSettings": {"enabled": true, "messages": 3}}"#, "level", "default"),
            (r#"{"NewGuildSettings": {"enabled": true, "messages": "1"}}"#, "level", "1"),
            (r#"{"ServerListIndicators": {"enabled": true, "mode": 3}}"#, "mode", "both"),
            (r#"{"ShowTimeoutDuration": {"enabled": true, "displayStyle": "ssalggnikool"}}"#, "displayStyle", "inline"),
            (r#"{"SilentTyping": {"enabled": true, "showTypingIn": "1,2"}}"#, "ignoreChannels", "1,2"),
            (r#"{"USRBG": {"enabled": true, "nitroFirst": false}}"#, "nitroFirst", "false"),
            (r#"{"VolumeBooster": {"enabled": true, "multiplier": 2.5}}"#, "highestVolume", "500"),
        ] {
            assert_eq!(settings(theirs, true).get(key), Some(&text(here)), "{theirs}");
        }
        let narrator = settings(r#"{"VcNarrator": {"enabled": true, "volume": 0.5, "joinMessage": "{{DISPLAY_NAME}} is here", "leaveMessage": "{{USER}} left {{CHANNEL}}"}}"#, true);
        assert_eq!((&narrator["volume"], &narrator["joinMessage"]), (&number(50.0), &text("{user} is here")));
        assert!(!narrator.contains_key("leaveMessage"));
    }

    /// What doesn't fit keeps RustCord's own value.
    #[test]
    fn strange_values_are_left_out() {
        let odd = settings(r#"{"BetterFolders": {"enabled": true, "showFolderIcon": 9, "sidebar": "yes", "keepIcons": null, "forceOpen": [true]}}"#, true);
        assert!(odd.is_empty(), "{odd:?}");
        assert!(settings(r#"{"CustomIdle": {"enabled": true, "idleTimeout": "soon"}}"#, true).is_empty());
    }

    #[test]
    fn text_rules_come_over_when_they_mean_the_same() {
        let rules = r#"{"TextReplace": {"enabled": true, "stringRules": [{"find": "teh", "replace": "the", "onlyIfIncludes": ""}, {"find": " u ", "replace": " you "},
            {"find": "a", "replace": "b", "onlyIfIncludes": "c"}, {"find": "brb", "replace": "one\\ntwo"}, {"find": "", "replace": ""}, {"find": "x => y", "replace": "z"}, {"find": "gg", "replace": ""}]}}"#;
        assert_eq!(settings(rules, true).get("rules"), Some(&text("teh => the\ngg => ")));
        assert!(settings(rules, false).is_empty());
    }

    #[test]
    fn groups_and_the_profile_in_use_come_over() {
        let groups = r#"{"PinDMs": {"enabled": true, "pinOrder": 1, "userBasedCategoryList": {"7": [{"id": "a", "name": "Friends", "color": 1, "channels": ["5"]}], "8": []}}}"#;
        let pinned = settings(groups, true);
        assert_eq!((pinned.len(), &pinned["pinOrder"]), (2, &text("Custom")));
        assert!(matches!(&pinned["groups:7"], SettingValue::Text(s) if s.contains("Friends")));
        // (Somebody else's groups are none of this account's.)
        assert_eq!(settings(&groups.replace("\"7\"", "\"9\""), true).len(), 1);
        let rpc = r#"{"CustomRPC": {"enabled": true, "enablePresence": false, "selectedProfileId": "b", "profiles": [{"id": "a", "appName": "One"}, {"id": "b", "appName": "Two", "type": 2, "startTime": 1700000000000}]}}"#;
        let two = settings(rpc, true);
        assert_eq!((&two["appName"], &two["type"], &two["startTime"]), (&text("Two"), &text("listening"), &text("1700000000000")));
        assert_eq!(two["enablePresence"], SettingValue::Bool(false));
        assert_eq!(settings(&rpc.replace("\"b\", \"profiles\"", "\"c\", \"profiles\""), true)["appName"], text("One"));
    }

    /// A file somebody sends brings no keys and no texts.
    #[test]
    fn a_picked_file_brings_no_keys_and_no_texts() {
        let music = r#"{"MusicRichPresence": {"enabled": true, "apiKey": "k", "username": "me", "instanceAPIBaseUrl": "https://a.b", "shareUsername": true, "nameFormat": "song"}}"#;
        let (own, picked) = (settings(music, true), settings(music, false));
        assert_eq!((&own["apiKey"], &own["username"]), (&text("k"), &text("me")));
        assert_eq!(picked.keys().collect::<Vec<_>>(), ["nameFormat", "shareUsername"]);
    }

    /// Every entry of the tables names a plugin, a setting and a choice there is.
    #[test]
    fn the_tables_name_settings_there_are() {
        let r = Rencord::load(None);
        let def = |plugin: &str, key: &str| {
            let e = r.entries().iter().find(|e| e.meta.id == plugin).expect(plugin);
            assert_eq!(e.meta.vencord_equivalent, Some(plugin));
            e.settings.defs().iter().find(|d| d.key == key).unwrap_or_else(|| panic!("{plugin}: {key}")).clone()
        };
        for (plugin, key, theirs) in RENAMED {
            assert_ne!(def(plugin, key).key, theirs);
        }
        for (plugin, key, _, here) in CHOICES {
            assert!(fits(&def(plugin, key), &text(here), false), "{plugin}: {key} = {here}");
        }
        for (_, here) in ALIKE {
            assert!(r.entries().iter().any(|e| e.meta.id == here && e.meta.vencord_equivalent.is_none()), "{here}");
        }
    }

    #[test]
    fn the_files_are_where_each_client_keeps_them() {
        let all = places(Path::new("c"), Some(Path::new("h")));
        assert_eq!(all.len(), CLIENTS.len() + FLATPAKS.len());
        assert_eq!(all[1], ("Vesktop", Path::new("c").join("vesktop").join("settings").join("settings.json")));
        assert_eq!(places(Path::new("c"), None).len(), CLIENTS.len());
    }
}
