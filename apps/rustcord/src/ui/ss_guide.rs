//! Server Settings → Onboarding → Server Guide: the welcome sign, the new
//! member to-dos, the resource pages and the banner.

use super::super::community_pages::save_bar;
use super::super::safety_pages::{dialog, first_frame, run};
use super::super::{btn, divider, help, input, link, prepare_image, section, tag_guild, Act, Btn, Theme, IMAGE_EXTS};
use super::{dropped, emoji, grip};
use crate::app::RustCord;
use crate::features::{EmojiSlot, PickedEmoji, PickerTarget};
use crate::i18n::{tr, trf};
use crate::style::bold;
use discord::model::{channel_kind, permissions, Id};
use eframe::egui::{self, Margin, RichText, Ui};
use reqwest::Method;
use serde_json::{json, Value};
use std::time::Instant;

const MAX_TASKS: usize = 5;
const MAX_RESOURCES: usize = 7;
const MIN_MESSAGE: usize = 7;
/// Field limits of RustCord's own: Discord refuses what it finds too long.
const MESSAGE_LEN: usize = 300;
const TITLE_LEN: usize = 100;
const DESCRIPTION_LEN: usize = 200;

#[derive(Clone, PartialEq, Debug, Default)]
struct Item {
    channel: String,
    /// The task is done by sending a message rather than visiting.
    chat: bool,
    title: String,
    description: String,
    emoji: Option<Value>,
    icon: Option<String>,
}

#[derive(Clone, PartialEq, Debug, Default)]
struct Guide {
    authors: Vec<String>,
    message: String,
    tasks: Vec<Item>,
    resources: Vec<Item>,
    enabled: bool,
}

#[derive(Clone)]
enum Form {
    Welcome { author: Option<String>, message: String, search: String },
    /// `at` is None for a new one.
    Item { resource: bool, at: Option<usize>, item: Item, tried: bool },
}

#[derive(Clone, Default)]
struct GuideUi {
    /// (as Discord has it, as edited); None until the settings have loaded.
    guide: Option<(Guide, Guide)>,
    form: Option<Form>,
    sending: Option<Guide>,
    error: Option<String>,
}

pub(super) fn forget(ctx: &egui::Context) {
    ctx.data_mut(|d| d.remove_by_type::<GuideUi>());
}

fn state_id(g: Id) -> egui::Id {
    egui::Id::new(("ss_guide", g.0))
}
fn tag(g: Id) -> String {
    format!("ss:guide:{g}")
}
fn tag_save(g: Id) -> String {
    format!("ss:guide-save:{g}")
}
fn tag_banner(g: Id) -> String {
    format!("ss:guide-banner:{g}")
}
fn path(g: Id) -> String {
    format!("/guilds/{g}/new-member-welcome")
}

fn items(v: &Value) -> Option<Vec<Item>> {
    if v.is_null() {
        return Some(Vec::new());
    }
    v.as_array()?
        .iter()
        .map(|i| {
            Some(Item {
                channel: i["channel_id"].as_str()?.into(),
                chat: i["action_type"].as_u64() == Some(1),
                title: i["title"].as_str()?.into(),
                description: i["description"].as_str().unwrap_or_default().into(),
                emoji: Some(i["emoji"].clone()).filter(|e| e["id"].is_string() || e["name"].as_str().is_some_and(|n| !n.is_empty())),
                icon: i["icon"].as_str().map(String::from),
            })
        })
        .collect()
}

/// None unless every part a save would replace came back.
fn parse(v: &Value) -> Option<Guide> {
    let o = v.as_object()?;
    let welcome = o.get("welcome_message")?;
    Some(Guide {
        authors: welcome["author_ids"].as_array().into_iter().flatten().filter_map(Value::as_str).map(String::from).collect(),
        message: welcome["message"].as_str().unwrap_or_default().into(),
        tasks: items(o.get("new_member_actions")?)?,
        resources: items(o.get("resource_channels")?)?,
        enabled: v["enabled"].as_bool().unwrap_or(false),
    })
}

fn wire_emoji(e: Option<&Value>) -> Value {
    let mut out = serde_json::Map::new();
    for key in ["id", "name", "animated"] {
        if let Some(v) = e.map(|e| &e[key]).filter(|v| !v.is_null()) {
            out.insert(key.into(), v.clone());
        }
    }
    Value::Object(out)
}

