//! What moderators are told when Discord notices a raid or a wave of DMs: a
//! bar over the chat, a card on the Members page, and "Mark as Resolved"
//! there and on AutoMod's alert.

use super::button::{Alert, Button, Size};
use super::guild_menu::{GuildDialog, INCIDENT_PERMS};
use crate::app::RustCord;
use crate::dates::Format;
use crate::i18n::{tr, trf};
use crate::style::{icon, icon_font, medium, Theme};
use chrono::{DateTime, Local, Utc};
use discord::model::Id;
use eframe::egui::{self, vec2, Align2, Color32, Frame, Label, Margin, Order, RichText, Sense, Stroke, TopBottomPanel, Ui};
use reqwest::Method;
use serde_json::{json, Value};
use std::collections::HashSet;

const RESOLVE: &str = "raid:resolve";
/// Discord's choices for "What happened?", the one it tells first when several are ticked.
const REASONS: [(&str, &str); 4] = [
    ("LEGITIMATE_ACTIVITY", "Increased activity from normal members. No action needed."),
    ("DM_SPAM", "DM spam. Spammers were removed."),
    ("JOIN_RAID", "Join raid. Raiders were removed."),
    ("OTHER", "Other"),
];

/// What goes on in a server right now.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Incident {
    /// When unusual joins, or DMs, were noticed (in the last two hours).
    joins: Option<DateTime<Utc>>,
    dms: Option<DateTime<Utc>>,
    /// Until when they are paused.
    joins_paused: Option<DateTime<Utc>>,
    dms_paused: Option<DateTime<Utc>>,
}

impl Incident {
    fn read(v: &Value, now: DateTime<Utc>) -> Option<Incident> {
        let time = |key: &str| v[key].as_str().and_then(|s| DateTime::parse_from_rfc3339(s).ok()).map(|t| t.to_utc());
        let recent = |key: &str| time(key).filter(|t| *t + chrono::Duration::hours(2) > now);
        let ahead = |key: &str| time(key).filter(|t| *t > now);
        let i = Incident { joins: recent("raid_detected_at"), dms: recent("dm_spam_detected_at"), joins_paused: ahead("invites_disabled_until"), dms_paused: ahead("dms_disabled_until") };
        (i != Incident::default()).then_some(i)
    }

    fn noticed(&self) -> bool {
        self.joins.is_some() || self.dms.is_some()
    }

    fn paused(&self) -> bool {
        self.joins_paused.is_some() || self.dms_paused.is_some()
    }

    fn paused_text(&self, server: &str) -> String {
        let text = match (self.dms_paused, self.joins_paused) {
            (Some(_), Some(_)) => "DMs and joins are paused for {guildName} until {time}",
            (Some(_), None) => "Direct messages are paused for {guildName} until {time}",
            _ => "Joins are paused for {guildName} until {time}",
        };
        trf(text, &[("guildName", &server), ("time", &self.dms_paused.or(self.joins_paused).map(when).unwrap_or_default())])
    }
}

fn when(t: DateTime<Utc>) -> String {
    crate::dates::format(&t.with_timezone(&Local), Format::DateTime)
}

/// What an alert says about when it began (AutoMod's card too).
pub(super) fn began(t: DateTime<Utc>) -> String {
    trf("Activity began on {dateTime}. Discord is serving CAPTCHA to all joiners and blocks suspicious joins and DMs. Enable security actions and review members, if needed.", &[("dateTime", &when(t))])
}

/// What an alert's resolve button says, once it was resolved.
pub(super) fn resolved_label(reason: Option<&str>) -> &'static str {
    match reason {
        None => "Mark as Resolved",
        Some("LEGITIMATE_ACTIVITY") => "Resolved: No action",
        Some("DM_SPAM") => "Resolved: DM spam",
        Some("JOIN_RAID") => "Resolved: Join raid",
        Some(_) => "Resolved: Other",
    }
}

fn resolution(message: Option<Id>, ticked: &[bool; 4]) -> Value {
    let reason = REASONS.iter().zip(ticked).find(|(_, on)| **on).map_or("OTHER", |((name, _), _)| name);
    json!({ "alert_message_id": message, "reason": reason })
}

#[derive(Default)]
pub struct RaidAlerts {
    /// Bars closed, by server and when it was noticed.
    closed: HashSet<(Id, i64)>,
    resolving: Option<Resolving>,
    /// Servers whose answer is on its way.
    sent: HashSet<Id>,
}

