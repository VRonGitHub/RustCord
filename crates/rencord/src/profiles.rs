//! A profile contains only declared preferences, never plugin state, button
//! presses or private data such as DM groups. Files use a stricter allow-list:
//! arbitrary text (URLs, notes, credentials) stays on the machine.

use crate::{ConfigFile, Entry, Rencord, SettingDef, SettingKind, SettingValue};
use discord::model::Id;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub type Profile = BTreeMap<String, Preferences>;

/// The plugin no profile and no backup holds: what AI apps may do on this
/// computer is said in its window and nowhere else, so a file from somebody
/// can't let them in.
const STAYS_HERE: &str = crate::plugins::mcp_server::ID;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Preferences {
    enabled: bool,
    settings: BTreeMap<String, SettingValue>,
}

/// Whether a setting of this name may hold a key or another secret.
fn secret(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    ["key", "token", "password", "secret", "credential", "cookie", "webhook", "auth"].iter().any(|s| name.contains(s))
}

/// `rencord.json` for a backup of RustCord's settings: without API keys and
/// other secrets, and without what plugins recorded.
pub fn for_backup(file: &[u8]) -> Option<Vec<u8>> {
    let mut config: ConfigFile = serde_json::from_slice(file).ok()?;
    config.plugins.remove(STAYS_HERE);
    for p in config.plugins.values_mut() {
        p.state = None;
        p.settings.retain(|k, _| !secret(k));
    }
    for p in config.profiles.values_mut().flat_map(|p| p.values_mut()) {
        p.settings.retain(|k, _| !secret(k));
    }
    serde_json::to_vec_pretty(&config).ok()
}

/// `rencord.json` from such a backup, with the secrets and the records of the
/// one it replaces (if there is one), and the plugins the backup doesn't know
/// as they are there. `theme_file` says where a theme's file is here, given
/// where it was when the backup was made.
pub fn restored(backup: &[u8], current: Option<&[u8]>, theme_file: impl FnOnce(&str) -> Option<String>) -> Option<Vec<u8>> {
    use std::collections::btree_map::Entry::{Occupied, Vacant};
    let mut config: ConfigFile = serde_json::from_slice(backup).ok()?;
    config.plugins.remove(STAYS_HERE);
    let current: ConfigFile = current.and_then(|now| serde_json::from_slice(now).ok()).unwrap_or_default();
    let theme = &mut config.theme.source;
    if *theme != current.theme.source && theme.as_ref().is_some_and(|source| !source.starts_with("https://")) {
        *theme = theme.as_deref().and_then(theme_file);
    }
    for (id, now) in current.plugins {
        match config.plugins.entry(id) {
            Vacant(place) => {
                place.insert(now);
            }
            Occupied(mut p) => {
                let p = p.get_mut();
                p.state = now.state;
                p.settings.extend(now.settings.into_iter().filter(|(k, _)| secret(k)));
            }
        }
    }
    serde_json::to_vec_pretty(&config).ok()
}

/// Whether a setting may have this value from a profile, which holds no secrets.
pub(crate) fn allowed(d: &SettingDef, value: &SettingValue, file: bool) -> bool {
    !secret(d.key) && !secret(d.label) && fits(d, value, file)
}

/// Whether a value is one this setting can have; out of a `file` comes no text.
pub(crate) fn fits(d: &SettingDef, value: &SettingValue, file: bool) -> bool {
    match (&d.kind, value) {
        (SettingKind::Bool { .. }, SettingValue::Bool(_)) => true,
        (SettingKind::Number { min, max, .. }, SettingValue::Number(n)) => n.is_finite() && n >= min && n <= max,
        (SettingKind::Select { options, .. }, SettingValue::Text(s)) => options.iter().any(|(v, _)| *v == s),
        (SettingKind::Text { .. }, SettingValue::Text(s)) => !file && s.len() <= 64 * 1024,
        _ => false,
    }
}

