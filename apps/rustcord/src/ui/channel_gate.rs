//! What stands before an age-restricted or a spoiler channel until you say
//! to go on. As in Discord web, nothing of the channel is asked for before.

use super::button::{Button, Size};
use crate::app::RustCord;
use crate::i18n::tr;
use crate::store::Store;
use crate::style::{bold_font, icon, icon_font};
use discord::model::{Channel, Id};
use eframe::egui::{Label, RichText, Ui};
use std::collections::BTreeSet;

const AGE_HELP: &str = "https://support.discord.com/hc/en-us/articles/115000084051";

/// What you agreed to on this device: the servers whose age-restricted
/// channels open, and the spoiler channels shown, by account.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Agreed {
    age_by_account: BTreeSet<(Id, Id)>,
    spoilers: BTreeSet<(Id, Id)>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Gate {
    /// (`server`: all of the server is, not just the channel.)
    Age { guild: Id, server: bool },
    /// Discord knows you to be too young.
    TooYoung { server: bool },
    /// The channel, or the one a thread is in.
    Spoiler(Id),
}

impl Agreed {
    /// What has to be agreed to before `c` opens, the age first.
    pub fn gate(&self, store: &Store, c: &Channel) -> Option<Gate> {
        let guild = c.guild_id?;
        let parent = c.parent_id.and_then(|p| store.channels.get(&p));
        let server = store.guilds.get(&guild).is_some_and(|g| g.guild.age_restricted());
        // (A thread is as its channel is; a category says nothing of those in it.)
        let of_thread = parent.filter(|_| discord::model::channel_kind::is_thread(c.kind));
        if server || c.nsfw || of_thread.is_some_and(|p| p.nsfw) {
            if store.age.too_young() {
                return Some(Gate::TooYoung { server });
            }
            if !self.of_age(store, guild) {
                return Some(Gate::Age { guild, server });
            }
        }
        let spoiler = [Some(c), of_thread].into_iter().flatten().find(|c| c.flags & Channel::FLAG_SPOILER != 0)?;
        (!store.me_id().is_some_and(|me| self.shows_spoilers(me, spoiler.id))).then_some(Gate::Spoiler(spoiler.id))
    }

    fn agree(&mut self, me: Option<Id>, gate: Gate) {
        match gate {
            Gate::Age { guild, .. } => {
                self.age_by_account.extend(me.map(|me| (me, guild)));
            }
            Gate::Spoiler(channel) => {
                self.spoilers.extend(me.map(|me| (me, channel)));
            }
            Gate::TooYoung { .. } => {}
        }
    }

    pub fn of_age(&self, store: &Store, guild: Id) -> bool {
        !store.age.too_young() && store.me_id().is_some_and(|me| self.age_by_account.contains(&(me, guild)))
    }

    pub fn shows_spoilers(&self, me: Id, channel: Id) -> bool {
        self.spoilers.contains(&(me, channel))
    }

    fn hide_spoilers(&mut self, me: Id, channel: Id) {
        self.spoilers.remove(&(me, channel));
    }
}

/// What a notification says of a message in a spoiler channel.
pub fn spoiler_notice(content: &str, types: &[Option<&str>]) -> &'static str {
    match types {
        [] => "Sent a message in a spoiler channel",
        [one] if content.trim().is_empty() => match one.unwrap_or_default() {
            "image/gif" => "Sent a GIF in a spoiler channel",
            t if t.starts_with("image/") => "Sent an image in a spoiler channel",
            t if t.starts_with("video/") => "Sent a video in a spoiler channel",
            _ => "Sent a message with attachments in a spoiler channel",
        },
        _ => "Sent a message with attachments in a spoiler channel",
    }
}

/// Check the current permissions even if the message came from an earlier page.
pub(super) fn preview_allowed(store: &Store, agreed: &Agreed, channel: Id) -> bool {
    let Some(c) = store.channels.get(&channel) else { return false };
    if discord::model::channel_kind::is_thread(c.kind) {
        let Some(parent) = c.parent_id.and_then(|p| store.channels.get(&p)) else { return false };
        if store.is_hidden(parent) {
            return false;
        }
    }
    !store.is_hidden(c) && agreed.gate(store, c).is_none()
}

impl RustCord {
    pub(crate) fn can_preview(&self, channel: Id) -> bool {
        preview_allowed(&self.store, &self.prefs.agreed, channel)
    }

    pub fn channel_gate(&self, channel: Id) -> Option<Gate> {
        self.prefs.agreed.gate(&self.store, self.store.channels.get(&channel)?)
    }

