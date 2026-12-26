//! Discord's shared Nitro plan ("Nitro Squad", the web client's premium group;
//! read 2026-12-25): the invitation in a DM, the plan's card in Settings →
//! Subscriptions, and their windows (web modules 728666, 116541, 428959,
//! 115225, 205463, 391040, 307399, 470147).

use super::button::{Alert, Button, Size};
use crate::app::RustCord;
use crate::i18n::{tr, trf};
use crate::style::{bold, medium, overlay, Theme};
use discord::model::{channel_kind, Id, Message};
use eframe::egui::{self, vec2, Frame, Margin, RichText, Sense, Stroke, TextEdit, Ui};
use reqwest::Method;
use serde_json::{json, Value};
use std::cell::RefCell;
use std::collections::HashSet;
use std::time::Instant;

pub(crate) const HELP: &str = "https://support.discord.com/hc/articles/36320645875479";
/// The plan's id among a subscription's items.
pub(super) const PLAN: &str = "1432523012455792640";
/// Discord's name for it, which its sentences take as `{premiumGroupProductName}`.
pub(super) const NAME: &str = "Nitro Squad";
const SEATS: usize = 5;
const COOLDOWN_MONTHS: u64 = 12;
const ALREADY_ACCEPTED: u64 = 100_125;

const MEMBERSHIP: &str = "squad:membership";
const MEMBERSHIP_PATH: &str = "/users/@me/premium-group/membership";
const ACCEPT: &str = "squad:accept";
const CANCEL: &str = "squad:cancel";
const REMOVE: &str = "squad:remove";
const LEAVE: &str = "squad:leave";
const ELIGIBLE: &str = "squad:eligible";
const SEND: &str = "squad:send";

fn invite_tag(id: Id) -> String {
    format!("squad:invite:{id}")
}

/// A window's own request: its answer counts for the same plan and person
/// (or invite) only, not for the window opened after it.
fn act_tag(what: &str, sub: Id, who: Id) -> String {
    format!("{what}:{sub}:{who}")
}

/// Whether accepting an invite ends a subscription of your own; None until
/// Discord has sent the list.
fn ends_own(subscriptions: Option<&Result<Value, String>>) -> Option<bool> {
    subscriptions?.as_ref().ok()?.as_array().map(|a| !a.is_empty())
}

fn members_tag(sub: Id) -> String {
    format!("squad:members:{sub}")
}

fn members_path(sub: Id) -> String {
    format!("/users/@me/billing/subscriptions/{sub}/members")
}

fn member_path(sub: Id, user: Id) -> String {
    format!("{}/{user}", members_path(sub))
}

fn invite_path(sub: Id, user: Id) -> String {
    format!("{}/invite", member_path(sub, user))
}

