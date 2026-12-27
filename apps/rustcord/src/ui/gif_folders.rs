//! BetterGifPicker keeps a local index by favourite URL. Nothing in the
//! index is serialised into Discord's frecency settings.

use crate::i18n::tr;
use crate::style::Theme;
use discord::settings_proto::FavoriteGif;
use eframe::egui::{self, TextEdit, Ui};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Default, Serialize, Deserialize)]
struct Index {
    folders: Vec<String>,
    items: BTreeMap<String, Item>,
}

#[derive(Default, Serialize, Deserialize)]
struct Item {
    folder: Option<String>,
    tags: String,
}

#[derive(Default)]
pub(crate) struct Library {
    index: Index,
    selected: Option<String>,
    edit: Option<Edit>,
    dirty: bool,
}

enum Edit {
    Folder(Option<String>, String),
    Gif(String, Item),
}

struct Drag(String);

impl Library {
    pub fn load(json: &str) -> Self {
        let index = serde_json::from_str::<Index>(json).ok()
            .filter(|i| i.folders.len() <= 64 && i.items.len() <= 2500).unwrap_or_default();
        Self { index, ..Default::default() }
    }

    fn rename(&mut self, old: Option<&str>, new: Option<String>) {
        if let Some(old) = old {
            self.index.folders.retain(|name| name != old);
            for item in self.index.items.values_mut().filter(|i| i.folder.as_deref() == Some(old)) {
                item.folder.clone_from(&new);
            }
        }
        if let Some(name) = &new {
            self.index.folders.push(name.clone());
        }
        self.selected = new;
        self.dirty = true;
    }

    pub fn matches(&self, url: &str, src: &str, q: &str) -> bool {
        let item = self.index.items.get(url);
        (self.selected.is_none() || item.and_then(|i| i.folder.as_ref()) == self.selected.as_ref())
            && (q.is_empty() || url.to_lowercase().contains(q) || src.to_lowercase().contains(q)
                || item.is_some_and(|i| i.tags.to_lowercase().contains(q)))
    }

    pub fn tile(&mut self, resp: &egui::Response, url: &str) {
        if resp.drag_started() {
            resp.dnd_set_drag_payload(Drag(url.to_owned()));
        }
        if resp.secondary_clicked() {
            let mut item = Item::default();
            if let Some(saved) = self.index.items.get(url) {
                item.folder.clone_from(&saved.folder);
                item.tags.clone_from(&saved.tags);
            }
            self.edit = Some(Edit::Gif(url.to_owned(), item));
        }
    }

    // Keep controls inside the picker so clicking them never dismisses it.
    pub fn bar(&mut self, ui: &mut Ui, t: &Theme) {
        ui.spacing_mut().item_spacing.y = 5.0;
        let mut edit = self.edit.take();
        let mut done = false;
        if let Some(Edit::Folder(old, name)) = &mut edit {
            ui.horizontal_wrapped(|ui| {
                let r = ui.add(TextEdit::singleline(name).desired_width(140.0).char_limit(40).hint_text(tr("Folder name")));
                let valid = !name.trim().is_empty() && !self.index.folders.iter().any(|f| f == name.trim());
                if ui.add_enabled(valid, egui::Button::new(tr("Save"))).clicked()
                    || valid && r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    self.rename(old.as_deref(), Some(name.trim().to_owned()));
                    done = true;
                }
                if old.is_some() && ui.button(tr("Delete Folder")).on_hover_text(tr("Your favourite GIFs and tags stay.")).clicked() {
                    self.rename(old.as_deref(), None);
                    done = true;
                }
                done |= ui.button(tr("Cancel")).clicked();
            });
        } else {
            let editing = edit.is_some();
            if !editing {
                ui.horizontal_wrapped(|ui| {
                    if ui.add_enabled(self.index.folders.len() < 64, egui::Button::new(tr("New Folder"))).clicked() {
                        self.edit = Some(Edit::Folder(None, String::new()));
                    }
                    if let Some(name) = &self.selected {
                        if ui.button(tr("Edit Folder")).clicked() {
                            self.edit = Some(Edit::Folder(Some(name.clone()), name.clone()));
                        }
                    }
                    ui.small(tr("Right-click a GIF to organise it."));
                });
            }
            let selected = match &mut edit {
                Some(Edit::Gif(_, item)) => &mut item.folder,
                _ => &mut self.selected,
            };
            if editing || !self.index.folders.is_empty() {
                egui::ScrollArea::horizontal().id_salt("gif_folders").max_height(35.0).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        for folder in std::iter::once(None).chain(self.index.folders.iter().map(Some)) {
                            let label = folder.map_or_else(|| tr(if editing { "No folder" } else { "All" }), String::as_str);
                            let r = ui.selectable_label(selected.as_ref() == folder, label);
                            if r.clicked() { *selected = folder.cloned(); }
                            if !editing && r.dnd_hover_payload::<Drag>().is_some() {
                                ui.painter().rect_stroke(r.rect, 4.0, egui::Stroke::new(2.0_f32, t.accent));
                                if let Some(drag) = r.dnd_release_payload::<Drag>() {
                                    self.index.items.entry(drag.0.clone()).or_default().folder = folder.cloned();
                                    self.dirty = true;
                                }
                            }
                        }
                    });
                });
            }
            if let Some(Edit::Gif(url, item)) = &mut edit {
                ui.horizontal_wrapped(|ui| {
                    ui.add(TextEdit::singleline(&mut item.tags).desired_width(190.0).char_limit(256).hint_text(tr("Search tags")));
                    if ui.button(tr("Save")).clicked() {
                        self.index.items.insert(url.clone(), std::mem::take(item));
                        self.dirty = true;
                        done = true;
                    }
                    done |= ui.button(tr("Cancel")).clicked();
                });
            }
        }
        if !done && edit.is_some() { self.edit = edit; }
        ui.add_space(6.0);
    }

    pub fn save(&mut self, favourites: &[FavoriteGif]) -> Option<String> {
        if !std::mem::take(&mut self.dirty) { return None; }
        let urls: std::collections::HashSet<_> = favourites.iter().map(|g| g.url.as_str()).collect();
        self.index.items.retain(|url, i| urls.contains(url.as_str()) && url.len() <= 4096 && (i.folder.is_some() || !i.tags.is_empty()));
        while self.index.items.len() > 2500 { self.index.items.pop_first(); }
        serde_json::to_string(&self.index).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renaming_and_deleting_preserve_tags() {
        let mut lib = Library::default();
        lib.rename(None, Some("Cats".into()));
        lib.index.items.insert("a".into(), Item { folder: lib.selected.clone(), tags: "Funny pet".into() });
        lib.rename(Some("Cats"), Some("Animals".into()));
        assert!(lib.matches("a", "", "funny"));
        assert!(!lib.matches("b", "", ""));
        lib.rename(Some("Animals"), None);
        assert!(lib.matches("a", "", "pet"));
        assert!(lib.matches("b", "", ""));
    }
}