fn preferences(e: &Entry, source: Option<&Preferences>, file: bool) -> Preferences {
    let settings = e.settings.defs().iter().filter_map(|d| {
        let v = match source {
            Some(p) => p.settings.get(d.key)?.clone(),
            None => e.settings.get(d.key),
        };
        allowed(d, &v, file).then(|| (d.key.to_owned(), v))
    }).collect();
    Preferences { enabled: source.map_or(e.on(), |p| p.enabled), settings }
}

impl Entry {
    /// These settings and the switch in this position, as one change.
    pub(crate) fn put(&mut self, me: Option<Id>, paused: bool, on: bool, settings: BTreeMap<String, SettingValue>) {
        if self.enabled && !on {
            self.guarded(me, (), |plugin, cx| plugin.stop(cx));
            self.enabled = false;
        }
        let changed: Vec<_> = settings.into_iter().filter(|(k, v)| self.settings.get(k) != *v).collect();
        for (key, v) in &changed {
            self.settings.set(key, v.clone());
        }
        for (key, v) in &changed {
            self.guarded(me, (), |plugin, cx| plugin.setting_changed(cx, key, v));
        }
        if paused {
            // (Safe Mode starts none: it's on from the next start.)
            self.paused = on;
        } else if on && !self.enabled && self.crashed.is_none() {
            self.enabled = true;
            self.guarded(me, (), |plugin, cx| plugin.start(cx));
        }
    }
}

impl Rencord {
    /// The plugins a profile holds.
    fn profiled(&self) -> impl Iterator<Item = &Entry> {
        self.entries.iter().filter(|e| e.meta.id != STAYS_HERE)
    }

    pub fn snapshot(&self) -> Profile {
        self.profiled().map(|e| (e.meta.id.to_owned(), preferences(e, None, false))).collect()
    }

    fn validated(&self, profile: &Profile, file: bool) -> Profile {
        self.profiled().filter_map(|e| {
            let p = profile.get(e.meta.id)?;
            Some((e.meta.id.to_owned(), preferences(e, Some(p), file)))
        }).collect()
    }

    pub fn export_profile(&self, profile: &Profile) -> Option<Vec<u8>> {
        serde_json::to_vec_pretty(&self.validated(profile, true)).ok()
    }

    pub fn import_profile(&self, bytes: &[u8]) -> Option<Profile> {
        if bytes.len() > 512 * 1024 { return None; }
        let parsed = serde_json::from_slice(bytes).ok()?;
        let safe = self.validated(&parsed, true);
        (!safe.is_empty()).then_some(safe)
    }

    pub fn apply_profile(&mut self, profile: &Profile) {
        for (id, p) in self.validated(profile, false) {
            if let Some(e) = self.entries.iter_mut().find(|e| e.meta.id == id) {
                e.put(self.me, self.paused, p.enabled, p.settings);
            }
        }
        self.save();
    }
}

