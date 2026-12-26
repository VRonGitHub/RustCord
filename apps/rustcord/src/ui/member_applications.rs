//! Member Applications: for servers that let people in by hand, the people who
//! applied, what they answered, and Approve, Reject and Interview for
//! whoever may kick members. The applicant's own side is `applications.rs`.

use super::button::{Alert, Button, Size};
use super::{a11y, paint_avatar};
use crate::app::RustCord;
use crate::dates::Format;
use crate::i18n::{tr, trf};
use crate::style::{icon, icon_font, medium, Theme};
use chrono::{DateTime, Local, Utc};
use discord::model::{Id, User};
use eframe::egui::{self, pos2, vec2, Align2, CentralPanel, Color32, CursorIcon, FontId, Frame, Label, Margin, Order, Rect, RichText, Sense, SidePanel, Stroke, TextEdit, TopBottomPanel, Ui};
use reqwest::Method;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::time::{Duration, Instant};

const PAGE: usize = 100;
/// The web client counts the pending ones again after ten minutes at the soonest.
const COUNTED_FOR: Duration = Duration::from_secs(600);
/// Discord's "this person can't join" (they are in too many servers, say).
const INELIGIBLE: u64 = 150_023;
const REASON_LONGEST: usize = 160;
const GREEN: Color32 = Color32::from_rgb(0x23, 0xa5, 0x5a);
const PANEL: f32 = 400.0;
const LIST: &str = "applications:list:";
const ACT: &str = "applications:act:";
const OF_USER: &str = "applications:user:";
const INTERVIEW: &str = "applications:interview:";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(super) enum Status {
    #[default]
    Submitted,
    Rejected,
    Approved,
}

impl Status {
    fn name(self) -> &'static str {
        match self {
            Status::Submitted => "SUBMITTED",
            Status::Rejected => "REJECTED",
            Status::Approved => "APPROVED",
        }
    }

    fn of(name: &str) -> Option<Status> {
        [Status::Submitted, Status::Rejected, Status::Approved].into_iter().find(|s| s.name() == name)
    }
}

/// One question of the form with what they answered.
#[derive(Clone, Debug, PartialEq)]
enum Answer {
    Rules(Vec<String>),
    Text(String),
}

#[derive(Clone, Debug)]
struct Application {
    id: Id,
    user: User,
    status: Status,
    created: DateTime<Utc>,
    reason: Option<String>,
    /// When it was decided, as the snowflake Discord sends and pages by.
    decided: Option<Id>,
    decided_by: Option<String>,
    interview: Option<Id>,
    answers: Vec<(String, Answer)>,
}

impl Application {
    fn parse(v: &Value) -> Option<Application> {
        let user = User::deserialize(&v["user"]).ok().filter(|u| u.id.0 != 0)?;
        let by = &v["actioned_by_user"];
        let id = Id::from_value(&v["join_request_id"]).or_else(|| Id::from_value(&v["id"]))?;
        Some(Application {
            id,
            user,
            status: Status::of(v["application_status"].as_str()?)?,
            created: v["created_at"].as_str().and_then(|s| DateTime::parse_from_rfc3339(s).ok()).map(|t| t.to_utc()).or_else(|| time_of(id))?,
            reason: v["rejection_reason"].as_str().filter(|r| !r.is_empty()).map(String::from),
            decided: Id::from_value(&v["actioned_at"]),
            decided_by: by["global_name"].as_str().or(by["username"].as_str()).map(String::from),
            interview: Id::from_value(&v["interview_channel_id"]),
            answers: v["form_responses"].as_array().into_iter().flatten().filter_map(answer).collect(),
        })
    }

    /// Where a list is ordered and paged by: when they applied, or were decided on.
    fn key(&self) -> Id {
        if self.status == Status::Submitted { self.id } else { self.decided.unwrap_or(self.id) }
    }
}

fn time_of(id: Id) -> Option<DateTime<Utc>> {
    DateTime::from_timestamp_millis(id.timestamp_ms() as i64)
}

fn answer(v: &Value) -> Option<(String, Answer)> {
    let list = |k: &str| -> Vec<String> { v[k].as_array().into_iter().flatten().filter_map(Value::as_str).map(String::from).collect() };
    let label = v["label"].as_str().unwrap_or_default().to_owned();
    Some(match v["field_type"].as_str()? {
        "TERMS" => (label, Answer::Rules(list("values"))),
        "TEXT_INPUT" | "PARAGRAPH" => (label, Answer::Text(v["response"].as_str().unwrap_or_default().to_owned())),
        "MULTIPLE_CHOICE" => (label, Answer::Text(v["response"].as_u64().and_then(|i| list("choices").get(i as usize).cloned()).unwrap_or_default())),
        _ => return None,
    })
}

/// The applications of one kind, as far as they were loaded.
#[derive(Default)]
struct Listing {
    rows: Vec<Application>,
    asked: bool,
    complete: bool,
    error: Option<String>,
}