/// The whole-settings PUT, as web sends it: entries whose channel is gone are
/// left out.
fn body(g: Id, guide: &Guide, exists: &dyn Fn(&str) -> bool) -> Value {
    let entries = |list: &[Item], task: bool| -> Vec<Value> {
        list.iter()
            .filter(|i| exists(&i.channel))
            .map(|i| {
                let mut v = json!({ "channel_id": i.channel, "title": i.title, "description": i.description, "emoji": wire_emoji(i.emoji.as_ref()) });
                if task {
                    v["action_type"] = json!(u8::from(i.chat));
                }
                if let Some(icon) = &i.icon {
                    v["icon"] = json!(icon);
                }
                v
            })
            .collect()
    };
    json!({
        "guild_id": g.to_string(),
        "welcome_message": { "author_ids": guide.authors, "message": guide.message },
        "new_member_actions": entries(&guide.tasks, true),
        "resource_channels": entries(&guide.resources, false),
        "enabled": guide.enabled,
    })
}

fn is_empty(guide: &Guide) -> bool {
    guide.authors.is_empty() && guide.message.is_empty() && guide.tasks.is_empty() && guide.resources.is_empty()
}

/// Discord's rule for a guide that may be saved: nothing at all, or a welcome
/// message with an author and to-dos everyone can see.
fn valid(guide: &Guide, everyone_sees: &dyn Fn(&str) -> bool) -> bool {
    is_empty(guide) || (guide.message.chars().count() >= MIN_MESSAGE && !guide.authors.is_empty() && guide.tasks.iter().all(|t| everyone_sees(&t.channel)))
}

/// Why a channel can't take this entry, in Discord's words.
fn channel_problem(resource: bool, sees: bool, sends: bool) -> Option<&'static str> {
    if resource {
        (!sees || sends).then_some("Assigned channel must be readonly for @everyone")
    } else {
        (!sees).then_some("Assigned channel is missing permissions for @everyone")
    }
}

impl RustCord {
    /// What @everyone may do in a channel.
    fn everyone_can(&self, g: Id, channel: &str, bit: u64) -> bool {
        let Ok(id) = channel.parse().map(Id) else { return false };
        let (Some(gs), Some(c)) = (self.store.guilds.get(&g), self.store.channels.get(&id)) else { return false };
        let mut perms: u64 = gs.guild.roles.iter().find(|r| r.id == g).and_then(|r| r.permissions.parse().ok()).unwrap_or(0);
        if perms & permissions::ADMINISTRATOR != 0 {
            return true;
        }
        if let Some(o) = c.permission_overwrites.iter().find(|o| o.id == g) {
            perms &= !o.deny.parse::<u64>().unwrap_or(0);
            perms |= o.allow.parse::<u64>().unwrap_or(0);
        }
        perms & bit != 0
    }

    fn guide_channel_name(&self, id: &str) -> String {
        id.parse().ok().and_then(|i| self.store.channels.get(&Id(i))).map_or_else(|| tr("Unknown channel").to_string(), crate::store::Store::channel_label)
    }

    fn guide_banner(&self, ui: &mut Ui, t: &Theme, acts: &mut Vec<Act>, g: Id) {
        ui.label(bold(tr("Server Guide Banner")).size(16.0).color(t.header_primary));
        help(ui, t, "The recommended minimum size is 1920x480 and recommended aspect ratio is 4:1.");
        ui.add_space(8.0);
        if !self.store.guilds.get(&g).is_some_and(|s| s.guild.has_feature("BANNER")) {
            help(ui, t, "Unlock with Boosting");
            return;
        }
        self.on_answer(acts, tag_banner(g), move |app, r| match r {
            Ok(v) => app.ss_guild_changed(g, v.clone()),
            Err(e) => app.toast(trf("Couldn't save the server settings: {e}", &[("e", &e)]), true),
        });
        let (gtag, gpath) = (tag_guild(g), format!("/guilds/{g}"));
        self.ss_want(acts, gtag.clone(), gpath.clone());
        let Some(v) = self.ss_loaded(ui, t, &gtag, &gpath, acts) else { return };
        let banner = v["home_header"].as_str();
        if let Some(hash) = banner {
            let url = format!("https://cdn.discordapp.com/home-headers/{g}/{hash}.png?size=1280");
            let w = ui.available_width().min(440.0);
            ui.add(egui::Image::new(url).fit_to_exact_size(egui::vec2(w, w / 4.0)).rounding(8.0));
        }
        let busy = self.api_busy(&tag_banner(g));
        ui.horizontal(|ui| {
            if btn(ui, t, Btn::Secondary, "Upload Background", !busy).clicked() {
                acts.push(run(move |app| {
                    let Some(file) = rfd::FileDialog::new().set_title(tr("Choose Image")).add_filter(tr("Images"), &IMAGE_EXTS).pick_file() else { return };
                    match prepare_image(&file, 1920, 10 << 20) {
                        Ok(img) => app.api(&tag_banner(g), Method::PATCH, format!("/guilds/{g}"), Some(json!({ "home_header": img.data_uri }))),
                        Err(e) => app.toast(e, true),
                    }
                }));
            }
            if banner.is_some() && link(ui, "Remove", t.danger).clicked() {
                acts.push(run(move |app| app.api(&tag_banner(g), Method::PATCH, format!("/guilds/{g}"), Some(json!({ "home_header": null })))));
            }
        });
    }

