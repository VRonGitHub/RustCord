//! PinDMs' local categories and native DM menu actions.
//! Local settings use `categories` JSON (`userBasedCategoryList`); native Discord pins stay untouched.

use crate::app::RustCord;
use crate::style::{bold_font, icon, icon_font, medium, rgb};
use crate::ui::button::{Alert, Button};
use crate::ui::guild_menu::{draw_menu, item, Row};
use discord::model::Id;
use eframe::egui::{self, pos2, vec2, Align2, Color32, CursorIcon, FontId, Margin, Rect, Response, Sense, Stroke, Ui};
use rencord::plugins::pin_dms::{Category, DmRow, Pins, CATEGORIES, DM_COLLAPSED};
use rencord::SettingValue;

pub enum DmAction {
    Native(u16),
    Pin(usize),
    PinNew,
    Unpin,
    Move(usize, usize, usize),
    Edit(usize),
    MoveCategory(usize, isize),
    Delete(usize),
}

impl Clone for DmAction {
    fn clone(&self) -> Self {
        *self
    }
}

impl Copy for DmAction {}

fn tag(account: Id) -> egui::Id {
    egui::Id::new(("pin_dms_draft", account.0))
}

fn delete_tag(account: Id) -> egui::Id {
    egui::Id::new(("pin_dms_delete_cat", account.0))
}

fn new_id() -> String {
    let mut id = rand::random::<u128>();
    id = (id & !(0xf << 76)) | (0x4 << 76);
    id = (id & !(0x3 << 62)) | (0x2 << 62);
    format!("{id:032x}")
}

fn dismiss(ctx: &egui::Context, opened: u64, rects: &[Rect]) -> bool {
    let now = ctx.cumulative_pass_nr();
    let outside = now > opened + 1 && ctx.input(|i| i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|p| !rects.iter().any(|r| r.contains(p))));
    outside || ctx.input(|i| i.key_pressed(egui::Key::Escape))
}

/// Per-account edit dialog kept in egui temp memory (no new app fields).
#[derive(Clone, Default)]
struct Draft {
    category: Option<usize>,
    channel: Option<Id>,
    name: String,
    color: u32,
    opened: u64,
}

fn draft(ctx: &egui::Context) -> Option<Draft> {
    let me = ctx.data(|d| d.get_temp::<Id>(egui::Id::new("pin_dms_me"))).unwrap_or_default();
    ctx.data(|d| d.get_temp::<Draft>(tag(me)))
}

fn set_draft(ctx: &egui::Context, draft: Option<Draft>) {
    let me = ctx.data(|d| d.get_temp::<Id>(egui::Id::new("pin_dms_me"))).unwrap_or_default();
    let id = tag(me);
    match draft {
        Some(d) => ctx.data_mut(|m| m.insert_temp(id, d)),
        None => ctx.data_mut(|m| {
            m.remove_temp::<Draft>(id);
        }),
    }
}

const DEFAULT_COLOR: u32 = 10070709;
const SWATCHES: [u32; 20] = [
    1752220, 3066993, 3447003, 10181046, 15277667, 15844367, 15105570, 15158332, 9807270, 6323595,
    1146986, 2067276, 2123412, 7419530, 11342935, 12745742, 11027200, 10038562, 9936031, 5533306,
];

pub(super) fn color(c: u32) -> Color32 {
    rgb(c)
}

const MENU: &str = "pin_category_menu_state";

/// The sidebar hands a right-clicked category header to [`RustCord::category_menu`].
pub(super) fn open_category_menu(ctx: &egui::Context, index: usize, at: egui::Pos2) {
    // (Asked before the lock: inside `data_mut` it would wait for itself for ever.)
    let now = ctx.cumulative_pass_nr();
    ctx.data_mut(|d| d.insert_temp(egui::Id::new(MENU), (index, at, now)));
}