#[derive(Default)]
struct Server {
    /// How many wait, and when Discord said so.
    pending: u64,
    counted: Option<Instant>,
    lists: HashMap<Status, Listing>,
    oldest_first: bool,
    /// Goes up with each change of order: a page asked for before it isn't for these lists.
    turn: u32,
}

#[derive(Default)]
pub struct Reviews {
    servers: HashMap<Id, Server>,
    /// The list shown in place of all members.
    tab: Option<Status>,
    selected: Option<Id>,
    /// Being decided on, and in which server.
    busy: HashMap<Id, Id>,
    /// Reject: the server, whom, and the reason being typed.
    rejecting: Option<(Id, Id, String)>,
    /// A person's other applications to a server, by that server and their id.
    others: HashMap<(Id, Id), Vec<Application>>,
}

impl Reviews {
    /// An application as it is now, wherever it is kept: the panel shows it from any of them.
    fn put(&mut self, guild: Id, id: Id, now: Option<Application>) {
        for (_, list) in self.others.iter_mut().filter(|((g, _), _)| *g == guild) {
            match (list.iter().position(|a| a.id == id), &now) {
                (Some(i), Some(a)) => list[i] = a.clone(),
                (Some(i), None) => drop(list.remove(i)),
                (None, _) => {}
            }
        }
        if let Some(s) = self.servers.get_mut(&guild) {
            s.put(id, now);
        }
    }
}

impl Server {
    /// An application as it is now (None: it is gone), from Discord's answer
    /// or the gateway.
    fn put(&mut self, id: Id, now: Option<Application>) {
        let was = self.lists.values_mut().find_map(|l| Some(l.rows.remove(l.rows.iter().position(|a| a.id == id)?).status));
        let is = now.as_ref().map(|a| a.status);
        if self.counted.is_some() && was != is {
            self.pending += u64::from(is == Some(Status::Submitted));
            self.pending = self.pending.saturating_sub((was == Some(Status::Submitted)).into());
        }
        let Some(a) = now else { return };
        let oldest_first = self.oldest_first;
        let list = self.lists.entry(a.status).or_default();
        if !list.asked {
            return;
        }
        let at = list.rows.partition_point(|b| if oldest_first { b.key() < a.key() } else { b.key() > a.key() });
        // (Past the last one loaded, it comes with its page.)
        if at < list.rows.len() || list.complete || !oldest_first && at == 0 {
            list.rows.insert(at, a);
        }
    }
}

/// The page of `status` after the rows there are, as the web client asks for it.
fn page(guild: Id, status: Status, oldest_first: bool, rows: &[Application], now_ms: u64) -> String {
    let (word, from) = match (oldest_first, rows.last()) {
        (false, None) => ("before", Id::from_timestamp_ms(now_ms)),
        (true, None) => ("after", guild),
        (false, Some(a)) => ("before", a.key()),
        (true, Some(a)) => ("after", a.key()),
    };
    format!("/guilds/{guild}/requests?status={}&limit={PAGE}&{word}={from}", status.name())
}

fn decision(status: Status, reason: &str) -> Value {
    let mut body = json!({ "action": status.name() });
    if status == Status::Rejected && !reason.trim().is_empty() {
        body["rejection_reason"] = json!(reason);
    }
    body
}

/// What was pressed on the page.
enum Act {
    Tab(Option<Status>),
    Order,
    Select(Option<Id>),
    Profile(User),
    Approve(Id),
    Reject(Id),
    Interview(Id),
    More,
}

fn page_tag(guild: Id, status: Status, turn: u32) -> String {
    format!("{LIST}{guild}:{}:{turn}", status.name())
}

impl RustCord {
    /// You decide who joins this server.
    pub(super) fn reviews_applications(&self, guild: Id) -> bool {
        let by_hand = |g: &crate::store::GuildState| ["MEMBER_VERIFICATION_GATE_ENABLED", "MEMBER_VERIFICATION_MANUAL_APPROVAL"].iter().all(|f| g.guild.has_feature(f));
        self.store.guilds.get(&guild).is_some_and(by_hand) && self.store.has_perm(guild, super::guild_pages::KICK_MEMBERS)
    }

    /// How many applications wait, for the badge on "Members"; asked for when
    /// the server is opened.
    pub(super) fn applications_waiting(&mut self, guild: Id) -> u64 {
        if !self.reviews_applications(guild) {
            return 0;
        }
        self.applications_answers(guild);
        let s = self.reviews.servers.entry(guild).or_default();
        let tag = format!("{LIST}{guild}:count");
        if s.counted.is_none_or(|at| at.elapsed() > COUNTED_FOR) && !self.api_pending.contains(&tag) && !self.api_results.contains_key(&tag) {
            let path = format!("/guilds/{guild}/requests?status=SUBMITTED&limit={PAGE}");
            self.api(&tag, Method::GET, path, None);
        }
        self.reviews.servers.get(&guild).map_or(0, |s| s.pending)
    }