fn eligible_path(sub: Id, index: u64, query: &str) -> String {
    format!("/users/@me/billing/subscriptions/{sub}/eligible-users?index={index}&limit=10&search_query={}&include_ineligible=true", discord::http::url_encode(query))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Status {
    Pending,
    Accepted,
    Removed,
}

#[derive(Clone, Debug, PartialEq)]
struct Invite {
    id: Id,
    primary: Id,
    subscription: Id,
    status: Status,
}

fn invite(v: &Value) -> Option<Invite> {
    let status = if !v["removed_at"].is_null() {
        Status::Removed
    } else if !v["accepted_at"].is_null() {
        Status::Accepted
    } else {
        Status::Pending
    };
    Some(Invite { id: Id::from_value(&v["id"])?, primary: Id::from_value(&v["primary_user"])?, subscription: Id::from_value(&v["subscription"])?, status })
}

/// A raw answer's body, or (status, what Discord said).
fn answer(v: Result<Value, String>) -> Result<Value, (u64, Value)> {
    match v {
        Ok(v) => match v["status"].as_u64() {
            Some(200..=299) => Ok(v["body"].clone()),
            status => Err((status.unwrap_or(0), v["body"].clone())),
        },
        Err(e) => Err((0, json!({ "message": e }))),
    }
}

fn said(body: &Value) -> String {
    body["message"].as_str().map_or_else(|| tr("Something went wrong. Please try again later.").to_string(), String::from)
}

/// Why an invite couldn't be accepted: the window's title and text.
fn refusal(code: u64) -> (&'static str, &'static str) {
    const YET: &str = "Can’t join {premiumGroupProductName} yet";
    const CANT: &str = "Can’t join {premiumGroupProductName}";
    match code {
        100_132 => (CANT, "Looks like you were on a {premiumGroupProductName} plan recently. You can only join one {premiumGroupProductName} every {cooldownMonths} months."),
        100_133 | 100_129 => (YET, "You’ll need to cancel your Server Boosts before joining this plan."),
        10_013 => ("Invite no longer valid", "This {premiumGroupProductName} invite was canceled. You’ll need to ask the plan owner to send a new one."),
        100_128 => (CANT, "You’ll be able to join a {premiumGroupProductName} plan once your current Nitro credits are used up."),
        100_135 => (CANT, "You’re currently on a gifted subscription. You’ll need to wait for the gift to end before upgrading your plan."),
        100_137 => (CANT, "This {premiumGroupProductName} subscription is currently paused. You’ll need to reach out to the plan owner for more information."),
        _ => (YET, "Your account doesn’t meet the requirements to join right now. Learn more about eligibility below."),
    }
}

/// A sentence of Discord's about the plan, with whoever it names.
fn fill(template: &str, name: &str) -> String {
    trf(template, &[("premiumGroupProductName", &NAME), ("name", &name), ("cooldownMonths", &COOLDOWN_MONTHS), ("totalSeats", &SEATS)])
}

/// A DM card's title and text.
pub(super) fn card_words(mine: bool, status: Status, name: &str) -> (String, String) {
    let (title, text) = match (mine, status) {
        (true, Status::Accepted) => ("{premiumGroupProductName} invite accepted", "{name} has joined your squad!"),
        (true, Status::Pending) => ("{premiumGroupProductName} invite sent", "Your invitation to {name} has been sent. The squad is really coming together now."),
        (true, Status::Removed) => ("{premiumGroupProductName} invite canceled", "This {premiumGroupProductName} invite was canceled. You can send another in Subscription Settings."),
        (false, Status::Accepted) => ("Nitro is now yours", "{name}’s squad just got a whole lot better."),
        (false, Status::Pending) => ("Nitro is now yours", "Join {name}’s {premiumGroupProductName} plan, and enjoy {premiumGroupProductName} perks at no cost to you."),
        (false, Status::Removed) => ("{premiumGroupProductName} invite canceled", "This {premiumGroupProductName} invite was canceled. You’ll need to ask the plan owner to send a new one."),
    };
    (fill(title, name), fill(text, name))
}

#[derive(Default, Debug)]
struct Members {
    primary: Option<Value>,
    members: Vec<Value>,
    invited: Vec<Value>,
}

impl Members {
    fn of(v: &Value) -> Self {
        let mut out = Members::default();
        for m in v.as_array().into_iter().flatten() {
            let user = m["user"].clone();
            match (m["member_type"].as_u64(), m["accepted_at"].is_null()) {
                (Some(1), _) => out.primary = Some(user),
                (Some(2), false) => out.members.push(user),
                (Some(2), true) => out.invited.push(user),
                _ => {}
            }
        }
        out
    }

    /// Places nobody holds or was offered.
    fn free(&self) -> usize {
        SEATS.saturating_sub(self.members.len() + self.invited.len())
    }
}

/// A subscription that is past due, held or paused can't be shared further.
fn may_invite(status: u64, free: usize) -> bool {
    !matches!(status, 2 | 6 | 7 | 8) && free > 0
}

/// Whether a subscription is for the shared plan.
pub(super) fn is_group(sub: &Value) -> bool {
    sub["items"].as_array().is_some_and(|items| items.iter().any(|i| i["plan_id"].as_str() == Some(PLAN)))
}

fn name_of(user: &Value) -> String {
    let text = |key: &str| user[key].as_str().map(String::from);
    let user = discord::model::User { username: text("username").unwrap_or_default(), global_name: text("global_name"), ..Default::default() };
    crate::streamer::name(&user).into_owned()
}

/// Someone who could be invited.
#[derive(Clone, Debug)]
struct Candidate {
    user: Value,
    eligible: bool,
}

/// The answer's people (the eligible first) and where the next page starts.
fn candidates(v: &Value) -> (Vec<Candidate>, Option<u64>) {
    let list = |key: &str, eligible: bool| v[key].as_array().into_iter().flatten().map(move |u| Candidate { user: u.clone(), eligible }).collect::<Vec<_>>();
    let mut out = list("users", true);
    out.extend(list("ineligible_users", false));
    (out, v["next_index"].as_u64())
}

/// Each invited id with whether it was sent; a failed request sends none.
fn invite_results(picked: &[(Id, String)], answer: Option<&Value>) -> Vec<(String, bool)> {
    let sent: HashSet<Id> = answer.map(|a| a["invited_users"].as_array().into_iter().flatten().filter_map(Id::from_value).collect()).unwrap_or_default();
    picked.iter().map(|(id, name)| (name.clone(), sent.contains(id))).collect()
}

#[derive(Default)]
struct Inviting {
    sub: Id,
    /// When it was opened (ms): its requests' tags carry it.
    opened: u64,
    query: String,
    /// When the search box last changed.
    typed: Option<Instant>,
    /// What was last asked for, and from where.
    asked: Option<(String, u64)>,
    people: Vec<Candidate>,
    next: Option<u64>,
    picked: Vec<(Id, String)>,
    error: Option<String>,
    sent: Option<Vec<(String, bool)>>,
}

enum Accept {
    Ask,
    Welcome,
    Refused(u64, String),
}

enum Dialog {
    Accept { invite: Id, sub: Id, primary: String, step: Accept },
    Cancel { sub: Id, user: Id, name: String, already: bool, error: Option<String> },
    Remove { sub: Id, user: Id, name: String, error: Option<String> },
    Leave { sub: Id, confirm: bool, error: Option<String> },
    Invite(Box<Inviting>),
}

/// What a card in the chat was asked to do.
enum Press {
    See(Id),
    Cancel { sub: Id, user: Id },
    Retry(Id),
}

#[derive(Default)]
pub struct State {
    dialog: Option<Dialog>,
    /// Invites on screen that haven't been asked for, and the cards' buttons
    /// (the chat draws without `&mut`).
    wanted: RefCell<Vec<Id>>,
    pressed: RefCell<Option<Press>>,
}

fn user_row(ui: &mut Ui, t: &Theme, user: &Value, name: &str, label: &str, button: Option<&str>) -> bool {
    let mut hit = false;
    ui.horizontal(|ui| {
        let (r, _) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::hover());
        if user.is_null() {
            ui.painter().circle_filled(r.center(), 12.0, overlay(0.08));
        } else {
            avatar(ui, r, user, name);
        }
        ui.label(RichText::new(name).font(medium(14.0)).color(t.header_primary));
        if !label.is_empty() {
            ui.label(RichText::new(format!("· {label}")).size(14.0).color(t.text_muted));
        }
        if let Some(text) = button {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                hit = super::button::text_button(ui, text, 14.0, t.text_link).clicked();
            });
        }
    });
    ui.add_space(6.0);
    hit
}