    /// The page in place of Onboarding's; false once "Back" is pressed.
    pub(super) fn ss_guide(&self, ui: &mut Ui, t: &Theme, acts: &mut Vec<Act>, g: Id) -> bool {
        let key = state_id(g);
        let mut st = ui.data_mut(|d| d.get_temp::<GuideUi>(key)).unwrap_or_default();
        // Read again at each visit: a save replaces the whole guide, so an old
        // copy would undo what others changed since.
        let clean = st.guide.as_ref().is_none_or(|(saved, edit)| saved == edit) && st.sending.is_none();
        if first_frame(ui, "guide", g) && clean && !self.api_busy(&tag(g)) && self.api_result(&tag(g)).is_some() {
            st = GuideUi::default();
            ui.data_mut(|d| d.insert_temp(key, st));
            acts.push(run(move |app| drop(app.api_take(&tag(g)))));
            ui.ctx().request_repaint();
            return true;
        }
        let back = link(ui, "Back to Onboarding Settings", t.text_link).clicked();
        ui.label(bold(tr("Server Guide")).size(20.0).color(t.header_primary));
        ui.add_space(16.0);
        self.on_answer(acts, tag_save(g), move |app, r| {
            let key = state_id(g);
            let mut st = app.ctx.data_mut(|d| d.get_temp::<GuideUi>(key)).unwrap_or_default();
            let sent = st.sending.take();
            match r {
                Ok(v) => match (parse(&v).or(sent), st.guide.as_mut()) {
                    (Some(now), Some((saved, edit))) => {
                        if edit == saved || st.error.is_none() {
                            *edit = now.clone();
                        }
                        *saved = now;
                    }
                    _ => st.guide = None,
                },
                Err(e) => st.error = Some(e),
            }
            app.ctx.data_mut(|d| d.insert_temp(key, st));
        });
        if st.guide.is_none() {
            self.ss_want(acts, tag(g), path(g));
            if let Some(v) = self.ss_loaded(ui, t, &tag(g), &path(g), acts) {
                match parse(v) {
                    Some(mut guide) => {
                        // (Web drops what's about a channel that is gone.)
                        let there = |i: &Item| i.channel.parse().is_ok_and(|c| self.store.channels.contains_key(&Id(c)));
                        guide.tasks.retain(there);
                        guide.resources.retain(there);
                        st.guide = Some((guide.clone(), guide));
                    }
                    None => {
                        ui.label(RichText::new(tr("Couldn't load this: Discord's answer is missing parts of the page.")).color(t.danger));
                        if btn(ui, t, Btn::Secondary, "Try Again", true).clicked() {
                            acts.push(Act::Refetch(tag(g), path(g)));
                        }
                    }
                }
            }
        }
        if let Some((saved, mut edit)) = st.guide.clone() {
            self.guide_body(ui, t, acts, g, &mut st, &saved, &mut edit);
            if let Some((_, current)) = st.guide.as_mut() {
                *current = edit;
            }
        }
        // Changes are saved or reset before leaving, as on any page.
        let unsaved = st.guide.as_ref().is_some_and(|(a, b)| a != b);
        let back = back && !unsaved || back && { crate::ui::server_settings::nag_save_bar(ui.ctx()); false };
        if back {
            // (Fetched afresh next time.)
            st = GuideUi::default();
            acts.push(run(move |app| drop(app.api_take(&tag(g)))));
        }
        ui.data_mut(|d| d.insert_temp(key, st));
        !back
    }

