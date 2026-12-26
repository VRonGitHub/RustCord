//! What Discord asks about an event that repeats: this one or the whole
//! series, for Interested, Edit and Cancel; and the dates still to come.

use super::button::{Alert, Button, Size};
use super::guild_pages::{date_time_row, event_when, local_day, EventsPopup};
use crate::app::RustCord;
use crate::event_series::{self, answer, Answer, Change, Occurrence};
use crate::i18n::tr;
use crate::store::ScheduledEvent;
use crate::style::{icon, icon_font, Theme};
use chrono::{DateTime, Local, NaiveDate, Utc};
use discord::model::Id;
use eframe::egui::{self, pos2, vec2, Align, Align2, Key, Layout, Order, Rect, RichText, Sense, Ui};
use reqwest::Method;
use serde_json::json;

/// How many dates "View Future Events" lists.
const LISTED: usize = 10;
pub(super) const CHANGE_TAG: &str = "gp:event-exception";

/// What is asked about a series.
pub(super) enum Ask {
    /// Interested (or not any more) in this one or in all?
    Rsvp { event: Id, one: Id, all: bool },
    /// The time of this one.
    Move { event: Id, one: Occurrence, start: (NaiveDate, u32), end: Option<(NaiveDate, u32)> },
    Cancel { event: Id, one: Occurrence },
    /// Editing changes them all: go on?
    EditAll { event: Id },
    /// "View Future Events".
    Future { event: Id },
}

impl Ask {
    pub(super) fn event(&self) -> Id {
        match self {
            Ask::Rsvp { event, .. } | Ask::Move { event, .. } | Ask::Cancel { event, .. } | Ask::EditAll { event } | Ask::Future { event } => *event,
        }
    }

    /// Edit This Event, as it is now.
    pub(super) fn edit(event: Id, one: Occurrence) -> Ask {
        Ask::Move { event, start: local_day(one.start), end: one.end.map(local_day), one }
    }
}

/// What a row of the future dates asked for.
enum Row {
    Rsvp(Occurrence),
    Edit(Occurrence),
    Cancel(Occurrence),
    Restore(Occurrence),
}

impl RustCord {
    /// Interested was pressed on one of a series: done, or asked about.
    pub(super) fn answer_series(&mut self, guild: Id, event: Id, one: &Occurrence) -> Option<Ask> {
        let known = self.store.my_rsvps_to_one.contains_key(&(event, one.id));
        match answer(self.store.my_rsvps.contains(&event), known, one.canceled) {
            Answer::Series(on) => self.rsvp(guild, event, None, on.then_some(true)),
            Answer::TakeBack => self.rsvp(guild, event, Some(one.id), None),
            Answer::Ask => return Some(Ask::Rsvp { event, one: one.id, all: true }),
        }
        None
    }

    /// What you say about an event or one of its series (None: nothing any
    /// more). Shown at once; the gateway moves the count.
    pub(super) fn rsvp(&mut self, guild: Id, event: Id, one: Option<Id>, interested: Option<bool>) {
        let which = one.map(|o| format!("/{o}")).unwrap_or_default();
        let path = format!("/guilds/{guild}/scheduled-events/{event}{which}/users/@me");
        match interested {
            Some(on) => self.api("gp:event-rsvp", Method::PUT, path, Some(json!({ "response": u8::from(on) }))),
            None => self.api("gp:event-rsvp", Method::DELETE, path, None),
        }
        match one {
            Some(one) => self.store.set_my_rsvp_to_one(event, one, interested),
            None => {
                if interested == Some(true) {
                    self.store.my_rsvps.insert(event);
                } else {
                    self.store.my_rsvps.remove(&event);
                }
                self.store.events_version += 1;
            }
        }
    }

    pub(super) fn change_occurrence(&mut self, guild: Id, e: &ScheduledEvent, one: &Occurrence, to: Change) {
        let (method, path, body) = event_series::change(e, one, to);
        self.api(CHANGE_TAG, method, format!("/guilds/{guild}/scheduled-events/{}{path}", e.id), body);
    }

