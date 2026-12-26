//! Server Settings → Onboarding: default channels, the questions asked before
//! and after joining, preview, and the on/off switch.

use super::community_pages::save_bar;
use super::safety_pages::{dialog, first_frame, run};
use super::{btn, divider, help, input, link, notice, section, switch_row, title, Act, Btn, Theme};
use crate::app::RustCord;
use crate::features::{EmojiSlot, PickedEmoji, PickerTarget};
use crate::i18n::{tr, trf};
use crate::style::bold;
use discord::model::{channel_kind, permissions, Id};
use eframe::egui::{self, vec2, DragAndDrop, Frame, Margin, RichText, Sense, Stroke, Ui};
use reqwest::Method;
use serde_json::{json, Value};

#[path = "ss_guide.rs"]
mod guide;

const MAX_PREJOIN: usize = 4;
const MAX_ANSWERS: usize = 50;
/// From this many answers Discord shows a question as a dropdown.
const DROPDOWN_AT: usize = 13;
const TITLE_LEN: usize = 100;
const ANSWER_LEN: usize = 50;
const DESCRIPTION_LEN: usize = 100;

#[derive(Clone, PartialEq, Debug, Default)]
struct Answer {
    id: String,
    title: String,
    description: String,
    channels: Vec<String>,
    roles: Vec<String>,
    /// `{id, name, animated}` as Discord gives it.
    emoji: Option<Value>,
}

#[derive(Clone, PartialEq, Debug)]
struct Question {
    id: String,
    title: String,
    single: bool,
    disabled: bool,
    required: bool,
    prejoin: bool,
    kind: u64,
    answers: Vec<Answer>,
}

/// What a save replaces.
#[derive(Clone, PartialEq, Debug)]
struct Setup {
    defaults: Vec<String>,
    questions: Vec<Question>,
}

/// The open answer dialog.
#[derive(Clone)]
struct AnswerForm {
    question: String,
    answer: Answer,
    new: bool,
    search: String,
    tried: bool,
}

#[derive(Clone, Default)]
struct OnboardingUi {
    /// (as Discord has it, as edited); None until the whole page has loaded.
    setup: Option<(Setup, Setup)>,
    enabled: bool,
    /// "Advanced Server Setup".
    advanced: bool,
    /// Asking before the mode changes.
    mode_ask: bool,
    dialog: Option<AnswerForm>,
    preview: bool,
    /// The Server Guide editor shows in the page's place.
    guide: bool,
    /// Asking before the 13th answer makes a dropdown.
    dropdown_for: Option<String>,
    /// What the save in flight replaces, and the questions still to send after it.
    sending: Option<Setup>,
    queued: Option<Value>,
    error: Option<String>,
    tried: bool,
    category_search: String,
}

/// The drafts of every server, and their Server Guides', go with the account.
pub(super) fn forget(ctx: &egui::Context) {
    ctx.data_mut(|d| d.remove_by_type::<OnboardingUi>());
    guide::forget(ctx);
}

/// An emoji picked for a dialog that has closed since isn't the next one's.
fn drop_stray_emoji(ui: &Ui) {
    let id = EmojiSlot::pick_id();
    if ui.data(|d| d.get_temp::<(EmojiSlot, PickedEmoji)>(id)).is_some_and(|(slot, _)| slot == EmojiSlot::Onboarding) {
        ui.data_mut(|d| d.remove::<(EmojiSlot, PickedEmoji)>(id));
    }
}

fn state_id(g: Id) -> egui::Id {
    egui::Id::new(("ss_onboarding", g.0))
}
fn tag(g: Id) -> String {
    format!("ss:onboarding:{g}")
}
fn tag_save(g: Id) -> String {
    format!("ss:onboarding-save:{g}")
}
fn tag_enabled(g: Id) -> String {
    format!("ss:onboarding-enabled:{g}")
}
fn tag_mode(g: Id) -> String {
    format!("ss:onboarding-mode:{g}")
}
/// The switch between Discord's regular (0) and advanced (1) requirements.
fn mode_body(advanced: bool) -> Value {
    json!({ "mode": advanced as u8 })
}
fn path(g: Id) -> String {
    format!("/guilds/{g}/onboarding")
}

fn now_id() -> String {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis()).to_string()
}

fn strings(v: &Value) -> Vec<String> {
    v.as_array().into_iter().flatten().filter_map(Value::as_str).map(String::from).collect()
}

/// None unless every part a save would replace came back: a half-read page
/// must never be sent.
fn parse(v: &Value) -> Option<Setup> {
    let mut defaults: Vec<String> = v["default_channel_ids"].as_array()?.iter().map(|c| c.as_str().map(String::from)).collect::<Option<_>>()?;
    defaults.sort();
    let questions = v["prompts"]
        .as_array()?
        .iter()
        .map(|p| {
            let answers = p["options"]
                .as_array()?
                .iter()
                .map(|o| {
                    Some(Answer {
                        id: o["id"].as_str()?.into(),
                        title: o["title"].as_str()?.into(),
                        description: o["description"].as_str().unwrap_or_default().into(),
                        channels: strings(&o["channel_ids"]),
                        roles: strings(&o["role_ids"]),
                        emoji: Some(o["emoji"].clone()).filter(|e| e["id"].is_string() || e["name"].as_str().is_some_and(|n| !n.is_empty())),
                    })
                })
                .collect::<Option<_>>()?;
            Some(Question {
                id: p["id"].as_str()?.into(),
                title: p["title"].as_str()?.into(),
                single: p["single_select"].as_bool()?,
                disabled: p["disabled"].as_bool().unwrap_or(false),
                required: p["required"].as_bool()?,
                prejoin: p["in_onboarding"].as_bool()?,
                kind: p["type"].as_u64()?,
                answers,
            })
        })
        .collect::<Option<_>>()?;
    Some(Setup { defaults, questions })
}

