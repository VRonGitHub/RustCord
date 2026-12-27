//! A profile contains only declared preferences, never plugin state, button
//! presses or private data such as DM groups. Files use a stricter allow-list:
//! arbitrary text (URLs, notes, credentials) stays on the machine.

use crate::{Entry, Rencord, SettingDef, SettingKind, SettingValue};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub type Profile = BTreeMap<String, Preferences>;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Preferences {
    enabled: bool,
    settings: BTreeMap<String, SettingValue>,
}

fn allowed(d: &SettingDef, value: &SettingValue, file: bool) -> bool {
    let name = format!("{} {}", d.key, d.label).to_ascii_lowercase();
    if ["key", "token", "password", "secret", "credential", "cookie", "webhook", "auth"].iter().any(|s| name.contains(s)) { return false; }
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
    Preferences { enabled: source.map_or(e.enabled, |p| p.enabled), settings }
}

impl Rencord {
    pub fn snapshot(&self) -> Profile {
        self.entries.iter().map(|e| (e.meta.id.to_owned(), preferences(e, None, false))).collect()
    }

    fn validated(&self, profile: &Profile, file: bool) -> Profile {
        self.entries.iter().filter_map(|e| {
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
            let Some(e) = self.entries.iter_mut().find(|e| e.meta.id == id) else { continue };
            if e.enabled && !p.enabled {
                e.guarded(self.me, (), |plugin, cx| plugin.stop(cx));
                e.enabled = false;
            }
            let changed: Vec<_> = p.settings.into_iter().filter(|(k, v)| e.settings.get(k) != *v).collect();
            for (key, v) in &changed { e.settings.set(key, v.clone()); }
            for (key, v) in &changed {
                e.guarded(self.me, (), |plugin, cx| plugin.setting_changed(cx, key, v));
            }
            if p.enabled && !e.enabled && e.crashed.is_none() {
                e.enabled = true;
                e.guarded(self.me, (), |plugin, cx| plugin.start(cx));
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