fn avatar(ui: &Ui, rect: egui::Rect, user: &Value, name: &str) {
    let url = Id::from_value(&user["id"]).and_then(|id| discord::model::User { id, avatar: user["avatar"].as_str().map(String::from), ..Default::default() }.avatar_url(64));
    super::paint_avatar(ui, rect, url, name);
}

/// Someone in the invite window; true when ticked or unticked.
fn person_row(ui: &mut Ui, t: &Theme, user: &Value, name: &str, on: bool, can: bool, eligible: bool) -> bool {
    let (row, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 44.0), Sense::click());
    super::a11y(&resp, egui::WidgetType::Checkbox, name);
    if can && resp.hovered() {
        ui.painter().rect_filled(row, 6.0, t.bg_hover);
    }
    let fade = |c: egui::Color32| if can { c } else { c.gamma_multiply(0.5) };
    avatar(ui, egui::Rect::from_min_size(row.min + vec2(6.0, 6.0), vec2(32.0, 32.0)), user, name);
    let at = row.min + vec2(48.0, 0.0);
    ui.painter().text(at + vec2(0.0, 14.0), egui::Align2::LEFT_CENTER, name, medium(14.0), fade(t.header_primary));
    let username = user["username"].as_str().filter(|_| !crate::streamer::hides_personal()).unwrap_or("");
    ui.painter().text(at + vec2(0.0, 31.0), egui::Align2::LEFT_CENTER, username, egui::FontId::proportional(12.0), fade(t.text_muted));
    super::guild_menu::paint_check(ui, t, egui::Rect::from_center_size(egui::pos2(row.right() - 18.0, row.center().y), vec2(18.0, 18.0)), on);
    if !eligible {
        resp.on_hover_text(trf("{disabledUserName} can’t join your {premiumGroupProductName} right now", &[("disabledUserName", &name), ("premiumGroupProductName", &NAME)]));
        return false;
    }
    can && resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

fn plan_card(ui: &mut Ui, t: &Theme, title: &str, text: &str, body: impl FnOnce(&mut Ui)) {
    Frame::none().fill(overlay(0.04)).stroke(Stroke::new(1.0_f32, t.border_subtle)).rounding(8.0).inner_margin(Margin::same(16.0)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(bold(NAME).size(14.0).color(t.header_primary));
        ui.add_space(4.0);
        ui.label(bold(title).size(20.0).color(t.header_primary));
        ui.add(egui::Label::new(RichText::new(text).size(14.0).color(t.text_muted)).wrap());
        ui.add_space(10.0);
        body(ui);
    });
    ui.add_space(8.0);
}

impl RustCord {
    /// The card under a plan invite in a DM (Discord's `MkcFjx` sentence is
    /// the system line above it).
    pub(super) fn squad_invite_card(&self, ui: &mut Ui, m: &Message) {
        let t = &self.theme;
        let Some(id) = m.content.trim().parse::<u64>().ok().map(Id) else { return };
        let mine = Some(m.author.id) == self.store.me_id();
        let answered = self.api_result(&invite_tag(id)).map(|r| answer(r.clone()));
        let Some(answered) = answered else {
            self.commerce.squad.wanted.borrow_mut().push(id);
            ui.spinner();
            return;
        };
        let other = if mine { self.store.channels.get(&m.channel_id).filter(|c| c.kind == channel_kind::DM).and_then(|c| c.recipients.first()) } else { Some(&m.author) };
        let name = other.map_or_else(|| tr("Someone").to_string(), |u| self.store.name_in(None, Some(m.channel_id), u));
        let found = match answered {
            Ok(body) => invite(&body),
            Err((404, _)) => None,
            Err((_, body)) => {
                ui.label(RichText::new(said(&body)).size(14.0).color(t.danger));
                if Button::secondary(tr("Retry")).size(Size::Sm).show(ui, t).clicked() {
                    *self.commerce.squad.pressed.borrow_mut() = Some(Press::Retry(id));
                }
                return;
            }
        };
        let status = found.as_ref().map_or(Status::Removed, |i| i.status);
        let (title, text) = card_words(mine, status, &name);
        Frame::none().fill(t.surface_high).stroke(Stroke::new(1.0_f32, t.border_subtle)).rounding(8.0).inner_margin(Margin::same(16.0)).show(ui, |ui| {
            ui.set_width(ui.available_width().min(400.0));
            ui.label(RichText::new(tr("Beta")).font(medium(12.0)).color(t.text_link));
            ui.label(bold(&title).size(18.0).color(t.header_primary));
            ui.add(egui::Label::new(RichText::new(text).size(14.0).color(t.text_muted)).wrap());
            ui.add_space(8.0);
            let pending = status == Status::Pending;
            if !mine {
                if Button::primary(tr("See Invite")).enabled(pending && found.is_some()).show(ui, t).clicked() {
                    *self.commerce.squad.pressed.borrow_mut() = Some(Press::See(id));
                }
            } else if let (Some(i), Some(u), false) = (&found, other, status == Status::Accepted) {
                if Button::secondary(tr("Cancel Invite")).enabled(pending).show(ui, t).clicked() {
                    *self.commerce.squad.pressed.borrow_mut() = Some(Press::Cancel { sub: i.subscription, user: u.id });
                }
            }
        });
    }

    /// Opens a window, without an answer left from the last time.
    fn squad_open(&mut self, dialog: Dialog) {
        let old = match &dialog {
            Dialog::Accept { invite, sub, .. } => act_tag(ACCEPT, *sub, *invite),
            Dialog::Cancel { sub, user, .. } => act_tag(CANCEL, *sub, *user),
            Dialog::Remove { sub, user, .. } => act_tag(REMOVE, *sub, *user),
            Dialog::Leave { sub, .. } => act_tag(LEAVE, *sub, *sub),
            Dialog::Invite(_) => String::new(),
        };
        self.api_results.remove(&old);
        self.commerce.squad.dialog = Some(dialog);
    }