/// A question as the web client sends it.
fn wire(q: &Question) -> Value {
    let answers: Vec<Value> = q
        .answers
        .iter()
        .map(|a| {
            let mut v = json!({ "id": a.id, "channel_ids": a.channels, "role_ids": a.roles, "title": a.title, "description": a.description });
            if let Some(e) = &a.emoji {
                v["emoji"] = e.clone();
                v["emoji_id"] = e["id"].clone();
                v["emoji_name"] = e["name"].clone();
                v["emoji_animated"] = e["animated"].clone();
            }
            v
        })
        .collect();
    json!({ "id": q.id, "options": answers, "title": q.title, "single_select": q.single, "disabled": q.disabled, "required": q.required, "in_onboarding": q.prejoin, "type": q.kind })
}

/// What still exists in the server; deleted channels, roles and emoji are
/// dropped from the questions that changed, as Discord does.
struct Exists<'a> {
    channel: &'a dyn Fn(&str) -> bool,
    role: &'a dyn Fn(&str) -> bool,
    emoji: &'a dyn Fn(&str) -> bool,
}

/// Every question, pre-join ones first.
fn prompts_body(saved: &[Question], edited: &[Question], exists: &Exists) -> Vec<Value> {
    let tidy = |q: &Question| {
        let mut q = q.clone();
        if !saved.contains(&q) {
            for a in &mut q.answers {
                a.channels.retain(|c| (exists.channel)(c));
                a.roles.retain(|r| (exists.role)(r));
                if a.emoji.as_ref().and_then(|e| e["id"].as_str()).is_some_and(|id| !(exists.emoji)(id)) {
                    a.emoji = None;
                }
            }
            q.kind = u64::from(q.answers.len() >= DROPDOWN_AT);
        }
        wire(&q)
    };
    let pre = edited.iter().filter(|q| q.prejoin);
    pre.chain(edited.iter().filter(|q| !q.prejoin)).map(tidy).collect()
}

/// The PUT bodies of a save: (first, then). Like the web client, default
/// channels and questions go apart, except in advanced mode.
fn save_plan(saved: &Setup, edited: &Setup, advanced: bool, exists: &Exists) -> (Option<Value>, Option<Value>) {
    let defaults = (saved.defaults != edited.defaults).then(|| edited.defaults.iter().filter(|c| (exists.channel)(c)).collect::<Vec<_>>());
    let prompts = (saved.questions != edited.questions).then(|| prompts_body(&saved.questions, &edited.questions, exists));
    match (defaults, prompts) {
        (Some(d), Some(p)) if advanced => (Some(json!({ "default_channel_ids": d, "prompts": p })), None),
        (Some(d), Some(p)) => (Some(json!({ "default_channel_ids": d })), Some(json!({ "prompts": p }))),
        (Some(d), None) => (Some(json!({ "default_channel_ids": d })), None),
        (None, Some(p)) => (Some(json!({ "prompts": p })), None),
        (None, None) => (None, None),
    }
}

/// Why an answer can't be kept.
fn answer_problem(all: &[Question], question: &str, a: &Answer) -> Option<&'static str> {
    let single = all.iter().any(|q| q.id == question && q.single);
    if single && all.iter().filter(|q| q.id != question).any(|q| q.answers.iter().any(|o| o.roles.iter().any(|r| a.roles.contains(r)))) {
        return Some("Roles used in single-select questions cannot be granted by other questions");
    }
    (a.roles.is_empty() && a.channels.is_empty()).then_some("At least one channel or role is required")
}

/// Why a question can't be saved.
fn question_problem(all: &[Question], q: &Question) -> Option<&'static str> {
    if q.title.is_empty() {
        Some("Question is required")
    } else if q.answers.is_empty() {
        Some("At least one answer is required")
    } else if q.prejoin && all.iter().filter(|q| q.prejoin).count() > MAX_PREJOIN {
        Some("You cannot have more than 4 questions marked as \"Ask before member joins\".")
    } else {
        q.answers.iter().find_map(|a| answer_problem(all, &q.id, a))
    }
}

/// The first question that can't be saved, by its number, of those changed:
/// a role or channel that is gone counts for nothing.
fn first_problem(saved: &[Question], edit: &[Question], exists: &Exists) -> Option<(usize, &'static str)> {
    let mut all = edit.to_vec();
    for a in all.iter_mut().flat_map(|q| q.answers.iter_mut()) {
        a.roles.retain(|r| (exists.role)(r));
        a.channels.retain(|c| (exists.channel)(c));
    }
    edit.iter().enumerate().filter(|(_, q)| !saved.contains(q)).find_map(|(n, _)| Some((n + 1, question_problem(&all, &all[n])?)))
}

/// Move question `id` to just before `before` (None: the end) on one side of
/// the pre-join line. False when that side would hold too many.
fn move_question(list: &mut Vec<Question>, id: &str, before: Option<&str>, prejoin: bool) -> bool {
    let Some(from) = list.iter().position(|q| q.id == id) else { return true };
    if prejoin && !list[from].prejoin && list.iter().filter(|q| q.prejoin).count() >= MAX_PREJOIN {
        return false;
    }
    if before == Some(id) {
        list[from].prejoin = prejoin;
        list[from].required &= prejoin;
        return true;
    }
    let mut q = list.remove(from);
    q.prejoin = prejoin;
    q.required &= prejoin;
    let at = before.and_then(|b| list.iter().position(|q| q.id == b)).unwrap_or(list.len());
    list.insert(at, q);
    true
}

/// Move `from` to where `to` sits.
fn move_answer(list: &mut Vec<Answer>, from: &str, to: &str) {
    let (Some(f), Some(t)) = (list.iter().position(|a| a.id == from), list.iter().position(|a| a.id == to)) else { return };
    let a = list.remove(f);
    list.insert(t, a);
}

