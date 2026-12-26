//! Settings → Import: what Vesktop, Vencord or Discord on this computer have
//! differently, to bring over ([`crate::import`] reads and compares it).
//!
//! Every change can be left out, the settings as they were are kept in a
//! folder first, and "Undo" takes the last import back.

use super::settings::{heading, note, primary_button, secondary_button};
use crate::app::RustCord;
use crate::backend::Command;
use crate::import::{changes, load, sources, with_field, Change, Edit, Found, Group, Now, Source};
use crate::style::{icon_font, medium, Theme};
use discord::model::Id;
use eframe::egui::{self, pos2, vec2, Align2, Color32, CursorIcon, FontId, Rect, RichText, Sense, Stroke, Ui};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver};

#[derive(Default)]
pub struct ImportState {
    /// Looked for each time the page opens.
    sources: Option<Vec<Source>>,
    /// The frame the page was last drawn in.
    drawn: u64,
    picked: usize,
    reading: Option<Receiver<Found>>,
    found: Option<Found>,
    changes: Vec<Change>,
    /// Groups showing their changes one by one.
    open: HashSet<Group>,
    /// What takes the last import back, in the order to do it.
    undo: Vec<Edit>,
    /// How the last import went.
    outcome: Option<Outcome>,
}

struct Outcome {
    text: String,
    failed: Vec<String>,
}

impl ImportState {
    /// How many changes are ticked. (One without a name belongs to the one
    /// above it.)
    fn ticked(&self) -> usize {
        self.changes.iter().filter(|c| c.on && !c.what.is_empty()).count()
    }

    /// Tick or untick change `i`, and what belongs to it.
    fn tick(&mut self, i: usize, on: bool) {
        self.changes[i].on = on;
        for c in self.changes[i + 1..].iter_mut().take_while(|c| c.what.is_empty()) {
            c.on = on;
        }
    }

    /// Read app `i` in the background.
    fn read(&mut self, i: usize, ctx: &egui::Context) {
        let Some(source) = self.sources.as_ref().and_then(|s| s.get(i)).cloned() else { return };
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            // (Nobody waits for it any more once the page is gone.)
            let _ = tx.send(load(&source));
            ctx.request_repaint();
        });
        self.picked = i;
        self.found = None;
        self.changes.clear();
        self.reading = Some(rx);
    }
}