/// The DM menu's Pin DMs submenu (Vencord: categories or Add Category, then Unpin, and Move Up/Down in Custom order).
pub(super) fn pin_menu(pins: &Pins, channel: Id) -> Row<DmAction> {
    let mut rows = Vec::new();
    match pins.categories.iter().position(|c| c.channels.contains(&channel)) {
        None => {
            rows.push(item(None, crate::i18n::tr("Add Category"), DmAction::PinNew));
            if !pins.categories.is_empty() {
                rows.push(Row::Sep);
            }
            rows.extend(pins.categories.iter().enumerate().map(|(i, c)| item(None, &c.name, DmAction::Pin(i))));
        }
        Some(i) => {
            rows.push(item(None, crate::i18n::tr("Unpin DM"), DmAction::Unpin));
            if pins.custom {
                let channels = &pins.categories[i].channels;
                let from = channels.iter().position(|&c| c == channel).unwrap_or(0);
                if from > 0 {
                    rows.push(item(None, crate::i18n::tr("Move Up"), DmAction::Move(i, from, from - 1)));
                }
                if from + 1 < channels.len() {
                    rows.push(item(None, crate::i18n::tr("Move Down"), DmAction::Move(i, from, from + 1)));
                }
            }
        }
    }
    Row::Sub { glyph: Some(icon::PIN), label: crate::i18n::tr("Pin DMs").into(), sub: None, rows }
}