/// Dragged question id.
struct DragQuestion(String);
/// Dragged answer: (question id, answer id).
struct DragAnswer(String, String);

/// What was released over `resp`, if it is a `T`.
fn dropped<T: std::any::Any + Send + Sync>(resp: &egui::Response) -> Option<std::sync::Arc<T>> {
    if DragAndDrop::has_payload_of_type::<T>(&resp.ctx) {
        resp.dnd_release_payload::<T>()
    } else {
        None
    }
}

fn grip<T: std::any::Any + Send + Sync>(ui: &mut Ui, t: &Theme, id: egui::Id, payload: T) {
    ui.dnd_drag_source(id, payload, |ui| {
        ui.label(RichText::new("::").size(16.0).color(t.text_muted));
    });
}

/// A server channel as the page lists it.
struct Channel {
    id: String,
    name: String,
    category: bool,
    parent: Option<String>,
    everyone_sees: bool,
}

impl RustCord {
    /// The server's channels in sidebar order, each category before its own.
    fn onboarding_channels(&self, g: Id) -> Vec<Channel> {
        let Some(gs) = self.store.guilds.get(&g) else { return Vec::new() };
        let everyone: u64 = gs.guild.roles.iter().find(|r| r.id == g).and_then(|r| r.permissions.parse().ok()).unwrap_or(0);
        let mut list: Vec<_> = gs.channels.iter().filter_map(|id| self.store.channels.get(id)).filter(|c| !super::channel_kind::is_thread(c.kind)).collect();
        list.sort_by_key(|c| {
            let category = c.kind == channel_kind::GUILD_CATEGORY;
            let parent = if category { Some(*c) } else { c.parent_id.and_then(|p| self.store.channels.get(&p)) };
            (parent.map_or((-1, Id(0)), |p| (p.position, p.id)), !category, c.position, c.id)
        });
        list.into_iter()
            .map(|c| {
                let own = c.permission_overwrites.iter().find(|o| o.id == g);
                let bits = own.map_or(everyone, |o| everyone & !o.deny.parse().unwrap_or(0) | o.allow_bits());
                Channel {
                    id: c.id.to_string(),
                    name: super::Store::channel_label(c),
                    category: c.kind == channel_kind::GUILD_CATEGORY,
                    parent: c.parent_id.map(|p| p.to_string()),
                    everyone_sees: bits & permissions::VIEW_CHANNEL != 0,
                }
            })
            .collect()
    }

    pub(super) fn ss_onboarding(&self, ui: &mut Ui, t: &Theme, acts: &mut Vec<Act>, g: Id) {
        let key = state_id(g);
        let mut st = ui.data_mut(|d| d.get_temp::<OnboardingUi>(key)).unwrap_or_default();
        let clean = st.setup.as_ref().is_none_or(|(a, b)| a == b) && st.sending.is_none();
        // Read again at each visit, as the Server Guide is: a save replaces
        // every question, so an old copy would undo what changed since.
        if first_frame(ui, "onboarding", g) && clean && !self.api_busy(&tag(g)) && self.api_result(&tag(g)).is_some() {
            ui.data_mut(|d| d.insert_temp(key, OnboardingUi::default()));
            acts.push(run(move |app| drop(app.api_take(&tag(g)))));
            ui.ctx().request_repaint();
            return;
        }
        if st.guide {
            st.guide = self.ss_guide(ui, t, acts, g);
            ui.data_mut(|d| d.insert_temp(key, st));
            return;
        }
        title(ui, t, "Onboarding");
        help(ui, t, "Give your members a simple starting experience with custom channels, roles, and first steps.");
        ui.add_space(20.0);
        if st.setup.is_none() {
            let Some(v) = self.ss_loaded(ui, t, &tag(g), &path(g), acts) else {
                self.ss_want(acts, tag(g), path(g));
                ui.data_mut(|d| d.insert_temp(key, st));
                return;
            };
            let Some(setup) = parse(v) else {
                ui.label(RichText::new(tr("Couldn't load this: Discord's answer is missing parts of the page.")).color(t.danger));
                if btn(ui, t, Btn::Secondary, "Try Again", true).clicked() {
                    acts.push(Act::Refetch(tag(g), path(g)));
                }
                return;
            };
            st.enabled = v["enabled"].as_bool().unwrap_or(false);
            st.advanced = v["mode"].as_u64() == Some(1);
            st.setup = Some((setup.clone(), setup));
        }
        self.onboarding_answers(acts, g);
        self.onboarding_body(ui, t, acts, g, &mut st);
        ui.data_mut(|d| d.insert_temp(key, st));
    }

    /// Take the answers of a save or of the on/off switch.
    fn onboarding_answers(&self, acts: &mut Vec<Act>, g: Id) {
        self.on_answer(acts, tag_save(g), move |app, r| {
            let ctx = app.ctx.clone();
            let mut st = ctx.data_mut(|d| d.get_temp::<OnboardingUi>(state_id(g))).unwrap_or_default();
            match r {
                Ok(_) => match st.queued.take() {
                    Some(body) => app.api(&tag_save(g), Method::PUT, path(g), Some(body)),
                    None => {
                        if let (Some((saved, _)), Some(sent)) = (st.setup.as_mut(), st.sending.take()) {
                            *saved = sent;
                        }
                    }
                },
                Err(e) => {
                    st.queued = None;
                    st.sending = None;
                    st.error = Some(e);
                }
            }
            ctx.data_mut(|d| d.insert_temp(state_id(g), st));
        });
        self.on_answer(acts, tag_mode(g), move |app, r| {
            app.ctx.data_mut(|d| {
                let st = d.get_temp_mut_or_default::<OnboardingUi>(state_id(g));
                match r {
                    Ok(_) => st.advanced = !st.advanced,
                    Err(e) => st.error = Some(e),
                }
            });
        });
        self.on_answer(acts, tag_enabled(g), move |app, r| {
            if let Err(e) = r {
                app.ctx.data_mut(|d| {
                    let st = d.get_temp_mut_or_default::<OnboardingUi>(state_id(g));
                    st.enabled = !st.enabled;
                    st.error = Some(e);
                });
            }
        });
    }