    fn squad_pressed(&mut self, press: Press) {
        match press {
            Press::Retry(id) => {
                self.api_results.remove(&invite_tag(id));
            }
            Press::See(id) => {
                let Some(found) = self.api_result(&invite_tag(id)).and_then(|r| answer(r.clone()).ok()).and_then(|b| invite(&b)) else { return };
                let primary = self.store.users.get(&found.primary).map_or_else(|| tr("Someone").to_string(), |u| self.store.name_in(None, None, u));
                // Whether accepting ends a subscription of your own.
                self.want_subscriptions();
                self.squad_open(Dialog::Accept { invite: found.id, sub: found.subscription, primary, step: Accept::Ask });
            }
            Press::Cancel { sub, user } => {
                let name = self.store.users.get(&user).map_or_else(|| tr("Someone").to_string(), |u| self.store.name_in(None, None, u));
                self.squad_open(Dialog::Cancel { sub, user, name, already: false, error: None });
            }
        }
    }

    /// Settings → Subscriptions: the owner's card for `sub`, or (`None`) a
    /// member's.
    pub(super) fn squad_card(&mut self, ui: &mut Ui, t: &Theme, owned: Option<&Value>) {
        let Some(sub) = owned else { return self.squad_member_card(ui, t) };
        let (Some(id), status) = (Id::from_value(&sub["id"]), sub["status"].as_u64().unwrap_or(1)) else { return };
        let Some(members) = self.squad_members(ui, t, id) else { return };
        let end = sub["current_period_end"].as_str().map(super::settings::long_date).unwrap_or_default();
        let (title, text) = match status {
            3 => (tr("Subscription ending soon").to_string(), trf("Your subscription has been canceled. All members will lose access to {premiumGroupProductName} perks on {endDate}.", &[("premiumGroupProductName", &NAME), ("endDate", &end)])),
            8 => (tr("Subscription on hold").to_string(), fill("Please update your payment info to continue using your {premiumGroupProductName} perks.", "")),
            2 | 6 | 7 => (tr("Payment failed").to_string(), trf("Please update your payment info, or your subscription will end on {endDate}.", &[("endDate", &end)])),
            _ => (fill("Your {premiumGroupProductName}", ""), fill("Nitro for your whole crew. Share {premiumGroupProductName} perks with up to {totalSeats} members.", "")),
        };
        let (mut invite, mut remove, mut cancel) = (false, None, None);
        plan_card(ui, t, &title, &text, |ui| {
            invite = Button::primary(tr("Invite to Plan")).enabled(may_invite(status, members.free())).show(ui, t).clicked();
            ui.add_space(12.0);
            ui.label(bold(tr("Plan members")).size(14.0).color(t.header_primary));
            ui.label(RichText::new(trf("{usedSeats}/{totalSeats} accepted", &[("usedSeats", &members.members.len()), ("totalSeats", &SEATS)])).size(12.0).color(t.text_muted));
            ui.add_space(6.0);
            if let Some(u) = &members.primary {
                user_row(ui, t, u, &format!("{} ({})", name_of(u), tr("You")), tr("Owner"), None);
            }
            for u in &members.members {
                if user_row(ui, t, u, &name_of(u), tr("Member"), Some(tr("Remove"))) {
                    remove = Some(u.clone());
                }
            }
            for u in &members.invited {
                if user_row(ui, t, u, &name_of(u), tr("Invited"), Some(tr("Cancel Invite"))) {
                    cancel = Some(u.clone());
                }
            }
            for _ in 0..members.free() {
                if user_row(ui, t, &Value::Null, tr("Available"), "", may_invite(status, members.free()).then(|| tr("Invite"))) {
                    invite = true;
                }
            }
        });
        if let Some((u, user)) = remove.and_then(|u| Id::from_value(&u["id"]).map(|id| (u, id))) {
            self.squad_open(Dialog::Remove { sub: id, user, name: name_of(&u), error: None });
        }
        if let Some((u, user)) = cancel.and_then(|u| Id::from_value(&u["id"]).map(|id| (u, id))) {
            self.squad_open(Dialog::Cancel { sub: id, user, name: name_of(&u), already: false, error: None });
        }
        if invite {
            self.squad_open(Dialog::Invite(Box::new(Inviting { sub: id, opened: crate::app::now_ms(), ..Default::default() })));
        }
    }

    /// A plan's people once Discord has said; a failure shows here.
    fn squad_members(&mut self, ui: &mut Ui, t: &Theme, sub: Id) -> Option<Members> {
        let tag = members_tag(sub);
        self.api_get_once(&tag, members_path(sub));
        match self.api_result(&tag) {
            Some(Ok(v)) => Some(Members::of(v)),
            Some(Err(e)) => {
                ui.label(RichText::new(e).size(14.0).color(t.danger));
                if Button::secondary(tr("Retry")).size(Size::Sm).show(ui, t).clicked() {
                    self.api_results.remove(&tag);
                }
                None
            }
            None => {
                ui.spinner();
                None
            }
        }
    }