/// A tick box: filled with a ✓, with a – when only part of it is ticked.
fn tick_box(ui: &Ui, t: &Theme, centre: egui::Pos2, id: egui::Id, on: Option<bool>) -> bool {
    let rect = Rect::from_center_size(centre, vec2(20.0, 20.0));
    let r = ui.interact(rect.expand(4.0), id, Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
    if on == Some(false) {
        ui.painter().rect_stroke(rect.shrink(1.0), 4.0, Stroke::new(1.5_f32, if r.hovered() { t.header_primary } else { t.interactive_normal }));
    } else {
        ui.painter().rect_filled(rect, 4.0, t.accent);
        let s = Stroke::new(2.0_f32, Color32::WHITE);
        if on.is_none() {
            ui.painter().line_segment([centre - vec2(5.0, 0.0), centre + vec2(5.0, 0.0)], s);
        } else {
            ui.painter().add(egui::Shape::line(vec![centre + vec2(-5.0, 0.0), centre + vec2(-1.5, 3.5), centre + vec2(5.0, -4.0)], s));
        }
    }
    super::a11y(&r, egui::WidgetType::Checkbox, "");
    r.clicked()
}

/// A group's card: its tick box, name and count, and its changes while open.
fn group_card(ui: &mut Ui, t: &Theme, state: &mut ImportState, group: Group) {
    let mine: Vec<usize> = (0..state.changes.len()).filter(|i| state.changes[*i].group == group && !state.changes[*i].what.is_empty()).collect();
    if mine.is_empty() {
        return;
    }
    let open = state.open.contains(&group);
    let height = 52.0 + if open { mine.len() as f32 * 28.0 + 8.0 } else { 0.0 };
    let (card, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    ui.painter().rect(card, 8.0, t.bg_secondary, Stroke::new(1.0_f32, t.border_subtle));
    let head = Rect::from_min_size(card.min, vec2(card.width(), 52.0));
    let r = ui.interact(head, ui.id().with(("import_group", group)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
    let y = head.center().y;
    let ticked = mine.iter().filter(|i| state.changes[**i].on).count();
    let all = if ticked == mine.len() { Some(true) } else if ticked == 0 { Some(false) } else { None };
    if tick_box(ui, t, pos2(card.left() + 26.0, y), ui.id().with(("import_all", group)), all) {
        for i in &mine {
            state.tick(*i, all != Some(true));
        }
    } else if r.clicked() && !state.open.remove(&group) {
        state.open.insert(group);
    }
    ui.painter().text(pos2(card.left() + 48.0, y), Align2::LEFT_CENTER, crate::i18n::tr(group.title()), medium(16.0), t.header_primary);
    let count = crate::i18n::trf(if mine.len() == 1 { "{n} change" } else { "{n} changes" }, &[("n", &mine.len())]);
    let glyph = if open { crate::ui::icon::CHEVRON_DOWN } else { crate::ui::icon::CHEVRON };
    let c = if r.hovered() { t.interactive_hover } else { t.interactive_normal };
    ui.painter().text(pos2(card.right() - 20.0, y), Align2::CENTER_CENTER, glyph, icon_font(12.0), c);
    ui.painter().text(pos2(card.right() - 38.0, y), Align2::RIGHT_CENTER, count, FontId::proportional(14.0), t.text_muted);
    if open {
        for (row, i) in mine.iter().enumerate() {
            let y = head.bottom() + row as f32 * 28.0 + 14.0;
            let c = &state.changes[*i];
            let on = c.on;
            let name = if c.detail.is_empty() { c.what.clone() } else { format!("{} · {}", c.what, c.detail) };
            let becomes = if c.now.is_empty() { c.then.clone() } else { format!("{} → {}", c.now, c.then) };
            let right = ui.painter().layout_job(one_line(&becomes, t.text_muted, card.width() * 0.42));
            let left = ui.painter().layout_job(one_line(&name, if on { t.text_normal } else { t.text_muted }, card.width() - 48.0 - 36.0 - right.size().x - 16.0));
            ui.painter().galley(pos2(card.left() + 76.0, y - left.size().y / 2.0), left, t.text_normal);
            ui.painter().galley(pos2(card.right() - 16.0 - right.size().x, y - right.size().y / 2.0), right, t.text_muted);
            if tick_box(ui, t, pos2(card.left() + 54.0, y), ui.id().with(("import_one", group, row)), Some(on)) {
                state.tick(*i, !on);
            }
        }
    }
    ui.add_space(8.0);
}

fn one_line(text: &str, color: Color32, width: f32) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::simple_singleline(text.replace('\n', " "), FontId::proportional(14.0), color);
    job.wrap = egui::text::TextWrapping { max_width: width.max(40.0), max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
    job
}

/// RustCord's settings files, copied to a folder of their own before an
/// import. An error stops the import: nothing is written over without a copy.
fn keep_copies(files: &[PathBuf], config: &Path) -> Result<PathBuf, String> {
    let dir = config.join("backups").join(chrono::Local::now().format("import-%Y-%m-%d-%H%M%S").to_string());
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    for file in files.iter().filter(|f| f.is_file()) {
        let name = file.file_name().ok_or("a settings file has no name")?;
        std::fs::copy(file, dir.join(name)).map_err(|e| format!("{}: {e}", file.display()))?;
    }
    Ok(dir)
}

impl RustCord {
    pub(super) fn import_tab(&mut self, ui: &mut Ui, t: &Theme) {
        heading(ui, t, "Import");
        note(ui, t, "Bring your plugins, their settings and what Discord keeps only on this computer over to RustCord. Nothing is changed in the other app, and lists of yours, like pinned chats and volumes, are added to, never replaced.");
        let frame = ui.ctx().cumulative_pass_nr();
        if self.import.sources.is_none() || frame > self.import.drawn + 2 {
            self.import.sources = Some(sources());
            self.import.read(0, ui.ctx());
        }
        self.import.drawn = frame;
        let list = self.import.sources.clone().unwrap_or_default();
        let Some(app) = list.get(self.import.picked).map(|s| s.name) else {
            note(ui, t, "Vesktop, Vencord, Equibop, Equicord and Discord weren't found on this computer.");
            return;
        };
        if list.len() > 1 {
            super::settings::field_label(ui, t, "Import from");
            for (i, source) in list.iter().enumerate() {
                if super::settings::radio_row(ui, t, source.name, &source.place(), i == self.import.picked) && i != self.import.picked {
                    self.import.outcome = None;
                    self.import.read(i, ui.ctx());
                }
                ui.add_space(4.0);
            }
            ui.add_space(12.0);
        }
        if let Some(found) = self.import.reading.as_ref().and_then(|r| r.try_recv().ok()) {
            self.import.reading = None;
            self.import.found = Some(found);
            self.compare_import();
        }
        let Some(found) = self.import.found.as_ref() else {
            ui.add(egui::Spinner::new().size(24.0));
            return;
        };
        let (problems, missing) = (found.problems.clone(), found.missing().join(", "));

        for p in &problems {
            ui.add(egui::Label::new(RichText::new(p).size(14.0).color(t.danger)).wrap());
            ui.add_space(8.0);
        }
        if let Some(o) = &self.import.outcome {
            ui.add(egui::Label::new(RichText::new(&o.text).font(medium(16.0)).color(t.toast.positive)).wrap());
            for f in &o.failed {
                ui.add(egui::Label::new(RichText::new(f).size(14.0).color(t.danger)).wrap());
            }
            ui.add_space(8.0);
            if !self.import.undo.is_empty() && secondary_button(ui, t, "Undo").clicked() {
                self.undo_import();
            }
            ui.add_space(16.0);
        }
        if self.import.changes.is_empty() {
            if self.import.outcome.is_none() {
                ui.add(egui::Label::new(RichText::new(crate::i18n::trf("Everything RustCord can bring over is already the same as in {app}.", &[("app", &app)])).size(16.0).color(t.text_normal)).wrap());
                ui.add_space(16.0);
            }
        } else {
            for group in Group::ALL {
                group_card(ui, t, &mut self.import, group);
            }
            ui.add_space(8.0);
            let n = self.import.ticked();
            let label = crate::i18n::trf(if n == 1 { "Import {n} change" } else { "Import {n} changes" }, &[("n", &n)]);
            if ui.add_enabled_ui(n > 0, |ui| primary_button(ui, t, &label)).inner.clicked() {
                self.run_import();
            }
            ui.add_space(24.0);
        }
        if !missing.is_empty() {
            super::settings::subheading(ui, t, "Not in RustCord");
            let text = crate::i18n::trf("On in {app}, but RustCord has no plugin like them: {plugins}", &[("app", &app), ("plugins", &missing)]);
            ui.add(egui::Label::new(RichText::new(text).size(14.0).color(t.text_muted)).wrap());
        }
    }

    fn compare_import(&mut self) {
        let Some(found) = &self.import.found else { return };
        let now = Now {
            rencord: &self.rencord,
            prefs: &self.prefs,
            voice: &self.voice_ui.prefs,
            me: self.store.me.as_ref().map(|m| m.id),
            last_channel: &self.last_channel,
            searches: &self.search_history,
        };
        self.import.changes = changes(found, &now);
    }

    fn run_import(&mut self) {
        let edits: Vec<Edit> = std::mem::take(&mut self.import.changes).into_iter().filter(|c| c.on).map(|c| c.edit).collect();
        if let Some(config) = self.config_dir.clone().filter(|_| !self.demo) {
            let mut files: Vec<PathBuf> = ["rencord.json", "prefs.json", "voice.json"].iter().map(|f| config.join(f)).collect();
            files.extend(crate::features::nav_file(self.account));
            match keep_copies(&files, &config) {
                Ok(dir) => log::info!("import: the settings before it are kept in {}", dir.display()),
                Err(e) => {
                    let text = crate::i18n::trf("Nothing was imported: your settings couldn't be copied first ({error}).", &[("error", &e)]);
                    self.import.outcome = Some(Outcome { text: String::new(), failed: vec![text] });
                    self.compare_import();
                    return;
                }
            }
        }
        let (undo, failed) = self.do_edits(edits);
        let n = undo.len();
        self.import.undo = undo;
        self.import.outcome = Some(Outcome { text: if n > 0 { crate::i18n::tr("Imported. Everything is in place.").to_string() } else { String::new() }, failed });
        // (What was left out, or failed, is still there to pick.)
        self.compare_import();
    }

    fn undo_import(&mut self) {
        let edits = std::mem::take(&mut self.import.undo);
        let (_, failed) = self.do_edits(edits);
        self.import.outcome = Some(Outcome { text: crate::i18n::tr("Your settings are back as they were before the import.").to_string(), failed });
        self.compare_import();
    }

    /// Do each edit. Returns the edits that take them back, last one first,
    /// and what didn't work.
    fn do_edits(&mut self, edits: Vec<Edit>) -> (Vec<Edit>, Vec<String>) {
        let (mut undo, mut failed) = (Vec::new(), Vec::new());
        for edit in edits {
            match self.do_edit(edit) {
                Ok(back) => undo.push(back),
                Err(e) => {
                    log::error!("import: {e}");
                    failed.push(e);
                }
            }
        }
        undo.reverse();
        (undo, failed)
    }

    fn plugin_index(&self, id: &str) -> Result<usize, String> {
        self.rencord.entries().iter().position(|e| e.meta.id == id).ok_or_else(|| format!("RustCord has no plugin {id}"))
    }

    fn do_edit(&mut self, edit: Edit) -> Result<Edit, String> {
        Ok(match edit {
            Edit::Plugin(id, on) => {
                let i = self.plugin_index(id)?;
                let was = self.rencord.entries()[i].enabled;
                self.rencord.set_enabled(i, on);
                Edit::Plugin(id, was)
            }
            Edit::Setting(id, key, value) => {
                let i = self.plugin_index(id)?;
                let was = self.rencord.entries()[i].settings.values().get(&key).cloned();
                match value {
                    Some(v) => self.rencord.set_setting(i, &key, v),
                    None => self.rencord.unset_setting(i, &key),
                }
                Edit::Setting(id, key, was)
            }
            Edit::QuickCss(css) => {
                let was = std::mem::replace(&mut self.quick_css_input, css);
                let was = if self.rencord.theme.quick_css == self.quick_css_input { was } else { self.rencord.theme.quick_css.clone() };
                self.save_quick_css();
                Edit::QuickCss(was)
            }
            Edit::Theme(source) => {
                let was = self.rencord.theme.source.clone();
                match source {
                    Some(s) if !s.starts_with("https://") => {
                        let copy = crate::theme_files::add_beside(Path::new(&s))?;
                        self.load_theme_source(copy.to_string_lossy().into_owned());
                    }
                    Some(link) => self.load_theme_source(link),
                    None => self.clear_theme(),
                }
                Edit::Theme(was)
            }
            Edit::ThemeBase(base) => {
                let was = self.rencord.theme.base.clone();
                self.set_base_theme(&base);
                Edit::ThemeBase(was)
            }
            Edit::Pref(key, value) => {
                let (mut prefs, was) = with_field(&self.prefs, key, &value)?;
                prefs.keep_unsaved(&self.prefs);
                self.prefs = prefs;
                self.save_prefs();
                Edit::Pref(key, was)
            }
            Edit::Voice(key, value) => {
                let (prefs, was) = with_field(&self.voice_ui.prefs, key, &value)?;
                // (Someone whose volume goes back to normal in a call hears so too.)
                let before: HashSet<u64> = self.voice_ui.people_changed();
                self.voice_ui.prefs = prefs;
                self.voice_ui.changed();
                if self.voice.is_some() {
                    for user in before.into_iter().chain(self.voice_ui.people_changed()).map(Id) {
                        self.backend.send(Command::VoiceUserVolume { user, volume: self.voice_ui.playback_gain(user) });
                    }
                }
                Edit::Voice(key, was)
            }
            Edit::LastChannels(all) => {
                let was = std::mem::replace(&mut self.last_channel, all);
                self.save_nav();
                Edit::LastChannels(was)
            }
            Edit::Searches(all) => {
                let was = std::mem::replace(&mut self.search_history, all);
                self.save_nav();
                Edit::Searches(was)
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn change(what: &str, on: bool) -> Change {
        Change { group: Group::Settings, what: what.into(), detail: String::new(), now: String::new(), then: String::new(), on, edit: Edit::Pref("zoom", json!(1.0)) }
    }

    #[test]
    fn what_belongs_together_is_ticked_together() {
        let mut s = ImportState { changes: vec![change("A", true), change("", true), change("", true), change("B", true)], ..Default::default() };
        assert_eq!(s.ticked(), 2);
        s.tick(0, false);
        assert_eq!(s.changes.iter().map(|c| c.on).collect::<Vec<_>>(), [false, false, false, true]);
        assert_eq!(s.ticked(), 1);
    }

    #[test]
    fn settings_are_copied_before_anything_is_written() {
        let dir = tempfile::tempdir().unwrap();
        let (a, gone) = (dir.path().join("prefs.json"), dir.path().join("voice.json"));
        std::fs::write(&a, "{\"zoom\":1.1}").unwrap();
        let kept = keep_copies(&[a.clone(), gone], dir.path()).unwrap();
        assert_eq!(std::fs::read_to_string(kept.join("prefs.json")).unwrap(), "{\"zoom\":1.1}");
        assert_eq!(std::fs::read_dir(kept).unwrap().count(), 1, "a file that isn't there yet needs no copy");
        // Nowhere to keep them: an error, and so no import.
        assert!(keep_copies(&[a.clone()], &a).is_err());
    }
}
