//! The account menu's status flyout, with Discord's "for how long" submenu.

use eframe::egui::{self, pos2, vec2, Align2, Color32, FontId, Frame, Order, Rect, Sense, Stroke, Ui};

use super::{icon, icon_font, paint_status_dot};
use crate::style::Theme;

/// A status picked: which, and for how long (ms; `None` is "Forever").
pub(super) struct Pick {
    pub status: &'static str,
    pub duration: Option<u64>,
}

impl Pick {
    /// When it ends (Unix ms, 0 for never).
    pub fn until(&self, now: u64) -> u64 {
        self.duration.map_or(0, |d| now + d)
    }
}

const MINUTE: u64 = 60_000;
const HOUR: u64 = 60 * MINUTE;

fn durations() -> [(Option<u64>, &'static str); 6] {
    use crate::i18n::tr;
    [
        (Some(15 * MINUTE), tr("For 15 Minutes")),
        (Some(HOUR), tr("For 1 Hour")),
        (Some(8 * HOUR), tr("For 8 Hours")),
        (Some(24 * HOUR), tr("For 24 Hours")),
        (Some(72 * HOUR), tr("For 3 Days")),
        (None, tr("Forever")),
    ]
}

/// "Until 5:51 PM", or with the day when the end isn't today.
fn until_line(end: chrono::DateTime<chrono::Local>, today: chrono::NaiveDate) -> String {
    use crate::dates::{format, Format};
    let time = format(&end, Format::ClockTime);
    match (end.date_naive() - today).num_days() {
        0 => crate::i18n::trf("Until {timeString}", &[("timeString", &time)]),
        days => {
            let date = if days == 1 { crate::i18n::tr("tomorrow").to_string() } else { format(&end, Format::Date) };
            crate::i18n::trf("Until {dateString} at {timeString}", &[("dateString", &date), ("timeString", &time)])
        }
    }
}

/// What the submenu is open beside: a status, and its row's top right.
fn sub_id() -> egui::Id {
    egui::Id::new("status_duration_sub")
}

/// The flyout's rows. `current` is the status picked, `until` its end.
pub(super) fn rows(ui: &mut Ui, t: &Theme, current: &str, until: Option<u64>, font: &FontId) -> Option<Pick> {
    use crate::i18n::tr;
    let overlay = Color32::from_rgba_unmultiplied(148, 156, 169, 41);
    let ends = until
        .and_then(|e| chrono::DateTime::from_timestamp_millis(i64::try_from(e).ok()?))
        .map(|e| until_line(e.with_timezone(&chrono::Local), chrono::Local::now().date_naive()));
    let mut sub = ui.data(|d| d.get_temp::<(&'static str, egui::Pos2)>(sub_id()));
    let mut picked = None;
    for (status, label, hint) in [
        ("online", tr("Online"), ""),
        ("idle", tr("Idle"), ""),
        ("dnd", tr("Do Not Disturb"), tr("You will not receive desktop notifications")),
        ("invisible", tr("Invisible"), tr("You will appear offline")),
    ] {
        let hint = ends.as_deref().filter(|_| current == status && status != "online").unwrap_or(hint);
        let h = if hint.is_empty() { 36.0 } else { 52.0 };
        let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::click());
        let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
        if resp.hovered() {
            sub = (status != "online").then(|| (status, pos2(r.right(), r.top())));
        }
        if resp.hovered() || sub.is_some_and(|(s, _)| s == status) {
            ui.painter().rect_filled(r, 6.0, overlay);
        }
        let top = if hint.is_empty() { r.center().y } else { r.top() + 17.0 };
        paint_status_dot(ui, pos2(r.left() + 18.0, top), 5.0, if status == "invisible" { "offline" } else { status }, Color32::TRANSPARENT);
        ui.painter().text(pos2(r.left() + 36.0, top), Align2::LEFT_CENTER, label, font.clone(), t.header_primary);
        if !hint.is_empty() {
            ui.painter().text(pos2(r.left() + 36.0, top + 18.0), Align2::LEFT_CENTER, hint, FontId::proportional(12.0), t.text_muted);
        }
        let mut right = r.right() - 14.0;
        if status != "online" {
            super::paint_icon(ui.painter(), Rect::from_center_size(pos2(right, top), vec2(12.0, 12.0)), icon::CHEVRON_SMALL_RIGHT, t.interactive_normal);
            right -= 20.0;
        }
        if current == status {
            ui.painter().text(pos2(right, top), Align2::CENTER_CENTER, icon::CHECK, icon_font(12.0), t.accent);
        }
        if resp.clicked() {
            // The row itself is "Forever".
            picked = Some(Pick { status, duration: None });
        }
        if status == "online" {
            let (line, _) = ui.allocate_exact_size(vec2(ui.available_width(), 9.0), Sense::hover());
            ui.painter().hline(line.x_range().shrink(4.0), line.center().y, Stroke::new(1.0_f32, t.border_subtle));
        }
    }
    ui.data_mut(|d| match sub {
        Some(sub) => d.insert_temp(sub_id(), sub),
        None => d.remove::<(&'static str, egui::Pos2)>(sub_id()),
    });
    picked
}

/// Forget the open submenu (the flyout it hangs from has closed).
pub(super) fn close(ctx: &egui::Context) {
    ctx.data_mut(|d| d.remove::<(&'static str, egui::Pos2)>(sub_id()));
}

/// The durations beside the hovered status; its rectangle and what was picked.
pub(super) fn submenu(ctx: &egui::Context, t: &Theme, shadow: egui::epaint::Shadow) -> Option<(Rect, Option<Pick>)> {
    let (status, at) = ctx.data(|d| d.get_temp::<(&'static str, egui::Pos2)>(sub_id()))?;
    let mut picked = None;
    let area = egui::Area::new(egui::Id::new("status_duration_flyout"))
        .order(Order::Tooltip)
        .fixed_pos(at + vec2(8.0, -6.0))
        .constrain(true)
        .show(ctx, |ui| {
            Frame::none().fill(t.bg_floating).rounding(8.0).stroke(Stroke::new(1.0_f32, t.border_subtle)).shadow(shadow).inner_margin(6.0).show(ui, |ui| {
                ui.set_width(180.0);
                ui.spacing_mut().item_spacing.y = 0.0;
                for (duration, label) in durations() {
                    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::click());
                    if resp.hovered() {
                        ui.painter().rect_filled(r, 6.0, Color32::from_rgba_unmultiplied(148, 156, 169, 41));
                    }
                    ui.painter().text(r.left_center() + vec2(8.0, 0.0), Align2::LEFT_CENTER, label, crate::style::medium(14.0), t.header_primary);
                    if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        picked = Some(Pick { status, duration });
                    }
                }
            });
        });
    Some((area.response.rect, picked))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn the_end_of_a_status_names_its_day_when_it_is_not_today() {
        let at = |d: u32| chrono::Local.with_ymd_and_hms(2026, 12, d, 17, 5, 0).unwrap();
        let today = at(5).date_naive();
        assert_eq!(until_line(at(5), today), "Until 5:05 PM");
        assert_eq!(until_line(at(6), today), "Until tomorrow at 5:05 PM");
        assert!(until_line(at(8), today).starts_with("Until 12/8/"));
    }

    #[test]
    fn forever_has_no_end() {
        assert_eq!(Pick { status: "dnd", duration: None }.until(9), 0);
        assert_eq!(Pick { status: "dnd", duration: Some(1) }.until(9), 10);
    }
}