    fn squad_member_card(&mut self, ui: &mut Ui, t: &Theme) {
        self.api_get_once(MEMBERSHIP, MEMBERSHIP_PATH);
        let membership = match self.api_result(MEMBERSHIP) {
            Some(Ok(v)) => v.clone(),
            Some(Err(e)) => {
                ui.label(RichText::new(e).size(14.0).color(t.danger));
                if Button::secondary(tr("Retry")).size(Size::Sm).show(ui, t).clicked() {
                    self.api_results.remove(MEMBERSHIP);
                }
                return;
            }
            None => {
                ui.spinner();
                return;
            }
        };
        let Some(sub) = Id::from_value(&membership["subscription_id"]) else { return };
        let Some(members) = self.squad_members(ui, t, sub) else { return };
        let end = membership["current_period_end"].as_str().map(super::settings::long_date).unwrap_or_default();
        let owner = members.primary.as_ref().map(name_of).unwrap_or_default();
        let (title, text) = match membership["subscription_status"].as_u64() {
            Some(3) => (tr("Subscription ending soon").to_string(), trf("The plan owner has canceled this plan. You have access to your perks until {endDate}.", &[("endDate", &end)])),
            Some(8) => (tr("Subscription on hold").to_string(), fill("Your {premiumGroupProductName} perk access is on hold until the plan owner resolves the payment issue.", "")),
            Some(2 | 6 | 7) => (tr("Payment failed").to_string(), trf("Your access to {premiumGroupProductName} perks will end on {endDate} unless the plan owner resolves their payment issue.", &[("premiumGroupProductName", &NAME), ("endDate", &end)])),
            _ => (fill("{premiumGroupProductName} member", ""), fill("Enjoy {premiumGroupProductName} perks under {name}’s subscription.", &owner)),
        };
        let me = self.store.me_id();
        let mut leave = false;
        plan_card(ui, t, &title, &text, |ui| {
            leave = Button::secondary(tr("Leave Plan")).show(ui, t).clicked();
            ui.add_space(12.0);
            ui.label(bold(tr("Plan members")).size(14.0).color(t.header_primary));
            ui.add_space(6.0);
            if let Some(u) = &members.primary {
                user_row(ui, t, u, &name_of(u), tr("Owner"), None);
            }
            for u in &members.members {
                let you = Id::from_value(&u["id"]) == me;
                let name = if you { format!("{} ({})", name_of(u), tr("You")) } else { name_of(u) };
                user_row(ui, t, u, &name, tr("Member"), None);
            }
        });
        if leave {
            self.squad_open(Dialog::Leave { sub, confirm: false, error: None });
        }
    }

    /// The plan's lists are read again after a change.
    fn squad_reload(&mut self, sub: Id) {
        let tag = members_tag(sub);
        if self.api_result(&tag).is_some() {
            self.api_refresh(&tag, members_path(sub));
        }
        // Cards in the chat ask again for their invites.
        self.api_results.retain(|k, _| !k.starts_with("squad:invite:"));
    }

    /// Every frame: the cards' requests and clicks, and the open window.
    pub(super) fn squad_ui(&mut self, ctx: &egui::Context) {
        let wanted: Vec<Id> = self.commerce.squad.wanted.take();
        for id in wanted {
            let tag = invite_tag(id);
            if self.api_result(&tag).is_none() && !self.api_busy(&tag) {
                self.api_raw(&tag, Method::GET, format!("/users/@me/premium-group/invites/{id}"), None);
            }
        }
        let pressed = self.commerce.squad.pressed.take();
        if let Some(press) = pressed {
            self.squad_pressed(press);
        }
        let Some(dialog) = self.commerce.squad.dialog.take() else { return };
        let t = self.theme.clone();
        self.commerce.squad.dialog = match dialog {
            Dialog::Accept { invite, sub, primary, step } => self.squad_accept(ctx, &t, invite, sub, primary, step),
            Dialog::Cancel { sub, user, name, already, error } => self.squad_cancel(ctx, &t, sub, user, name, already, error),
            Dialog::Remove { sub, user, name, error } => self.squad_remove(ctx, &t, sub, user, name, error),
            Dialog::Leave { sub, confirm, error } => self.squad_leave(ctx, &t, sub, confirm, error),
            Dialog::Invite(state) => self.squad_inviting(ctx, &t, state),
        };
    }

    fn squad_accept(&mut self, ctx: &egui::Context, t: &Theme, invite: Id, sub: Id, primary: String, mut step: Accept) -> Option<Dialog> {
        let tag = act_tag(ACCEPT, sub, invite);
        if let Some(result) = self.api_take(&tag) {
            step = match answer(result) {
                Ok(_) => {
                    self.squad_reload(sub);
                    self.api_results.remove(MEMBERSHIP);
                    self.api_refresh(super::nitro::SUBSCRIPTIONS, super::nitro::SUBSCRIPTIONS_AGAIN);
                    Accept::Welcome
                }
                Err((_, body)) => Accept::Refused(body["code"].as_u64().unwrap_or(0), said(&body)),
            };
        }
        let busy = self.api_busy(&tag);
        let own = ends_own(self.api_result(super::nitro::SUBSCRIPTIONS));
        if let (Accept::Ask, None) = (&step, own) {
            // Nothing to accept before it's known whether that ends a
            // subscription of your own.
            let error = self.api_result(super::nitro::SUBSCRIPTIONS).and_then(|r| r.as_ref().err().cloned());
            let button = Button::primary(tr(if error.is_some() { "Try Again" } else { "Accept" })).loading(error.is_none());
            let a = Alert::new("squad_accept", NAME, button).show(ctx, t, |ui| error_line(ui, t, &error));
            if a.confirm && error.is_some() {
                self.api_results.remove(super::nitro::SUBSCRIPTIONS);
                self.want_subscriptions();
            }
            return (!a.cancel).then_some(Dialog::Accept { invite, sub, primary, step });
        }
        let switching = own == Some(true);
        match &step {
            Accept::Ask => {
                let title = fill(if switching { "Switching to {premiumGroupProductName}" } else { "Welcome to {premiumGroupProductName}" }, "");
                let text = fill(
                    if switching {
                        "You’ve been invited to unlock {premiumGroupProductName} perks under {name}’s plan. Accepting ends your subscription immediately with no proration. You can only join one {premiumGroupProductName} every {cooldownMonths} months."
                    } else {
                        "Accepting this invite unlocks {premiumGroupProductName} perks through {name}’s plan. You can only join one {premiumGroupProductName} every {cooldownMonths} months."
                    },
                    &primary,
                );
                let mut learn = false;
                let a = Alert::new("squad_accept", &title, Button::primary(tr("Accept")).loading(busy)).subtitle(&text).show(ctx, t, |ui| {
                    learn = super::button::text_button(ui, tr("Learn more"), 14.0, t.text_link).clicked();
                });
                if learn {
                    super::leaving::open_link(ctx, HELP);
                }
                if a.confirm && !busy {
                    if let Some(me) = self.store.me_id() {
                        self.api_raw(&tag, Method::PATCH, invite_path(sub, me), None);
                    }
                }
                if a.cancel {
                    return None;
                }
            }
            Accept::Welcome => {
                let text = fill("You’re now a member of {name}’s {premiumGroupProductName} and have access to all Nitro perks. Yay friendship!", &primary);
                let a = Alert::new("squad_welcome", tr("Nitro Activated"), Button::primary(tr("Explore Nitro Perks"))).alone().subtitle(&text).show(ctx, t, |_| {});
                if a.confirm {
                    self.settings_open = false;
                    self.open_store_page(crate::features::StorePage::Nitro);
                }
                if a.confirm || a.cancel {
                    return None;
                }
            }
            Accept::Refused(code, message) => {
                let (title, text) = refusal(*code);
                let (title, text) = (fill(title, ""), fill(text, ""));
                let a = Alert::new("squad_refused", &title, Button::secondary(tr("Learn more"))).alone().subtitle(&text).show(ctx, t, |ui| {
                    ui.add(egui::Label::new(RichText::new(message).size(14.0).color(t.danger)).wrap());
                });
                if a.confirm {
                    super::leaving::open_link(ctx, HELP);
                }
                if a.confirm || a.cancel {
                    return None;
                }
            }
        }
        Some(Dialog::Accept { invite, sub, primary, step })
    }

