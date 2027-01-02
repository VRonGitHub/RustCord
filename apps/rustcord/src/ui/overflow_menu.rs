//! The "…" menu an app can put on its messages (Components V2's overflow
//! menu): a grey button whose menu holds more buttons, in groups. As in
//! Discord, the menu stays open on a press until the app has answered.

use super::button::{Look, Size};
use super::chat::UiAction;
use super::embeds::{control_off, emoji_url};
use crate::app::RustCord;
use crate::style::{bold_font, icon, medium, Theme};
use discord::model::{Component, Message};
use eframe::egui::{
    self, pos2, vec2, Align2, Color32, CursorIcon, FontId, Key, Order, Rect, Response, Sense, Ui,
    Vec2,
};

/// The kind of its buttons, and the red ones' style.
const ITEM: u8 = 26;
const DANGER: u8 = 2;

/// The menu's least width inside its padding (Discord: 188 px in all).
const LEAST: f32 = 170.0;
const PAD: f32 = 8.0;
const GAP: f32 = 8.0;

impl RustCord {
    pub(super) fn overflow_menu(
        &self,
        ui: &mut Ui,
        m: &Message,
        c: &Component,
        actions: &mut Vec<UiAction>,
    ) {
        let t = &self.theme;
        let items = || {
            c.groups
                .iter()
                .flat_map(|g| &g.components)
                .filter(|item| item.kind == ITEM)
        };
        if items().next().is_none() {
            return;
        }
        let menu = ui.id().with(("overflow_menu", m.id.0, c.id));
        let open = self.open_select == Some(menu);
        let button = menu_button(ui, t, open);
        if !open {
            if button.clicked() {
                ui.data_mut(|d| d.remove::<bool>(menu));
                actions.push(UiAction::OpenSelect(menu));
            }
            return;
        }
        let waiting = |item: &Component| self.interaction_state(m.id, item.custom_id.as_deref());
        let busy = items().any(|item| waiting(item) == Some(true));
        let was_busy =
            ui.data_mut(|d| std::mem::replace(d.get_temp_mut_or_default::<bool>(menu), busy));
        let mut close = button.clicked() || (was_busy && !busy);

        let previewing = self.store.lurking_in(m.channel_id);
        let id = menu.with("list");
        let (at, pivot) = place(ui, id, button.rect);
        let area = egui::Area::new(id)
            .order(ui.layer_id().order.max(Order::Foreground))
            .fixed_pos(at)
            .pivot(pivot);
        let shown = area
            .constrain_to(ui.ctx().screen_rect().shrink(8.0))
            .show(ui.ctx(), |ui| {
                super::scroll::menu(ui, super::ctx_menu_frame(t), |ui| {
                    super::menu_width(ui, LEAST);
                    ui.spacing_mut().item_spacing = Vec2::ZERO;
                    for (i, group) in c.groups.iter().enumerate() {
                        if i > 0 {
                            super::ctx_separator(ui, t);
                        }
                        if let Some(label) = group.label.as_deref().filter(|l| !l.is_empty()) {
                            let (r, _) = ui.allocate_exact_size(
                                vec2(ui.available_width(), 28.0),
                                Sense::hover(),
                            );
                            super::paint_text_emoji(
                                ui,
                                &ui.painter_at(r.shrink2(vec2(PAD, 0.0))),
                                pos2(r.left() + PAD, r.center().y),
                                label,
                                bold_font(12.0),
                                t.text_muted,
                            );
                        }
                        for item in group.components.iter().filter(|item| item.kind == ITEM) {
                            let state = waiting(item);
                            let resp = row(
                                ui,
                                t,
                                item,
                                control_off(item, state.is_some(), previewing),
                                state == Some(true),
                            );
                            if let Some(url) = item.url.as_deref().filter(|_| item.is_link()) {
                                if super::leaving::link_clicked(&resp, url) {
                                    actions.push(UiAction::OpenUrl(url.to_owned()));
                                    close = true;
                                }
                            } else if resp.clicked() {
                                let custom_id = item.custom_id.clone().unwrap_or_default();
                                actions.push(UiAction::Interact {
                                    channel: m.channel_id,
                                    msg: m.id,
                                    component_type: ITEM,
                                    custom_id,
                                    values: None,
                                });
                            }
                        }
                    }
                });
            });
        let (host, list) = (ui.layer_id(), shown.response.layer_id);
        if host.order == list.order {
            ui.ctx().set_sublayer(host, list);
        }
        close |= shown.response.clicked_elsewhere() && !button.clicked();
        if close || ui.input(|i| i.key_pressed(Key::Escape)) {
            actions.push(UiAction::CloseSelect(menu));
        }
    }
}

