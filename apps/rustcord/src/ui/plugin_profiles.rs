//! Saving and switching built-in plugin preferences. Import only adds a
//! profile to the list. Switching to it is a separate, explicit action.

use crate::{app::RustCord, i18n::tr};
use eframe::egui::{self, Ui};
use std::io::Read;

#[derive(Default)]
pub(super) struct Editor {
    error: Option<&'static str>,
    name: String,
    selected: String,
}

impl RustCord {
    pub(super) fn plugin_profiles(&mut self, ui: &mut Ui) {
        ui.collapsing(tr("Plugin profiles"), |ui| {
            let editor = &mut self.plugin_search.profiles;
            ui.label(tr("Profiles save built-in plugins and their settings on this PC. Keys and tokens are left out. Export also leaves out all free text, including URLs."));
            ui.horizontal_wrapped(|ui| {
                ui.add(egui::TextEdit::singleline(&mut editor.name).char_limit(40).desired_width(165.0).hint_text(tr("Profile name")));
                let name = editor.name.trim().to_owned();
                let unique = !name.is_empty() && !self.rencord.profiles.contains_key(&name);
                let add = unique && self.rencord.profiles.len() < 20;
                if ui.add_enabled(add, egui::Button::new(tr("Save current plugins"))).clicked() {
                    let values = self.rencord.snapshot();
                    self.rencord.profiles.insert(name.clone(), values);
                    editor.selected.clone_from(&name);
                    editor.name.clear();
                    self.rencord.save();
                }
                if ui.add_enabled(add, egui::Button::new(tr("Import from file"))).clicked() {
                    if let Some(path) = rfd::FileDialog::new().add_filter("JSON", &["json"]).pick_file() {
                        let mut bytes = Vec::new();
                        let profile = std::fs::File::open(path).ok().and_then(|f| f.take(512 * 1024 + 1).read_to_end(&mut bytes).ok())
                            .and_then(|_| self.rencord.import_profile(&bytes));
                        if let Some(profile) = profile {
                            self.rencord.profiles.insert(name.clone(), profile);
                            editor.selected.clone_from(&name);
                            editor.name.clear();
                            self.rencord.save();
                        } else {
                            editor.error = Some("Could not read that plugin profile.");
                        }
                    }
                }
                if ui.add_enabled(unique && self.rencord.profiles.contains_key(&editor.selected), egui::Button::new(tr("Rename"))).clicked() {
                    if let Some(profile) = self.rencord.profiles.remove(&editor.selected) {
                        self.rencord.profiles.insert(name.clone(), profile);
                        editor.selected = name;
                        editor.name.clear();
                        self.rencord.save();
                    }
                }
            });
            ui.small(tr("Enter a new name to save, import or rename a profile. You can keep up to 20. Only switch to profiles you trust."));
            if self.rencord.profiles.is_empty() {
                if let Some(error) = editor.error { ui.label(tr(error)); }
                return;
            }
            if !self.rencord.profiles.contains_key(&editor.selected) {
                editor.selected = self.rencord.profiles.keys().next().cloned().unwrap_or_default();
            }
            let mut switched = false;
            ui.horizontal_wrapped(|ui| {
                super::select::Select::from_id_salt("plugins_profile").width(175.0).selected_text(&editor.selected).show_ui(ui, |ui| {
                    for name in self.rencord.profiles.keys() {
                        if super::select::option(ui, editor.selected == *name, name).clicked() { editor.selected.clone_from(name); }
                    }
                });
                if ui.button(tr("Switch")).clicked() {
                    if let Some(profile) = self.rencord.profiles.get(&editor.selected).cloned() {
                        self.rencord.apply_profile(&profile);
                        switched = true;
                    }
                }
                if ui.button(tr("Export to file")).clicked() {
                    if let Some(path) = rfd::FileDialog::new().add_filter("JSON", &["json"]).set_file_name("plugins.json").save_file() {
                        if self.rencord.profiles.get(&editor.selected).and_then(|p| self.rencord.export_profile(p))
                            .and_then(|bytes| std::fs::write(path, bytes).ok()).is_none() {
                            editor.error = Some("Could not save that plugin profile.");
                        }
                    }
                }
                if ui.button(tr("Delete")).clicked() {
                    self.rencord.profiles.remove(&editor.selected);
                    editor.selected.clear();
                    self.rencord.save();
                }
            });
            if let Some(error) = editor.error { ui.label(tr(error)); }
            if switched {
                editor.error = None;
                self.history_contacts(true);
                self.custom_rpc_refresh();
                self.toast_success(tr("Plugin profile applied.").into());
            }
        });
    }
}
