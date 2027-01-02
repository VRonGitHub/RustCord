//! "Import from Vencord…" in Settings → Rencord Plugins: the plugins somebody uses in Vencord,
//! or in a client built on it, switched on here with the same settings. RustCord looks for
//! their settings on this computer when the page opens, and offers it there once; a browser's
//! come from a file its Vencord exports. Nothing is ever written there.

use super::button::{Button, Size};
use super::guild_menu::{footer, paint_check};
use super::select::{option, Select};
use super::{a11y, plugin_icons};
use crate::app::RustCord;
use crate::i18n::{tr, trf};
use crate::style::{icon, icon_font, medium, Theme};
use eframe::egui::{self, pos2, vec2, Align, Align2, Color32, CursorIcon, FontId, Frame, Id, Label, Layout, Margin, Rect, RichText, Sense, Stroke, Ui, WidgetInfo, WidgetType};
use rencord::vencord::{places, Found, Theirs};
use rencord::{Entry, Rencord};
use std::cmp::Reverse;
use std::collections::BTreeSet;
use std::io::Read;
use std::path::Path;
use std::sync::mpsc::{channel, Receiver};

/// The largest settings file read.
const LARGEST: u64 = 8 * 1024 * 1024;

/// Somebody's plugins there.
struct Client {
    /// Vencord's or Vesktop's name, or the file's.
    name: String,
    theirs: Theirs,
    /// From this computer, not from a file somebody picked.
    own: bool,
}

#[derive(Default)]
pub(super) struct Import {
    pub(super) open: bool,
    looking: Option<Receiver<Vec<Client>>>,
    looked: bool,
    /// The one used last first.
    clients: Vec<Client>,
    /// What each of them would bring over, and the plugins that were on here at that time.
    found: Vec<Found>,
    on: Vec<usize>,
    /// The one picked, and the plugins of it that aren't to be switched on.
    at: usize,
    left_out: BTreeSet<usize>,
    wrong_file: bool,
}

impl Import {
    /// Look for their settings on this computer, once, and take what was found.
    fn look(&mut self, ctx: &egui::Context) {
        if !self.looked {
            self.looked = true;
            let (found, looking) = channel();
            let ctx = ctx.clone();
            std::thread::spawn(move || {
                let _ = found.send(on_this_computer());
                ctx.request_repaint();
            });
            self.looking = Some(looking);
        }
        if let Some(clients) = self.looking.as_ref().and_then(|l| l.try_recv().ok()) {
            self.looking = None;
            self.clients = clients;
            self.found.clear();
        }
    }

    /// What they would bring over as things are now.
    fn compare(&mut self, rencord: &Rencord) {
        let on = || rencord.entries().iter().enumerate().filter(|(_, e)| e.on()).map(|(i, _)| i);
        if self.found.len() != self.clients.len() || !on().eq(self.on.iter().copied()) {
            self.on = on().collect();
            self.found = self.clients.iter().map(|c| rencord.from_vencord(&c.theirs, c.own)).collect();
        }
    }

    fn pick(&mut self, at: usize) {
        self.at = at;
        self.left_out.clear();
    }

    /// Plugins from a file somebody picked. False: there are none in it.
    fn add_file(&mut self, path: &Path) -> bool {
        let Some(theirs) = read(path) else { return false };
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        self.clients.push(Client { name, theirs, own: false });
        self.pick(self.clients.len() - 1);
        true
    }
}

fn on_this_computer() -> Vec<Client> {
    let Some((config, home)) = crate::paths::other_programs() else { return Vec::new() };
    let there = places(&config, cfg!(target_os = "linux").then_some(home.as_path())).into_iter();
    let mut found: Vec<_> = there.filter_map(|(name, path)| Some((std::fs::metadata(&path).ok()?.modified().ok(), name, read(&path)?))).collect();
    found.sort_by_key(|(changed, ..)| Reverse(*changed));
    found.into_iter().map(|(_, name, theirs)| Client { name: name.to_owned(), theirs, own: true }).collect()
}