    #[allow(clippy::too_many_arguments)]
    fn squad_cancel(&mut self, ctx: &egui::Context, t: &Theme, sub: Id, user: Id, name: String, mut already: bool, mut error: Option<String>) -> Option<Dialog> {
        let tag = act_tag(CANCEL, sub, user);
        if let Some(result) = self.api_take(&tag) {
            match answer(result) {
                Ok(_) => {
                    self.squad_reload(sub);
                    return None;
                }
                Err((_, body)) if body["code"].as_u64() == Some(ALREADY_ACCEPTED) => {
                    already = true;
                    self.squad_reload(sub);
                }
                Err((_, body)) => error = Some(said(&body)),
            }
        }
        if already {
            let a = Alert::new("squad_accepted", tr("Invite already accepted"), Button::secondary(tr("Manage Members")))
                .alone()
                .subtitle(tr("This invite was already accepted. You can manage your squad members in Subscription Settings."))
                .show(ctx, t, |_| {});
            if a.confirm {
                self.settings_open = true;
                self.settings_tab = crate::app::SettingsTab::Subscriptions;
            }
            if a.confirm || a.cancel {
                return None;
            }
        } else {
            let busy = self.api_busy(&tag);
            let text = fill("By canceling, you’re removing {name}’s invite to your {premiumGroupProductName}. They’ll require a new one to join in the future.", &name);
            let a = Alert::new("squad_cancel", tr("Cancel plan invite"), Button::critical(tr("Cancel Invite")).loading(busy)).subtitle(&text).show(ctx, t, |ui| error_line(ui, t, &error));
            if a.confirm && !busy {
                error = None;
                self.api_raw(&tag, Method::DELETE, invite_path(sub, user), None);
            }
            if a.cancel {
                return None;
            }
        }
        Some(Dialog::Cancel { sub, user, name, already, error })
    }

    fn squad_remove(&mut self, ctx: &egui::Context, t: &Theme, sub: Id, user: Id, name: String, mut error: Option<String>) -> Option<Dialog> {
        let tag = act_tag(REMOVE, sub, user);
        if let Some(result) = self.api_take(&tag) {
            match answer(result) {
                Ok(_) => {
                    self.squad_reload(sub);
                    return None;
                }
                Err((_, body)) => error = Some(said(&body)),
            }
        }
        let busy = self.api_busy(&tag);
        let text = fill("Once removed, {name} will lose most perks immediately. Remember, they can only join one {premiumGroupProductName} per {cooldownMonths}-month period.", &name);
        let a = Alert::new("squad_remove", tr("Remove member"), Button::critical(tr("Remove Member")).loading(busy)).subtitle(&text).show(ctx, t, |ui| error_line(ui, t, &error));
        if a.confirm && !busy {
            error = None;
            self.api_raw(&tag, Method::DELETE, member_path(sub, user), None);
        }
        (!a.cancel).then_some(Dialog::Remove { sub, user, name, error })
    }

