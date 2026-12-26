//! Message requests: accepting and ignoring them, and the Spam list's "Mark as Not Spam".

use discord::model::{Channel, Id, Message};
use discord::settings_proto::Leaf;
use eframe::egui::{self, RichText, Ui};
use reqwest::Method;
use serde_json::{json, Value};

use super::button::{Alert, Button, Size};
use crate::app::RustCord;
use crate::i18n::{tr, trf};
use crate::style::Theme;

pub(crate) const ANSWER_TAG: &str = "request:";
pub(crate) const HAM_TAG: &str = "not-spam:";

/// Discord's account setting for "forward this message" (unset until "Don't show this again").
const RETRAINING_OPT_IN: [u64; 2] = [8, 19];

/// "Confirm this isn't spam", while it is asked.
pub struct NotSpam {
    channel: Id,
    forward: bool,
    dont_show: bool,
}

fn answer_call(channel: Id, accept: bool) -> (Method, String, Option<Value>) {
    let path = format!("/channels/{channel}/recipients/@me");
    match accept {
        true => (Method::PUT, path, Some(json!({ "consent_status": 2 }))),
        false => (Method::DELETE, path, None),
    }
}

fn parse_answer_tag(tag: &str) -> Option<(bool, Id)> {
    let (how, id) = tag.strip_prefix(ANSWER_TAG)?.split_once(':')?;
    Some((how == "accept", Id(id.parse().ok()?)))
}

/// The message Discord forwards: the longest of those `sender` opened the chat with.
fn opening_message(list: &[Message], sender: Id) -> Option<Id> {
    let mut best = list.iter().find(|m| m.author.id == sender)?;
    for m in list.iter().take_while(|m| m.author.id == sender) {
        if m.content.len() > best.content.len() {
            best = m;
        }
    }
    Some(best.id)
}

impl RustCord {
    /// Accept or ignore a message request; the list changes once Discord has agreed.
    pub fn answer_request(&mut self, channel: Id, accept: bool) {
        let tag = format!("{ANSWER_TAG}{}:{channel}", if accept { "accept" } else { "ignore" });
        if !self.api_busy(&tag) {
            let (method, path, body) = answer_call(channel, accept);
            self.api(&tag, method, path, body);
        }
    }

    pub(crate) fn request_answered(&mut self, tag: &str, result: Result<Value, String>) {
        let Some((accept, channel)) = parse_answer_tag(tag) else { return };
        if let Err(e) = result {
            let spam = self.store.channels.get(&channel).is_some_and(|c| c.is_spam);
            let said = if spam {
                tr("Uh oh! Something went wrong while updating this spam message. Please wait a moment and try again.")
            } else {
                tr("Uh oh! Something went wrong while updating this message request. Please wait a moment and try again.")
            };
            return self.toast(format!("{said} ({e})"), true);
        }
        if self.request_preview == Some(channel) {
            self.request_preview = None;
        }
        if accept {
            if let Some(c) = self.store.channels.get_mut(&channel) {
                c.is_message_request = false;
            }
            self.requests_open = false;
            self.select_channel(Some(channel));
        } else {
            self.store.channels.remove(&channel);
            if self.current_channel == Some(channel) {
                self.current_channel = None;
                self.friends_open = true;
                self.requests_open = true;
            }
        }
    }

    /// What stands where the composer would on a request: Some(accept) for
    /// Decline / Accept DM; a spam one asks whether it was spam.
    pub(super) fn request_footer_ui(&mut self, ui: &mut Ui, t: &Theme, channel: &Channel) -> Option<bool> {
        if channel.is_spam {
            ui.add(egui::Label::new(RichText::new(tr("Was this message spam? Let us know and help improve Discord’s spam filtering.")).size(14.0).color(t.text_muted)).wrap());
            ui.add_space(8.0);
            if Button::secondary("Mark as Not Spam").size(Size::Sm).show(ui, t).clicked() {
                self.mark_not_spam(channel.id);
            }
            return None;
        }
        let spam = self.first_dm_report(channel.id);
        let mut report = false;
        let answer = super::chat::request_bar(ui, t, spam.map(|_| &mut report));
        if let Some(target) = spam.filter(|_| report) {
            self.open_report(target);
        }
        answer
    }

    /// The message "Report Spam" on a Spam row reports (none until it has been fetched).
    pub(super) fn spam_report_target(&self, channel: Id) -> Option<super::report::Target> {
        let sender = self.store.channels.get(&channel)?.recipients.first()?.id;
        let message = self.request_previews.get(&channel).filter(|m| m.author.id == sender)?.id;
        Some(super::report::Target::FirstDm { channel, message })
    }