    /// The window over the events for `pop.series`, if something is asked.
    pub(super) fn event_series_ui(&mut self, ctx: &egui::Context, t: &Theme, pop: &mut EventsPopup, manage: bool) {
        if let Some(result) = self.api_take(CHANGE_TAG) {
            match result {
                // (DELETE says nothing; the gateway tells of it.)
                Ok(v) => self.store.scheduled_event_exception(&v, false),
                Err(e) => self.toast(crate::i18n::trf("Couldn't change the event: {e}", &[("e", &e)]), true),
            }
        }
        let Some(ask) = pop.series.take() else { return };
        let guild = pop.guild;
        let Some(e) = self.store.guild_events(guild).iter().find(|e| e.id == ask.event()).cloned() else { return };
        pop.series = match ask {
            Ask::Rsvp { event, one, mut all } => {
                let on = !self.store.my_rsvps.contains(&event);
                let title = tr(if on { "I am interested in..." } else { "I am not interested in..." });
                let answer = Alert::new("event_series_rsvp", title, Button::primary("OK")).order(Order::Tooltip).show(ctx, t, |ui| {
                    if super::guild_menu::radio_row(ui, t, "All events in this series", all) {
                        all = true;
                    }
                    if super::guild_menu::radio_row(ui, t, "Only this event", !all) {
                        all = false;
                    }
                });
                if answer.confirm {
                    match (all, on) {
                        (true, true) => self.rsvp(guild, event, None, Some(true)),
                        (true, false) => self.rsvp(guild, event, None, None),
                        (false, on) => self.rsvp(guild, event, Some(one), Some(on)),
                    }
                }
                (!answer.confirm && !answer.cancel).then_some(Ask::Rsvp { event, one, all })
            }
            Ask::Cancel { event, one } => {
                let answer = Alert::new("event_series_cancel", tr("Cancel this Event"), Button::critical("Cancel Event"))
                    .subtitle(tr("Are you sure you want to cancel this event?"))
                    .cancel("Never Mind")
                    .order(Order::Tooltip)
                    .show(ctx, t, |ui| drop(ui.label(RichText::new(event_when(one.start)).size(14.0).color(t.text_muted))));
                if answer.confirm {
                    self.change_occurrence(guild, &e, &one, Change::Cancel);
                }
                (!answer.confirm && !answer.cancel).then_some(Ask::Cancel { event, one })
            }
            Ask::EditAll { event } => {
                let answer = Alert::new("event_series_edit", tr("Are you sure you want to edit this event?"), Button::primary("Edit Event"))
                    .subtitle(tr("Editing this event will also update all events in this series."))
                    .order(Order::Tooltip)
                    .show(ctx, t, |_| {});
                if answer.confirm {
                    pop.edit(&e);
                }
                (!answer.confirm && !answer.cancel).then_some(Ask::EditAll { event })
            }
            Ask::Move { event, one, mut start, mut end } => {
                let (from, to) = (super::guild_pages::local_at(start.0, start.1), end.map(|e| super::guild_pages::local_at(e.0, e.1)));
                let problem = moved(from, to, Local::now()).err();
                let (mut save, mut cancel) = (false, false);
                cancel |= super::guild_menu::dialog_over(ctx, t, "event_series_move", tr("Edit this Event"), None, 440.0, |ui| {
                    date_time_row(ui, t, ["Start Date", "Start Time"], &mut start.0, &mut start.1, "series_start");
                    if let Some(end) = end.as_mut() {
                        ui.add_space(14.0);
                        date_time_row(ui, t, ["End Date", "End Time"], &mut end.0, &mut end.1, "series_end");
                    }
                    if let Some(why) = problem {
                        ui.add_space(12.0);
                        ui.label(RichText::new(tr(why)).size(12.5).color(t.text_muted));
                    }
                    ui.add_space(24.0);
                    ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                        save = Button::primary("Save Event").enabled(problem.is_none()).show(ui, t).clicked();
                        ui.add_space(8.0);
                        cancel |= Button::secondary("Cancel").show(ui, t).clicked();
                    });
                });
                if save {
                    if let Ok((from, to)) = moved(from, to, Local::now()) {
                        self.change_occurrence(guild, &e, &one, Change::Move(from, to));
                    }
                }
                (!save && !cancel).then_some(Ask::Move { event, one, start, end })
            }
            Ask::Future { event } => {
                let list = event_series::upcoming(&e, Utc::now(), LISTED);
                let mut act = None;
                let closed = super::guild_menu::dialog_over(ctx, t, "event_series_future", &e.name, None, 520.0, |ui| {
                    super::scroll::vertical().max_height(420.0).min_scrolled_height(420.0).show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        for one in &list {
                            let interested = self.store.interested_in(event, Some(one.id));
                            act = date_row(ui, t, one, interested, manage).or(act.take());
                        }
                        if list.is_empty() {
                            ui.label(RichText::new(tr("There are no upcoming events.")).color(t.text_muted));
                        }
                    });
                });
                match act {
                    Some(Row::Rsvp(one)) => self.answer_series(guild, event, &one).or(Some(Ask::Future { event })),
                    Some(Row::Edit(one)) => Some(Ask::edit(event, one)),
                    Some(Row::Cancel(one)) => Some(Ask::Cancel { event, one }),
                    Some(Row::Restore(one)) => {
                        self.change_occurrence(guild, &e, &one, Change::Restore);
                        Some(Ask::Future { event })
                    }
                    None => (!closed && !ctx.input(|i| i.key_pressed(Key::Escape))).then_some(Ask::Future { event }),
                }
            }
        };
    }
}