    fn squad_leave(&mut self, ctx: &egui::Context, t: &Theme, sub: Id, mut confirm: bool, mut error: Option<String>) -> Option<Dialog> {
        let tag = act_tag(LEAVE, sub, sub);
        if let Some(result) = self.api_take(&tag) {
            match answer(result) {
                Ok(_) => {
                    self.api_results.remove(MEMBERSHIP);
                    self.api_results.remove(&members_tag(sub));
                    if let Some(c) = self.store.account_checks.as_mut() {
                        c.group_role = 0;
                    }
                    return None;
                }
                Err((_, body)) => error = Some(said(&body)),
            }
        }
        if !confirm {
            let title = tr("Are you sure you want to leave?");
            let text = fill("If you leave, you can join another group plan after the {cooldownMonths}-month cool down ends, and you lose these perks:", "");
            let a = Alert::new("squad_leave_perks", title, Button::primary(tr("Continue"))).cancel("Nevermind, keep Nitro").subtitle(&text).show(ctx, t, |ui| {
                for perk in ["An animated avatar and exclusive Nitro badge", "Access to custom emoji and stickers across all of your servers", "Your 2 free Boosts and 30% Boost discount", "Higher screen share quality", "Bigger uploads and longer messages"] {
                    ui.label(RichText::new(format!("• {}", tr(perk))).size(14.0).color(t.text_normal));
                }
            });
            confirm = a.confirm;
            return (!a.cancel).then_some(Dialog::Leave { sub, confirm, error });
        }
        let busy = self.api_busy(&tag);
        let title = fill("Leave {premiumGroupProductName}", "");
        let text = fill("After confirming, you’ll lose most perks immediately and won’t be able to join another {premiumGroupProductName} until your {cooldownMonths}-month cool down ends.", "");
        let a = Alert::new("squad_leave", &title, Button::critical(tr("Confirm")).loading(busy)).cancel("Nevermind, keep Nitro").subtitle(&text).show(ctx, t, |ui| error_line(ui, t, &error));
        if a.confirm && !busy {
            if let Some(me) = self.store.me_id() {
                error = None;
                self.api_raw(&tag, Method::DELETE, member_path(sub, me), None);
            }
        }
        (!a.cancel).then_some(Dialog::Leave { sub, confirm, error })
    }

    fn squad_inviting(&mut self, ctx: &egui::Context, t: &Theme, mut s: Box<Inviting>) -> Option<Dialog> {
        let (send_tag, list_tag) = (format!("{SEND}:{}", s.opened), format!("{ELIGIBLE}:{}", s.opened));
        if let Some(result) = self.api_take(&send_tag) {
            let answer = match result {
                Ok(v) => Some(v),
                Err(e) => {
                    s.error = Some(e);
                    None
                }
            };
            s.sent = Some(invite_results(&s.picked, answer.as_ref()));
            self.squad_reload(s.sub);
        }
        if let Some(sent) = &s.sent {
            let n = sent.iter().filter(|(_, ok)| *ok).count();
            let title = trf(if n == 1 { "{premiumGroupProductName} invite sent" } else { "{premiumGroupProductName} invites sent" }, &[("premiumGroupProductName", &NAME)]);
            let close = super::guild_menu::dialog_over(ctx, t, "squad_sent", &title, Some("View your squad members and manage your plan anytime in subscription settings."), 440.0, |ui| {
                error_line(ui, t, &s.error);
                for (name, ok) in sent {
                    ui.label(RichText::new(name).font(medium(15.0)).color(t.header_primary));
                    if !ok {
                        ui.label(RichText::new(trf("We were unable to invite {userName} to the plan. Please try again later.", &[("userName", name)])).size(13.0).color(t.danger));
                    }
                }
            });
            return (!close).then_some(Dialog::Invite(s));
        }

        // The people: asked for 400 ms after typing stops, then page by page.
        let waited = s.typed.is_none_or(|at| at.elapsed().as_millis() >= 400);
        if let Some(result) = self.api_take(&list_tag) {
            match result {
                Ok(v) => {
                    let (people, next) = candidates(&v);
                    if s.asked.as_ref().is_some_and(|(_, index)| *index == 0) {
                        s.people.clear();
                    }
                    s.next = next.filter(|_| !people.is_empty());
                    s.people.extend(people);
                }
                Err(e) => s.error = Some(e),
            }
        }
        let busy = self.api_busy(&list_tag);
        if waited && !busy && s.asked.as_ref().is_none_or(|(q, _)| *q != s.query) {
            s.error = None;
            s.asked = Some((s.query.clone(), 0));
            self.api(&list_tag, Method::GET, eligible_path(s.sub, 0, &s.query), None);
        } else if !waited {
            ctx.request_repaint_after(std::time::Duration::from_millis(400));
        }
        let free = match self.api_result(&members_tag(s.sub)) {
            Some(Ok(v)) => Members::of(v).free(),
            _ => 0,
        };
        let sending = self.api_busy(&send_tag);
        let subtitle = fill("Assemble your crew by inviting up to {totalSeats} users to join your {premiumGroupProductName} plan.", "");
        let (mut send, mut more) = (false, false);
        let close = super::guild_menu::dialog_over(ctx, t, "squad_invite", "Invite plan members", Some(&subtitle), 440.0, |ui| {
            let r = ui.add(TextEdit::singleline(&mut s.query).hint_text(tr("Search")).desired_width(f32::INFINITY));
            if r.changed() {
                s.typed = Some(Instant::now());
            }
            error_line(ui, t, &s.error);
            ui.add_space(8.0);
            crate::ui::scroll::vertical().max_height(260.0).min_scrolled_height(260.0).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.set_min_height(260.0);
                if s.people.is_empty() && !busy && s.error.is_none() {
                    let (head, body) = if s.query.is_empty() { ("No one’s eligible right now", "You have great friends, just none that are eligible right now. You can always check again later to see if that changes.") } else { ("No Results", "Double-check you spelled their name correctly and try again.") };
                    ui.label(bold(tr(head)).size(15.0).color(t.header_primary));
                    ui.add(egui::Label::new(RichText::new(tr(body)).size(14.0).color(t.text_muted)).wrap());
                }
                for c in &s.people {
                    let Some(id) = Id::from_value(&c.user["id"]) else { continue };
                    let name = name_of(&c.user);
                    let on = s.picked.iter().any(|p| p.0 == id);
                    let can = c.eligible && (on || s.picked.len() < free);
                    if person_row(ui, t, &c.user, &name, on, can, c.eligible) {
                        if on {
                            s.picked.retain(|p| p.0 != id);
                        } else {
                            s.picked.push((id, name));
                        }
                    }
                }
                if busy {
                    ui.spinner();
                } else if s.next.is_some() {
                    let (rect, _) = ui.allocate_exact_size(vec2(1.0, 1.0), Sense::hover());
                    more = ui.is_rect_visible(rect);
                }
            });
            ui.add_space(12.0);
            send = Button::primary(tr("Send Invite")).enabled(!s.picked.is_empty()).loading(sending).width(ui.available_width()).show(ui, t).clicked();
        });
        if let (true, Some(next), false) = (more, s.next, self.api_busy(&list_tag)) {
            if s.error.is_none() {
                s.asked = Some((s.query.clone(), next));
                self.api(&list_tag, Method::GET, eligible_path(s.sub, next, &s.query), None);
            }
        }
        if send && !sending {
            let ids: Vec<String> = s.picked.iter().map(|p| p.0.to_string()).collect();
            self.api(&send_tag, Method::POST, format!("/users/@me/billing/subscriptions/{}/invites", s.sub), Some(json!({ "user_ids": ids })));
        }
        (!close).then_some(Dialog::Invite(s))
    }
}