    /// "Re-hide Spoiler Channel", in the channel's menu.
    pub fn rehide_spoilers(&mut self, channel: Id) {
        if let Some(me) = self.store.me_id() {
            self.prefs.agreed.hide_spoilers(me, channel);
            self.save_prefs();
        }
    }

    pub(super) fn channel_gate_ui(&mut self, ui: &mut Ui, channel: &Channel, gate: Gate) {
        let t = self.theme.clone();
        let name = self.store.label(channel);
        let (title, text, go, back) = match gate {
            Gate::Age { server: true, .. } => (tr("Age-Restricted Server"), tr("This server contains sensitive content marked as age-restricted. Do you wish to proceed?"), true, "No thanks"),
            Gate::Age { .. } => (tr("Age-Restricted Channel"), tr("This channel contains adult content marked as age-restricted. Do you wish to proceed?"), true, "No thanks"),
            Gate::TooYoung { server: true } => (tr("You do not have access to this age-restricted server"), tr("You must be over legal age in order to view age-restricted servers."), false, "Go Back"),
            Gate::TooYoung { .. } => (tr("Sorry, you're not old enough to view this age-restricted channel"), tr("You need to be 18 or older in order to view age-restricted channels on Discord."), false, "Go Back"),
            Gate::Spoiler(_) => (name.as_str(), tr("This channel may contain spoilers. Do you wish to see the contents of this channel?"), true, "Go Back"),
        };
        let topic = channel.topic.as_deref().map(str::trim).filter(|topic| !topic.is_empty() && matches!(gate, Gate::Spoiler(_)));
        let (mut agreed, mut left) = (false, false);
        ui.vertical_centered(|ui| {
            ui.add_space((ui.available_height() / 2.0 - 150.0).max(24.0));
            let width = ui.available_width().min(480.0);
            ui.scope(|ui| {
                ui.set_max_width(width);
                let (glyph, colour) = if matches!(gate, Gate::Spoiler(_)) { (icon::EYE_SLASH, t.text_muted) } else { (icon::SHIELD, t.danger) };
                ui.label(RichText::new(glyph).font(icon_font(64.0)).color(colour));
                ui.add_space(16.0);
                ui.add(Label::new(RichText::new(title).font(bold_font(24.0)).color(t.header_primary)).wrap());
                if let Some(topic) = topic {
                    ui.add_space(8.0);
                    ui.add(Label::new(RichText::new(topic.lines().next().unwrap_or_default()).size(14.0).color(t.text_muted)).truncate());
                }
                ui.add_space(8.0);
                ui.add(Label::new(RichText::new(text).size(16.0).color(t.text_normal)).wrap());
                if !go && ui.link(RichText::new(tr("Learn more")).size(14.0)).clicked() {
                    super::leaving::open_link(ui.ctx(), AGE_HELP);
                }
            });
            ui.add_space(24.0);
            let (back, on) = (Button::secondary(tr(back)).size(Size::Md), Button::primary(tr("Continue")).size(Size::Md));
            let both = back.measure(ui) + if go { 8.0 + on.measure(ui) } else { 0.0 };
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                ui.add_space(((ui.available_width() - both) / 2.0).max(0.0));
                left = back.show(ui, &t).clicked();
                agreed = go && on.show(ui, &t).clicked();
            });
        });
        if agreed {
            self.prefs.agreed.agree(self.store.me_id(), gate);
            self.save_prefs();
        } else if left {
            self.leave_gated_channel();
        }
    }

    /// Back to where you were, or else the server's first channel you may
    /// see at once, or your friends.
    fn leave_gated_channel(&mut self) {
        let guild = self.current_guild;
        while self.can_go_back() {
            self.navigate_history(false);
            if self.current_channel.is_none_or(|c| self.channel_gate(c).is_none()) {
                return;
            }
        }
        match self.store.first_text_channel(guild).filter(|c| guild.is_some() && self.channel_gate(*c).is_none()) {
            Some(channel) => {
                self.current_guild = guild;
                self.select_channel(Some(channel));
            }
            None => {
                self.current_guild = None;
                self.select_channel(None);
                self.friends_open = true;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn store() -> Store {
        let mut store = Store::default();
        store.me = Some(discord::model::User { id: Id(1), ..Default::default() });
        store.age = crate::sensitive::Age::from_ready(&json!({ "user": { "nsfw_allowed": true } }));
        for c in [
            json!({ "id": "10", "type": 0, "guild_id": "5", "name": "adults", "nsfw": true }),
            json!({ "id": "11", "type": 11, "guild_id": "5", "parent_id": "10", "name": "a thread there" }),
            json!({ "id": "12", "type": 0, "guild_id": "5", "name": "endings", "flags": 1 << 21 }),
            json!({ "id": "13", "type": 11, "guild_id": "5", "parent_id": "12", "name": "a thread there" }),
            json!({ "id": "14", "type": 0, "guild_id": "5", "name": "general" }),
        ] {
            store.upsert_channel(&c);
        }
        store
    }

    #[test]
    fn a_gate_stands_until_its_agreed_to_and_threads_follow_their_channel() {
        let (mut store, mut agreed) = (store(), Agreed::default());
        let gate = |agreed: &Agreed, store: &Store, id| agreed.gate(store, &store.channels[&Id(id)]);
        let age = Some(Gate::Age { guild: Id(5), server: false });
        assert_eq!((gate(&agreed, &store, 10), gate(&agreed, &store, 11)), (age, age));
        assert_eq!((gate(&agreed, &store, 12), gate(&agreed, &store, 13)), (Some(Gate::Spoiler(Id(12))), Some(Gate::Spoiler(Id(12)))));
        assert_eq!(gate(&agreed, &store, 14), None);

        // The age is agreed to for all the server, a spoiler for its channel.
        agreed.agree(Some(Id(1)), Gate::Age { guild: Id(5), server: false });
        agreed.agree(Some(Id(1)), Gate::Spoiler(Id(12)));
        assert!([10, 11, 12, 13].iter().all(|id| gate(&agreed, &store, *id).is_none()));
        agreed.hide_spoilers(Id(1), Id(12));
        assert_eq!(gate(&agreed, &store, 13), Some(Gate::Spoiler(Id(12))));

        // No agreeing one's way past an age Discord knows; unknown isn't too young.
        store.age = crate::sensitive::Age::from_ready(&json!({ "user": { "nsfw_allowed": false } }));
        assert_eq!(gate(&agreed, &store, 11), Some(Gate::TooYoung { server: false }));
        store.age = crate::sensitive::Age::from_ready(&json!({ "user": {} }));
        assert_eq!(gate(&agreed, &store, 10), None);
    }

    #[test]
    fn previews_follow_the_parent_even_for_cached_messages() {
        let mut store = Store::default();
        let agreed = Agreed::default();
        store.upsert_channel(&serde_json::json!({"id":"11","type":11,"guild_id":"5","parent_id":"10"}));
        assert!(!preview_allowed(&store, &agreed, Id(11)));
        store.upsert_channel(&serde_json::json!({"id":"10","type":0,"guild_id":"5"}));
        assert!(preview_allowed(&store, &agreed, Id(11)));
        store.channels.get_mut(&Id(10)).unwrap().flags = discord::model::Channel::FLAG_SPOILER;
        assert!(!preview_allowed(&store, &agreed, Id(11)));
        store.upsert_channel(&serde_json::json!({"id":"10","type":0,"guild_id":"5","nsfw":true}));
        assert!(!preview_allowed(&store, &agreed, Id(11)));
        store.upsert_channel(&serde_json::json!({"id":"20","type":1}));
        assert!(preview_allowed(&store, &agreed, Id(20)));
    }

    #[test]
    fn agreements_do_not_follow_an_account_switch() {
        let mut store = store();
        let mut agreed = Agreed::default();
        agreed.agree(store.me_id(), Gate::Age { guild: Id(5), server: false });
        agreed.agree(store.me_id(), Gate::Spoiler(Id(12)));
        let saved = serde_json::to_string(&agreed).unwrap();
        let saved: Agreed = serde_json::from_str(&saved).unwrap();
        assert!(saved.of_age(&store, Id(5)));
        store.me.as_mut().unwrap().id = Id(2);
        assert!(!saved.of_age(&store, Id(5)));
        assert_eq!(saved.gate(&store, &store.channels[&Id(11)]), Some(Gate::Age { guild: Id(5), server: false }));
        assert_eq!(saved.gate(&store, &store.channels[&Id(13)]), Some(Gate::Spoiler(Id(12))));
    }

    #[test]
    fn a_spoiler_channels_notification_tells_only_the_kind_of_message() {
        assert_eq!(spoiler_notice("he dies", &[]), "Sent a message in a spoiler channel");
        assert_eq!(spoiler_notice("", &[Some("image/gif")]), "Sent a GIF in a spoiler channel");
        assert_eq!(spoiler_notice("", &[Some("image/png")]), "Sent an image in a spoiler channel");
        assert_eq!(spoiler_notice("", &[Some("video/mp4")]), "Sent a video in a spoiler channel");
        assert_eq!(spoiler_notice("look", &[Some("video/mp4")]), "Sent a message with attachments in a spoiler channel");
        assert_eq!(spoiler_notice("", &[None, None]), "Sent a message with attachments in a spoiler channel");
    }
}