/// The new times of one of a series, or what is wrong with them.
fn moved(start: Option<DateTime<Local>>, end: Option<Option<DateTime<Local>>>, now: DateTime<Local>) -> Result<(DateTime<Utc>, Option<DateTime<Utc>>), &'static str> {
    let start = start.filter(|s| *s > now).ok_or("Pick a start time in the future.")?;
    let end = match end {
        None => None,
        Some(end) => Some(end.filter(|e| *e > start).ok_or("The end has to be after the start.")?),
    };
    Ok((start.to_utc(), end.map(|e| e.to_utc())))
}

/// One date still to come: when, Interested, and for whoever manages events
/// Edit and Cancel, or Restore once it is called off.
fn date_row(ui: &mut Ui, t: &Theme, one: &Occurrence, interested: bool, manage: bool) -> Option<Row> {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 48.0), Sense::hover());
    let mut act = None;
    let (text, color) = if one.canceled { (format!("{}, {}", event_when(one.start), tr("Canceled")), t.text_muted) } else { (event_when(one.start), t.text_normal) };
    let mut ui = ui.new_child(egui::UiBuilder::new().id_salt(one.id).max_rect(r.with_max_x(r.right() - 12.0)).layout(Layout::right_to_left(Align::Center)));
    ui.spacing_mut().item_spacing.x = 4.0;
    if manage {
        if one.canceled {
            if Button::secondary("Restore Event").size(Size::Sm).show(&mut ui, t).clicked() {
                act = Some(Row::Restore(one.clone()));
            }
        } else {
            if super::button::icon_button(&mut ui, t, icon::CLOSE, Size::Sm, "Cancel this Event").clicked() {
                act = Some(Row::Cancel(one.clone()));
            }
            if super::button::icon_button(&mut ui, t, icon::EDIT, Size::Sm, "Edit this Event").clicked() {
                act = Some(Row::Edit(one.clone()));
            }
        }
    }
    if !one.canceled {
        let tip = if interested { "Mark as Not Interested" } else { "Mark as Interested" };
        if super::button::icon_button(&mut ui, t, if interested { icon::CHECK } else { icon::BELL }, Size::Sm, tip).clicked() {
            act = Some(Row::Rsvp(one.clone()));
        }
    }
    let left = Rect::from_min_max(r.min, pos2(ui.min_rect().left(), r.bottom()));
    ui.painter().text(pos2(r.left() + 12.0, r.center().y), Align2::CENTER_CENTER, super::guild_pages::G_CALENDAR, icon_font(16.0), if one.canceled { t.danger } else { t.interactive_normal });
    ui.painter().with_clip_rect(left).text(pos2(r.left() + 32.0, r.center().y), Align2::LEFT_CENTER, text, crate::style::medium(14.0), color);
    act
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn one_moves_to_a_time_still_to_come() {
        let at = |h: u32| Local.with_ymd_and_hms(2026, 12, 1, h, 0, 0).earliest();
        let now = at(10).unwrap();
        assert!(moved(at(9), None, now).is_err() && moved(None, None, now).is_err());
        assert!(moved(at(11), Some(at(11)), now).is_err() && moved(at(11), Some(None), now).is_err());
        assert_eq!(moved(at(11), Some(at(12)), now), Ok((at(11).unwrap().to_utc(), at(12).map(|e| e.to_utc()))));
        assert_eq!(moved(at(11), None, now), Ok((at(11).unwrap().to_utc(), None)));
    }
}