    fn applications_answers(&mut self, guild: Id) {
        let tag = format!("{LIST}{guild}:count");
        if let Some(result) = self.api_take(&tag) {
            let s = self.reviews.servers.entry(guild).or_default();
            s.counted = Some(Instant::now());
            match result {
                Ok(v) => {
                    s.pending = v["total"].as_u64().unwrap_or(0);
                    if !s.oldest_first {
                        let rows: Vec<Application> = v["guild_join_requests"].as_array().into_iter().flatten().filter_map(Application::parse).collect();
                        s.lists.insert(Status::Submitted, Listing { complete: rows.len() < PAGE, rows, asked: true, error: None });
                    }
                }
                Err(e) => log::warn!("applications of {guild}: {e}"),
            }
        }
        for status in [Status::Submitted, Status::Rejected, Status::Approved] {
            let turn = self.reviews.servers.get(&guild).map_or(0, |s| s.turn);
            let Some(result) = self.api_take(&page_tag(guild, status, turn)) else { continue };
            let s = self.reviews.servers.entry(guild).or_default();
            let list = s.lists.entry(status).or_default();
            match result {
                Ok(v) => {
                    let all = v["guild_join_requests"].as_array().map(Vec::as_slice).unwrap_or_default();
                    list.complete = all.len() < PAGE;
                    for a in all.iter().filter_map(Application::parse) {
                        if !list.rows.iter().any(|b| b.id == a.id) {
                            list.rows.push(a);
                        }
                    }
                    if status == Status::Submitted {
                        (s.pending, s.counted) = (v["total"].as_u64().unwrap_or(s.pending), Some(Instant::now()));
                    }
                }
                Err(e) => list.error = Some(e),
            }
        }
    }

    /// GUILD_JOIN_REQUEST_CREATE / _UPDATE of someone else (`None`: _DELETE).
    pub(crate) fn application_changed(&mut self, guild: Id, id: Option<Id>, v: Option<&Value>) {
        let now = v.and_then(Application::parse).filter(|a| self.store.me_id() != Some(a.user.id));
        if let Some(id) = now.as_ref().map(|a| a.id).or(id.filter(|_| v.is_none())) {
            self.reviews.put(guild, id, now);
        }
    }

    fn application(&self, guild: Id, id: Id) -> Option<&Application> {
        self.reviews.servers.get(&guild)?.lists.values().flat_map(|l| &l.rows).chain(self.reviews.others.iter().filter(|((g, _), _)| *g == guild).flat_map(|(_, l)| l)).find(|a| a.id == id)
    }

    fn applications_more(&mut self, guild: Id, status: Status) {
        let s = self.reviews.servers.entry(guild).or_default();
        let (oldest_first, tag) = (s.oldest_first, page_tag(guild, status, s.turn));
        let list = s.lists.entry(status).or_default();
        if list.complete || list.error.is_some() || self.api_pending.contains(&tag) {
            return;
        }
        list.asked = true;
        let path = page(guild, status, oldest_first, &list.rows, Utc::now().timestamp_millis() as u64);
        self.api(&tag, Method::GET, path, None);
    }

    fn decide(&mut self, guild: Id, id: Id, status: Status, reason: &str) {
        if self.reviews.busy.insert(id, guild).is_none() {
            self.api_raw(&format!("{ACT}{id}"), Method::PATCH, format!("/guilds/{guild}/requests/{id}"), Some(decision(status, reason)));
        }
    }

    /// Discord's answers to Approve, Reject and Interview, also when you have left the page.
    pub(crate) fn reviews_tick(&mut self) {
        if self.reviews.busy.is_empty() {
            return;
        }
        for (id, guild) in self.reviews.busy.clone() {
            if let Some(result) = self.api_take(&format!("{ACT}{id}")) {
                self.reviews.busy.remove(&id);
                match result {
                    Ok(v) if v["status"].as_u64().is_some_and(|s| (200..300).contains(&s)) => {
                        // (The answer may leave out who applied.)
                        let mut a = v["body"].clone();
                        if let Some(old) = self.application(guild, id).cloned() {
                            if a["user"].is_null() {
                                a["user"] = json!({ "id": old.user.id, "username": old.user.username, "global_name": old.user.global_name, "avatar": old.user.avatar });
                            }
                        }
                        self.application_changed(guild, Some(id), Some(&a));
                    }
                    Ok(v) if v["body"]["code"].as_u64() == Some(INELIGIBLE) => self.toast(tr("The user is not eligible to join this server."), true),
                    Ok(v) => self.toast(v["body"]["message"].as_str().unwrap_or(tr("Oops, something went wrong...")).to_owned(), true),
                    Err(e) => self.toast(e, true),
                }
            }
            if let Some(result) = self.api_take(&format!("{INTERVIEW}{id}")) {
                self.reviews.busy.remove(&id);
                match result {
                    Ok(v) => {
                        self.store.upsert_channel(&v);
                        if let Some(c) = Id::from_value(&v["id"]).filter(|_| self.current_guild == Some(guild)) {
                            self.current_guild = None;
                            self.select_channel(Some(c));
                        }
                    }
                    Err(e) => self.toast(e, true),
                }
            }
        }
    }

