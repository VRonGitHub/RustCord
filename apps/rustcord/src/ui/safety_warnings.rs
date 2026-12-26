//! Discord's warnings about a direct message ("Watch out for stolen
//! accounts", "Unwanted message?"): the banner over the chat, its tips, and
//! what you can do about the person. Discord decides who is warned about;
//! nothing is read or judged here.

use super::button::{Alert, Button, Size};
use crate::app::RustCord;
use crate::i18n::{tr, trf};
use crate::style::medium;
use chrono::{DateTime, Utc};
use discord::model::{channel_kind, Channel, Id, SafetyWarning};
use eframe::egui::{self, pos2, vec2, Frame, Label, Margin, Order, Rect, RichText, Sense, Stroke, TopBottomPanel, Ui};
use reqwest::Method;
use serde_json::json;

const GRAPHIC: &str = "https://cdn.discordapp.com/assets/content/8bebc44873d2e7c35f88dbb91386484816332e49b46e9379ef31b1fd9d01e85c.svg";
const SCAMS: &str = "https://discord.com/safety/understanding-and-avoiding-common-scams";
/// What the web client calls these places when it blocks or ignores someone.
const FROM_BANNER: &str = "SAFETY_WARNING_BANNER_WEB";
const FROM_TIPS: &str = "web_stranger_danger_more";
const FROM_TOOLS: &str = "SafetyToolsActionSheet-web";

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Stranger,
    Unsafe,
    StolenAccount,
}

const ALWAYS_IN_CONTROL: [&str; 3] = [
    "Trust your gut. If something feels off, you can always take a break.",
    "Be careful with private details like your full name, school, or how to find you off Discord.",
    "You're not alone. If you need help, talk to a trusted adult. You can also report messages to us anytime.",
];
const COMMON_SCAMS: [(&str, &str); 3] = [
    ("“I reported you by accident”", "Scammers will try to scare you into messaging a fake “employee” to steal your account."),
    ("“Temporarily change your email to validate or unban your account”", "Do not change the email on your account. Discord will never ask you to do this!"),
    ("“Try my game”", "Be careful! These files might be dangerous to you or your computer."),
];

impl Kind {
    fn title(self) -> &'static str {
        match self {
            Kind::Stranger => "Unwanted message?",
            Kind::Unsafe => "It looks like this conversation may not be safe",
            Kind::StolenAccount => "Watch out for stolen accounts",
        }
    }

    fn text(self) -> &'static str {
        match self {
            Kind::Stranger => "If you don't want to chat with this person, you can block or mute them.",
            Kind::Unsafe => "Take action to protect yourself.",
            Kind::StolenAccount => "Unexpected asks with unusual urgency may be a sign of a stolen account. Stay vigilant!",
        }
    }
}

/// The warning to show over `c`, as the web client picks it: the first two
/// kinds are only for people Discord knows to be under 18.
fn warning(c: &Channel, too_young: bool, now: DateTime<Utc>) -> Option<(Kind, &SafetyWarning)> {
    if c.kind != channel_kind::DM || c.is_message_request || c.is_spam {
        return None;
    }
    let live = |kind: u8| {
        let ahead = |w: &SafetyWarning| w.expiry.as_deref().is_none_or(|e| DateTime::parse_from_rfc3339(e).is_ok_and(|e| e > now));
        c.safety_warnings.iter().find(|w| w.kind == kind && w.dismiss_timestamp.is_none() && ahead(w))
    };
    let talk = || c.safety_warnings.iter().filter(|w| matches!(w.kind, 2 | 3));
    if talk().next().is_some() {
        // (A first-tier one is told by a mark on the header, a dismissed one no more.)
        let quiet = talk().any(|w| w.kind == 2 || w.dismiss_timestamp.is_some());
        return live(3).filter(|_| too_young && !quiet).map(|w| (Kind::Unsafe, w));
    }
    live(1).filter(|_| too_young).map(|w| (Kind::Stranger, w)).or_else(|| live(4).map(|w| (Kind::StolenAccount, w)))
}

#[derive(Default)]
pub struct SafetyWarnings {
    /// The tips of a DM's warning.
    tips: Option<(Id, Kind)>,
    /// "Block …?", asked first.
    block: Option<Id>,
    /// Dismissed here, not yet confirmed: the DM and the warning.
    dismissed: Vec<(Id, String)>,
}