/// The button: 32 px, grey like an app's secondary ones.
fn menu_button(ui: &mut Ui, t: &Theme, open: bool) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(32.0, 32.0), Sense::click());
    super::a11y(
        &resp,
        egui::WidgetType::Button,
        crate::i18n::tr("More Options"),
    );
    let state = if resp.is_pointer_button_down_on() {
        2
    } else {
        usize::from(open || resp.hovered())
    };
    let (fill, edge, ink) = Look::Secondary.colors(t, state);
    super::button::paint(ui.painter(), rect, Size::Sm, fill, edge);
    super::paint_icon(
        ui.painter(),
        Rect::from_center_size(rect.center(), vec2(18.0, 18.0)),
        icon::MORE,
        ink,
    );
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// Where the menu goes: below the button, or above it without room there.
fn place(ui: &Ui, menu: egui::Id, button: Rect) -> (egui::Pos2, Align2) {
    let height = ui
        .memory(|mem| mem.area_rect(menu))
        .map_or(0.0, |r| r.height());
    let screen = ui.ctx().screen_rect().shrink(8.0);
    let (below, above) = (
        screen.bottom() - button.bottom() - GAP,
        button.top() - GAP - screen.top(),
    );
    if height <= below || below >= above {
        (button.left_bottom() + vec2(0.0, GAP), Align2::LEFT_TOP)
    } else {
        (button.left_top() - vec2(0.0, GAP), Align2::LEFT_BOTTOM)
    }
}