fn read(path: &Path) -> Option<Theirs> {
    let mut text = String::new();
    std::fs::File::open(path).ok()?.take(LARGEST + 1).read_to_string(&mut text).ok()?;
    (text.len() as u64 <= LARGEST).then(|| Theirs::read(text.trim_start_matches('\u{feff}'))).flatten()
}

impl RustCord {
    /// On the page's front, until it's answered: somebody who used Vencord here can have their
    /// plugins switched on.
    pub(super) fn vencord_offer(&mut self, ui: &mut Ui, t: &Theme) {
        if self.prefs.vencord_offered {
            return;
        }
        let import = &mut self.plugin_search.vencord;
        import.look(ui.ctx());
        import.compare(&self.rencord);
        let Some(at) = import.found.iter().position(|f| !f.new.is_empty()) else { return };
        let title = trf("Coming from {name}?", &[("name", &import.clients[at].name)]);
        let text = trf("RustCord can turn on the plugins you use there, with the same settings: {n}", &[("n", &import.found[at].new.len())]);
        let (mut open, mut close) = (false, false);
        Frame::none().fill(t.accent.gamma_multiply(0.12)).stroke(Stroke::new(1.0_f32, t.accent.gamma_multiply(0.4))).rounding(8.0).inner_margin(Margin::same(16.0)).show(ui, |ui| {
            let button = Button::primary("Import from Vencord…").size(Size::Sm);
            let room = ui.available_width();
            // (Beside the text, or under it on a narrow page.)
            let side = button.measure(ui) + 16.0;
            let beside = room - 52.0 - 32.0 - side >= 220.0;
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                let (tile, _) = ui.allocate_exact_size(vec2(40.0, 40.0), Sense::hover());
                ui.painter().rect_filled(tile, 10.0, t.accent);
                ui.painter().text(tile.center(), Align2::CENTER_CENTER, icon::PLUGIN, icon_font(20.0), Color32::WHITE);
                ui.add_space(12.0);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.set_width(room - 52.0 - 32.0 - if beside { side } else { 0.0 });
                    ui.add(Label::new(RichText::new(title).font(medium(16.0)).color(t.header_primary)).wrap());
                    ui.add(Label::new(RichText::new(text).size(14.0).color(t.text_normal)).wrap());
                    if !beside {
                        ui.add_space(8.0);
                        open = button.show(ui, t).clicked();
                    }
                });
                if beside {
                    ui.add_space(16.0);
                    ui.vertical(|ui| {
                        ui.add_space((40.0 - Size::Sm.height()) / 2.0);
                        open = Button::primary("Import from Vencord…").size(Size::Sm).show(ui, t).clicked();
                    });
                }
                ui.add_space(8.0);
                let (x, resp) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::click());
                a11y(&resp, WidgetType::Button, tr("Dismiss"));
                ui.painter().text(x.center(), Align2::CENTER_CENTER, icon::CLOSE, icon_font(12.0), if resp.hovered() { t.interactive_hover } else { t.interactive_normal });
                close = resp.on_hover_cursor(CursorIcon::PointingHand).clicked();
            });
        });
        ui.add_space(20.0);
        if open {
            self.plugin_search.vencord.open = true;
            self.plugin_search.vencord.pick(at);
        }
        if close {
            self.prefs.vencord_offered = true;
            self.save_prefs();
        }
    }

    /// The window where they pick the plugins.
    pub(super) fn vencord_import(&mut self, ctx: &egui::Context, t: &Theme) {
        if !self.plugin_search.vencord.open {
            return;
        }
        let import = &mut self.plugin_search.vencord;
        import.look(ctx);
        import.compare(&self.rencord);
        let entries = self.rencord.entries();
        let screen = ctx.screen_rect().size();
        let width = (screen.x - 96.0).clamp(240.0, 520.0);
        let (mut go, mut file, mut cancel) = (false, false, false);
        let title = tr("Import from Vencord…").trim_end_matches('…').trim_end();
        let about = "RustCord turns on the plugins you use there, with the same settings. Nothing changes in Vencord.";
        let closed = super::guild_menu::dialog(ctx, t, title, Some(about), width, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            if import.clients.len() > 1 {
                let mut at = import.at;
                Select::from_id_salt("vencord_client").selected_text(&import.clients[at].name).show_ui(ui, |ui| {
                    for (i, client) in import.clients.iter().enumerate() {
                        if option(ui, i == import.at, &client.name).clicked() {
                            at = i;
                        }
                    }
                });
                if at != import.at {
                    import.pick(at);
                }
                ui.add_space(12.0);
            }
            let quiet = |ui: &mut Ui, text: &str| ui.add(Label::new(RichText::new(text).size(14.0).color(t.text_muted)).wrap());
            let found = import.found.get(import.at);
            let n = match (found, &import.clients.get(import.at)) {
                (Some(found), Some(client)) => {
                    let tall = (screen.y - 380.0).clamp(120.0, 420.0);
                    super::scroll::in_margin(ui, 24.0, super::scroll::vertical().id_salt(("vencord_plugins", import.at)).max_height(tall), |ui| {
                        for &(i, _) in &found.new {
                            if plugin_row(ui, t, &entries[i], !import.left_out.contains(&i)) && !import.left_out.remove(&i) {
                                import.left_out.insert(i);
                            }
                        }
                        if found.new.is_empty() {
                            quiet(ui, tr("Everything you use there that RustCord has is on already."));
                        }
                        let names = |found: &mut dyn Iterator<Item = &str>| found.collect::<Vec<_>>().join(", ");
                        for (title, names) in [("Already on here", names(&mut found.on.iter().map(|i| entries[*i].title.as_str()))), ("Not in RustCord", names(&mut found.missing.iter().map(String::as_str)))] {
                            if !names.is_empty() {
                                ui.add_space(16.0);
                                ui.label(RichText::new(tr(title)).font(medium(14.0)).color(t.header_secondary));
                                ui.add_space(4.0);
                                quiet(ui, &names);
                            }
                        }
                        if !client.own {
                            ui.add_space(16.0);
                            quiet(ui, tr("A file can be anybody's, so RustCord leaves out the texts and keys in it. You can enter yours in each plugin's settings."));
                        }
                    });
                    found.new.iter().filter(|(i, _)| !import.left_out.contains(i)).count()
                }
                _ => {
                    quiet(ui, if import.looking.is_some() { "…" } else { tr("RustCord found no Vencord on this computer. If you use it in a browser, open Vencord's settings there, go to Backup & Restore, export your settings and import that file here.") });
                    0
                }
            };
            if import.wrong_file {
                ui.add_space(12.0);
                ui.add(Label::new(RichText::new(tr("That file has no plugins from Vencord.")).size(14.0).color(t.danger)).wrap());
            }
            ui.add_space(20.0);
            let from_file = Button::secondary("Import from File…");
            // (The button for files goes above the others where they don't fit in one row.)
            let buttons: f32 = [&from_file, &Button::secondary("Cancel"), &Button::primary("Turn On")].iter().map(|b| b.measure(ui) + 8.0).sum();
            let one_row = buttons <= ui.available_width();
            if !one_row {
                file = Button::secondary("Import from File…").show(ui, t).clicked();
                ui.add_space(8.0);
            }
            footer(ui, |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                go = Button::primary("Turn On").enabled(n > 0).show(ui, t).clicked();
                cancel = Button::secondary("Cancel").show(ui, t).clicked();
                if one_row {
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| file = from_file.show(ui, t).clicked());
                }
            });
        });
        // The dim goes over the settings window it was opened from.
        let layer = |id: &str| egui::LayerId::new(egui::Order::Foreground, Id::new(id));
        ctx.set_sublayer(layer("settings_window"), layer("guild_dialog_dim"));

        if file {
            let picker = crate::file_dialog::new().set_title(title).add_filter("JSON", &["json"]);
            if let Some(path) = crate::file_dialog::pick(picker) {
                import.wrong_file = !import.add_file(&path);
            }
        } else if go {
            let found = import.found.swap_remove(import.at);
            let picked: Vec<_> = found.new.into_iter().filter(|(i, _)| !import.left_out.contains(i)).collect();
            let n = picked.len();
            self.rencord.switch_on(picked);
            // What the page does for plugins switched on by hand.
            self.history_contacts(true);
            self.custom_rpc_refresh();
            self.apply_audio_plugins();
            self.toast_success(trf("Plugins turned on: {n}", &[("n", &n)]));
            self.prefs.vencord_offered = true;
            self.save_prefs();
        }
        if go || closed || cancel {
            // (Opened again it looks again: they may have changed something there.)
            self.plugin_search.vencord = Import::default();
        }
    }
}