fn error_line(ui: &mut Ui, t: &Theme, error: &Option<String>) {
    if let Some(e) = error {
        ui.add(egui::Label::new(RichText::new(e).size(14.0).color(t.danger)).wrap());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepting_waits_for_your_own_subscriptions() {
        assert_eq!(ends_own(None), None);
        assert_eq!(ends_own(Some(&Err("offline".into()))), None);
        assert_eq!(ends_own(Some(&Ok(Value::Null))), None);
        assert_eq!(ends_own(Some(&Ok(json!([])))), Some(false));
        assert_eq!(ends_own(Some(&Ok(json!([{ "id": "1" }])))), Some(true));
    }

    #[test]
    fn an_answer_counts_for_one_person_only() {
        assert_ne!(act_tag(REMOVE, Id(1), Id(2)), act_tag(REMOVE, Id(1), Id(3)));
        assert_ne!(act_tag(REMOVE, Id(1), Id(2)), act_tag(CANCEL, Id(1), Id(2)));
    }

    #[test]
    fn an_invite_is_pending_until_accepted_or_removed() {
        let of = |accepted: Value, removed: Value| invite(&json!({ "id": "1", "primary_user": "2", "subscription": "3", "accepted_at": accepted, "removed_at": removed })).unwrap().status;
        assert_eq!(of(Value::Null, Value::Null), Status::Pending);
        assert_eq!(of(json!("x"), Value::Null), Status::Accepted);
        assert_eq!(of(json!("x"), json!("y")), Status::Removed);
        assert!(invite(&json!({})).is_none());
    }

    #[test]
    fn seats_count_members_and_open_invites() {
        let user = |kind: u8, accepted: Value| json!({ "user": { "id": "1" }, "member_type": kind, "accepted_at": accepted });
        let m = Members::of(&json!([user(1, Value::Null), user(2, json!("x")), user(2, Value::Null), user(2, Value::Null)]));
        assert!(m.primary.is_some());
        assert_eq!((m.members.len(), m.invited.len(), m.free()), (1, 2, 2));
        assert!(may_invite(1, 2) && may_invite(3, 1));
        assert!(!may_invite(1, 0) && !may_invite(2, 2) && !may_invite(8, 2));
    }

    #[test]
    fn answers_keep_discords_words_and_codes() {
        assert_eq!(answer(Ok(json!({ "status": 200, "body": { "a": 1 } }))), Ok(json!({ "a": 1 })));
        let (status, body) = answer(Ok(json!({ "status": 400, "body": { "code": 100_132, "message": "Too soon" } }))).unwrap_err();
        assert_eq!((status, said(&body)), (400, "Too soon".to_string()));
        assert_eq!(refusal(100_132).0, "Can’t join {premiumGroupProductName}");
        assert_eq!(refusal(100_130).0, "Can’t join {premiumGroupProductName} yet");
    }

    #[test]
    fn requests_are_the_web_clients() {
        assert_eq!(invite_path(Id(5), Id(7)), "/users/@me/billing/subscriptions/5/members/7/invite");
        assert_eq!(member_path(Id(5), Id(7)), "/users/@me/billing/subscriptions/5/members/7");
        assert_eq!(eligible_path(Id(5), 0, "a b"), "/users/@me/billing/subscriptions/5/eligible-users?index=0&limit=10&search_query=a%20b&include_ineligible=true");
    }

    #[test]
    fn invite_results_say_who_was_left_out() {
        let picked = vec![(Id(1), "a".to_string()), (Id(2), "b".to_string())];
        assert_eq!(invite_results(&picked, Some(&json!({ "invited_users": ["2"], "ineligible_users": ["1"] }))), vec![("a".to_string(), false), ("b".to_string(), true)]);
        assert!(invite_results(&picked, None).iter().all(|r| !r.1));
        let (people, next) = candidates(&json!({ "users": [{ "id": "1" }], "ineligible_users": [{ "id": "2" }], "next_index": 10 }));
        assert_eq!((people.iter().map(|c| c.eligible).collect::<Vec<_>>(), next), (vec![true, false], Some(10)));
    }

    #[test]
    fn cards_say_who() {
        let (title, text) = card_words(false, Status::Pending, "Ferris");
        assert_eq!(title, "Nitro is now yours");
        assert_eq!(text, "Join Ferris’s Nitro Squad plan, and enjoy Nitro Squad perks at no cost to you.");
        assert_eq!(card_words(true, Status::Accepted, "Ferris").1, "Ferris has joined your squad!");
    }

    #[test]
    fn only_the_plans_own_item_makes_a_group_subscription() {
        assert!(is_group(&json!({ "items": [{ "plan_id": PLAN }] })));
        assert!(!is_group(&json!({ "items": [{ "plan_id": "511651880837840896" }] })));
    }
}