    fn onboarding_body(&self, ui: &mut Ui, t: &Theme, acts: &mut Vec<Act>, g: Id, st: &mut OnboardingUi) {
        let Some((saved, mut edit)) = st.setup.clone() else { return };
        let busy = st.sending.is_some() || self.api_busy(&tag_enabled(g)) || self.api_busy(&tag_mode(g));

        let mut enabled = st.enabled;
        let label = if enabled { "Onboarding is Enabled" } else { "Onboarding is Disabled" };
        ui.add_enabled_ui(!busy, |ui| switch_row(ui, t, label, Some("Changes will not take effect until you save."), &mut enabled));
        if enabled != st.enabled {
            st.enabled = enabled;
            st.error = None;
            acts.push(run(move |app| app.api(&tag_enabled(g), Method::PUT, path(g), Some(json!({ "enabled": enabled })))));
        }
        if self.store.guilds.get(&g).is_some_and(|s| s.guild.verification_level >= 4) {
            notice(ui, t, "Once enabled, getting a role will not bypass a member through verification and Rules. To manually verify members, you can right click a user and select Verify Member, or use the Members tab.");
        }
        if link(ui, "Preview", t.text_link).clicked() {
            st.preview = true;
        }
        let mode = if st.advanced { "Switch to Regular Mode" } else { "Switch to Advanced Mode" };
        if link(ui, mode, t.text_link).clicked() && !busy {
            st.mode_ask = true;
        }

        divider(ui, t);
        self.onboarding_defaults(ui, t, g, &mut edit, &mut st.category_search, busy);

        for prejoin in [true, false] {
            divider(ui, t);
            let (heading, about) = if prejoin {
                ("Pre-join Questions", "Members will be asked these questions before they join your server. Use them to assign channels and important roles. Pre-join Questions will also be available on the Channels & Roles page.")
            } else {
                ("Post-join Questions", "Members will be asked these questions after they join your server, on the Channels & Roles page. Use them to assign roles that members can pick later, like vanity roles.")
            };
            let head = ui
                .vertical(|ui| {
                    ui.set_width(ui.available_width());
                    ui.label(bold(tr(heading)).size(16.0).color(t.header_primary));
                    help(ui, t, about);
                })
                .response;
            // A question dropped on the heading goes to the top of its side.
            if let Some(d) = dropped::<DragQuestion>(&head) {
                let first = edit.questions.iter().find(|q| q.prejoin == prejoin && q.id != d.0).map(|q| q.id.clone());
                if !move_question(&mut edit.questions, &d.0, first.as_deref(), prejoin) {
                    st.error = Some(tr("You cannot have more than 4 pre-join Questions.").to_string());
                }
            }
            ui.add_space(12.0);
            let ids: Vec<String> = edit.questions.iter().filter(|q| q.prejoin == prejoin).map(|q| q.id.clone()).collect();
            for (n, id) in ids.iter().enumerate() {
                self.ss_onboarding_question(ui, t, &mut edit, st, id, n + 1);
                ui.add_space(12.0);
            }
            if (!prejoin || ids.len() < MAX_PREJOIN) && btn(ui, t, Btn::Secondary, "Add a Question", !busy).clicked() {
                edit.questions.push(Question { id: now_id(), title: String::new(), single: false, disabled: false, required: false, prejoin, kind: 0, answers: Vec::new() });
            }
        }

        divider(ui, t);
        ui.label(bold(tr("Server Guide")).size(16.0).color(t.header_primary));
        help(ui, t, "Set up your Server Guide to help new members get started.");
        ui.add_space(8.0);
        if btn(ui, t, Btn::Secondary, "Set up", !busy).clicked() {
            st.guide = true;
        }

        self.onboarding_dialogs(ui, t, acts, g, &mut edit, st);

        if let Some(e) = &st.error {
            ui.add_space(12.0);
            ui.label(RichText::new(trf("Failed to save changes: {e}", &[("e", e)])).color(t.danger));
        }
        let dirty = saved != edit;
        if let Some((_, current)) = st.setup.as_mut() {
            *current = edit.clone();
        }
        if !dirty {
            st.tried = false;
            return;
        }
        ui.add_space(80.0);
        let (save, reset) = save_bar(ui, t, st.sending.is_some());
        if reset {
            st.setup = Some((saved.clone(), saved));
            st.error = None;
            st.dialog = None;
        } else if save {
            st.tried = true;
            st.error = None;
            let guild = self.store.guilds.get(&g);
            let exists = Exists {
                channel: &|c| c.parse().is_ok_and(|c| self.store.channels.contains_key(&Id(c))),
                role: &|r| guild.is_some_and(|s| s.guild.roles.iter().any(|x| x.id.to_string() == r)),
                emoji: &|e| guild.is_some_and(|s| s.guild.emojis.iter().any(|x| x.id.is_some_and(|i| i.to_string() == e))),
            };
            if let Some((n, p)) = first_problem(&saved.questions, &edit.questions, &exists) {
                st.error = Some(format!("{}: {}", trf("Question {index}", &[("index", &n.to_string())]), tr(p)));
                return;
            }
            let (first, then) = save_plan(&saved, &edit, st.advanced, &exists);
            if let Some(body) = first {
                st.sending = Some(edit);
                st.queued = then;
                acts.push(run(move |app| app.api(&tag_save(g), Method::PUT, path(g), Some(body))));
            }
        }
    }