#[test]
fn files_cannot_transfer_secrets_state_or_unrecognised_values() {
    let mut r = Rencord::load(None);
    let i = r.entries.iter().position(|e| e.meta.id == "MusicRichPresence").unwrap();
    for key in ["apiKey", "username", "private"] {
        r.set_setting(i, key, SettingValue::Text("sensitive".into()));
    }
    let profile = r.snapshot();
    let bytes = r.export_profile(&profile).unwrap();
    assert!(!String::from_utf8_lossy(&bytes).contains("sensitive"));
    assert!(r.import_profile(&bytes).is_some());
    assert!(r.import_profile(br#"{"Unknown":{"enabled":true,"settings":{}}}"#).is_none());
    r.set_enabled(i, true);
    r.apply_profile(&profile);
    assert!(!r.entries[i].enabled);
    assert_eq!(r.entries[i].settings.text("apiKey"), "sensitive");
}

#[test]
fn a_backup_leaves_the_plugins_it_does_not_know() {
    let backup = br#"{"plugins":{"Old":{"enabled":false,"settings":{"size":2.0}}}}"#;
    let now = br#"{"plugins":{"Old":{"enabled":true,"settings":{"size":1.0,"apiKey":"mine"},"state":"kept"},"New":{"enabled":true,"settings":{"size":3.0},"state":"its own"}}}"#;
    let config: ConfigFile = serde_json::from_slice(&restored(backup, Some(now), |_| None).unwrap()).unwrap();
    let (old, new) = (&config.plugins["Old"], &config.plugins["New"]);
    assert!(!old.enabled && old.state.as_deref() == Some("kept"));
    assert_eq!((old.settings.get("size"), old.settings.get("apiKey")), (Some(&SettingValue::Number(2.0)), Some(&SettingValue::Text("mine".into()))));
    assert!(new.enabled && new.state.as_deref() == Some("its own"));
    assert_eq!(new.settings.get("size"), Some(&SettingValue::Number(3.0)));
}

#[test]
fn what_ai_apps_may_do_is_in_no_profile_and_no_backup() {
    let mut r = Rencord::load(None);
    let i = r.entries.iter().position(|e| e.meta.id == STAYS_HERE).unwrap();
    assert!(!r.snapshot().contains_key(STAYS_HERE));
    let theirs = br#"{"McpServer":{"enabled":true,"settings":{"mode":"all"}},"MessageLogger":{"enabled":true,"settings":{}}}"#;
    let parsed: Profile = serde_json::from_slice(theirs).unwrap();
    assert!(!r.import_profile(theirs).unwrap().contains_key(STAYS_HERE));
    r.apply_profile(&parsed);
    assert!(!r.entries[i].enabled && r.entries[i].settings.text("mode") == "ask");

    let all = br#"{"plugins":{"McpServer":{"enabled":true,"settings":{"mode":"all"}}}}"#;
    let mine = br#"{"plugins":{"McpServer":{"enabled":true,"settings":{"mode":"look"}}}}"#;
    let plugins = |file: Vec<u8>| serde_json::from_slice::<ConfigFile>(&file).unwrap().plugins;
    assert!(plugins(for_backup(all).unwrap()).is_empty());
    assert!(plugins(restored(all, Some(b"{}"), |_| None).unwrap()).is_empty());
    let kept = plugins(restored(all, Some(mine), |_| None).unwrap());
    assert_eq!(kept[STAYS_HERE].settings.get("mode"), Some(&SettingValue::Text("look".into())));
}

#[test]
fn a_backup_names_no_theme_file_of_its_own() {
    let theme = |source: &str, now: Option<&str>| {
        let config = |source| serde_json::to_vec(&ConfigFile { theme: crate::ThemeConfig { source, ..Default::default() }, ..Default::default() }).unwrap();
        let now = now.map(|now| config(Some(now.to_owned())));
        let restored = restored(&config(Some(source.to_owned())), now.as_deref(), |path| Some(format!("here:{path}"))).unwrap();
        serde_json::from_slice::<ConfigFile>(&restored).unwrap().theme.source.unwrap()
    };
    assert_eq!(theme("https://a.b/c.css", None), "https://a.b/c.css");
    assert_eq!(theme(r"D:\c.css", Some(r"D:\c.css")), r"D:\c.css");
    for other in [r"D:\c.css", r"\\host\share\c.css", "http://a.b/c.css"] {
        assert_eq!(theme(other, None), format!("here:{other}"));
        assert_eq!(theme(other, Some("E:/d.css")), format!("here:{other}"));
    }
}

#[test]
fn a_profile_starts_no_plugin_in_safe_mode() {
    let mut r = Rencord::load(None);
    let i = r.entries.iter().position(|e| e.meta.id == "MusicRichPresence").unwrap();
    r.set_enabled(i, true);
    let profile = r.snapshot();
    let mut safe = Rencord::load_as(None, true);
    safe.apply_profile(&profile);
    assert!(!safe.entries[i].enabled && safe.entries[i].on());
    r.set_enabled(i, false);
    safe.apply_profile(&r.snapshot());
    assert!(!safe.entries[i].on());
}