/// Draw a category heading (Discord header spacing); click toggles collapse.
pub(super) fn header(ui: &mut Ui, id_salt: impl std::hash::Hash, rect: Rect, label: &str, color: Color32, collapsed: bool) -> Response {
    let resp = ui.interact(rect, ui.id().with(("pin_header", id_salt)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
    super::a11y(&resp, egui::WidgetType::Button, label);
    let font = medium(14.0);
    let mut job = egui::text::LayoutJob::single_section(label.to_string(), egui::TextFormat { font_id: font, color, ..Default::default() });
    job.wrap.max_width = (rect.width() - 40.0).max(0.0);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    job.wrap.overflow_character = Some('…');
    let galley = ui.fonts(|f| f.layout_job(job));
    let y = rect.center().y;
    let p = ui.painter_at(rect);
    p.galley(pos2(rect.left() + 16.0, y - galley.size().y / 2.0), galley.clone(), color);
    let chevron = if collapsed { icon::CHEVRON } else { icon::CHEVRON_DOWN };
    let x = (rect.left() + 16.0 + galley.size().x + 8.0).min(rect.right() - 16.0);
    p.text(pos2(x, y), Align2::LEFT_CENTER, chevron, icon_font(12.0), color);
    resp
}

impl RustCord {
    pub(super) fn dm_pins(&self) -> Option<Pins> {
        let me = self.store.me_id()?;
        let e = self.rencord.enabled("PinDMs")?;
        match Pins::load(&e.settings, me) {
            Ok(p) => Some(p),
            Err(e) => {
                log::warn!("{e}");
                None
            }
        }
    }

    /// The DM list from the top. A collapsed category still shows the DM
    /// that's open and those with new messages.
    pub(super) fn dm_rows(&self, pins: &Pins) -> Vec<DmRow> {
        let open = self.current_channel.filter(|_| !self.friends_open);
        pins.rows(self.store.dm_list().to_vec(), &self.store.pinned_dms, |c| Some(c) == open || self.store.mentions(c) > 0)
    }

    /// The DMs the list shows, from the top.
    pub(super) fn dms_shown(&self) -> Vec<Id> {
        let rows = self.dm_rows(&self.dm_pins().unwrap_or_default());
        rows.into_iter().filter_map(|r| if let DmRow::Channel(id) = r { Some(id) } else { None }).collect()
    }

    pub(super) fn save_dm_pins(&mut self, pins: Pins) {
        let Some(me) = self.store.me_id() else { return };
        let Some(e) = self.rencord.enabled("PinDMs") else { return };
        if Pins::load(&e.settings, me).is_err() {
            log::warn!("PinDMs: refusing to overwrite unreadable category data");
            return;
        }
        match pins.encode() {
            Ok(value) => {
                let Some(i) = self.rencord.entries().iter().position(|e| e.meta.id == "PinDMs") else { return };
                self.rencord.set_setting(i, CATEGORIES, value);
            }
            Err(e) => log::warn!("PinDMs: couldn't encode categories: {e}"),
        }
    }

    pub(super) fn toggle_dm_section(&mut self, collapsed: bool) {
        let Some(i) = self.rencord.entries().iter().position(|e| e.meta.id == "PinDMs") else { return };
        self.rencord.set_setting(i, DM_COLLAPSED, SettingValue::Bool(!collapsed));
    }

    pub fn category_ui(&mut self, ctx: &egui::Context) {
        let Some(me) = self.store.me_id() else { return };
        ctx.data_mut(|d| d.insert_temp(egui::Id::new("pin_dms_me"), me));
        let Some(mut draft) = draft(ctx).filter(|_| self.dm_pins().is_some()) else { return };
        let t = self.theme.clone();
        let mut close = !ctx.memory(|m| m.any_popup_open()) && ctx.input(|i| i.key_pressed(egui::Key::Escape));
        let mut confirm = false;
        const W: f32 = 440.0;
        let edit = draft.category.is_some();
        let title = if edit { "Edit Category" } else { "New Category" };
        let action = if edit { "Save" } else { "Create" };
        close |= super::guild_pages::modal_frame(ctx, &t, "pin_dms_category", W, |ui| {
            ui.set_width(W);
            ui.add_space(20.0);
            ui.horizontal(|ui| {
                ui.add_space(20.0);
                ui.label(egui::RichText::new(crate::i18n::tr(title)).font(bold_font(22.0)).color(t.header_primary));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add_space(20.0);
                    let (cr, _) = ui.allocate_exact_size(vec2(28.0, 28.0), Sense::hover());
                    close |= super::guild_pages::close_button(ui, &t, cr.center(), "pin_dms_category_close");
                });
            });
            ui.add_space(18.0);
            let margin = Margin::symmetric(20.0, 0.0);
            egui::Frame::none().inner_margin(margin).show(ui, |ui| {
                ui.label(egui::RichText::new(crate::i18n::tr("Name")).font(medium(14.0)).color(t.text_muted));
                ui.add_space(8.0);
                egui::Frame::none().fill(t.input_bg).stroke(Stroke::new(1.0_f32, t.border_subtle)).rounding(8.0).inner_margin(Margin::symmetric(12.0, 8.0)).show(ui, |ui| {
                    let r = ui.add(egui::TextEdit::singleline(&mut draft.name).id(egui::Id::new("pin_dms_category_name")).frame(false).char_limit(100).desired_width(f32::INFINITY).font(FontId::proportional(16.0)).text_color(t.text_normal));
                    if ctx.cumulative_pass_nr() <= draft.opened + 1 {
                        r.request_focus();
                    }
                    confirm |= r.lost_focus() && ctx.input(|i| i.key_pressed(egui::Key::Enter));
                });
                ui.add_space(16.0);
                ui.label(egui::RichText::new(crate::i18n::tr("Color")).font(medium(14.0)).color(t.text_muted));
                ui.add_space(8.0);
                for row in SWATCHES.chunks(10) {
                    ui.horizontal(|ui| {
                        for &c in row {
                            let (rect, r) = ui.allocate_exact_size(vec2(28.0, 28.0), Sense::click());
                            let r = r.on_hover_cursor(CursorIcon::PointingHand);
                            ui.painter().rect_filled(rect, 4.0, color(c));
                            if draft.color == c {
                                let luma = ((c >> 16) & 0xff) * 299 + ((c >> 8) & 0xff) * 587 + (c & 0xff) * 114;
                                let check = if luma > 160_000 { Color32::BLACK } else { Color32::WHITE };
                                ui.painter().text(rect.center(), Align2::CENTER_CENTER, icon::CHECK, icon_font(16.0), check);
                            }
                            if r.clicked() {
                                draft.color = c;
                            }
                        }
                    });
                }
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    let c = draft.color;
                    ui.label(egui::RichText::new(format!("#{c:06x}")).font(FontId::monospace(13.0)).color(t.text_muted));
                    let mut srgb = [((c >> 16) as u8), ((c >> 8) as u8), (c as u8)];
                    if egui::color_picker::color_edit_button_srgb(ui, &mut srgb).changed() {
                        draft.color = u32::from(srgb[0]) << 16 | u32::from(srgb[1]) << 8 | u32::from(srgb[2]);
                    }
                });
                ui.add_space(24.0);
                let can = !draft.name.trim().is_empty();
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let bw = ((ui.available_width() - 8.0) / 2.0).max(0.0);
                    if Button::secondary(crate::i18n::tr("Cancel")).width(bw).show(ui, &t).clicked() {
                        close = true;
                    }
                    confirm |= Button::primary(crate::i18n::tr(action)).enabled(can).width(bw).show(ui, &t).clicked();
                });
                ui.add_space(20.0);
            });
        });
        if ctx.cumulative_pass_nr() <= draft.opened + 1 {
            ctx.memory_mut(|m| m.request_focus(egui::Id::new("pin_dms_category_name")));
        }
        if confirm && !draft.name.trim().is_empty() {
            if let Some(mut pins) = self.dm_pins() {
                let name = draft.name.trim().to_string();
                if let Some(i) = draft.category.filter(|&i| i < pins.categories.len()) {
                    pins.categories[i].name = name;
                    pins.categories[i].color = draft.color;
                } else {
                    let mut channels = Vec::new();
                    if let Some(channel) = draft.channel {
                        pins.pin(channel, None);
                        channels.push(channel);
                    }
                    pins.categories.push(Category { id: new_id(), name, color: draft.color, channels, collapsed: false });
                }
                self.save_dm_pins(pins);
            }
            close = true;
        }
        if close {
            set_draft(ctx, None);
        } else {
            set_draft(ctx, Some(draft));
        }
    }

    /// Right-clicked category header; the sidebar records the anchor in temp memory.
    pub fn category_menu(&mut self, ctx: &egui::Context) {
        self.delete_category_confirm(ctx);
        let menu_id = egui::Id::new(MENU);
        let Some((index, at, opened)) = ctx.data(|d| d.get_temp::<(usize, egui::Pos2, u64)>(menu_id)) else { return };
        let Some(pins) = self.dm_pins() else {
            ctx.data_mut(|d| {
                d.remove_temp::<(usize, egui::Pos2, u64)>(menu_id);
            });
            return;
        };
        if index >= pins.categories.len() {
            ctx.data_mut(|d| {
                d.remove_temp::<(usize, egui::Pos2, u64)>(menu_id);
            });
            return;
        }
        let t = self.theme.clone();
        let mut rows = vec![item(None, crate::i18n::tr("Edit Category"), DmAction::Edit(index))];
        if index > 0 {
            rows.push(item(None, crate::i18n::tr("Move Up"), DmAction::MoveCategory(index, -1)));
        }
        if index + 1 < pins.categories.len() {
            rows.push(item(None, crate::i18n::tr("Move Down"), DmAction::MoveCategory(index, 1)));
        }
        rows.push(Row::Sep);
        rows.push(Row::Item { glyph: None, label: crate::i18n::tr("Delete Category").into(), sub: None, act: DmAction::Delete(index), danger: true, enabled: true });
        let mut pick = None;
        let mut rects = Vec::new();
        draw_menu(ctx, &t, egui::Id::new("pin_category_menu"), at, &rows, 0, &mut pick, &mut rects);
        if let Some(action) = pick {
            ctx.data_mut(|d| {
                d.remove_temp::<(usize, egui::Pos2, u64)>(menu_id);
            });
            match action {
                DmAction::Delete(i) => {
                    if let Some(me) = self.store.me_id() {
                        ctx.data_mut(|d| d.insert_temp(delete_tag(me), i));
                    }
                }
                a => self.pin_dm_action(pins, Id::default(), a),
            }
        } else if dismiss(ctx, opened, &rects) {
            ctx.data_mut(|d| {
                d.remove_temp::<(usize, egui::Pos2, u64)>(menu_id);
            });
        }
    }

    fn delete_category_confirm(&mut self, ctx: &egui::Context) {
        let Some(me) = self.store.me_id() else { return };
        let id = delete_tag(me);
        let Some(index) = ctx.data(|d| d.get_temp::<usize>(id)) else { return };
        let Some(cat_name) = self.dm_pins().and_then(|p| p.categories.get(index).map(|c| c.name.clone())) else {
            ctx.data_mut(|d| {
                d.remove_temp::<usize>(id);
            });
            return;
        };
        let t = self.theme.clone();
        let answer = Alert::new("pin_dms_delete", crate::i18n::tr("Delete Category?"), Button::critical("Delete")).order(egui::Order::Tooltip).show(ctx, &t, |ui| {
            ui.label(egui::RichText::new(format!("Delete \"{cat_name}\"? Its DMs will return to Direct Messages.")).color(t.text_normal));
        });
        if answer.confirm {
            if let Some(mut pins) = self.dm_pins() {
                if index < pins.categories.len() {
                    pins.categories.remove(index);
                    self.save_dm_pins(pins);
                }
            }
        }
        if answer.confirm || answer.cancel {
            ctx.data_mut(|d| {
                d.remove_temp::<usize>(id);
            });
        }
    }

    pub(super) fn pin_dm_action(&mut self, mut pins: Pins, id: Id, action: DmAction) {
        if let Some(me) = self.store.me_id() {
            self.ctx.data_mut(|d| d.insert_temp(egui::Id::new("pin_dms_me"), me));
        }
        match action {
            DmAction::Native(_) => {}
            DmAction::Pin(category) => { pins.pin(id, Some(category)); self.save_dm_pins(pins); }
            DmAction::PinNew => set_draft(&self.ctx, Some(Draft { category: None, channel: Some(id), name: format!("Pin Category {}", pins.categories.len() + 1), color: DEFAULT_COLOR, opened: self.ctx.cumulative_pass_nr() })),
            DmAction::Unpin => { pins.pin(id, None); self.save_dm_pins(pins); }
            DmAction::Move(category, from, to) => {
                if category < pins.categories.len() && from < pins.categories[category].channels.len() && to < pins.categories[category].channels.len() {
                    pins.categories[category].channels.swap(from, to);
                    self.save_dm_pins(pins);
                }
            }
            DmAction::Edit(category) => {
                if let Some(c) = pins.categories.get(category) {
                    set_draft(&self.ctx, Some(Draft { category: Some(category), channel: None, name: c.name.clone(), color: c.color, opened: self.ctx.cumulative_pass_nr() }));
                }
            }
            DmAction::MoveCategory(category, dir) => {
                let to = category as isize + dir;
                if to >= 0 && (to as usize) < pins.categories.len() {
                    pins.categories.swap(category, to as usize);
                    self.save_dm_pins(pins);
                }
            }
            DmAction::Delete(category) => {
                if category < pins.categories.len() {
                    pins.categories.remove(category);
                    self.save_dm_pins(pins);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rencord::PluginSettings;

    /// Right-clicking a category froze RustCord: egui's lock was asked for by
    /// whoever already held it.
    #[test]
    fn a_right_clicked_category_gets_its_menu() {
        let ctx = egui::Context::default();
        let (done, opened) = std::sync::mpsc::channel();
        let theirs = ctx.clone();
        std::thread::spawn(move || {
            open_category_menu(&theirs, 2, pos2(5.0, 6.0));
            let _ = done.send(());
        });
        opened.recv_timeout(std::time::Duration::from_secs(5)).expect("the menu never opened: RustCord hangs");
        assert_eq!(ctx.data(|d| d.get_temp::<(usize, egui::Pos2, u64)>(egui::Id::new(MENU))), Some((2, pos2(5.0, 6.0), 0)));
    }

    #[test]
    fn custom_menu_swaps_the_right_dm_and_last_message_hides_move_actions() {
        let mut settings = PluginSettings::default();
        settings.set(CATEGORIES, SettingValue::Text(r#"{"1":[{"id":"x","name":"Team","color":42,"channels":["5","6"]}]}"#.into()));
        let mut pins = Pins::load(&settings, Id(1)).unwrap();
        let actions = |pins: &Pins| {
            let Row::Sub { rows, .. } = pin_menu(pins, Id(6)) else { panic!() };
            rows.into_iter().filter_map(|r| match r {
                Row::Item { act: DmAction::Move(c, from, to), .. } => Some((c, from, to)),
                _ => None,
            }).collect::<Vec<_>>()
        };
        assert!(actions(&pins).is_empty());
        pins.custom = true;
        assert_eq!(actions(&pins), [(0, 1, 0)]);
    }
}