/// A plugin to switch on, with a check box. True: it was clicked.
fn plugin_row(ui: &mut Ui, t: &Theme, e: &Entry, on: bool) -> bool {
    let (row, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 52.0), Sense::click());
    if !ui.is_rect_visible(row) {
        return false;
    }
    resp.widget_info(|| WidgetInfo::selected(WidgetType::Checkbox, true, on, &e.title));
    if resp.hovered() {
        ui.painter().rect_filled(row, 8.0, t.bg_hover);
    }
    let mid = row.center().y;
    paint_check(ui, t, Rect::from_center_size(pos2(row.left() + 20.0, mid), vec2(20.0, 20.0)), on);
    let p = ui.painter();
    p.text(pos2(row.left() + 54.0, mid), Align2::CENTER_CENTER, plugin_icons::of(e), icon_font(20.0), if on { t.accent } else { t.interactive_normal });
    let (left, room) = (row.left() + 76.0, row.width() - 76.0 - 8.0);
    super::settings::text_line(ui, left, mid - 9.0, &e.title, medium(16.0), t.header_primary, room);
    super::settings::text_line(ui, left, mid + 10.0, tr(e.meta.description), FontId::proportional(13.0), t.text_muted, room);
    resp.on_hover_cursor(CursorIcon::PointingHand).clicked()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picked_file_is_the_one_shown() {
        let dir = std::env::temp_dir().join(format!("rustcord-vencord-import-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (good, bad) = (dir.join("vencord-settings.json"), dir.join("notes.json"));
        std::fs::write(&good, "\u{feff}{\"settings\": {\"plugins\": {\"CallTimer\": {\"enabled\": true}, \"PetPet\": {\"enabled\": true}}}}").unwrap();
        std::fs::write(&bad, "{}").unwrap();

        let rencord = Rencord::load(None);
        let mut import = Import { left_out: BTreeSet::from([1]), ..Default::default() };
        assert!(!import.add_file(&bad) && !import.add_file(&dir.join("gone.json")));
        assert!(import.clients.is_empty());
        let read = import.add_file(&good);
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(read);
        import.compare(&rencord);
        assert_eq!((import.at, import.left_out.len(), import.clients[0].own), (0, 0, false));
        let found = &import.found[0];
        assert_eq!(found.new.iter().map(|(i, _)| rencord.entries()[*i].meta.id).collect::<Vec<_>>(), ["CallTimer"]);
        assert_eq!(found.missing, ["PetPet"]);
    }

    /// Switched on by hand in the meantime, a plugin isn't offered again.
    #[test]
    fn what_was_switched_on_since_is_compared_again() {
        let mut rencord = Rencord::load(None);
        let theirs = Theirs::read(r#"{"plugins": {"CallTimer": {"enabled": true}}}"#).unwrap();
        let mut import = Import { clients: vec![Client { name: "Vencord".into(), theirs, own: true }], ..Default::default() };
        import.compare(&rencord);
        let (i, _) = import.found[0].new[0];
        rencord.set_enabled(i, true);
        import.compare(&rencord);
        assert!(import.found[0].new.is_empty());
        assert_eq!(import.found[0].on, [i]);
    }
}