struct Resolving {
    guild: Id,
    message: Option<Id>,
    ticked: [bool; 4],
}

impl RustCord {
    fn incident(&self, guild: Id) -> Option<Incident> {
        let g = self.store.guilds.get(&guild)?;
        Incident::read(g.guild.incidents_data.as_ref()?, Utc::now()).filter(|_| self.store.guild_perms(guild) & INCIDENT_PERMS != 0)
    }

    pub(super) fn open_security_actions(&mut self, guild: Id) {
        self.guild_dialog = Some(GuildDialog::Security { guild, invites: None, dms: None, hours: 2 });
    }

    /// "Mark as Resolved" on AutoMod's alert, or (without one) the Members page.
    pub(super) fn resolve_raid(&mut self, guild: Id, message: Option<Id>) {
        let last = || {
            let g = self.store.guilds.get(&guild)?;
            let alerts = g.channels.iter().filter_map(|c| self.store.messages.get(c)).flat_map(|m| &m.list);
            alerts.filter(|m| m.kind == 24 && m.embeds.first().is_some_and(|e| e.kind.as_deref() == Some("auto_moderation_notification"))).map(|m| m.id).max()
        };
        let message = message.or_else(last);
        self.raid_alerts.resolving = Some(Resolving { guild, message, ticked: [false; 4] });
    }

    /// The bar over the chat; true when it is up.
    pub(super) fn raid_bar(&mut self, ctx: &egui::Context) -> bool {
        let here = self.current_guild;
        // A raid is told wherever you are, a pause only in its own server.
        let told = |g: Id| self.incident(g).filter(|i| if i.paused() { here == Some(g) } else { i.noticed() }).map(|i| (g, i));
        let open = |(g, i): &(Id, Incident)| !self.raid_alerts.closed.contains(&(*g, started(i)));
        let with_news = self.store.guilds.iter().filter(|(_, g)| g.guild.incidents_data.is_some()).map(|(id, _)| *id);
        let Some((guild, i)) = with_news.filter_map(told).filter(open).max_by_key(|(g, i)| (here == Some(*g), started(i))) else { return false };
        let name = self.store.guilds.get(&guild).map(|g| g.guild.name.clone()).unwrap_or_default();
        let t = self.theme.clone();
        let (text, button, color) = if i.paused() {
            (i.paused_text(&name), "Edit Security Actions", t.accent)
        } else {
            let text = if i.dms.is_some() { "Unusual DM activity detected in {guildName}" } else { "Unusual join activity detected in {guildName}" };
            (trf(text, &[("guildName", &name)]), "Security Actions", Color32::from_rgb(210, 45, 57))
        };
        let answer = super::voice_notice::nagbar(ctx, &t, "raid_bar", (color, Color32::WHITE), Color32::from_white_alpha(30), &text, Some(tr(button)));
        if answer.action {
            self.open_security_actions(guild);
        }
        if answer.dismiss {
            self.raid_alerts.closed.insert((guild, started(&i)));
        }
        true
    }

