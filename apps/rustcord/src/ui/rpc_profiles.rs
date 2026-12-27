//! Named CustomRPC presets. The active one lives in the ordinary settings
//! so an existing presence needs no migration and edits take effect at once.

use crate::i18n::tr;
use eframe::egui::{self, Ui};
use rencord::{PluginSettings, SettingValue};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

type Fields = BTreeMap<String, SettingValue>;

#[derive(Default, Serialize, Deserialize)]
struct Profiles {
    active: String,
    others: BTreeMap<String, Fields>,
}

pub(super) enum Change {
    Copy(String),
    Rename(String),
    Switch(String),
    Delete,
}

const KEY: &str = "rpcProfiles";

fn load(s: &PluginSettings) -> Profiles {
    serde_json::from_str(&s.text(KEY)).unwrap_or_default()
}

fn label(name: &str) -> &str {
    if name.is_empty() { tr("Default") } else { name }
}

pub(super) fn controls(ui: &mut Ui, s: &PluginSettings) -> Option<Change> {
    let mut change = None;
    let active = s.text("rpcActive");
    ui.horizontal_wrapped(|ui| {
        ui.label(tr("Profile"));
        super::select::Select::from_id_salt("rpc_picker").width(180.0).selected_text(label(&active)).show_ui(ui, |ui| {
            let profiles = load(s);
            for name in profiles.others.keys() {
                if super::select::option(ui, false, label(name)).clicked() {
                    change = Some(Change::Switch(name.clone()));
                }
            }
            if profiles.others.is_empty() { ui.label(tr("Save a copy to add another profile.")); }
        });
        if s.bool("rpcMultiple") && ui.button(tr("Delete")).clicked() { change = Some(Change::Delete); }
    });
    let id = ui.id().with("rpc_name");
    let mut name = ui.data(|d| d.get_temp::<String>(id)).unwrap_or_default();
    ui.horizontal_wrapped(|ui| {
        ui.add(egui::TextEdit::singleline(&mut name).desired_width(150.0).char_limit(40).hint_text(tr("Profile name")));
        let next = name.trim();
        let valid = !next.is_empty() && next != label(&active) && next != tr("Default");
        ui.add_enabled_ui(valid, |ui| {
            if ui.button(tr("Save a copy")).clicked() { change = Some(Change::Copy(next.into())); }
            if ui.button(tr("Rename")).clicked() { change = Some(Change::Rename(next.into())); }
        });
    });
    if change.is_some() { name.clear(); }
    ui.data_mut(|d| d.insert_temp(id, name));
    change
}

fn apply(s: &PluginSettings, change: Change) -> Option<Fields> {
    let mut profiles = load(s);
    let mut fields: Fields = s.defs().iter().map(|d| (d.key.to_owned(), s.get(d.key))).collect();
    match change {
        Change::Rename(name) if !profiles.others.contains_key(&name) => profiles.active = name,
        Change::Copy(name) if profiles.others.len() < 19 && !profiles.others.contains_key(&name) => {
            profiles.others.insert(profiles.active, fields.clone());
            profiles.active = name;
        }
        Change::Switch(name) => {
            let saved = profiles.others.remove(&name)?;
            profiles.others.insert(profiles.active, fields);
            profiles.active = name;
            fields = saved;
        }
        Change::Delete => (profiles.active, fields) = profiles.others.pop_first()?,
        _ => return None,
    }
    fields.insert("rpcActive".into(), SettingValue::Text(profiles.active.clone()));
    fields.insert("rpcMultiple".into(), SettingValue::Bool(!profiles.others.is_empty()));
    fields.insert(KEY.into(), SettingValue::Text(serde_json::to_string(&profiles).ok()?));
    Some(fields)
}

impl crate::app::RustCord {
    pub(super) fn switch_rpc(&mut self, index: usize, change: Change) {
        let Some(entry) = self.rencord.entries().get(index) else { return };
        if let Some(values) = apply(&entry.settings, change) {
            self.rencord.set_settings(index, values);
            self.custom_rpc_refresh();
        } else {
            self.toast(tr("Choose a different name or remove a profile. You can keep up to 20."), true);
        }
    }
}

#[test]
fn edits_stay_with_their_profile() {
    use rencord::Plugin;
    let defs = rencord::plugins::custom_rpc::CustomRpc.settings();
    let mut settings = PluginSettings::new(defs.clone(), Fields::new());
    settings.set("details", SettingValue::Text("first".into()));
    let copy = apply(&settings, Change::Copy("Second".into())).unwrap();
    let mut second = PluginSettings::new(defs, copy);
    second.set("details", SettingValue::Text("second".into()));
    let first = apply(&second, Change::Switch(String::new())).unwrap();
    assert_eq!(first.get("details"), Some(&SettingValue::Text("first".into())));
}