    fn onboarding_defaults(&self, ui: &mut Ui, t: &Theme, g: Id, edit: &mut Setup, search: &mut String, busy: bool) {
        let channels = self.onboarding_channels(g);
        let rules = self.store.guilds.get(&g).and_then(|s| s.guild.rules_channel_id).map(|c| c.to_string());
        ui.label(bold(tr("Default Channels")).size(16.0).color(t.header_primary));
        let count = channels.iter().filter(|c| !c.category && (edit.defaults.contains(&c.id) || c.parent.as_ref().is_some_and(|p| edit.defaults.contains(p)))).count();
        ui.label(RichText::new(trf("You have {count} Default Channels", &[("count", &count.to_string())])).size(14.0).color(t.text_muted));
        ui.add_space(8.0);
        let w = ui.available_width();
        input(ui, t, egui::Id::new(("ss_onboarding_search", g.0)), search, tr("Search channels"), 1, 100, w);
        ui.add_space(8.0);
        let want = search.trim().to_lowercase();
        crate::ui::scroll::vertical().id_salt("ss_onboarding_defaults").max_height(260.0).min_scrolled_height(260.0).show(ui, |ui| {
            for c in channels.iter().filter(|c| want.is_empty() || c.name.to_lowercase().contains(&want)) {
                let followed = !c.category && c.parent.as_ref().is_some_and(|p| edit.defaults.contains(p));
                let was = edit.defaults.contains(&c.id);
                let mut on = was || followed;
                // (One already chosen can always be taken off.)
                let can = !busy && !followed && (c.everyone_sees || was);
                ui.horizontal(|ui| {
                    if !c.category && c.parent.is_some() {
                        ui.add_space(20.0);
                    }
                    let label = if c.category { c.name.to_uppercase() } else { c.name.clone() };
                    let mut r = ui.add_enabled(can, egui::Checkbox::new(&mut on, label));
                    if followed {
                        r = r.on_disabled_hover_text(tr("You must unfollow this category to add or remove specific channels."));
                    } else if !c.everyone_sees {
                        r = r.on_disabled_hover_text(tr("@everyone must have View permission for this channel."));
                    } else if rules.as_ref() == Some(&c.id) {
                        r = r.on_hover_text(tr("We don't recommend adding the rules channel as a Default Channel"));
                    }
                    if r.changed() {
                        if on {
                            edit.defaults.push(c.id.clone());
                            edit.defaults.sort();
                        } else {
                            edit.defaults.retain(|d| d != &c.id);
                        }
                    }
                });
            }
        });
    }