    #[allow(clippy::too_many_arguments)]
    fn guide_body(&self, ui: &mut Ui, t: &Theme, acts: &mut Vec<Act>, g: Id, st: &mut GuideUi, saved: &Guide, edit: &mut Guide) {
        let busy = st.sending.is_some();
        let dirty = saved != edit;
        let sees = |c: &str| self.everyone_can(g, c, permissions::VIEW_CHANNEL);

        if !is_empty(saved) {
            let mut on = saved.enabled;
            let can = !busy && !dirty && (saved.enabled || valid(saved, &sees));
            ui.add_enabled_ui(can, |ui| super::super::switch_row(ui, t, "Enable Server Guide", None, &mut on));
            if on != saved.enabled {
                let mut next = saved.clone();
                next.enabled = on;
                self.guide_send(acts, g, st, next);
                edit.enabled = on;
            }
            if !saved.enabled && !dirty && !valid(saved, &sees) {
                help(ui, t, "You must have a welcome message and valid channels for any To Do tasks.");
            }
            divider(ui, t);
        }

        ui.label(bold(tr("Welcome Sign")).size(16.0).color(t.header_primary));
        help(ui, t, "Tell new members what's special about your community and why you're excited to see them!");
        ui.add_space(8.0);
        if !edit.message.is_empty() {
            ui.label(RichText::new(&edit.message).size(14.0).color(t.text_normal));
            ui.add_space(8.0);
        }
        let label = if edit.message.is_empty() { "Set Up Welcome Sign" } else { "Edit" };
        if btn(ui, t, Btn::Secondary, label, !busy).clicked() {
            st.form = Some(Form::Welcome { author: edit.authors.first().cloned().or_else(|| self.store.me_id().map(|i| i.to_string())), message: edit.message.clone(), search: String::new() });
        }

        for resource in [false, true] {
            divider(ui, t);
            if resource {
                ui.label(bold(tr("Resource Pages")).size(16.0).color(t.header_primary));
                help(ui, t, "Turn read-only channels into fancy resource pages in your Server Guide. They will no longer appear on the channel list unless you enable All Channels. Resources come with some perks:");
                for perk in [
                    "Members start at the top of pages instead of the bottom of a message thread",
                    "Chat bars and avatars are removed so it looks cleaner",
                    "All the content, embeds, media, and formatting will stay the same",
                ] {
                    help(ui, t, &format!("• {}", tr(perk)));
                }
            } else {
                ui.label(bold(tr("New Member To Do's")).size(16.0).color(t.header_primary));
                help(ui, t, "Optionally add up to 5 tasks for your new members to do. Get them to talk and engage in your channels.");
                if self.store.guilds.get(&g).is_some_and(|s| s.guild.rules_channel_id.is_some()) {
                    ui.add_space(6.0);
                    ui.label(RichText::new(tr("Read the rules")).size(14.0).color(t.text_muted));
                }
            }
            ui.add_space(8.0);
            let kind = if resource { "resource" } else { "task" };
            let list = if resource { &mut edit.resources } else { &mut edit.tasks };
            let mut moved = None;
            for (n, item) in list.iter().enumerate() {
                let row = egui::Frame::none().fill(t.bg_secondary).rounding(8.0).inner_margin(Margin::symmetric(12.0, 8.0)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        // (A save's answer replaces the lists: nothing moves meanwhile.)
                        ui.add_enabled_ui(!busy, |ui| grip(ui, t, egui::Id::new(("ss_guide_drag", kind, n)), (resource, n)));
                        emoji(ui, item.emoji.as_ref());
                        ui.vertical(|ui| {
                            ui.label(bold(&item.title).size(15.0).color(t.header_primary));
                            help(ui, t, &trf("in #{channelName}", &[("channelName", &self.guide_channel_name(&item.channel))]));
                            let problem = channel_problem(resource, sees(&item.channel), self.everyone_can(g, &item.channel, permissions::SEND_MESSAGES));
                            if let Some(p) = problem {
                                ui.label(RichText::new(tr(p)).size(13.0).color(t.danger));
                            }
                        });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if btn(ui, t, Btn::Secondary, "Edit", !busy).clicked() {
                                st.form = Some(Form::Item { resource, at: Some(n), item: item.clone(), tried: false });
                            }
                        });
                    });
                });
                if let Some(from) = dropped::<(bool, usize)>(&row.response).filter(|d| d.0 == resource) {
                    moved = Some((from.1, n));
                }
                ui.add_space(6.0);
            }
            if let Some((from, to)) = moved.filter(|&(from, to)| from != to && from < list.len()) {
                let item = list.remove(from);
                list.insert(to.min(list.len()), item);
            }
            let (max, add) = if resource { (MAX_RESOURCES, "Add a resource") } else { (MAX_TASKS, "Add a task") };
            if list.len() < max && btn(ui, t, Btn::Secondary, add, !busy).clicked() {
                st.form = Some(Form::Item { resource, at: None, item: Item::default(), tried: false });
            }
        }

        divider(ui, t);
        self.guide_banner(ui, t, acts, g);
        self.guide_dialogs(ui, t, acts, g, st, edit);

        if let Some(e) = &st.error {
            ui.add_space(12.0);
            ui.label(RichText::new(tr("Failed to save Server Guide")).color(t.danger));
            ui.label(RichText::new(e).color(t.danger));
        }
        if saved == edit {
            return;
        }
        ui.add_space(80.0);
        let (save, reset) = save_bar(ui, t, busy);
        if reset {
            *edit = saved.clone();
            st.error = None;
        } else if save {
            // (One that's off may be saved half-made.)
            if !edit.enabled || valid(edit, &sees) {
                self.guide_send(acts, g, st, edit.clone());
            } else {
                st.error = Some(tr("You must have a welcome message and valid channels for any To Do tasks.").to_string());
            }
        }
    }

    fn guide_send(&self, acts: &mut Vec<Act>, g: Id, st: &mut GuideUi, guide: Guide) {
        let body = body(g, &guide, &|c| c.parse().is_ok_and(|c| self.store.channels.contains_key(&Id(c))));
        st.error = None;
        st.sending = Some(guide);
        acts.push(run(move |app| app.api(&tag_save(g), Method::PUT, path(g), Some(body))));
    }

    fn guide_dialogs(&self, ui: &mut Ui, t: &Theme, acts: &mut Vec<Act>, g: Id, st: &mut GuideUi, edit: &mut Guide) {
        let Some(mut form) = st.form.take() else {
            super::drop_stray_emoji(ui);
            return;
        };
        let (mut save, mut remove, mut cancel) = (false, false, false);
        if let Form::Item { item, .. } = &mut form {
            let left = ui.data(|d| d.get_temp::<(EmojiSlot, PickedEmoji)>(EmojiSlot::pick_id()));
            if let Some((EmojiSlot::Onboarding, picked)) = left {
                ui.data_mut(|d| d.remove::<(EmojiSlot, PickedEmoji)>(EmojiSlot::pick_id()));
                item.emoji = Some(match picked {
                    PickedEmoji::Unicode(e) => json!({ "id": null, "name": e, "animated": false }),
                    PickedEmoji::Custom { id, name, animated } => json!({ "id": id.to_string(), "name": name, "animated": animated }),
                });
            }
        }
        match &mut form {
            Form::Welcome { author, message, search } => {
                let want = search.trim().to_string();
                if !want.is_empty() {
                    self.member_search.borrow_mut().want(g, &want, 10, Instant::now());
                }
                let name = |id: &str| id.parse().ok().and_then(|i| self.store.users.get(&Id(i))).map(|u| crate::streamer::name(u).to_string());
                let lower = want.to_lowercase();
                let found: Vec<(String, String)> = if want.is_empty() {
                    Vec::new()
                } else {
                    self.store
                        .users
                        .values()
                        .filter(|u| self.store.members.contains_key(&(g, u.id)) && crate::streamer::name(u).to_lowercase().contains(&lower))
                        .take(6)
                        .map(|u| (u.id.to_string(), crate::streamer::name(u).to_string()))
                        .collect()
                };
                let ready = author.is_some() && message.trim().chars().count() >= MIN_MESSAGE;
                cancel |= dialog(
                    ui,
                    t,
                    "guide_welcome",
                    480.0,
                    |ui| {
                        ui.label(bold(tr("Welcome Sign")).size(20.0).color(t.header_primary));
                        ui.add_space(14.0);
                        let w = ui.available_width();
                        section(ui, t, "Message Author");
                        if let Some(a) = author.as_deref() {
                            ui.label(RichText::new(name(a).unwrap_or_else(|| tr("Unknown User").to_string())).color(t.text_normal));
                        }
                        input(ui, t, egui::Id::new("ss_guide_author"), search, tr("Search"), 1, 100, w);
                        for (id, shown) in &found {
                            if link(ui, shown, t.text_link).clicked() {
                                *author = Some(id.clone());
                                *search = String::new();
                            }
                        }
                        ui.add_space(14.0);
                        input(ui, t, egui::Id::new("ss_guide_message"), message, tr("Tell new members what's special about your community and why you're excited to see them!"), 4, MESSAGE_LEN, w);
                        help(ui, t, "[@username] is replaced with the member's name.");
                        if !message.is_empty() && message.chars().count() < MIN_MESSAGE {
                            ui.label(RichText::new(trf("Welcome messages require a message of at least {minLength} characters.", &[("minLength", &MIN_MESSAGE.to_string())])).color(t.danger));
                        }
                        if author.is_none() {
                            ui.label(RichText::new(tr("Welcome messages require an author")).color(t.danger));
                        }
                    },
                    |ui| {
                        save = btn(ui, t, Btn::Primary, "Save", ready).clicked();
                        ui.add_space(8.0);
                        cancel |= link(ui, "Cancel", t.text_normal).clicked();
                    },
                );
                if save {
                    edit.authors = author.iter().cloned().collect();
                    edit.message = message.trim().to_string();
                    return;
                }
            }
            Form::Item { resource, at, item, tried } => {
                let resource = *resource;
                let channels: Vec<(String, String)> = self
                    .ss_guild_channels(g, |k| {
                        k == channel_kind::GUILD_TEXT || (!resource && matches!(k, channel_kind::GUILD_ANNOUNCEMENT | channel_kind::GUILD_FORUM | channel_kind::GUILD_MEDIA))
                    })
                    .into_iter()
                    .map(|c| (c.id.to_string(), c.name))
                    .filter(|(id, _)| channel_problem(resource, self.everyone_can(g, id, permissions::VIEW_CHANNEL), self.everyone_can(g, id, permissions::SEND_MESSAGES)).is_none())
                    .collect();
                let picker = self.store.guilds.get(&g).and_then(|s| s.channels.first().copied());
                let gone = item.emoji.as_ref().and_then(|e| e["id"].as_str()).is_some_and(|id| {
                    !self.store.guilds.get(&g).is_some_and(|s| s.guild.emojis.iter().any(|e| e.id.is_some_and(|i| i.to_string() == id)))
                });
                let ready = !item.title.trim().is_empty() && channels.iter().any(|(id, _)| *id == item.channel) && !gone;
                let heading = match (resource, at.is_some()) {
                    (false, false) => "Add a task",
                    (false, true) => "Edit task",
                    (true, false) => "Add a resource",
                    (true, true) => "Edit Resource",
                };
                cancel |= dialog(
                    ui,
                    t,
                    "guide_item",
                    480.0,
                    |ui| {
                        ui.label(bold(tr(heading)).size(20.0).color(t.header_primary));
                        ui.add_space(14.0);
                        let w = ui.available_width();
                        section(ui, t, if resource { "1. Choose a resource channel" } else { "What should the new member do?" });
                        if !resource {
                            input(ui, t, egui::Id::new("ss_guide_title"), &mut item.title, tr("Introduce yourself"), 1, TITLE_LEN, w);
                            ui.add_space(8.0);
                        }
                        let shown = channels.iter().find(|(id, _)| *id == item.channel).map_or_else(|| tr("Select a channel").to_string(), |(_, n)| format!("#{n}"));
                        super::super::combo(ui, "ss_guide_channel", w, shown.into(), |ui| {
                            for (id, name) in &channels {
                                if crate::ui::select::option(ui, *id == item.channel, format!("#{name}")).clicked() {
                                    item.channel.clone_from(id);
                                }
                            }
                        });
                        ui.add_space(10.0);
                        if resource {
                            section(ui, t, "2. Give this resource a name");
                            input(ui, t, egui::Id::new("ss_guide_title"), &mut item.title, "", 1, TITLE_LEN, w);
                            ui.add_space(8.0);
                            section(ui, t, "3. Give this resource a description");
                            input(ui, t, egui::Id::new("ss_guide_description"), &mut item.description, "", 2, DESCRIPTION_LEN, w);
                        } else {
                            section(ui, t, "This task is complete when:");
                            ui.radio_value(&mut item.chat, false, tr("Member visits the channel"));
                            ui.radio_value(&mut item.chat, true, tr("Member sends a message in the channel"));
                        }
                        ui.add_space(10.0);
                        ui.horizontal(|ui| {
                            emoji(ui, item.emoji.as_ref());
                            let pick = btn(ui, t, Btn::Secondary, "Choose emoji", picker.is_some());
                            if let Some(channel) = picker.filter(|_| pick.clicked()) {
                                let at = pick.rect.right_top();
                                acts.push(run(move |app| app.open_emoji_picker(PickerTarget::Settings { channel, slot: EmojiSlot::Onboarding }, at)));
                            }
                            if item.emoji.is_some() && link(ui, "Remove emoji", t.text_muted).clicked() {
                                item.emoji = None;
                            }
                        });
                        if gone {
                            ui.label(RichText::new(tr("This emoji no longer exists. Select a new one.")).color(t.danger));
                        }
                    },
                    |ui| {
                        save = btn(ui, t, Btn::Primary, "Save", ready).clicked();
                        ui.add_space(8.0);
                        cancel |= link(ui, "Cancel", t.text_normal).clicked();
                        if at.is_some() {
                            ui.add_space(8.0);
                            remove = link(ui, "Remove", t.danger).clicked();
                        }
                    },
                );
                *tried |= save;
                let list = if resource { &mut edit.resources } else { &mut edit.tasks };
                if save {
                    item.title = item.title.trim().to_string();
                    // (One entry a channel: a second for it takes the first's place.)
                    let same = list.iter().position(|i| i.channel == item.channel);
                    match (at.filter(|&n| n < list.len()), same) {
                        (Some(n), same) => {
                            list[n] = item.clone();
                            if let Some(other) = same.filter(|&o| o != n) {
                                list.remove(other);
                            }
                        }
                        (None, Some(n)) => list[n] = item.clone(),
                        (None, None) => list.push(item.clone()),
                    }
                    return;
                }
                if remove {
                    if let Some(n) = at.filter(|&n| n < list.len()) {
                        list.remove(n);
                    }
                    return;
                }
            }
        }
        if !cancel {
            st.form = Some(form);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn loaded() -> Value {
        json!({ "guild_id": "1", "enabled": true, "welcome_message": { "author_ids": ["2"], "message": "Hello [@username]!" },
            "new_member_actions": [{ "channel_id": "3", "action_type": 1, "title": "Say hi", "description": "d", "emoji": { "id": null, "name": "🦀", "animated": false }, "icon": null }],
            "resource_channels": [{ "channel_id": "4", "title": "Docs", "description": null, "emoji": null, "icon": "abc" }] })
    }

    #[test]
    fn a_half_loaded_guide_is_not_a_guide() {
        for key in ["welcome_message", "new_member_actions", "resource_channels"] {
            let mut v = loaded();
            v.as_object_mut().unwrap().remove(key);
            assert!(parse(&v).is_none(), "{key}");
        }
        assert!(parse(&Value::Null).is_none());
    }

    #[test]
    fn a_save_sends_the_whole_guide_and_drops_deleted_channels() {
        let guide = parse(&loaded()).unwrap();
        let v = body(Id(1), &guide, &|c| c == "3");
        assert_eq!(v["welcome_message"], loaded()["welcome_message"]);
        assert_eq!(v["new_member_actions"], json!([{ "channel_id": "3", "action_type": 1, "title": "Say hi", "description": "d", "emoji": { "name": "🦀", "animated": false } }]));
        assert_eq!(v["resource_channels"], json!([]));
        let v = body(Id(1), &guide, &|_| true);
        assert_eq!(v["resource_channels"], json!([{ "channel_id": "4", "title": "Docs", "description": "", "emoji": {}, "icon": "abc" }]));
    }

    #[test]
    fn a_guide_needs_a_welcome_unless_it_is_empty() {
        let mut guide = parse(&loaded()).unwrap();
        assert!(valid(&Guide::default(), &|_| false));
        assert!(valid(&guide, &|_| true));
        assert!(!valid(&guide, &|_| false));
        guide.message = "Hi".into();
        assert!(!valid(&guide, &|_| true));
    }

    #[test]
    fn resources_must_be_read_only() {
        assert_eq!(channel_problem(true, true, false), None);
        assert!(channel_problem(true, true, true).is_some());
        assert!(channel_problem(false, false, false).is_some());
        assert_eq!(channel_problem(false, true, true), None);
    }
}