    fn mark_not_spam(&mut self, channel: Id) {
        match self.account_proto.bool(&RETRAINING_OPT_IN) {
            Some(forward) => self.not_spam(channel, forward),
            None => self.not_spam_ask = Some(NotSpam { channel, forward: true, dont_show: true }),
        }
    }

    fn not_spam(&mut self, channel: Id, forward: bool) {
        if forward {
            let sender = self.store.channels.get(&channel).and_then(|c| c.recipients.first()).map(|u| u.id);
            let message = sender.zip(self.store.messages.get(&channel)).and_then(|(u, m)| opening_message(&m.list, u));
            if let Some(message) = message {
                self.api(&format!("{HAM_TAG}menu:{channel}:{message}"), Method::GET, "/reporting/menu/first_dm?variant=_first_dm_ham_v1", None);
            }
        }
        self.answer_request(channel, true);
    }

    /// Discord's answers to forwarding: its menu, which is sent straight back, then the report's.
    pub(crate) fn spam_forwarded(&mut self, tag: &str, result: Result<Value, String>) {
        let menu_of = tag.strip_prefix(HAM_TAG).and_then(|t| t.strip_prefix("menu:")).and_then(|t| t.split_once(':'));
        let sent = result.and_then(|v| {
            let Some((channel, message)) = menu_of else { return Ok(()) };
            let menu = super::report::parse_menu(v).map_err(|e| e.to_string())?;
            let id = |s: &str| s.parse().map(Id).map_err(|_| "bad message".to_string());
            let body = super::report::not_spam_body(&menu, id(channel)?, id(message)?);
            self.api(&format!("{HAM_TAG}send"), Method::POST, "/reporting/first_dm", Some(body));
            Ok(())
        });
        if let Err(e) = sent {
            self.toast(trf("Couldn't forward the message to Discord: {e}", &[("e", &e)]), true);
        }
    }

    pub(crate) fn not_spam_ui(&mut self, ctx: &egui::Context) {
        let Some(mut ask) = self.not_spam_ask.take() else { return };
        let t = self.theme.clone();
        let answer = Alert::new("not_spam", tr("Confirm this isn't spam"), Button::primary("Confirm"))
            .subtitle(tr("Are you sure this message isn't spam?"))
            .show(ctx, &t, |ui| {
                super::compose_tools::checkbox(ui, &t, &mut ask.forward, "Help improve our spam filter by forwarding this message to Discord");
                ui.add_space(8.0);
                super::compose_tools::checkbox(ui, &t, &mut ask.dont_show, "Don't show this again");
            });
        if answer.confirm {
            if ask.dont_show {
                self.set_proto(&RETRAINING_OPT_IN, Leaf::BoolValue(ask.forward));
            }
            self.not_spam(ask.channel, ask.forward);
        } else if !answer.cancel {
            self.not_spam_ask = Some(ask);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(id: u64, author: u64, content: &str) -> Message {
        serde_json::from_value(json!({ "id": id.to_string(), "channel_id": "1", "author": { "id": author.to_string(), "username": "a" }, "content": content, "timestamp": "2026-12-25T00:00:00Z" })).unwrap()
    }

    #[test]
    fn accepting_and_ignoring_a_request() {
        assert_eq!(answer_call(Id(7), true), (Method::PUT, "/channels/7/recipients/@me".into(), Some(json!({ "consent_status": 2 }))));
        assert_eq!(answer_call(Id(7), false), (Method::DELETE, "/channels/7/recipients/@me".into(), None));
        assert_eq!(parse_answer_tag("request:accept:7"), Some((true, Id(7))));
        assert_eq!(parse_answer_tag("request:ignore:7"), Some((false, Id(7))));
    }

    #[test]
    fn the_longest_of_the_strangers_opening_messages_is_forwarded() {
        let list = [message(1, 2, "hi"), message(2, 2, "buy these coins now"), message(3, 9, "no"), message(4, 2, "a much longer message that came after my answer")];
        assert_eq!(opening_message(&list, Id(2)), Some(Id(2)));
        assert_eq!(opening_message(&list, Id(5)), None);
    }

    #[test]
    fn not_spam_setting_is_told_apart_from_unset() {
        let mut raw = discord::settings_proto::RawSettings::default();
        assert_eq!(raw.bool(&RETRAINING_OPT_IN), None);
        for forward in [false, true] {
            raw.set(&RETRAINING_OPT_IN, Leaf::BoolValue(forward)).unwrap();
            assert_eq!(raw.bool(&RETRAINING_OPT_IN), Some(forward));
        }
    }
}