    fn ss_onboarding_question(&self, ui: &mut Ui, t: &Theme, edit: &mut Setup, st: &mut OnboardingUi, id: &str, number: usize) {
        let problem = edit.questions.iter().find(|q| q.id == id).filter(|_| st.tried).and_then(|q| question_problem(&edit.questions, q));
        let Some(q) = edit.questions.iter_mut().find(|q| q.id == id) else { return };
        let mut delete = false;
        let mut moved: Option<(String, String)> = None;
        let border = if problem.is_some() { t.danger } else { t.border_subtle };
        let card = Frame::none()
            .fill(t.bg_secondary)
            .rounding(8.0)
            .stroke(Stroke::new(1.0_f32, border))
            .inner_margin(Margin::same(14.0))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    grip(ui, t, egui::Id::new(("ss_onboarding_q", id)), DragQuestion(id.to_string()));
                    section(ui, t, &trf("Question {index}", &[("index", &number.to_string())]));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        delete = link(ui, "Delete this question", t.danger).clicked();
                    });
                });
                let w = ui.available_width();
                input(ui, t, egui::Id::new(("ss_onboarding_title", id)), &mut q.title, tr("Enter a question..."), 1, TITLE_LEN, w);
                if q.title.is_empty() {
                    ui.add_space(6.0);
                    help(ui, t, "Here are some examples:");
                    ui.horizontal_wrapped(|ui| {
                        for example in ["What off-topic channels do you want?", "What do you want notifications for?", "What kind of events are you interested in?", "What’s your favorite book genre?"] {
                            if ui.button(tr(example)).clicked() {
                                q.title = tr(example).to_string();
                            }
                        }
                    });
                }
                ui.add_space(12.0);
                let count = q.answers.len().to_string();
                let label = if q.answers.len() >= DROPDOWN_AT { "Available Answers — {count} of 50 shown in a dropdown list" } else { "Available Answers — {count} of 50" };
                section(ui, t, &trf(label, &[("count", &count)]));
                for a in &q.answers {
                    let row = Frame::none().fill(t.bg_primary).rounding(6.0).inner_margin(Margin::symmetric(10.0, 6.0)).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            grip(ui, t, egui::Id::new(("ss_onboarding_a", id, &a.id)), DragAnswer(id.to_string(), a.id.clone()));
                            emoji(ui, a.emoji.as_ref());
                            let text = ui.vertical(|ui| {
                                ui.label(RichText::new(&a.title).size(15.0).color(t.header_primary));
                                if !a.description.is_empty() {
                                    ui.label(RichText::new(&a.description).size(12.0).color(t.text_muted));
                                }
                            });
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if link(ui, "Edit", t.text_link).clicked() || text.response.interact(Sense::click()).clicked() {
                                    st.dialog = Some(AnswerForm { question: id.to_string(), answer: a.clone(), new: false, search: String::new(), tried: false });
                                }
                            });
                        });
                    });
                    if let Some(d) = dropped::<DragAnswer>(&row.response).filter(|d| d.0 == id) {
                        moved = Some((d.1.clone(), a.id.clone()));
                    }
                    ui.add_space(4.0);
                }
                if q.answers.len() < MAX_ANSWERS && btn(ui, t, Btn::Secondary, "Add an Answer", true).clicked() {
                    if q.answers.len() + 1 == DROPDOWN_AT {
                        st.dropdown_for = Some(id.to_string());
                    } else {
                        st.dialog = Some(new_answer(id));
                    }
                }
                ui.add_space(8.0);
                let mut many = !q.single;
                if ui.checkbox(&mut many, tr("Allow multiple answers")).changed() {
                    q.single = !many;
                }
                if q.prejoin {
                    ui.checkbox(&mut q.required, tr("Required"));
                }
                if let Some(p) = problem {
                    ui.label(RichText::new(tr(p)).color(t.danger));
                }
            });
        if let Some((from, to)) = moved {
            move_answer(&mut q.answers, &from, &to);
        }
        let prejoin = q.prejoin;
        if let Some(d) = dropped::<DragQuestion>(&card.response).filter(|d| d.0 != id) {
            if !move_question(&mut edit.questions, &d.0, Some(id), prejoin) {
                st.error = Some(tr("You cannot have more than 4 pre-join Questions.").to_string());
            }
        }
        if delete {
            edit.questions.retain(|q| q.id != id);
        }
    }

    fn onboarding_dialogs(&self, ui: &mut Ui, t: &Theme, acts: &mut Vec<Act>, g: Id, edit: &mut Setup, st: &mut OnboardingUi) {
        if let Some(q) = st.dropdown_for.clone() {
            let (mut ok, mut cancel) = (false, false);
            cancel |= dialog(
                ui,
                t,
                "onboarding_dropdown",
                440.0,
                |ui| {
                    ui.label(bold(tr("Changing answers to a dropdown")).size(20.0).color(t.header_primary));
                    ui.add_space(14.0);
                    help(ui, t, "When adding 13 or more answers to a question, we show them to members as dropdown options without descriptions.");
                },
                |ui| {
                    ok = btn(ui, t, Btn::Primary, "Okay", true).clicked();
                    ui.add_space(8.0);
                    cancel |= link(ui, "Cancel", t.text_normal).clicked();
                },
            );
            if ok {
                st.dialog = Some(new_answer(&q));
            }
            if ok || cancel {
                st.dropdown_for = None;
            }
        }
        if st.mode_ask {
            let (heading, about, yes) = if st.advanced {
                ("Disable Advanced Server Setup", "Return to the regular requirements where at least one Default Channel must be chattable.", "Disable")
            } else {
                ("Advanced Server Setup", "Have an advanced server setup? Enable this mode to meet requirements via Default Channels and Questions combined.", "Enable")
            };
            let (mut ok, mut cancel) = (false, false);
            cancel |= dialog(
                ui,
                t,
                "onboarding_mode",
                440.0,
                |ui| {
                    ui.label(bold(tr(heading)).size(20.0).color(t.header_primary));
                    ui.add_space(14.0);
                    help(ui, t, about);
                },
                |ui| {
                    ok = btn(ui, t, Btn::Primary, yes, true).clicked();
                    ui.add_space(8.0);
                    cancel |= link(ui, "Cancel", t.text_normal).clicked();
                },
            );
            if ok {
                let body = mode_body(!st.advanced);
                st.error = None;
                acts.push(run(move |app| app.api(&tag_mode(g), Method::PUT, path(g), Some(body))));
            }
            if ok || cancel {
                st.mode_ask = false;
            }
        }
        self.onboarding_answer_dialog(ui, t, acts, g, edit, st);
        if st.preview {
            let mut done = false;
            let closed = dialog(
                ui,
                t,
                "onboarding_preview",
                520.0,
                |ui| {
                    ui.label(bold(tr("Preview")).size(20.0).color(t.header_primary));
                    ui.add_space(14.0);
                    crate::ui::scroll::vertical().max_height(420.0).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        for q in edit.questions.iter().filter(|q| q.prejoin) {
                            ui.label(bold(&q.title).size(16.0).color(t.header_primary));
                            ui.add_space(6.0);
                            for a in &q.answers {
                                ui.horizontal(|ui| {
                                    emoji(ui, a.emoji.as_ref());
                                    ui.label(RichText::new(&a.title).size(15.0).color(t.text_normal));
                                    ui.label(RichText::new(&a.description).size(12.0).color(t.text_muted));
                                });
                            }
                            ui.add_space(14.0);
                        }
                    });
                },
                |ui| done = btn(ui, t, Btn::Secondary, "Close", true).clicked(),
            );
            if closed || done {
                st.preview = false;
            }
        }
    }

    fn onboarding_answer_dialog(&self, ui: &mut Ui, t: &Theme, acts: &mut Vec<Act>, g: Id, edit: &mut Setup, st: &mut OnboardingUi) {
        let Some(mut form) = st.dialog.take() else { return };
        let Some(number) = edit.questions.iter().position(|q| q.id == form.question) else { return };
        // The pick the emoji picker left for this dialog.
        let left = ui.data(|d| d.get_temp::<(EmojiSlot, PickedEmoji)>(EmojiSlot::pick_id()));
        if let Some((EmojiSlot::Onboarding, picked)) = left {
            ui.data_mut(|d| d.remove::<(EmojiSlot, PickedEmoji)>(EmojiSlot::pick_id()));
            form.answer.emoji = Some(match picked {
                PickedEmoji::Unicode(e) => json!({ "id": null, "name": e, "animated": false }),
                PickedEmoji::Custom { id, name, animated } => json!({ "id": id.to_string(), "name": name, "animated": animated }),
            });
        }
        let Some(gs) = self.store.guilds.get(&g) else { return };
        let channels: Vec<Channel> = self.onboarding_channels(g).into_iter().filter(|c| !c.category).collect();
        let mut roles: Vec<_> = gs.guild.roles.iter().filter(|r| r.id != g && !r.managed).collect();
        roles.sort_by_key(|r| std::cmp::Reverse(r.position));
        let picker_channel = gs.channels.first().copied();
        let problem = answer_problem(&edit.questions, &form.question, &form.answer);
        let subtitle = edit.questions[number].title.clone();
        let (mut save, mut remove, mut cancel) = (false, false, false);
        cancel |= dialog(
            ui,
            t,
            "onboarding_answer",
            520.0,
            |ui| {
                ui.label(bold(trf("Question {index}", &[("index", &(number + 1).to_string())])).size(20.0).color(t.header_primary));
                let subtitle = if subtitle.is_empty() { tr("What do you want to do in this community?") } else { &subtitle };
                ui.label(RichText::new(subtitle).size(14.0).color(t.text_muted));
                ui.add_space(14.0);
                crate::ui::scroll::vertical().max_height((ui.ctx().screen_rect().height() - 260.0).max(200.0)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let w = ui.available_width();
                    section(ui, t, "1. Add an answer");
                    input(ui, t, egui::Id::new("ss_onboarding_answer"), &mut form.answer.title, tr("Enter an answer..."), 1, ANSWER_LEN, w);
                    if form.tried && form.answer.title.is_empty() {
                        ui.label(RichText::new(tr("Title is required")).color(t.danger));
                    }
                    ui.add_space(8.0);
                    input(ui, t, egui::Id::new("ss_onboarding_description"), &mut form.answer.description, tr("Enter a description... (optional)"), 1, DESCRIPTION_LEN, w);
                    ui.add_space(14.0);
                    section(ui, t, "2. Assign channels and/or roles");
                    input(ui, t, egui::Id::new("ss_onboarding_find"), &mut form.search, tr("Search channels or roles"), 1, 100, w);
                    let want = form.search.trim().to_lowercase();
                    ui.add_space(6.0);
                    ui.columns(2, |cols| {
                        help(&mut cols[0], t, "@everyone must have View permission for channels used in answers");
                        crate::ui::scroll::vertical().id_salt("ss_onboarding_channels").max_height(140.0).min_scrolled_height(140.0).show(&mut cols[0], |ui| {
                            for c in channels.iter().filter(|c| c.name.to_lowercase().contains(&want)) {
                                let was = form.answer.channels.contains(&c.id);
                                let mut on = was;
                                if ui.add_enabled(c.everyone_sees || was, egui::Checkbox::new(&mut on, &c.name)).changed() {
                                    toggle(&mut form.answer.channels, &c.id, on);
                                }
                            }
                        });
                        help(&mut cols[1], t, "Members will receive all channels granted by these roles");
                        crate::ui::scroll::vertical().id_salt("ss_onboarding_roles").max_height(140.0).min_scrolled_height(140.0).show(&mut cols[1], |ui| {
                            for r in roles.iter().filter(|r| r.name.to_lowercase().contains(&want)) {
                                let id = r.id.to_string();
                                let mut on = form.answer.roles.contains(&id);
                                if ui.checkbox(&mut on, &r.name).changed() {
                                    toggle(&mut form.answer.roles, &id, on);
                                }
                            }
                        });
                    });
                    if let Some(p) = problem.filter(|_| form.tried) {
                        ui.label(RichText::new(tr(p)).color(t.danger));
                    }
                    ui.add_space(14.0);
                    section(ui, t, "3. Pick an emoji");
                    help(ui, t, "Optional, but why not add some fun?");
                    ui.horizontal(|ui| {
                        emoji(ui, form.answer.emoji.as_ref());
                        let pick = btn(ui, t, Btn::Secondary, "Choose emoji", picker_channel.is_some());
                        if let Some(channel) = picker_channel.filter(|_| pick.clicked()) {
                            let at = pick.rect.right_top();
                            acts.push(run(move |app| app.open_emoji_picker(PickerTarget::Settings { channel, slot: EmojiSlot::Onboarding }, at)));
                        }
                        if form.answer.emoji.is_some() && link(ui, "Remove emoji", t.text_muted).clicked() {
                            form.answer.emoji = None;
                        }
                    });
                });
            },
            |ui| {
                save = btn(ui, t, Btn::Primary, "Save", true).clicked();
                ui.add_space(8.0);
                cancel |= link(ui, "Cancel", t.text_normal).clicked();
                if !form.new {
                    ui.add_space(8.0);
                    remove = link(ui, "Remove", t.danger).clicked();
                }
            },
        );
        let q = &mut edit.questions[number];
        if save {
            form.tried = true;
            if !form.answer.title.is_empty() && problem.is_none() {
                form.answer.channels.sort();
                form.answer.roles.sort();
                match q.answers.iter_mut().find(|a| a.id == form.answer.id) {
                    Some(a) => *a = form.answer,
                    None => q.answers.push(form.answer),
                }
                return;
            }
        }
        if remove {
            q.answers.retain(|a| a.id != form.answer.id);
        } else if !cancel {
            st.dialog = Some(form);
        }
    }
}