    /// The card over the Members page.
    pub(super) fn raid_card(&mut self, ui: &mut Ui, guild: Id) {
        let Some(i) = self.incident(guild) else { return };
        let t: Theme = self.theme.clone();
        let name = self.store.guilds.get(&guild).map(|g| g.guild.name.clone()).unwrap_or_default();
        let (color, title, text, button) = if i.paused() {
            let title = match (i.dms_paused, i.joins_paused) {
                (Some(_), Some(_)) => "Direct messages and invites are paused",
                (Some(_), None) => "Direct messages are paused",
                _ => "Invites are paused",
            };
            (t.accent, title, i.paused_text(&name), Button::primary("Edit Security Actions"))
        } else {
            let title = if i.dms.is_some() { "Unusual DM activity detected" } else { "Unusual join activity detected" };
            (t.danger, title, began(i.joins.or(i.dms).unwrap_or_default()), Button::critical("Security Actions"))
        };
        let (mut edit, mut resolve) = (false, false);
        TopBottomPanel::top("raid_card").show_separator_line(false).frame(Frame::none().fill(t.page(t.bg_primary)).inner_margin(Margin { left: 16.0, right: 16.0, top: 12.0, bottom: 4.0 })).show_inside(ui, |ui| {
            Frame::none().fill(t.bg_secondary).stroke(Stroke::new(1.0_f32, t.border_subtle)).rounding(8.0).inner_margin(Margin::same(14.0)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 12.0;
                    let (r, _) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::hover());
                    ui.painter().text(r.center(), Align2::CENTER_CENTER, icon::SHIELD, icon_font(22.0), color);
                    ui.vertical(|ui| {
                        ui.set_width((ui.available_width() - 330.0).max(160.0));
                        ui.spacing_mut().item_spacing.y = 4.0;
                        ui.add(Label::new(RichText::new(tr(title)).font(medium(17.0)).color(color)).wrap());
                        ui.add(Label::new(RichText::new(text).size(14.0).color(t.text_normal)).wrap());
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        edit = button.size(Size::Sm).show(ui, &t).clicked();
                        resolve = i.noticed() && Button::secondary("Mark as Resolved").size(Size::Sm).show(ui, &t).clicked();
                    });
                });
            });
        });
        if edit {
            self.open_security_actions(guild);
        }
        if resolve {
            self.resolve_raid(guild, None);
        }
    }

    /// "What happened?", and Discord's answer to it.
    pub(crate) fn raid_alerts_ui(&mut self, ctx: &egui::Context) {
        for guild in self.raid_alerts.sent.iter().copied().collect::<Vec<_>>() {
            let Some(result) = self.api_take(&format!("{RESOLVE}:{guild}")) else { continue };
            self.raid_alerts.sent.remove(&guild);
            match result {
                Ok(_) => {
                    self.raid_alerts.resolving.take_if(|r| r.guild == guild);
                    self.toast_success(tr("Thanks for your feedback!"));
                }
                Err(e) => self.toast(e, true),
            }
        }
        let t = self.theme.clone();
        let Some(r) = self.raid_alerts.resolving.as_mut() else { return };
        let busy = self.raid_alerts.sent.contains(&r.guild);
        let subtitle = tr("Let your mods know how this alert was resolved. Discord will use your response to improve our alerts and tools.");
        let answer = Alert::new("raid_resolve", tr("What happened?"), Button::primary("Mark as resolved").enabled(!busy)).subtitle(subtitle).order(Order::Tooltip).show(ctx, &t, |ui| {
            for ((_, label), on) in REASONS.iter().zip(r.ticked.iter_mut()) {
                *on ^= super::report::choice_row(ui, &t, tr(label), None, *on, false);
            }
        });
        let (guild, body) = (r.guild, resolution(r.message, &r.ticked));
        if answer.cancel {
            self.raid_alerts.resolving = None;
        } else if answer.confirm && !busy {
            self.raid_alerts.sent.insert(guild);
            self.api(&format!("{RESOLVE}:{guild}"), Method::POST, format!("/guilds/{guild}/auto-moderation/false-alarm"), Some(body));
        }
    }
}

/// Which incident it is: a closed bar comes back for the next one.
fn started(i: &Incident) -> i64 {
    [i.joins, i.dms, i.joins_paused, i.dms_paused].into_iter().flatten().map(|t| t.timestamp()).max().unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_incident_is_news_for_two_hours_and_a_pause_until_it_ends() {
        let now = DateTime::parse_from_rfc3339("2026-12-26T12:00:00Z").unwrap().to_utc();
        let read = |v: Value| Incident::read(&v, now);
        let raid = read(json!({ "raid_detected_at": "2026-12-26T10:30:00+00:00", "dm_spam_detected_at": null })).unwrap();
        assert!(raid.noticed() && !raid.paused());
        assert_eq!(read(json!({ "raid_detected_at": "2026-12-26T09:59:00+00:00" })), None);
        assert_eq!(read(json!({ "invites_disabled_until": "2026-12-26T11:59:00+00:00" })), None);
        assert_eq!(read(Value::Null), None);
        let both = read(json!({ "invites_disabled_until": "2026-12-26T14:00:00+00:00", "dms_disabled_until": "2026-12-26T14:00:00+00:00" })).unwrap();
        assert!(both.paused() && !both.noticed());
        assert!(both.paused_text("Crab Club").starts_with("DMs and joins are paused for Crab Club until "));
    }

    #[test]
    fn resolving_names_the_alert_and_the_first_reason_ticked() {
        assert_eq!(resolution(Some(Id(5)), &[false, true, true, false]), json!({ "alert_message_id": "5", "reason": "DM_SPAM" }));
        assert_eq!(resolution(None, &[false; 4]), json!({ "alert_message_id": null, "reason": "OTHER" }));
        assert_eq!((resolved_label(None), resolved_label(Some("DM_SPAM"))), ("Mark as Resolved", "Resolved: DM spam"));
    }
}