enum Act {
    Tips,
    Dismiss,
    Mute,
    Ignore(bool),
    Block(bool),
    Report,
}

impl RustCord {
    /// The banner over a DM's messages.
    pub(super) fn safety_banner(&mut self, ui: &mut Ui, channel: &Channel) {
        if channel.safety_warnings.is_empty() {
            return;
        }
        let Some((kind, _)) = warning(channel, self.store.age.too_young(), Utc::now()) else { return };
        let t = self.theme.clone();
        let mut act = None;
        let blocked = channel.recipients.first().is_some_and(|u| self.store.blocked(u.id));
        TopBottomPanel::top("safety_banner").show_separator_line(false).frame(Frame::none().fill(t.page(t.bg_primary)).inner_margin(Margin { left: 16.0, right: 16.0, top: 12.0, bottom: 4.0 })).show_inside(ui, |ui| {
            Frame::none().fill(t.bg_floating).stroke(Stroke::new(1.0_f32, t.border_subtle)).rounding(8.0).inner_margin(Margin::same(12.0)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 12.0;
                    ui.add(egui::Image::new(GRAPHIC).fit_to_exact_size(vec2(32.0, 32.0)));
                    let buttons = 260.0_f32.min(ui.available_width() * 0.5);
                    ui.vertical(|ui| {
                        ui.set_width((ui.available_width() - buttons).max(120.0));
                        ui.spacing_mut().item_spacing.y = 2.0;
                        ui.add(Label::new(RichText::new(tr(kind.title())).font(medium(15.0)).color(t.header_primary)).wrap());
                        ui.add(Label::new(RichText::new(tr(kind.text())).size(14.0).color(t.text_normal)).wrap());
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        let (x, _) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::hover());
                        if super::guild_pages::close_button(ui, &t, x.center(), "safety_banner") {
                            act = Some(Act::Dismiss);
                        }
                        if kind == Kind::StolenAccount {
                            if Button::secondary("Mute").size(Size::Sm).show(ui, &t).clicked() {
                                act = Some(Act::Mute);
                            }
                        } else if !blocked && Button::critical("Block").size(Size::Sm).show(ui, &t).clicked() {
                            act = Some(Act::Block(true));
                        }
                        let more = if kind == Kind::Unsafe { "Open safety tools" } else { "More tips" };
                        if Button::primary(more).size(Size::Sm).show(ui, &t).clicked() {
                            act = Some(Act::Tips);
                        }
                    });
                });
            });
        });
        if let Some(act) = act {
            self.safety_act(channel.id, kind, act);
        }
    }

    fn safety_act(&mut self, ch: Id, kind: Kind, act: Act) {
        let Some(user) = self.store.channels.get(&ch).and_then(|c| c.recipients.first()).map(|u| u.id) else { return };
        match act {
            Act::Tips => self.safety_warnings.tips = Some((ch, kind)),
            Act::Dismiss => self.dismiss_safety_warning(ch),
            Act::Mute => {
                self.mute_channel(ch, Some(-1));
                self.safety_warnings.tips = None;
                self.dismiss_safety_warning(ch);
            }
            Act::Ignore(on) => self.backend.send(crate::backend::Command::Ignore { user, on, location: if kind == Kind::Unsafe { FROM_TOOLS } else { FROM_TIPS } }),
            Act::Block(true) => {
                (self.safety_warnings.tips, self.safety_warnings.block) = (None, Some(ch));
            }
            Act::Block(false) => self.set_blocked_from(user, false, Some(FROM_BANNER)),
            Act::Report => {
                self.safety_warnings.tips = None;
                match self.first_dm_report(ch) {
                    Some(target) => self.open_report(target),
                    None => self.toast(tr("There is no message of theirs to report."), true),
                }
            }
        }
    }

    /// The warning shown goes, here and at Discord.
    fn dismiss_safety_warning(&mut self, ch: Id) {
        let (young, now) = (self.store.age.too_young(), Utc::now());
        let Some(id) = self.store.channels.get(&ch).and_then(|c| warning(c, young, now)).map(|(_, w)| w.id.clone()) else { return };
        if let Some(w) = self.store.channels.get_mut(&ch).and_then(|c| c.safety_warnings.iter_mut().find(|w| w.id == id)) {
            w.dismiss_timestamp = Some(now.to_rfc3339_opts(chrono::SecondsFormat::Millis, true));
        }
        self.api(&format!("safety:ack:{id}"), Method::POST, format!("/channels/{ch}/safety-warnings/ack"), Some(json!({ "warning_ids": [id] })));
        self.safety_warnings.dismissed.push((ch, id));
    }

    /// A warning Discord didn't take back is shown again.
    fn safety_warnings_dismissed(&mut self) {
        for (ch, id) in std::mem::take(&mut self.safety_warnings.dismissed) {
            match self.api_take(&format!("safety:ack:{id}")) {
                None => self.safety_warnings.dismissed.push((ch, id)),
                Some(Ok(_)) => {}
                Some(Err(e)) => {
                    if let Some(w) = self.store.channels.get_mut(&ch).and_then(|c| c.safety_warnings.iter_mut().find(|w| w.id == id)) {
                        w.dismiss_timestamp = None;
                    }
                    self.toast(trf("Couldn't dismiss the warning: {e}", &[("e", &e)]), true);
                }
            }
        }
    }

    /// The tips, and "Block …?".
    pub(crate) fn safety_warnings_ui(&mut self, ctx: &egui::Context) {
        self.safety_warnings_dismissed();
        let t = self.theme.clone();
        if let Some(ch) = self.safety_warnings.block {
            let Some(user) = self.store.channels.get(&ch).and_then(|c| c.recipients.first()).cloned() else {
                self.safety_warnings.block = None;
                return;
            };
            let title = trf("Block {name}?", &[("name", &crate::streamer::name(&user))]);
            let text = tr("They won't be able to message you. If you feel their actions could harm someone, please submit a report to Discord.");
            let mut report = false;
            let can_report = self.first_dm_report(ch);
            let answer = Alert::new("safety_block", &title, Button::critical("Block")).subtitle(text).order(Order::Tooltip).show(ctx, &t, |ui| {
                if can_report.is_some() {
                    report = Button::secondary("Block and report").width(ui.available_width()).show(ui, &t).clicked();
                }
            });
            if answer.confirm || report {
                self.dismiss_safety_warning(ch);
                self.set_blocked_from(user.id, true, Some(FROM_BANNER));
            }
            if let Some(target) = can_report.filter(|_| report) {
                self.open_report(target);
            }
            if answer.confirm || answer.cancel || report {
                self.safety_warnings.block = None;
            }
            return;
        }
        let Some((ch, kind)) = self.safety_warnings.tips else { return };
        let Some(user) = self.store.channels.get(&ch).and_then(|c| c.recipients.first()).map(|u| u.id) else {
            self.safety_warnings.tips = None;
            return;
        };
        let ignored = self.store.relationships.get(&user).is_some_and(|r| r.user_ignored);
        let blocked = self.store.blocked(user);
        let subtitle = if kind == Kind::StolenAccount { "Keep an eye out for common scams" } else { "Remember, you're always in control" };
        let mut act = None;
        let answer = Alert::new("safety_tips", tr(if kind == Kind::Unsafe { "Safety tools" } else { "Safety Tips" }), Button::secondary("Close")).alone().subtitle(tr(subtitle)).show(ctx, &t, |ui| {
            ui.spacing_mut().item_spacing.y = 10.0;
            let tips: Vec<(&str, Option<&str>)> = if kind == Kind::StolenAccount { COMMON_SCAMS.iter().map(|(a, b)| (*a, Some(*b))).collect() } else { ALWAYS_IN_CONTROL.iter().map(|a| (*a, None)).collect() };
            for (i, (title, text)) in tips.into_iter().enumerate() {
                ui.horizontal_top(|ui| {
                    let (r, _) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::hover());
                    ui.painter().circle_filled(r.center(), 12.0, t.bg_selected);
                    ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, i + 1, medium(13.0), t.header_primary);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        let title = RichText::new(tr(title)).size(14.0).color(t.header_primary);
                        ui.add(Label::new(if text.is_some() { title.font(medium(14.0)) } else { title }).wrap());
                        if let Some(text) = text {
                            ui.add(Label::new(RichText::new(tr(text)).size(14.0).color(t.text_muted)).wrap());
                        }
                    });
                });
            }
            if kind == Kind::StolenAccount && ui.link(RichText::new(tr("Learn more about common scams")).size(14.0).color(t.text_link)).clicked() {
                super::leaving::open_link(ui.ctx(), SCAMS);
            }
            ui.add_space(4.0);
            ui.label(RichText::new(tr("More you can do")).font(medium(14.0)).color(t.text_muted));
            let mut row = |ui: &mut Ui, title: &str, text: &str, button: Button, what: Act| {
                let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 48.0), Sense::hover());
                ui.painter().rect_filled(r, 8.0, t.bg_secondary);
                ui.painter().text(pos2(r.left() + 12.0, r.top() + 15.0), egui::Align2::LEFT_CENTER, tr(title), medium(14.0), t.header_primary);
                let clip = ui.painter().with_clip_rect(r.with_max_x(r.right() - 100.0));
                clip.text(pos2(r.left() + 12.0, r.top() + 33.0), egui::Align2::LEFT_CENTER, tr(text), egui::FontId::proportional(12.0), t.text_muted);
                let at = Rect::from_center_size(pos2(r.right() - 52.0, r.center().y), vec2(84.0, Size::Sm.height()));
                if button.size(Size::Sm).show_at(ui, &t, at, ui.id().with(title)).clicked() {
                    act = Some(what);
                }
            };
            if kind == Kind::StolenAccount {
                row(ui, "Mute", "Turn off notifications for this chat.", Button::secondary("Mute"), Act::Mute);
                return;
            }
            row(ui, "Ignore", "Get space without letting them know", Button::secondary(if ignored { "Unignore" } else { "Ignore" }), Act::Ignore(!ignored));
            row(ui, "Block", "Stop seeing their messages", if blocked { Button::secondary("Unblock") } else { Button::critical("Block") }, Act::Block(!blocked));
            if kind == Kind::Unsafe {
                row(ui, "Report", "Help make Discord safer for everyone.", Button::secondary("Report"), Act::Report);
            }
        });
        if answer.confirm || answer.cancel {
            self.safety_warnings.tips = None;
        }
        if let Some(act) = act {
            self.safety_act(ch, kind, act);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    fn dm(warnings: serde_json::Value) -> Channel {
        Channel::deserialize(&json!({ "id": "9", "type": 1, "recipients": [{ "id": "2", "username": "a" }], "safety_warnings": warnings })).unwrap()
    }

    #[test]
    fn a_warning_shows_until_it_is_dismissed_or_runs_out() {
        let now = DateTime::parse_from_rfc3339("2026-12-26T12:00:00Z").unwrap().to_utc();
        let kind = |c: &Channel, young| warning(c, young, now).map(|(k, w)| (k, w.id.clone()));
        let stolen = |more: serde_json::Value| {
            let mut w = json!({ "id": "7", "type": 4 });
            w.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            dm(json!([w]))
        };
        assert_eq!(kind(&stolen(json!({ "expiry": "2026-12-27T00:00:00+00:00" })), false), Some((Kind::StolenAccount, "7".into())));
        assert_eq!(kind(&stolen(json!({ "expiry": null })), false), Some((Kind::StolenAccount, "7".into())));
        assert_eq!(kind(&stolen(json!({ "expiry": "2026-12-26T00:00:00+00:00" })), false), None);
        assert_eq!(kind(&stolen(json!({ "dismiss_timestamp": "2026-12-26T00:00:00+00:00" })), false), None);
        // Not over a request: that has its own Accept and Decline.
        let mut request = stolen(json!({}));
        request.is_message_request = true;
        assert_eq!(kind(&request, false), None);
    }

    #[test]
    fn the_warnings_for_teens_are_only_shown_to_them() {
        let now = Utc::now();
        let kind = |c: &Channel, young| warning(c, young, now).map(|(k, _)| k);
        let stranger = dm(json!([{ "id": "1", "type": 1 }, { "id": "2", "type": 4 }]));
        assert_eq!((kind(&stranger, true), kind(&stranger, false)), (Some(Kind::Stranger), Some(Kind::StolenAccount)));
        let talk = dm(json!([{ "id": "1", "type": 3 }, { "id": "2", "type": 4 }]));
        assert_eq!((kind(&talk, true), kind(&talk, false)), (Some(Kind::Unsafe), None));
    }

    #[test]
    fn an_odd_warning_does_not_cost_the_whole_chat() {
        let c = dm(json!([{ "id": 7, "type": "new" }, { "id": "8", "type": 4 }]));
        assert_eq!((c.id, c.safety_warnings.len()), (Id(9), 1));
        assert!(dm(serde_json::Value::Null).safety_warnings.is_empty());
    }
}