    /// The other applications of the person shown.
    fn applications_of_selected(&mut self, guild: Id) {
        let user = self.reviews.selected.and_then(|id| self.application(guild, id)).map(|a| a.user.id);
        if let Some(user) = user.filter(|u| !self.reviews.others.contains_key(&(guild, *u))) {
            let tag = format!("{OF_USER}{guild}:{user}");
            match self.api_take(&tag) {
                Some(Ok(v)) => drop(self.reviews.others.insert((guild, user), v.as_array().into_iter().flatten().filter_map(Application::parse).collect())),
                Some(Err(e)) => {
                    log::warn!("applications of a person: {e}");
                    self.reviews.others.insert((guild, user), Vec::new());
                }
                None if !self.api_pending.contains(&tag) => self.api(&tag, Method::GET, format!("/guilds/{guild}/requests/users/{user}"), None),
                None => {}
            }
        }
    }

    /// The tabs over the Members page, and the list of the one picked. True:
    /// it has the page (else all members are shown).
    pub(super) fn applications_page(&mut self, ui: &mut Ui, guild: Id) -> bool {
        if !self.reviews_applications(guild) {
            return false;
        }
        let t = self.theme.clone();
        let waiting = self.applications_waiting(guild);
        self.applications_of_selected(guild);
        let mut act = None;
        let tab = self.reviews.tab;
        TopBottomPanel::top("applications_tabs").exact_height(49.0).show_separator_line(false).frame(Frame::none().fill(t.page(t.bg_primary)).inner_margin(Margin::symmetric(16.0, 8.0))).show_inside(ui, |ui| {
            let line = ui.max_rect();
            ui.painter().hline(line.x_range(), line.bottom() + 7.5, Stroke::new(1.0_f32, t.border_subtle));
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let pending = if waiting > 0 { trf("Pending ({count})", &[("count", &waiting)]) } else { tr("Pending").to_owned() };
                for (which, label) in [(None, tr("All Members").to_owned()), (Some(Status::Submitted), pending), (Some(Status::Rejected), tr("Rejected").to_owned()), (Some(Status::Approved), tr("Approved").to_owned())] {
                    let on = tab == which;
                    let g = ui.painter().layout_no_wrap(label.clone(), medium(15.0), if on { t.header_primary } else { t.interactive_normal });
                    let (r, resp) = ui.allocate_exact_size(vec2(g.size().x + 24.0, 32.0), Sense::click());
                    a11y(&resp, egui::WidgetType::SelectableLabel, &label);
                    if on || resp.hovered() {
                        ui.painter().rect_filled(r, 8.0, if on { t.bg_selected } else { t.bg_hover });
                    }
                    ui.painter().galley(r.center() - g.size() / 2.0, g, t.header_primary);
                    if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() && !on {
                        act = Some(Act::Tab(which));
                    }
                }
            });
        });
        if let Some(status) = tab {
            if self.reviews.servers.get(&guild).and_then(|s| s.lists.get(&status)).is_none_or(|l| !l.asked) {
                self.applications_more(guild, status);
            }
            let picked = self.reviews.selected.and_then(|id| self.application(guild, id)).cloned();
            if let Some(a) = &picked {
                SidePanel::right("application").exact_width(PANEL.min(ui.available_width() * 0.6)).resizable(false).show_separator_line(false).frame(Frame::none().fill(t.page(t.bg_primary)).inner_margin(Margin::same(16.0))).show_inside(ui, |ui| {
                    ui.painter().vline(ui.max_rect().left() - 15.5, ui.max_rect().y_range().expand(16.0), Stroke::new(1.0_f32, t.border_subtle));
                    act = self.application_ui(ui, &t, guild, a).or(act.take());
                });
            }
            CentralPanel::default().frame(Frame::none().fill(t.page(t.bg_primary)).inner_margin(Margin::same(16.0))).show_inside(ui, |ui| {
                act = self.applications_table(ui, &t, guild, status, picked.map(|a| a.id)).or(act.take());
            });
        }
        self.reject_dialog(ui.ctx(), &t, guild);
        match act {
            Some(Act::Tab(tab)) => (self.reviews.tab, self.reviews.selected) = (tab, None),
            Some(Act::Order) => {
                let s = self.reviews.servers.entry(guild).or_default();
                (s.oldest_first, s.turn) = (!s.oldest_first, s.turn + 1);
                s.lists.clear();
            }
            Some(Act::Select(id)) => self.reviews.selected = id,
            Some(Act::Profile(user)) => self.open_full_profile(user, Some(guild)),
            Some(Act::Approve(id)) => self.decide(guild, id, Status::Approved, ""),
            Some(Act::Reject(id)) => self.reviews.rejecting = Some((guild, id, String::new())),
            Some(Act::Interview(id)) => match self.application(guild, id).and_then(|a| a.interview).filter(|c| self.store.channels.contains_key(c)) {
                Some(c) => {
                    self.current_guild = None;
                    self.select_channel(Some(c));
                }
                None => {
                    if self.reviews.busy.insert(id, guild).is_none() {
                        self.api(&format!("{INTERVIEW}{id}"), Method::POST, format!("/join-requests/{id}/interview"), None);
                    }
                }
            },
            Some(Act::More) => {
                if let Some(status) = tab {
                    if let Some(l) = self.reviews.servers.get_mut(&guild).and_then(|s| s.lists.get_mut(&status)) {
                        l.error = None;
                    }
                    self.applications_more(guild, status);
                }
            }
            None => {}
        }
        tab.is_some()
    }

    fn reject_dialog(&mut self, ctx: &egui::Context, t: &Theme, guild: Id) {
        let Some((_, id, mut reason)) = self.reviews.rejecting.take().filter(|(of, ..)| *of == guild) else { return };
        let answer = Alert::new("application_reject", tr("Provide a denial reason to the user (OPTIONAL)"), Button::critical("Reject")).order(Order::Tooltip).show(ctx, t, |ui| {
            ui.add(TextEdit::multiline(&mut reason).desired_rows(3).desired_width(f32::INFINITY).char_limit(REASON_LONGEST).margin(Margin::same(10.0)));
            ui.label(RichText::new(format!("{}/{REASON_LONGEST}", reason.chars().count())).size(12.0).color(t.text_muted));
        });
        if answer.confirm {
            self.decide(guild, id, Status::Rejected, &reason);
        } else if !answer.cancel {
            self.reviews.rejecting = Some((guild, id, reason));
        }
    }

    fn applications_table(&self, ui: &mut Ui, t: &Theme, guild: Id, status: Status, picked: Option<Id>) -> Option<Act> {
        let mut act = None;
        let server = self.reviews.servers.get(&guild)?;
        let list = server.lists.get(&status);
        let busy = self.api_pending.contains(&page_tag(guild, status, server.turn));
        let when_x = |r: Rect| r.left() + (r.width() * 0.6).max(200.0);
        // Name | Applied (or Reviewed), whose arrow turns the order.
        let (head, _) = ui.allocate_exact_size(vec2(ui.available_width(), 36.0), Sense::hover());
        ui.painter().text(pos2(head.left() + 12.0, head.center().y), Align2::LEFT_CENTER, tr("Name"), medium(14.0), t.interactive_normal);
        let label = tr(if status == Status::Submitted { "Applied" } else { "Reviewed" });
        let said = ui.painter().text(pos2(when_x(head), head.center().y), Align2::LEFT_CENTER, label, medium(14.0), t.interactive_normal);
        ui.painter().text(pos2(said.right() + 14.0, head.center().y), Align2::CENTER_CENTER, if server.oldest_first { "\u{E70E}" } else { icon::CHEVRON_DOWN }, icon_font(12.0), t.interactive_normal);
        let order = ui.interact(said.expand2(vec2(24.0, 8.0)), egui::Id::new("applications_order"), Sense::click());
        a11y(&order, egui::WidgetType::Button, label);
        if order.on_hover_cursor(CursorIcon::PointingHand).clicked() {
            act = Some(Act::Order);
        }
        ui.painter().hline(head.x_range(), head.bottom() - 0.5, Stroke::new(1.0_f32, t.border_subtle));
        let rows = list.map(|l| l.rows.as_slice()).unwrap_or_default();
        if rows.is_empty() {
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 180.0), Sense::hover());
            if let Some(e) = list.and_then(|l| l.error.as_ref()) {
                ui.painter().text(r.center(), Align2::CENTER_CENTER, e, FontId::proportional(14.0), t.danger);
            } else if busy || list.is_none_or(|l| !l.complete) {
                ui.put(Rect::from_center_size(r.center(), vec2(28.0, 28.0)), egui::Spinner::new().size(28.0).color(t.text_muted));
            } else {
                let (title, sub) = match status {
                    Status::Submitted => ("There are no pending applications.", "You'll be able to manage new member applications here."),
                    Status::Rejected => ("There are no rejected applications.", "You'll be able to view rejected applications here."),
                    Status::Approved => ("There are no approved applications.", "You'll be able to view approved member applications here."),
                };
                ui.painter().text(r.center() - vec2(0.0, 34.0), Align2::CENTER_CENTER, icon::CHECK, icon_font(24.0), t.text_muted);
                ui.painter().text(r.center(), Align2::CENTER_CENTER, tr(title), medium(16.0), t.header_primary);
                ui.painter().text(r.center() + vec2(0.0, 22.0), Align2::CENTER_CENTER, tr(sub), FontId::proportional(14.0), t.text_muted);
            }
            return act;
        }
        super::scroll::vertical().id_salt(("applications", status)).auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for a in rows {
                let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 56.0), Sense::click());
                if !ui.is_rect_visible(r) {
                    continue;
                }
                let name = crate::streamer::name(&a.user);
                a11y(&resp, egui::WidgetType::Button, &name);
                if resp.hovered() || picked == Some(a.id) {
                    ui.painter().rect_filled(r, 8.0, if picked == Some(a.id) { t.bg_selected } else { t.bg_hover });
                }
                paint_avatar(ui, Rect::from_center_size(pos2(r.left() + 30.0, r.center().y), vec2(36.0, 36.0)), Some(super::avatar_uri(&a.user, 64, false)), &name);
                let p = ui.painter().with_clip_rect(r.with_max_x(when_x(r) - 8.0));
                p.text(pos2(r.left() + 60.0, r.center().y - 9.0), Align2::LEFT_CENTER, &name, medium(15.0), t.header_primary);
                p.text(pos2(r.left() + 60.0, r.center().y + 10.0), Align2::LEFT_CENTER, crate::streamer::username(&a.user), FontId::proportional(13.0), t.text_muted);
                let when = if status == Status::Submitted { Some(a.created) } else { a.decided.and_then(time_of) };
                let when = when.map(|w| crate::dates::format(&w.with_timezone(&Local), Format::ShortMonthDateTime)).unwrap_or_default();
                ui.painter().with_clip_rect(r).text(pos2(when_x(r), r.center().y), Align2::LEFT_CENTER, when, FontId::proportional(14.0), t.text_normal);
                if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                    act = Some(Act::Select(Some(a.id)));
                }
            }
            let list = list.filter(|l| !l.complete);
            if let Some(l) = list {
                let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 48.0), Sense::hover());
                match &l.error {
                    Some(_) => {
                        let at = Rect::from_center_size(r.center(), vec2(120.0, Size::Sm.height()));
                        if Button::secondary("Retry").size(Size::Sm).show_at(ui, t, at, egui::Id::new("applications_retry")).clicked() {
                            act = Some(Act::More);
                        }
                    }
                    // The next page, once this end of the list comes into view.
                    None if ui.is_rect_visible(r) => {
                        ui.put(Rect::from_center_size(r.center(), vec2(20.0, 20.0)), egui::Spinner::new().size(20.0).color(t.text_muted));
                        if !busy {
                            act = act.take().or(Some(Act::More));
                        }
                    }
                    None => {}
                }
            }
        });
        act
    }

    /// One application: who, what to do with it, their answers, their account.
    fn application_ui(&self, ui: &mut Ui, t: &Theme, guild: Id, a: &Application) -> Option<Act> {
        let mut act = None;
        let name = crate::streamer::name(&a.user);
        let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width() - 40.0, 48.0), Sense::click());
        paint_avatar(ui, Rect::from_min_size(r.min, vec2(48.0, 48.0)), Some(super::avatar_uri(&a.user, 96, false)), &name);
        let p = ui.painter_at(r);
        p.text(pos2(r.left() + 60.0, r.center().y - 10.0), Align2::LEFT_CENTER, &name, medium(18.0), t.header_primary);
        p.text(pos2(r.left() + 60.0, r.center().y + 12.0), Align2::LEFT_CENTER, crate::streamer::username(&a.user), FontId::proportional(14.0), t.text_normal);
        a11y(&resp, egui::WidgetType::Button, &name);
        if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
            act = Some(Act::Profile(a.user.clone()));
        }
        if super::guild_pages::close_button(ui, t, pos2(r.right() + 24.0, r.top() + 16.0), "application") {
            act = Some(Act::Select(None));
        }
        ui.add_space(16.0);
        let busy = self.reviews.busy.contains_key(&a.id);
        let open = a.interview.is_some_and(|c| self.store.channels.contains_key(&c));
        match a.status {
            Status::Submitted => {
                if a.interview.is_some() {
                    ui.label(RichText::new(tr("Interview in Progress")).font(medium(16.0)).color(t.header_primary));
                    ui.add_space(8.0);
                }
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    if Button::primary("Approve").size(Size::Sm).enabled(!busy).show(ui, t).clicked() {
                        act = Some(Act::Approve(a.id));
                    }
                    if Button::critical("Reject").size(Size::Sm).enabled(!busy).show(ui, t).clicked() {
                        act = Some(Act::Reject(a.id));
                    }
                    if Button::secondary(if a.interview.is_some() { "Join Interview" } else { "Interview" }).size(Size::Sm).enabled(!busy).show(ui, t).clicked() {
                        act = Some(Act::Interview(a.id));
                    }
                });
            }
            Status::Rejected | Status::Approved => {
                let (title, color) = if a.status == Status::Approved { ("Approved", GREEN) } else { ("Rejected", t.danger) };
                ui.label(RichText::new(tr(title)).font(medium(16.0)).color(color));
                if let (Some(by), Some(at)) = (&a.decided_by, a.decided.and_then(time_of)) {
                    let line = format!("{} · {}", trf("By {username}", &[("username", by)]), crate::dates::format(&at.with_timezone(&Local), Format::LongDate));
                    ui.label(RichText::new(line).size(14.0).color(t.text_muted));
                }
                if let Some(why) = &a.reason {
                    ui.add(Label::new(RichText::new(trf("Reason: {rejectionReason}", &[("rejectionReason", why)])).size(14.0).color(t.text_muted)).wrap());
                }
                if open {
                    ui.add_space(8.0);
                    if Button::secondary("Open Interview").size(Size::Sm).show(ui, t).clicked() {
                        act = Some(Act::Interview(a.id));
                    }
                }
            }
        }
        ui.add_space(16.0);
        super::scroll::vertical().id_salt(("application", a.id)).auto_shrink([false, false]).show(ui, |ui| {
            for (question, said) in &a.answers {
                match said {
                    Answer::Rules(rules) => {
                        let label = if question.is_empty() { tr("Server Rules") } else { question.as_str() };
                        ui.collapsing(RichText::new(label).font(medium(15.0)).color(t.header_primary), |ui| {
                            for (i, rule) in rules.iter().enumerate() {
                                ui.add(Label::new(RichText::new(format!("{}. {rule}", i + 1)).size(14.0).color(t.text_normal)).wrap());
                            }
                        });
                    }
                    Answer::Text(text) => {
                        ui.add(Label::new(RichText::new(question).font(medium(15.0)).color(t.header_primary)).wrap());
                        ui.add_space(4.0);
                        Frame::none().fill(t.bg_secondary).rounding(8.0).inner_margin(Margin::same(10.0)).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            let text = if text.is_empty() { RichText::new("—").color(t.text_muted) } else { RichText::new(text).color(t.text_normal) };
                            ui.add(Label::new(text.size(14.0)).wrap().selectable(true));
                        });
                    }
                }
                ui.add_space(14.0);
            }
            ui.label(RichText::new(tr("Account")).font(medium(14.0)).color(t.text_muted));
            for (label, at) in [("Discord Join Date", time_of(a.user.id)), ("Application Date", Some(a.created))] {
                let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::hover());
                ui.painter().text(pos2(r.left(), r.center().y), Align2::LEFT_CENTER, tr(label), FontId::proportional(14.0), t.text_normal);
                let at = at.map(|at| crate::dates::format(&at.with_timezone(&Local), Format::LongDate)).unwrap_or_default();
                ui.painter().text(pos2(r.right() - 4.0, r.center().y), Align2::RIGHT_CENTER, at, FontId::proportional(14.0), t.text_normal);
            }
            let others: Vec<&Application> = self.reviews.others.get(&(guild, a.user.id)).into_iter().flatten().filter(|o| o.id != a.id && self.application(guild, o.id).is_some()).collect();
            if !others.is_empty() {
                ui.add_space(14.0);
                ui.label(RichText::new(tr("Other Applications")).font(medium(14.0)).color(t.text_muted));
                for o in others {
                    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::click());
                    if resp.hovered() {
                        ui.painter().rect_filled(r, 6.0, t.bg_hover);
                    }
                    let when = crate::dates::format(&o.created.with_timezone(&Local), Format::LongDate);
                    ui.painter().text(pos2(r.left() + 6.0, r.center().y), Align2::LEFT_CENTER, &when, FontId::proportional(14.0), t.text_normal);
                    let (word, color) = match o.status {
                        Status::Submitted => ("Pending", t.text_muted),
                        Status::Rejected => ("Rejected", t.danger),
                        Status::Approved => ("Approved", GREEN),
                    };
                    ui.painter().text(pos2(r.right() - 6.0, r.center().y), Align2::RIGHT_CENTER, tr(word), FontId::proportional(13.0), color);
                    a11y(&resp, egui::WidgetType::Button, &when);
                    if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                        act = Some(Act::Select(Some(o.id)));
                    }
                }
            }
        });
        act
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(id: u64, status: &str, decided: Option<u64>) -> Value {
        json!({ "join_request_id": id.to_string(), "guild_id": "5", "user": { "id": (id + 1000).to_string(), "username": format!("u{id}") }, "application_status": status, "created_at": "2026-12-01T10:00:00+00:00",
            "actioned_at": decided.map(|d| d.to_string()), "actioned_by_user": { "username": "mod", "global_name": "Mod" }, "rejection_reason": "",
            "form_responses": [{ "field_type": "TERMS", "label": "Rules", "values": ["Be kind"], "response": true }, { "field_type": "MULTIPLE_CHOICE", "label": "Crab?", "choices": ["No", "Yes"], "response": 1 }, { "field_type": "PARAGRAPH", "label": "Why?" }] })
    }

    #[test]
    fn an_application_reads_as_discord_sends_it() {
        let a = Application::parse(&request(7, "REJECTED", Some(90))).unwrap();
        assert_eq!((a.id, a.user.id, a.status, a.key(), a.reason, a.decided_by.as_deref()), (Id(7), Id(1007), Status::Rejected, Id(90), None, Some("Mod")));
        assert_eq!(a.answers, [("Rules".into(), Answer::Rules(vec!["Be kind".into()])), ("Crab?".into(), Answer::Text("Yes".into())), ("Why?".into(), Answer::Text(String::new()))]);
        assert!(Application::parse(&json!({ "join_request_id": "7", "application_status": "SUBMITTED" })).is_none());
        assert!(Application::parse(&request(7, "STARTED", None)).is_none());
    }

    #[test]
    fn pages_go_on_as_the_web_client_asks_for_them() {
        let rows = [Application::parse(&request(7, "APPROVED", Some(90))).unwrap()];
        assert_eq!(page(Id(5), Status::Approved, false, &rows, 0), "/guilds/5/requests?status=APPROVED&limit=100&before=90");
        assert_eq!(page(Id(5), Status::Submitted, true, &[], 0), "/guilds/5/requests?status=SUBMITTED&limit=100&after=5");
        assert_eq!(page(Id(5), Status::Submitted, false, &[], 1_420_070_400_001), "/guilds/5/requests?status=SUBMITTED&limit=100&before=4194304");
        assert_eq!(decision(Status::Approved, "x").to_string(), r#"{"action":"APPROVED"}"#);
        assert_eq!(decision(Status::Rejected, " ").to_string(), r#"{"action":"REJECTED"}"#);
        assert_eq!(decision(Status::Rejected, "Not a crab").to_string(), r#"{"action":"REJECTED","rejection_reason":"Not a crab"}"#);
    }

    #[test]
    fn the_count_and_lists_follow_the_gateway() {
        let mut s = Server { counted: Some(Instant::now()), pending: 1, ..Default::default() };
        let app = |id, status, decided| Application::parse(&request(id, status, decided));
        s.lists.insert(Status::Submitted, Listing { rows: vec![app(7, "SUBMITTED", None).unwrap()], asked: true, complete: true, error: None });
        // A new one comes first, newest first.
        s.put(Id(8), app(8, "SUBMITTED", None));
        assert_eq!((s.pending, s.lists[&Status::Submitted].rows.iter().map(|a| a.id.0).collect::<Vec<_>>()), (2, vec![8, 7]));
        s.lists.insert(Status::Approved, Listing { asked: true, complete: true, ..Default::default() });
        // Said twice, it counts once; decided, it moves; withdrawn, it goes.
        s.put(Id(8), app(8, "SUBMITTED", None));
        s.put(Id(7), app(7, "APPROVED", Some(90)));
        assert_eq!((s.pending, s.lists[&Status::Approved].rows[0].id), (1, Id(7)));
        s.put(Id(8), None);
        s.put(Id(8), None);
        assert_eq!((s.pending, s.lists[&Status::Submitted].rows.len()), (0, 0));
    }

    #[test]
    fn a_decision_shows_in_the_persons_own_list_too() {
        let app = |id, status, decided| Application::parse(&request(id, status, decided)).unwrap();
        let mut r = Reviews::default();
        for guild in [Id(5), Id(6)] {
            r.others.insert((guild, Id(1007)), vec![app(7, "SUBMITTED", None), app(3, "REJECTED", Some(4))]);
        }
        r.put(Id(5), Id(7), Some(app(7, "APPROVED", Some(90))));
        let kept = |r: &Reviews, guild| r.others[&(guild, Id(1007))].iter().map(|a| (a.id.0, a.status)).collect::<Vec<_>>();
        assert_eq!(kept(&r, Id(5)), [(7, Status::Approved), (3, Status::Rejected)]);
        assert_eq!(kept(&r, Id(6))[0], (7, Status::Submitted), "another server's");
        r.put(Id(5), Id(7), None);
        assert_eq!(kept(&r, Id(5)), [(3, Status::Rejected)]);
    }

    /// The first page is asked for from the last row there: one put in early would hide all before it.
    #[test]
    fn a_list_that_was_never_loaded_stays_empty() {
        let app = |id, decided| Application::parse(&request(id, "APPROVED", decided));
        for (oldest_first, asked) in [(true, false), (false, false), (true, true)] {
            let mut s = Server { oldest_first, ..Default::default() };
            s.lists.insert(Status::Approved, Listing { asked, ..Default::default() });
            s.put(Id(7), app(7, Some(90)));
            assert!(s.lists[&Status::Approved].rows.is_empty(), "{oldest_first} {asked}");
        }
    }
}
