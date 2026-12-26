//! Discord's pills over a server's channel list: a red "1 New Mention" when a
//! channel that pinged you is scrolled out of view, a grey "New Unreads" when
//! only unread ones are. A click scrolls the list to the nearest one.
//!
//! Which pill shows, where, and how far a click scrolls follow Project
//! Phoenix's `channel_unread_bar.rs` (see THIRD_PARTY_NOTICES.md).

use super::motion;
use crate::style::{bold_font, icon, icon_font, Theme};
use discord::model::Id;
use eframe::egui::{self, pos2, vec2, Align2, Color32, CursorIcon, Rect, Sense, Stroke, Ui};

/// A click leaves the channel this far inside the list's edge.
const JUMP_PAD: f32 = 32.0;
const JUMP_SECS: f64 = 0.45;
const SLIDE_SECS: f32 = 0.2;
const HEIGHT: f32 = 26.0;
/// Discord's `--background-feedback-notification`, as on the server rail's "NEW".
const MENTION_RED: Color32 = Color32::from_rgb(210, 45, 57);

/// A channel or thread in the list with something new in it.
#[derive(Clone, Copy, Debug)]
pub struct Row {
    pub rect: Rect,
    pub unread: bool,
    pub mentions: u32,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum What {
    Unread,
    Mentions(u32),
}

/// What a pill says, and the row it scrolls to.
type Pill = Option<(What, Rect)>;

/// The pills for the top and the bottom of `view`. A side says "mentions"
/// while no mentioned channel is in view, else "unreads" while no unread one
/// is; both show only when that's news on both sides (mentions win).
fn pick(rows: &[Row], view: Rect) -> (Pill, Pill) {
    let above = |r: &&Row| r.rect.top() < view.top();
    let below = |r: &&Row| r.rect.top() >= view.top() && r.rect.bottom() > view.bottom();
    let seen = |r: &&Row| !above(r) && !below(r);
    let mention_seen = rows.iter().filter(seen).any(|r| r.mentions > 0);
    let unread_seen = rows.iter().filter(seen).any(|r| r.unread);
    // (Nearest to the view first.)
    let side = |side: &[&Row]| -> Pill {
        let mentions: u32 = side.iter().map(|r| r.mentions).sum();
        if let Some(r) = side.iter().find(|r| r.mentions > 0).filter(|_| !mention_seen) {
            return Some((What::Mentions(mentions), r.rect));
        }
        side.iter().find(|r| r.unread).filter(|_| !unread_seen).map(|r| (What::Unread, r.rect))
    };
    let top = side(&rows.iter().rev().filter(above).collect::<Vec<_>>());
    let bottom = side(&rows.iter().filter(below).collect::<Vec<_>>());
    let is_mention = |p: &Pill| matches!(p, Some((What::Mentions(_), _)));
    let top_shows = bottom.is_none() || (is_mention(&top) && !is_mention(&bottom));
    let bottom_shows = is_mention(&bottom) || !(top.is_some() && top_shows);
    (top.filter(|_| top_shows), bottom.filter(|_| bottom_shows))
}

/// The scroll offset that brings `row` into `view`, from `offset`.
fn target(row: Rect, view: Rect, offset: f32, max: f32) -> f32 {
    let by = if row.top() < view.top() + JUMP_PAD {
        row.top() - view.top() - JUMP_PAD
    } else if row.bottom() > view.bottom() - JUMP_PAD {
        row.bottom() - view.bottom() + JUMP_PAD
    } else {
        0.0
    };
    (offset + by).clamp(0.0, max.max(0.0))
}

/// A list on its way to a channel: from, to, and when it set off.
type Jump = (f32, f32, f64);

fn jump_id(guild: Id) -> egui::Id {
    egui::Id::new(("channel_pill_jump", guild))
}

/// Where `guild`'s list is while a click on a pill scrolls it (None when
/// nothing does). Turning the wheel takes over.
pub fn jump_offset(ctx: &egui::Context, guild: Id) -> Option<f32> {
    let (from, to, since) = ctx.data(|d| d.get_temp::<Jump>(jump_id(guild)))?;
    let (now, wheel) = ctx.input(|i| (i.time, i.raw_scroll_delta.y != 0.0));
    let done = if motion::enabled() { ((now - since) / JUMP_SECS).clamp(0.0, 1.0) as f32 } else { 1.0 };
    if done >= 1.0 || wheel {
        ctx.data_mut(|d| d.remove::<Jump>(jump_id(guild)));
    }
    if wheel {
        return None;
    }
    ctx.request_repaint();
    Some(from + (to - from) * motion::ease_out(done))
}

/// Draws the pills over the list (after its rows, so they take the click).
/// `view` is the part of the list you see, `offset` how far it's scrolled
/// and `max` how far it can be.
pub fn show(ui: &Ui, t: &Theme, guild: Id, rows: &[Row], view: Rect, offset: f32, max: f32) {
    let (top, bottom) = pick(rows, view);
    for (pill, at_top) in [(top, true), (bottom, false)] {
        let id = egui::Id::new(("channel_unread_pill", guild, at_top));
        // (What it said stays on it while it slides away.)
        let last = if let Some((what, _)) = pill {
            ui.ctx().data_mut(|d| d.insert_temp(id, what));
            Some(what)
        } else {
            ui.ctx().data(|d| d.get_temp::<What>(id))
        };
        let shown = ui.ctx().animate_bool_with_time(id.with("slide"), pill.is_some(), if motion::enabled() { SLIDE_SECS } else { 0.0 });
        let Some(what) = last.filter(|_| shown > 0.0) else { continue };
        let resp = draw(ui, t, id, what, view, at_top, motion::ease_out(shown), pill.is_some());
        if let (true, Some((_, row))) = (resp.clicked(), pill) {
            let jump: Jump = (offset, target(row, view, offset, max), ui.input(|i| i.time));
            ui.ctx().data_mut(|d| d.insert_temp(jump_id(guild), jump));
            ui.ctx().request_repaint();
        }
    }
}

fn label(what: What) -> String {
    match what {
        What::Unread => crate::i18n::tr("New Unreads").to_string(),
        What::Mentions(1) => crate::i18n::tr("1 New Mention").to_string(),
        What::Mentions(n) => crate::i18n::trf("{n} New Mentions", &[("n", &n)]),
    }
}

#[allow(clippy::too_many_arguments)]
fn draw(ui: &Ui, t: &Theme, id: egui::Id, what: What, view: Rect, at_top: bool, shown: f32, live: bool) -> egui::Response {
    let mention = matches!(what, What::Mentions(_));
    let fg = if mention { Color32::WHITE } else { t.header_primary };
    let text = label(what);
    let galley = ui.painter().layout_no_wrap(text.to_uppercase(), bold_font(12.0), fg);
    let mark = if mention { 0.0 } else { 16.0 };
    let size = vec2(galley.size().x + mark + 20.0, HEIGHT);
    let slide = (1.0 - shown) * (HEIGHT + 12.0);
    let y = if at_top { view.top() + 8.0 - slide } else { view.bottom() - 8.0 - HEIGHT + slide };
    let rect = Rect::from_min_size(pos2((view.center().x - size.x / 2.0).round(), y), size);
    let resp = ui.interact(rect.intersect(view), id, if live { Sense::click() } else { Sense::hover() });
    super::a11y(&resp, egui::WidgetType::Button, &text);
    let p = ui.painter().with_clip_rect(view);
    p.add(egui::Shape::rect_filled(rect.translate(vec2(0.0, 4.0)).expand(2.0), HEIGHT / 2.0 + 2.0, Color32::from_black_alpha(40)));
    let fill = if mention { MENTION_RED } else { t.surface_high };
    p.rect(rect, HEIGHT / 2.0, if resp.hovered() { super::over(fill, crate::style::overlay(0.08)) } else { fill }, Stroke::new(1.0_f32, t.border_subtle));
    if !mention {
        let at = pos2(rect.left() + 17.0, rect.center().y);
        if at_top {
            // (The icon font has no chevron up.)
            let (l, m, r) = (at + vec2(-4.0, 2.0), at + vec2(0.0, -2.0), at + vec2(4.0, 2.0));
            p.line_segment([l, m], Stroke::new(1.5_f32, fg));
            p.line_segment([m, r], Stroke::new(1.5_f32, fg));
        } else {
            p.text(at, Align2::CENTER_CENTER, icon::CHEVRON_DOWN, icon_font(9.0), fg);
        }
    }
    p.galley(pos2(rect.left() + 10.0 + mark, rect.center().y - galley.size().y / 2.0), galley, fg);
    if live { resp.on_hover_cursor(CursorIcon::PointingHand) } else { resp }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VIEW: Rect = Rect { min: pos2(0.0, 100.0), max: pos2(240.0, 500.0) };

    fn row(top: f32, unread: bool, mentions: u32) -> Row {
        Row { rect: Rect::from_min_size(pos2(0.0, top), vec2(240.0, 34.0)), unread, mentions }
    }

    fn whats(rows: &[Row]) -> (Option<What>, Option<What>) {
        let (top, bottom) = pick(rows, VIEW);
        (top.map(|p| p.0), bottom.map(|p| p.0))
    }

    #[test]
    fn a_mention_out_of_view_shows_its_count_on_its_side() {
        assert_eq!(whats(&[row(900.0, true, 1)]), (None, Some(What::Mentions(1))));
        assert_eq!(whats(&[row(-200.0, true, 1)]), (Some(What::Mentions(1)), None));
        // Every mention that way counts, and the pill goes to the nearest.
        let rows = [row(-300.0, true, 2), row(-50.0, true, 3)];
        let (top, _) = pick(&rows, VIEW);
        assert_eq!(top, Some((What::Mentions(5), rows[1].rect)));
        let rows = [row(600.0, true, 2), row(900.0, true, 3)];
        let (_, bottom) = pick(&rows, VIEW);
        assert_eq!(bottom, Some((What::Mentions(5), rows[0].rect)));
    }

    #[test]
    fn nothing_shows_for_what_is_already_in_view() {
        assert_eq!(whats(&[]), (None, None));
        assert_eq!(whats(&[row(200.0, true, 1)]), (None, None));
        assert_eq!(whats(&[row(200.0, true, 1), row(900.0, true, 4)]), (None, None));
        // An unread channel in view doesn't hide a mention out of it.
        assert_eq!(whats(&[row(200.0, true, 0), row(900.0, true, 1)]), (None, Some(What::Mentions(1))));
        // One cut off by the edge isn't in view.
        assert_eq!(whats(&[row(480.0, true, 1)]), (None, Some(What::Mentions(1))));
        assert_eq!(whats(&[row(90.0, true, 1)]), (Some(What::Mentions(1)), None));
    }

    #[test]
    fn mentions_win_over_unreads_and_one_unread_pill_is_enough() {
        assert_eq!(whats(&[row(900.0, true, 0)]), (None, Some(What::Unread)));
        assert_eq!(whats(&[row(-200.0, true, 0), row(900.0, true, 0)]), (None, Some(What::Unread)));
        assert_eq!(whats(&[row(-200.0, true, 1), row(900.0, true, 0)]), (Some(What::Mentions(1)), None));
        assert_eq!(whats(&[row(-200.0, true, 0), row(900.0, true, 1)]), (None, Some(What::Mentions(1))));
    }

    #[test]
    fn a_click_scrolls_only_as_far_as_the_channel() {
        let rect = |top: f32| row(top, true, 1).rect;
        // Below: its bottom ends 32 px above the list's. Above: its top 32 px under it.
        assert_eq!(target(rect(900.0), VIEW, 50.0, 5000.0), 50.0 + 934.0 - 500.0 + 32.0);
        assert_eq!(target(rect(-200.0), VIEW, 1000.0, 5000.0), 1000.0 - 332.0);
        // Never past either end.
        assert_eq!(target(rect(900.0), VIEW, 50.0, 100.0), 100.0);
        assert_eq!(target(rect(-200.0), VIEW, 10.0, 5000.0), 0.0);
        assert_eq!(target(rect(300.0), VIEW, 77.0, 5000.0), 77.0);
    }

    /// The whole way: a list with a ping far down shows the pill, and
    /// clicking it scrolls that channel into view.
    #[test]
    fn clicking_the_pill_brings_the_pinged_channel_into_view() {
        let ctx = egui::Context::default();
        crate::style::install_fonts(&ctx);
        let t = Theme::default();
        let guild = Id(7);
        let mut time = 0.0;
        let mut pinged = Rect::NOTHING;
        let mut frame = |events: Vec<egui::Event>| {
            time += 0.05;
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(240.0, 400.0))), time: Some(time), events, ..Default::default() };
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().frame(egui::Frame::none()).show(ctx, |ui| {
                    let mut area = egui::ScrollArea::vertical().auto_shrink([false, false]);
                    if let Some(y) = jump_offset(ctx, guild) {
                        area = area.vertical_scroll_offset(y);
                    }
                    let out = area.show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        for i in 0..60 {
                            let (r, _) = ui.allocate_exact_size(vec2(200.0, 34.0), Sense::click());
                            if i == 40 {
                                pinged = r;
                            }
                        }
                    });
                    let rows = [Row { rect: pinged, unread: true, mentions: 1 }];
                    show(ui, &t, guild, &rows, out.inner_rect, out.state.offset.y, out.content_size.y - out.inner_rect.height());
                });
            });
            pinged
        };
        for _ in 0..8 {
            frame(vec![]);
        }
        assert!(frame(vec![]).top() > 400.0, "the ping starts out of view");
        let at = pos2(120.0, 400.0 - 8.0 - HEIGHT / 2.0);
        let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        frame(vec![egui::Event::PointerMoved(at)]);
        frame(vec![button(true)]);
        frame(vec![button(false)]);
        for _ in 0..20 {
            frame(vec![]);
        }
        let r = frame(vec![]);
        assert!(r.top() >= 0.0 && r.bottom() <= 400.0, "the pinged channel is in view after the click: {r:?}");
    }
}