/// One of its buttons: an emoji, the label with what it's about in small
/// under it, and a mark on a link. `loading`: pressed, its app hasn't
/// answered yet.
fn row(ui: &mut Ui, t: &Theme, item: &Component, off: bool, loading: bool) -> Response {
    let label = item.label.as_deref().unwrap_or_default();
    let emoji = item.emoji.as_ref().and_then(emoji_url);
    let (before, after) = (
        if emoji.is_some() { 28.0 } else { 0.0 },
        if item.is_link() { 28.0 } else { 0.0 },
    );
    let about = item.description.as_deref().filter(|d| !d.is_empty());
    let (font, small) = (medium(14.0), FontId::proportional(12.0));
    let widest = super::text_emoji_width(ui, label, &font)
        .max(about.map_or(0.0, |d| super::text_emoji_width(ui, d, &small)));
    super::menu_row_needs(ui, 2.0 * PAD + before + widest + after);

    let room = ui.available_width() - 2.0 * PAD - before - after;
    let about = about.map(|d| {
        let mut job =
            egui::text::LayoutJob::simple(d.to_owned(), small, Color32::PLACEHOLDER, room);
        (job.wrap.max_rows, job.wrap.overflow_character) = (3, Some('…'));
        ui.painter().layout_job(job)
    });
    let height = (2.0 * PAD + 18.0 + about.as_ref().map_or(0.0, |d| d.size().y))
        .max(if emoji.is_some() { 36.0 } else { 0.0 });
    let (r, resp) = ui.allocate_exact_size(
        vec2(ui.available_width(), height),
        if off { Sense::hover() } else { Sense::click() },
    );
    super::a11y(&resp, egui::WidgetType::Button, label);
    let (danger, hovered) = (item.style == Some(DANGER), resp.hovered() && !off);
    if hovered {
        ui.painter()
            .rect_filled(r, 4.0, if danger { t.danger } else { t.bg_hover });
    }
    if loading {
        super::interactions::loading_dots(ui, r.center(), t.text_normal);
        return resp;
    }
    let fade = if off { 0.5 } else { 1.0 };
    let (ink, soft) = match (danger, hovered) {
        (true, true) => (Color32::WHITE, Color32::WHITE),
        (true, false) => (super::MENU_DANGER, t.text_muted),
        _ => (t.header_primary, t.text_muted),
    };
    let x = r.left() + PAD + before;
    if let Some(url) = emoji {
        let at =
            Rect::from_center_size(pos2(r.left() + PAD + 10.0, r.center().y), vec2(20.0, 20.0));
        super::paint_contained(
            ui,
            at,
            egui::Image::new(url).tint(Color32::WHITE.gamma_multiply(fade)),
        );
    }
    let text = ui.painter_at(Rect::from_min_max(
        pos2(x, r.top()),
        pos2(x + room, r.bottom()),
    ));
    // (In the middle, with the line about it 18 px lower.)
    let top = r.center().y - (18.0 + about.as_ref().map_or(0.0, |d| d.size().y)) / 2.0;
    super::paint_text_emoji(
        ui,
        &text,
        pos2(x, top + 9.0),
        label,
        font,
        ink.gamma_multiply(fade),
    );
    if let Some(about) = about {
        text.galley(pos2(x, top + 18.0), about, soft.gamma_multiply(fade));
    }
    if item.is_link() {
        let at =
            Rect::from_center_size(pos2(r.right() - PAD - 8.0, r.center().y), vec2(16.0, 16.0));
        super::paint_icon(
            ui.painter(),
            at,
            icon::OPEN_EXTERNAL,
            ink.gamma_multiply(fade),
        );
    }
    resp.on_hover_cursor(if off {
        CursorIcon::NotAllowed
    } else {
        CursorIcon::PointingHand
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{Event, Modifiers, PointerButton, RawInput};

    /// Laid out with its "…" open, a menu shows all its buttons below it, and
    /// above it where the window ends.
    #[test]
    fn the_menu_opens_where_there_is_room() {
        let ctx = egui::Context::default();
        let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(600.0, 400.0));
        let input = || RawInput {
            screen_rect: Some(screen),
            ..Default::default()
        };
        let id = egui::Id::new("menu");
        for (y, below) in [(40.0, true), (360.0, false)] {
            let button = Rect::from_min_size(pos2(100.0, y), vec2(32.0, 32.0));
            let mut at = None;
            for _ in 0..3 {
                let _ = ctx.run(input(), |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let (pos, pivot) = place(ui, id, button);
                        let shown = egui::Area::new(id)
                            .order(Order::Foreground)
                            .fixed_pos(pos)
                            .pivot(pivot)
                            .show(ctx, |ui| ui.allocate_space(vec2(180.0, 120.0)));
                        at = Some(shown.response.rect);
                    });
                });
            }
            let at = at.unwrap();
            assert_eq!(at.left(), 100.0);
            assert!(
                if below {
                    at.top() == button.bottom() + GAP
                } else {
                    at.bottom() == button.top() - GAP
                },
                "{at:?}"
            );
        }
    }

    /// A button that is switched off takes no click, and one that is on does.
    #[test]
    fn a_row_takes_clicks_only_while_it_is_on() {
        let ctx = egui::Context::default();
        crate::style::install_fonts(&ctx);
        let item: Component = serde_json::from_value(serde_json::json!({ "type": 26, "id": 4, "custom_id": "keep", "label": "Keep", "description": "Nothing changes" })).unwrap();
        for off in [false, true] {
            let mut clicks = 0;
            for down in [None, Some(true), Some(false)] {
                let at = pos2(40.0, 30.0);
                let events = [Event::PointerMoved(at)]
                    .into_iter()
                    .chain(down.map(|pressed| Event::PointerButton {
                        pos: at,
                        button: PointerButton::Primary,
                        pressed,
                        modifiers: Modifiers::NONE,
                    }));
                let input = RawInput {
                    screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, 300.0))),
                    events: events.collect(),
                    ..Default::default()
                };
                let _ = ctx.run(input, |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        clicks +=
                            usize::from(row(ui, &Theme::default(), &item, off, false).clicked())
                    });
                });
            }
            assert_eq!(clicks > 0, !off, "off: {off}");
        }
    }
}