fn new_answer(question: &str) -> AnswerForm {
    AnswerForm { question: question.into(), answer: Answer { id: now_id(), ..Default::default() }, new: true, search: String::new(), tried: false }
}

fn toggle(list: &mut Vec<String>, id: &str, on: bool) {
    if on {
        list.push(id.to_string());
    } else {
        list.retain(|x| x != id);
    }
}

fn emoji(ui: &mut Ui, e: Option<&Value>) {
    let url = e.and_then(|e| crate::ui::emoji_image(e["id"].as_str().and_then(|s| s.parse().ok()).map(Id), e["name"].as_str(), e["animated"].as_bool().unwrap_or(false)));
    match url {
        Some(url) => drop(ui.add(egui::Image::new(url).fit_to_exact_size(vec2(22.0, 22.0)))),
        None => drop(ui.allocate_exact_size(vec2(22.0, 22.0), Sense::hover())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn loaded() -> Value {
        json!({ "enabled": true, "mode": 0, "default_channel_ids": ["12", "11"], "prompts": [
            { "id": "1", "type": 0, "title": "Why?", "single_select": false, "required": true, "in_onboarding": true, "options": [
                { "id": "2", "title": "Fun", "description": "", "channel_ids": ["11"], "role_ids": [], "emoji": { "id": null, "name": "🦀", "animated": false } }] },
            { "id": "3", "type": 0, "title": "Pings?", "single_select": true, "required": false, "in_onboarding": false, "options": [
                { "id": "4", "title": "Yes", "description": "", "channel_ids": [], "role_ids": ["21"], "emoji": { "id": null, "name": null } }] },
        ] })
    }

    const ALL: Exists = Exists { channel: &|_| true, role: &|_| true, emoji: &|_| true };

    #[test]
    fn a_half_loaded_page_is_not_a_page() {
        for key in ["default_channel_ids", "prompts"] {
            let mut v = loaded();
            v.as_object_mut().unwrap().remove(key);
            assert!(parse(&v).is_none(), "{key}");
        }
        let mut v = loaded();
        v["prompts"][0].as_object_mut().unwrap().remove("options");
        assert!(parse(&v).is_none());
        assert_eq!(parse(&loaded()).unwrap().defaults, ["11", "12"]);
    }

    #[test]
    fn the_mode_goes_alone_as_discords_number() {
        assert_eq!((mode_body(true), mode_body(false)), (json!({ "mode": 1 }), json!({ "mode": 0 })));
    }

    #[test]
    fn a_save_sends_only_what_changed_apart_unless_advanced() {
        let saved = parse(&loaded()).unwrap();
        assert_eq!(save_plan(&saved, &saved, false, &ALL), (None, None));
        let mut edit = saved.clone();
        edit.defaults.push("13".into());
        assert_eq!(save_plan(&saved, &edit, false, &ALL), (Some(json!({ "default_channel_ids": ["11", "12", "13"] })), None));
        edit.questions[0].title = "Why though?".into();
        let (first, then) = save_plan(&saved, &edit, false, &ALL);
        assert!(first.unwrap().get("prompts").is_none());
        let prompts = then.unwrap()["prompts"].clone();
        assert_eq!(prompts.as_array().unwrap().len(), 2);
        assert_eq!(prompts[0]["options"][0]["emoji_name"], "🦀");
        assert_eq!(prompts[0]["in_onboarding"], true);
        let (first, then) = save_plan(&saved, &edit, true, &ALL);
        assert!(first.unwrap().get("prompts").is_some() && then.is_none());
    }

    #[test]
    fn deleted_things_leave_changed_questions_only() {
        let saved = parse(&loaded()).unwrap();
        let mut edit = saved.clone();
        edit.questions[0].title = "New".into();
        let none = Exists { channel: &|_| false, role: &|_| false, emoji: &|_| false };
        let p = prompts_body(&saved.questions, &edit.questions, &none);
        assert_eq!(p[0]["options"][0]["channel_ids"], json!([]));
        assert_eq!(p[1]["options"][0]["role_ids"], json!(["21"]));
    }

    #[test]
    fn answers_need_something_and_single_select_roles_are_not_shared() {
        let mut s = parse(&loaded()).unwrap();
        assert!(s.questions.iter().all(|q| question_problem(&s.questions, q).is_none()));
        s.questions[0].answers[0].roles.push("21".into());
        assert!(question_problem(&s.questions, &s.questions[1]).unwrap().starts_with("Roles used"));
        s.questions[0].answers[0] = Answer { id: "2".into(), title: "x".into(), ..Default::default() };
        assert_eq!(question_problem(&s.questions, &s.questions[0]), Some("At least one channel or role is required"));
    }

    #[test]
    fn only_a_changed_question_stops_a_save() {
        let answer = |role: &str| Answer { roles: vec![role.into()], ..Default::default() };
        let q = |id: &str, title: &str, role: &str| Question { id: id.into(), title: title.into(), single: false, disabled: false, required: false, prejoin: false, kind: 0, answers: vec![answer(role)] };
        let exists = Exists { channel: &|_| true, role: &|r| r != "gone", emoji: &|_| true };
        let saved = [q("1", "a", "gone"), q("2", "b", "r")];
        // (The first one's role was deleted, but it isn't what you changed.)
        assert_eq!(first_problem(&saved, &[q("1", "a", "gone"), q("2", "c", "r")], &exists), None);
        assert_eq!(first_problem(&saved, &[q("1", "a", "gone"), q("2", "c", "gone")], &exists), Some((2, "At least one channel or role is required")));
        assert_eq!(first_problem(&saved, &[q("1", "", "r"), q("2", "b", "r")], &exists), Some((1, "Question is required")));
    }

    #[test]
    fn dragging_moves_between_sides_and_keeps_four_before_joining() {
        let mut s = parse(&loaded()).unwrap();
        assert!(move_question(&mut s.questions, "3", Some("1"), true));
        assert_eq!(s.questions.iter().map(|q| q.id.as_str()).collect::<Vec<_>>(), ["3", "1"]);
        assert!(move_question(&mut s.questions, "1", None, false));
        assert!(!s.questions[1].prejoin && !s.questions[1].required);
        for n in 0..3 {
            let mut q = s.questions[0].clone();
            q.id = format!("9{n}");
            s.questions.push(q);
        }
        assert!(!move_question(&mut s.questions, "1", None, true));
    }
}
