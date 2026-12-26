//! Family Centre: your teen's or guardian's connections and the activity
//! Discord shares between them.

use std::collections::HashMap;
use std::rc::Rc;

use discord::model::{Id, User};
use eframe::egui::{self, Label, RichText, Ui};
use reqwest::Method;
use serde_json::{json, Value};

use super::age::Group;
use super::button::{Alert, Button, Size};
use super::guild_menu::dialog_over;
use super::settings::{money, subheading, toggle_row};
use super::paint_avatar;
use crate::app::RustCord;
use crate::i18n::{tr, trf};
use crate::style::Theme;

const LOAD: &str = "family:load";
const TEEN: &str = "family:teen";
const MORE: &str = "family:more";
const CODE: &str = "family:code";
const ACT: &str = "family:act";
const EMAIL: &str = "family:email";
const PREREQ: &str = "family:prereq";
const REQUEST: &str = "family:request";
const PATH: &str = "/family-center/@me";
const LINKS: &str = "/users/@me/linked-users";
const HELP_ADULT: &str = "https://support.discord.com/hc/articles/14155043715735";
const HELP_TEEN: &str = "https://support.discord.com/hc/articles/14155060633623";
/// Actions shown per list before "See more".
const FIRST: usize = 4;

/// `link_status`.
const PENDING: u64 = 1;
const ACTIVE: u64 = 2;

#[derive(Default, Clone, Copy, PartialEq)]
enum Tab {
    #[default]
    Activity,
    Family,
    Settings,
}

/// A connection, or a request for one.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Link {
    user: Id,
    status: u64,
    /// You sent the request.
    mine: bool,
}

pub(super) fn links(data: &Value, me: Option<Id>) -> Vec<Link> {
    let mut links: Vec<Link> = data["linked_users"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|l| Some(Link { user: Id::from_value(&l["user_id"])?, status: l["link_status"].as_u64()?, mine: Id::from_value(&l["requestor_id"]).is_some_and(|r| Some(r) == me) }))
        .collect();
    links.retain(|l| matches!(l.status, PENDING | ACTIVE));
    links
}

/// Whose side of the page this is: the parent's when Discord's answer says
/// you're an adult or a teen is linked to you (`link_type` 2), whatever your
/// own account's age check says.
fn side(data: Option<&Value>, account: Group) -> Group {
    let Some(data) = data else { return account };
    let teen_linked = data["linked_users"].as_array().into_iter().flatten().any(|l| l["link_status"].as_u64() == Some(ACTIVE) && l["link_type"].as_u64() == Some(2));
    match account {
        _ if teen_linked || data["age_group"] == "adult" => Group::Adult,
        Group::Adult if data["age_group"].is_string() => Group::Unconfirmed,
        other => other,
    }
}

/// Teens may have three guardians; adults may connect eight teens.
fn max_links(group: Group) -> usize {
    if group == Group::Adult { 8 } else { 3 }
}

/// The activity Discord keeps, in the order its page lists it: the type, its
/// count's name, and what it means for your teen and for you.
const KINDS: [(u64, &str, &str, &str); 8] = [
    (3, "Users messaged", "Users that your teen messaged one-on-one or in a group chat. Does not include servers.", "Users that you messaged one-on-one or in a group chat. Does not include servers."),
    (7, "Total purchases", "Purchases your teen made in the last 35 days, including Shop and subscriptions. Subscriptions appear in the week they're billed.", "Purchases you made in the last 35 days, including Shop and subscriptions. Subscriptions appear in the week they're billed."),
    (6, "In voice & video", "Minutes spent in calls across direct messages, group chats, and servers", "Minutes spent in calls across direct messages, group chats, and servers"),
    (5, "Users called", "Users that your teen had a voice or video call with one-on-one or in a group chat. Does not include servers.", "Users that you had a voice or video call with one-on-one or in a group chat. Does not include servers."),
    (1, "New friends", "New friends that your teen added or accepted", "New friends that you added or accepted"),
    (2, "New servers", "New servers your teen joined or created.", "New servers you joined or created. Guardians only see names of servers, but can't click or join them from here."),
    (4, "Active servers", "Servers where your teen joined a voice or video call or sent a message.", "Servers where you joined a voice or video call or sent a message. Guardians only see names of your active servers, but can't click or join them from here."),
    (8, "Gifts received", "All gifts received in the last month, including who sent them and how much they spent.", "All gifts received in the last month, including who sent them and how much they spent."),
];

fn total(log: &Value, kind: u64) -> u64 {
    log["totals"][kind.to_string().as_str()].as_u64().unwrap_or(0)
}

/// A kind's count as its tile shows it.
fn count_text(log: &Value, kind: u64) -> String {
    let n = total(log, kind);
    match kind {
        6 => match n / 60 {
            0 => format!("{}m", n % 60),
            h => format!("{h}h {}m", n % 60),
        },
        7 => match (log["total_spend"]["amount"].as_i64(), log["total_spend"]["currency"].as_str()) {
            (Some(amount), Some(currency)) => money(amount, currency),
            _ => n.to_string(),
        },
        _ => n.to_string(),
    }
}

fn actions(log: &Value, kind: u64) -> impl Iterator<Item = &Value> {
    log["actions"].as_array().into_iter().flatten().filter(move |a| a["display_type"].as_u64() == Some(kind))
}

/// "See more": the next actions, with whoever they name, joined to the log.
fn merge_more(log: &mut Value, more: &Value) {
    for (key, id) in [("actions", "event_id"), ("users", "id"), ("guilds", "id"), ("invoices", "id"), ("gifts", "entitlement_id")] {
        let Some(new) = more[key].as_array() else { continue };
        if !log[key].is_array() {
            log[key] = json!([]);
        }
        if let Some(old) = log[key].as_array_mut() {
            for item in new {
                if !old.iter().any(|o| o[id] == item[id]) {
                    old.push(item.clone());
                }
            }
        }
    }
}

/// The link a parent scans or opens to ask for a connection.
fn link_url(me: Id, code: &str) -> String {
    format!("https://discord.com/feature/family-center/my-family/{}/{code}", me.0)
}

/// When a link code runs out, in milliseconds.
fn expires(v: &Value) -> Option<i64> {
    v.as_i64().or_else(|| chrono::DateTime::parse_from_rfc3339(v.as_str()?).ok().map(|d| d.timestamp_millis()))
}

/// What the prerequisites of a teen's link allow.
#[derive(Debug, PartialEq)]
enum Prerequisite {
    Ready,
    Expired,
    Connected,
    TooYoung,
    ConfirmAge,
    Unknown,
}

fn prerequisite(v: &Value) -> Prerequisite {
    let has = |k: &str| v.get(k).is_some();
    if has("ready") {
        Prerequisite::Ready
    } else if has("invalid_link_code") {
        Prerequisite::Expired
    } else if has("already_connected") {
        Prerequisite::Connected
    } else if has("verified_teen_blocked") {
        Prerequisite::TooYoung
    } else if has("requires_adult_verification") {
        Prerequisite::ConfirmAge
    } else {
        Prerequisite::Unknown
    }
}

/// Something to confirm about a link.
#[derive(Clone, Copy, PartialEq)]
enum Change {
    Accept,
    Decline,
    Disconnect,
    Cancel,
}

impl Change {
    /// The request that makes it: PATCH sets a status, DELETE withdraws.
    fn request(self, user: Id) -> (Method, Value) {
        let id = user.0.to_string();
        match self {
            Self::Cancel => (Method::DELETE, json!({ "linked_user_id": id })),
            Self::Accept => (Method::PATCH, json!({ "linked_user_id": id, "link_status": ACTIVE })),
            Self::Disconnect => (Method::PATCH, json!({ "linked_user_id": id, "link_status": 3 })),
            Self::Decline => (Method::PATCH, json!({ "linked_user_id": id, "link_status": 4 })),
        }
    }
}

struct Ask {
    change: Change,
    user: Id,
    name: String,
    understood: bool,
}

/// A teen's link you opened, on its way to a connection request.
struct Request {
    teen: Id,
    code: String,
    sent: bool,
}

#[derive(Default)]
pub struct FamilyUi {
    /// Showing Family Centre's page instead of Account.
    pub(super) page: bool,
    /// Just opened: the page starts at its top, not where Account was.
    fresh: bool,
    tab: Tab,
    data: Option<Result<Rc<Value>, String>>,
    /// The people the answer names, read once for each answer.
    users: Option<(Rc<Value>, Rc<HashMap<Id, User>>)>,
    /// The link code's address and its QR code.
    qr: Option<(String, crate::qr::Code)>,
    shown: HashMap<u64, usize>,
    ask: Option<Ask>,
    request: Option<Request>,
    /// The teen last picked: other teens' answers don't count.
    teen: Option<Id>,
    /// When the link code was last renewed.
    code_at: Option<std::time::Instant>,
}

impl FamilyUi {
    pub(super) fn asking(&self) -> bool {
        self.ask.is_some() || self.request.is_some()
    }
}

/// A request about one teen: its answer counts for that teen only.
fn teen_tag(what: &str, teen: Id) -> String {
    format!("{what}:{teen}")
}

/// Whether to ask for a new link code: the one there has run out, and none
/// was asked for in the last minute (a clock that's wrong would ask for ever).
fn renew_code(expires: Option<i64>, now: i64, since_last: Option<std::time::Duration>) -> bool {
    expires.is_some_and(|at| at <= now) && since_last.is_none_or(|d| d.as_secs() >= 60)
}

impl RustCord {
    pub(crate) fn open_family_centre(&mut self) {
        self.family = FamilyUi { page: true, fresh: true, ..Default::default() };
        self.api_results.remove(CODE);
        self.api(LOAD, Method::GET, PATH, None);
    }

    /// Answers to Family Centre's requests.
    fn family_answers(&mut self) {
        if let Some(result) = self.api_take(LOAD) {
            self.family.data = Some(result.map(Rc::new));
        }
        let shown = self.family.data.as_ref().and_then(|d| d.as_ref().ok()).and_then(|d| Id::from_value(&d["teen_audit_log"]["teen_user_id"]));
        for (what, teen) in [(TEEN, self.family.teen), (MORE, shown)] {
            let Some(result) = teen.and_then(|teen| self.api_take(&teen_tag(what, teen))) else { continue };
            match (result, self.family.data.as_mut()) {
                (Ok(v), Some(Ok(data))) => {
                    if what == TEEN {
                        Rc::make_mut(data)["teen_audit_log"] = v["teen_audit_log"].clone();
                    } else {
                        merge_more(&mut Rc::make_mut(data)["teen_audit_log"], &v["teen_audit_log"]);
                    }
                }
                (Err(e), _) => self.toast(e, true),
                _ => {}
            }
        }
        if let Some(result) = self.api_take(ACT) {
            if let Err(e) = result {
                self.toast(e, true);
            }
            self.api(LOAD, Method::GET, PATH, None);
        }
        if let Some(Err(e)) = self.api_take(EMAIL) {
            self.toast(trf("Couldn't save that setting: {e}", &[("e", &e)]), true);
            self.api_results.remove("us:email");
        }
    }

    pub(super) fn family_page(&mut self, ui: &mut Ui, t: &Theme) {
        self.family_answers();
        if std::mem::take(&mut self.family.fresh) {
            ui.scroll_to_cursor(Some(egui::Align::Min));
        }
        if super::button::text_button(ui, "‹ Account", 14.0, t.text_link).clicked() {
            self.family.page = false;
        }
        ui.add_space(8.0);
        ui.label(RichText::new(tr("Family Centre")).font(crate::style::medium(20.0)).color(t.header_primary));
        ui.add_space(8.0);
        let group = self.family_side();
        ui.horizontal(|ui| {
            let tabs = [(Tab::Activity, "Activity"), (Tab::Family, "My Family"), (Tab::Settings, "Settings")];
            for (tab, label) in tabs {
                if tab == Tab::Settings && group != Group::Adult {
                    continue;
                }
                let button = if self.family.tab == tab { Button::primary(label) } else { Button::secondary(label) };
                if button.size(Size::Sm).show(ui, t).clicked() {
                    self.family.tab = tab;
                }
            }
        });
        ui.add_space(16.0);
        let data = match &self.family.data {
            None => {
                ui.add(egui::Spinner::new().size(32.0).color(t.text_muted));
                return;
            }
            Some(Err(e)) => {
                text(ui, tr("Something went wrong!"), t.danger);
                text(ui, e, t.text_muted);
                if Button::primary("Try Again").show(ui, t).clicked() {
                    self.family.data = None;
                    self.api(LOAD, Method::GET, PATH, None);
                }
                return;
            }
            Some(Ok(v)) => v.clone(),
        };
        match self.family.tab {
            Tab::Activity => self.family_activity(ui, t, &data, group),
            Tab::Family => self.family_links(ui, t, &data, group),
            Tab::Settings => self.family_emails(ui, t),
        }
    }

    /// [`users_of`] the answer, kept until another comes.
    fn family_users(&mut self) -> Rc<HashMap<Id, User>> {
        let Some(Ok(data)) = &self.family.data else { return Default::default() };
        match &self.family.users {
            Some((of, users)) if Rc::ptr_eq(of, data) => users.clone(),
            _ => {
                let users = Rc::new(users_of(data));
                self.family.users = Some((data.clone(), users.clone()));
                users
            }
        }
    }

    fn family_side(&self) -> Group {
        side(self.family.data.as_ref().and_then(|d| d.as_deref().ok()), Group::of(&self.own_account()))
    }

    fn family_activity(&mut self, ui: &mut Ui, t: &Theme, data: &Value, group: Group) {
        let me = self.store.me_id();
        let active: Vec<Link> = links(data, me).into_iter().filter(|l| l.status == ACTIVE).collect();
        let adult = group == Group::Adult;
        if active.is_empty() {
            if !adult {
                text(ui, tr(if group == Group::Teen { "You’re in the teen age group" } else { "Your age group hasn’t been confirmed yet." }), t.header_primary);
                if group == Group::Teen {
                    text(ui, tr("If your age group isn’t correct, you can confirm you’re an adult."), t.text_muted);
                } else {
                    text(ui, tr("If you’re a parent or guardian, confirm you’re an adult to connect with your teen."), t.text_muted);
                }
                if Button::secondary("Confirm Age").size(Size::Sm).show(ui, t).clicked() {
                    self.open_age_check();
                }
                ui.add_space(12.0);
            }
            subheading(ui, t, if adult { "Stay informed about how your teen is using Discord." } else { "Keep your parents informed, while maintaining your privacy." });
            for (title, what) in [
                ("Messages stay private", if adult { "You can see who your teen is talking to, while still respecting their privacy." } else { "Message contents are never shared with your parents." }),
                ("Transparent sharing", if adult { "You and your teen see the exact same information, so you're on the same page." } else { "You and your parents see the exact same information." }),
                ("Easily connect", if adult { "Setup is as simple as using your phone to scan the QR code your teen shows you." } else { "Setup is as simple as having your parent scan a QR code." }),
            ] {
                text(ui, tr(title), t.header_primary);
                text(ui, tr(what), t.text_muted);
            }
            if super::button::text_button(ui, "Learn more", 14.0, t.text_link).clicked() {
                ui.ctx().open_url(egui::OpenUrl::new_tab(if adult { HELP_ADULT } else { HELP_TEEN }));
            }
            ui.add_space(8.0);
            if Button::primary("Get Started").show(ui, t).clicked() {
                self.family.tab = Tab::Family;
            }
            return;
        }
        let log = &data["teen_audit_log"];
        let users = self.family_users();
        // A guardian of several teens picks whose activity to see.
        if adult && active.len() > 1 {
            let selected = Id::from_value(&log["teen_user_id"]);
            ui.horizontal_wrapped(|ui| {
                for link in &active {
                    let name = self.family_name(&users, link.user);
                    let button = if Some(link.user) == selected { Button::primary(&name) } else { Button::secondary(&name) };
                    if button.size(Size::Sm).show(ui, t).clicked() && Some(link.user) != selected {
                        self.family.shown.clear();
                        self.family.teen = Some(link.user);
                        self.api(&teen_tag(TEEN, link.user), Method::GET, format!("/family-center/{}/activity", link.user.0), None);
                    }
                }
            });
            ui.add_space(8.0);
        } else if adult {
            self.family_user(ui, t, &users, active[0].user, "");
        }
        if self.family.teen.is_some_and(|teen| self.api_busy(&teen_tag(TEEN, teen))) {
            ui.add(egui::Spinner::new().size(24.0).color(t.text_muted));
            return;
        }
        if KINDS.iter().all(|(kind, ..)| total(log, *kind) == 0) {
            text(ui, tr("No activity today"), t.text_muted);
            return;
        }
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(24.0, 12.0);
            for (kind, title, ..) in KINDS.iter().filter(|k| k.0 != 8) {
                ui.vertical(|ui| {
                    ui.label(RichText::new(count_text(log, *kind)).font(crate::style::medium(24.0)).color(if total(log, *kind) > 0 { t.text_link } else { t.text_muted }));
                    ui.label(RichText::new(tr(title)).size(13.0).color(t.text_normal));
                });
            }
        });
        ui.add_space(16.0);
        let top = log["top_user_activities"].as_array().map(Vec::as_slice).unwrap_or_default();
        if !top.is_empty() {
            subheading(ui, t, "Top Users");
            for entry in top {
                let Some(id) = Id::from_value(&entry["user_id"]) else { continue };
                let sub = together(entry["dms_sent"].as_u64().unwrap_or(0), entry["call_count"].as_u64().unwrap_or(0));
                self.family_user(ui, t, &users, id, &sub);
            }
        }
        let top = log["top_guild_activities"].as_array().map(Vec::as_slice).unwrap_or_default();
        if !top.is_empty() {
            subheading(ui, t, "Top Servers");
            for entry in top {
                let sub = together(entry["messages_sent"].as_u64().unwrap_or(0), entry["call_count"].as_u64().unwrap_or(0));
                family_guild(ui, t, log, &entry["guild_id"], &sub);
            }
        }
        for (kind, title, teen, own) in KINDS {
            let list: Vec<&Value> = actions(log, kind).collect();
            if list.is_empty() {
                continue;
            }
            subheading(ui, t, &format!("{} — {}", tr(title), count_text(log, kind)));
            text(ui, tr(if adult { teen } else { own }), t.text_muted);
            let shown = self.family.shown.get(&kind).copied().unwrap_or(FIRST);
            for action in list.iter().take(shown) {
                let when = action["event_id"].as_str().and_then(|s| s.parse().ok()).map(|id| when(Id(id))).unwrap_or_default();
                match kind {
                    1 | 3 | 5 => {
                        if let Some(id) = Id::from_value(&action["entity_id"]) {
                            self.family_user(ui, t, &users, id, &when);
                        }
                    }
                    2 | 4 => family_guild(ui, t, log, &action["entity_id"], ""),
                    7 => {
                        let invoice = log["invoices"].as_array().into_iter().flatten().find(|i| i["id"] == action["entity_id"]);
                        if let Some((total, currency)) = invoice.and_then(|i| Some((i["total"].as_i64()?, i["currency"].as_str()?))) {
                            text(ui, &format!("{} • {when}", money(total, currency)), t.text_normal);
                        }
                    }
                    _ => {
                        let gift = log["gifts"].as_array().into_iter().flatten().find(|g| g["entitlement_id"] == action["entity_id"]);
                        if let Some(gift) = gift {
                            let price = gift["price"]["amount"].as_i64().zip(gift["price"]["currency"].as_str()).map(|(a, c)| money(a, c));
                            let from = Id::from_value(&gift["gifter_user_id"]).map(|id| self.family_name(&users, id));
                            let line = match (price, from) {
                                (Some(price), Some(username)) => trf("{price} from {username}", &[("price", &price), ("username", &username)]),
                                (price, _) => price.unwrap_or_default(),
                            };
                            text(ui, &format!("{line} • {when}"), t.text_normal);
                        }
                    }
                }
            }
            if (shown as u64) < total(log, kind) {
                let next = (total(log, kind) - shown as u64).min(FIRST as u64);
                if super::button::text_button(ui, &trf("See {pageSize} more", &[("pageSize", &next)]), 14.0, t.text_link).clicked() && !Id::from_value(&log["teen_user_id"]).is_some_and(|teen| self.api_busy(&teen_tag(MORE, teen))) {
                    self.family.shown.insert(kind, shown + FIRST);
                    let ids = (log["teen_user_id"].as_str(), log["range_start_id"].as_str(), list.last().and_then(|a| a["event_id"].as_str()));
                    if let (Some(teen), Some(start), Some(last), Some(id)) = (ids.0, ids.1, ids.2, Id::from_value(&log["teen_user_id"])) {
                        self.api(&teen_tag(MORE, id), Method::GET, format!("/family-center/more-activity/{teen}/{kind}/{start}/{last}"), None);
                    }
                }
            }
        }
    }

    fn family_links(&mut self, ui: &mut Ui, t: &Theme, data: &Value, group: Group) {
        let me = self.store.me_id();
        let adult = group == Group::Adult;
        let (active, pending): (Vec<Link>, Vec<Link>) = links(data, me).into_iter().partition(|l| l.status == ACTIVE);
        let full = active.len() >= max_links(group);
        let users = self.family_users();
        if adult {
            subheading(ui, t, "Download the Discord app to connect with your teens!");
            text(ui, tr("Ask your teen for their QR code"), t.header_primary);
            text(ui, tr("Your teen can find this by going to Family Center in user settings and clicking My Family."), t.text_muted);
            text(ui, tr("Scan it with the Discord app on your phone, or open the link your teen sends you here."), t.text_muted);
        } else {
            subheading(ui, t, "Easily connect with your parents!");
            text(ui, tr("Connecting with your parent will give them limited visibility to information about your account. You will see the exact same information they do on their end."), t.text_muted);
            if !full {
                self.family_code(ui, t);
            }
        }
        let title = if adult { "CONNECTED TEENS — {count} OF {max}" } else { "CONNECTED PARENTS — {count} OF {max}" };
        subheading(ui, t, &trf(title, &[("count", &active.len()), ("max", &max_links(group))]));
        if active.is_empty() {
            text(ui, tr("No family members connected yet."), t.text_muted);
        }
        for link in &active {
            let name = self.family_name(&users, link.user);
            ui.horizontal(|ui| {
                self.family_user(ui, t, &users, link.user, "");
                if Button::secondary("Disconnect").size(Size::Sm).show(ui, t).clicked() {
                    self.family.ask = Some(Ask { change: Change::Disconnect, user: link.user, name: name.clone(), understood: false });
                }
            });
        }
        if !pending.is_empty() {
            let title = if adult { "PENDING REQUESTS — {count}" } else { "INCOMING PARENT REQUESTS — {count}" };
            subheading(ui, t, &trf(title, &[("count", &pending.len())]));
            for link in &pending {
                let name = self.family_name(&users, link.user);
                let mut change = None;
                ui.horizontal(|ui| {
                    self.family_user(ui, t, &users, link.user, "");
                    if link.mine {
                        change = Button::secondary("Cancel").size(Size::Sm).show(ui, t).clicked().then_some(Change::Cancel);
                    } else {
                        if !full && Button::primary("Accept").size(Size::Sm).show(ui, t).clicked() {
                            change = Some(Change::Accept);
                        }
                        if Button::secondary("Decline").size(Size::Sm).show(ui, t).clicked() {
                            change = Some(Change::Decline);
                        }
                    }
                });
                if let Some(change) = change {
                    self.family.ask = Some(Ask { change, user: link.user, name, understood: false });
                }
            }
        }
        if full {
            let which = if adult { "You can connect up to {maxConnections} teens in Family Center. To add another account, you must first remove one of the connected accounts above." } else { "You can connect up to {maxConnections} parents in Family Center. To add another account, you must first remove one of the connected accounts above." };
            text(ui, &trf(which, &[("maxConnections", &max_links(group))]), t.text_muted);
        }
    }

    /// The teen's QR code and link, renewed when it runs out.
    fn family_code(&mut self, ui: &mut Ui, t: &Theme) {
        let Some(me) = self.store.me_id() else { return };
        let ends = self.api_result(CODE).and_then(|r| r.as_ref().ok()).and_then(|v| expires(&v["expires_at"]));
        if renew_code(ends, chrono::Utc::now().timestamp_millis(), self.family.code_at.map(|at| at.elapsed())) {
            self.family.code_at = Some(std::time::Instant::now());
            self.api_results.remove(CODE);
        }
        self.api_get_once(CODE, "/family-center/@me/link-code");
        match self.api_result(CODE) {
            None => {
                ui.add(egui::Spinner::new().size(24.0).color(t.text_muted));
            }
            Some(Err(e)) => {
                text(ui, e, t.danger);
                if Button::secondary("Try Again").size(Size::Sm).show(ui, t).clicked() {
                    self.api_results.remove(CODE);
                }
            }
            Some(Ok(v)) => {
                let Some(url) = v["link_code"].as_str().map(|c| link_url(me, c)) else {
                    text(ui, tr("Something went wrong! Please try again later."), t.danger);
                    return;
                };
                if self.family.qr.as_ref().is_none_or(|(of, _)| *of != url) {
                    self.family.qr = crate::qr::encode(url.as_bytes()).map(|qr| (url.clone(), qr));
                }
                if let Some((_, qr)) = &self.family.qr {
                    super::security::paint_qr(ui, qr, 176.0);
                    ui.add_space(8.0);
                }
                if Button::secondary("Copy Link").size(Size::Sm).show(ui, t).clicked() {
                    ui.ctx().copy_text(url);
                    self.toast(tr("Link Copied!"), false);
                }
                ui.add_space(12.0);
            }
        }
    }

    fn family_emails(&mut self, ui: &mut Ui, t: &Theme) {
        self.api_get_once("us:email", "/users/@me/email-settings");
        match self.api_result("us:email") {
            None => {
                ui.add(egui::Spinner::new().size(24.0).color(t.text_muted));
            }
            Some(Err(e)) => text(ui, e, t.danger),
            Some(Ok(v)) => {
                // (Nothing to switch until Discord says how it is set.)
                let Some(on) = v["categories"]["family_center_digest"].as_bool() else {
                    text(ui, tr("Something went wrong! Please try again later."), t.danger);
                    return;
                };
                if let Some(on) = toggle_row(ui, t, "Receive Activity Summary emails", "You will receive a weekly email summarizing your teen(s)' recent activity. We recommend keeping this setting on.", on) {
                    if let Some(Ok(v)) = self.api_results.get_mut("us:email") {
                        v["categories"]["family_center_digest"] = json!(on);
                    }
                    self.api(EMAIL, Method::PATCH, "/users/@me/email-settings", Some(json!({ "settings": { "categories": { "family_center_digest": on } } })));
                }
            }
        }
    }

    fn family_name(&self, users: &HashMap<Id, User>, id: Id) -> String {
        users.get(&id).or_else(|| self.store.users.get(&id)).map_or_else(|| tr("Unknown User").to_string(), |u| u.global_name.clone().unwrap_or_else(|| u.username.clone()))
    }

    fn family_user(&mut self, ui: &mut Ui, t: &Theme, users: &HashMap<Id, User>, id: Id, sub: &str) {
        let name = self.family_name(users, id);
        let avatar = users.get(&id).or_else(|| self.store.users.get(&id)).map(|u| self.avatar_in(None, u, 64, false));
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(egui::vec2(32.0, 32.0), egui::Sense::hover());
            paint_avatar(ui, rect, avatar, &name);
            ui.vertical(|ui| {
                ui.label(RichText::new(&name).font(crate::style::medium(15.0)).color(t.header_primary));
                if !sub.is_empty() {
                    ui.label(RichText::new(sub).size(13.0).color(t.text_muted));
                }
            });
        });
        ui.add_space(4.0);
    }

    /// The confirmations, and a teen's link you opened.
    pub(crate) fn family_windows_ui(&mut self, ctx: &egui::Context) {
        self.family_ask_window(ctx);
        self.family_request_window(ctx);
    }

    fn family_ask_window(&mut self, ctx: &egui::Context) {
        let Some(mut ask) = self.family.ask.take() else { return };
        let t = self.theme.clone();
        let name = ask.name.as_str();
        let adult = self.family_side() == Group::Adult;
        let (title, body, action) = match ask.change {
            Change::Accept => (trf("Confirm parent connection with: {username}", &[("username", &name)]), trf("By accepting this request, I agree to connect my account with {username} in Family Center. I understand that I can withdraw my consent at any time by disconnecting from this user.", &[("username", &name)]), "Accept Request"),
            Change::Decline => (tr("Decline parent connection request?").to_string(), tr("Declining your parent’s request will send them a notification that you declined their request.").to_string(), "Decline"),
            Change::Cancel => (tr("Cancel parent connection request?").to_string(), String::new(), "Cancel request"),
            Change::Disconnect => {
                let body = if adult { "Disconnecting from {username} will send them a notification that you removed them. It will also revoke your access to information about their Discord activity." } else { "Disconnecting from {username} will send them a notification that you removed them. It will also revoke their access to information about your Discord activity." };
                (trf("Disconnect from {username}?", &[("username", &name)]), trf(body, &[("username", &name)]), "Disconnect")
            }
        };
        let button = match ask.change {
            Change::Accept => Button::primary(action),
            _ => Button::critical(action),
        };
        let disconnect = ask.change == Change::Disconnect;
        let understood = if adult { "I understand that disconnecting this teen will remove my access to information about their Discord activity." } else { "I understand that disconnecting this guardian will remove their access to information about my Discord activity." };
        let mut ticked = ask.understood;
        let answer = Alert::new("family-ask", &title, button.enabled(!disconnect || ticked)).order(egui::Order::Tooltip).show(ctx, &t, |ui| {
            ui.add(Label::new(RichText::new(&body).size(14.0).color(t.text_muted)).wrap());
            if disconnect {
                ui.add_space(8.0);
                ui.horizontal_top(|ui| {
                    let mut on = ticked;
                    super::compose_tools::checkbox(ui, &t, &mut on, "");
                    ui.add(Label::new(RichText::new(tr(understood)).size(14.0).color(t.text_normal)).wrap());
                    ticked = on;
                });
            }
        });
        ask.understood = ticked;
        if answer.confirm && (!disconnect || ask.understood) {
            let (method, body) = ask.change.request(ask.user);
            self.api_account(ACT, method, LINKS, Some(body));
        } else if !answer.cancel {
            self.family.ask = Some(ask);
        }
    }

    /// Asks Discord whether a teen's link can be used (from a clicked link).
    pub(super) fn open_family_request(&mut self, teen: Id, code: String) {
        self.api_results.remove(&teen_tag(REQUEST, teen));
        self.api(&teen_tag(PREREQ, teen), Method::GET, format!("/family-center/connection-prerequisites?teen_id={}&link_code={}", teen.0, url::form_urlencoded::byte_serialize(code.as_bytes()).collect::<String>()), None);
        self.family.request = Some(Request { teen, code, sent: false });
    }

    fn family_request_window(&mut self, ctx: &egui::Context) {
        let Some(request) = &mut self.family.request else { return };
        let (teen, code) = (request.teen, request.code.clone());
        let (prereq_tag, request_tag) = (teen_tag(PREREQ, teen), teen_tag(REQUEST, teen));
        match self.api_results.get(&request_tag) {
            Some(Ok(_)) => request.sent = true,
            Some(Err(_)) => {
                if let Some(Err(e)) = self.api_take(&request_tag) {
                    self.toast(e, true);
                }
            }
            None => {}
        }
        let sent = self.family.request.as_ref().is_some_and(|r| r.sent);
        let checked = self.api_result(&prereq_tag).map(|r| r.as_ref().map(|v| (prerequisite(v), v["ready"]["teen_identity"].clone(), v.clone())).map_err(Clone::clone));
        let t = self.theme.clone();
        let busy = self.api_busy(&request_tag);
        let email = self.own_account()["email"].as_str().unwrap_or_default().to_string();
        let name = match &checked {
            Some(Ok((_, _, v))) => {
                let identity = v.pointer("/ready/teen_identity").or_else(|| v.pointer("/requires_adult_verification/teen_identity")).unwrap_or(&v["teen_identity"]);
                identity["global_name"].as_str().or_else(|| identity["username"].as_str()).map(String::from)
            }
            _ => None,
        }
        .unwrap_or_else(|| self.family_name(&HashMap::new(), teen));
        let (mut send, mut confirm_age) = (false, false);
        let mut done = dialog_over(ctx, &t, "family-request", tr("Connect with your Teen"), None, 440.0, |ui| {
            if sent {
                text(ui, tr("Connection request sent!"), t.header_primary);
                text(ui, &trf("Your teen can accept your request in the Family Center. You'll receive an email to {email} once they accept or deny the request.", &[("email", &email)]), t.text_muted);
                return;
            }
            match &checked {
                None => {
                    ui.add(egui::Spinner::new().size(24.0));
                }
                Some(Err(e)) => text(ui, e, t.danger),
                Some(Ok((state, ..))) => match state {
                    Prerequisite::Ready => {
                        text(ui, &trf("By connecting to {username}, you confirm that you’re their parent or legal guardian and approve their use of Discord.", &[("username", &name)]), t.text_normal);
                        send = Button::primary("Send Connection Request").loading(busy).show(ui, &t).clicked();
                    }
                    Prerequisite::Expired => {
                        text(ui, tr("This link has expired"), t.header_primary);
                        text(ui, tr("Guardian connection links expire after 1 hour. Ask your teen to send you a new link, or scan the QR code in their Family Center."), t.text_muted);
                    }
                    Prerequisite::ConfirmAge => {
                        text(ui, tr("You must be 18 or older to be a connected guardian on Discord. Once connected, you can see information about your teen’s activity and help manage certain settings."), t.text_muted);
                        confirm_age = Button::primary("Confirm Age").show(ui, &t).clicked();
                    }
                    Prerequisite::TooYoung => {
                        text(ui, tr("You must be 18 or older to be a connected guardian"), t.header_primary);
                        text(ui, tr("You don’t meet the minimum age required to be a connected guardian. If this doesn't seem right, try confirming your age again."), t.text_muted);
                    }
                    Prerequisite::Connected | Prerequisite::Unknown => text(ui, tr("Something went wrong! Please try again later."), t.danger),
                },
            }
        });
        if send && !busy {
            self.api_account(&request_tag, Method::POST, LINKS, Some(json!({ "recipient_id": teen.0.to_string(), "code": code })));
        }
        if confirm_age {
            self.open_age_check();
            done = true;
        }
        if done {
            self.family.request = None;
            self.api_results.remove(&prereq_tag);
            self.api_results.remove(&request_tag);
        }
    }
}

fn text(ui: &mut Ui, text: &str, color: egui::Color32) {
    ui.add(Label::new(RichText::new(text).size(14.0).color(color)).wrap());
    ui.add_space(8.0);
}

/// The users the answer names (its own list and the activity's).
fn users_of(data: &Value) -> HashMap<Id, User> {
    let lists = [&data["users"], &data["teen_audit_log"]["users"]];
    lists.into_iter().flat_map(|l| l.as_array().into_iter().flatten()).filter_map(|u| serde_json::from_value::<User>(u.clone()).ok()).map(|u| (u.id, u)).collect()
}

fn family_guild(ui: &mut Ui, t: &Theme, log: &Value, id: &Value, sub: &str) {
    let guild = log["guilds"].as_array().into_iter().flatten().find(|g| g["id"] == *id);
    let Some(guild) = guild else { return };
    ui.label(RichText::new(guild["name"].as_str().unwrap_or_default()).font(crate::style::medium(15.0)).color(t.header_primary));
    let sub = match (sub.is_empty(), guild["approximate_member_count"].as_u64()) {
        (true, Some(members)) => trf("{members} members", &[("members", &members)]),
        _ => sub.to_string(),
    };
    if !sub.is_empty() {
        ui.label(RichText::new(sub).size(13.0).color(t.text_muted));
    }
    ui.add_space(4.0);
}

fn together(messages: u64, calls: u64) -> String {
    let message = trf(if messages == 1 { "{messageCount} message" } else { "{messageCount} messages" }, &[("messageCount", &messages)]);
    let call = trf(if calls == 1 { "{callCount} call" } else { "{callCount} calls" }, &[("callCount", &calls)]);
    match (messages, calls) {
        (0, c) if c > 0 => call,
        (m, 0) if m > 0 => message,
        _ => format!("{message} • {call}"),
    }
}

/// The day an action happened, from its snowflake.
fn when(event: Id) -> String {
    let ms = ((event.0 >> 22) + 1_420_070_400_000) as i64;
    chrono::DateTime::from_timestamp_millis(ms).map(|d| crate::dates::format(&d.with_timezone(&chrono::Local), crate::dates::Format::LongDate)).unwrap_or_default()
}

/// What the demo answers to these requests.
pub(crate) fn demo_answer(method: &Method, path: &str) -> Option<Value> {
    let users = json!([
        { "id": "900000000000000001", "username": "sam.rivers", "global_name": "Sam", "avatar": null },
        { "id": "900000000000000002", "username": "pixelfox", "global_name": "Pixel Fox", "avatar": null },
    ]);
    let log = json!({
        "teen_user_id": "900000000000000001",
        "range_start_id": "1300000000000000000",
        "totals": { "3": 6, "6": 95, "1": 1, "4": 1 },
        "actions": [
            { "event_id": "1450000000000000000", "display_type": 3, "entity_id": "900000000000000002" },
            { "event_id": "1449000000000000000", "display_type": 1, "entity_id": "900000000000000002" },
            { "event_id": "1448000000000000000", "display_type": 4, "entity_id": "800000000000000001" },
        ],
        "users": users,
        "guilds": [{ "id": "800000000000000001", "name": "Homework Club", "approximate_member_count": 42 }],
        "top_user_activities": [{ "user_id": "900000000000000002", "dms_sent": 31, "call_count": 2 }],
    });
    let p = path.split('?').next().unwrap_or(path);
    Some(match (method.as_str(), p) {
        ("GET", PATH) => json!({
            "linked_users": [
                { "user_id": "900000000000000001", "link_status": 2, "requestor_id": "1" },
                { "user_id": "900000000000000002", "link_status": 1, "requestor_id": "900000000000000002" },
            ],
            "users": users,
            "teen_audit_log": log,
        }),
        ("GET", "/family-center/@me/link-code") => json!({ "link_code": "Demo1234", "expires_at": "2099-01-01T00:00:00Z" }),
        ("GET", "/family-center/connection-prerequisites") => json!({ "ready": { "teen_identity": { "username": "sam.rivers", "global_name": "Sam" } } }),
        ("POST", LINKS) => json!({ "linked_users": [], "users": [] }),
        ("PATCH" | "DELETE", LINKS) => json!([]),
        ("GET", p) if p.starts_with("/family-center/") && p.ends_with("/activity") => json!({ "teen_audit_log": log }),
        ("GET", p) if p.starts_with("/family-center/more-activity/") => json!({ "teen_audit_log": { "actions": [] } }),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_parent_is_whoever_discord_says_or_has_a_teen_linked() {
        let link = |status: u64, kind: u64| json!({ "age_group": "unverified", "linked_users": [{ "user_id": "5", "link_status": status, "link_type": kind }] });
        assert!(side(Some(&link(ACTIVE, 2)), Group::Unconfirmed) == Group::Adult, "their teen is linked");
        assert!(side(Some(&link(PENDING, 2)), Group::Unconfirmed) == Group::Unconfirmed);
        assert!(side(Some(&link(ACTIVE, 1)), Group::Teen) == Group::Teen, "their parent is linked");
        assert!(side(Some(&json!({ "age_group": "adult" })), Group::Unconfirmed) == Group::Adult);
        assert!(side(None, Group::Adult) == Group::Adult);
    }

    #[test]
    fn only_live_links_are_kept_and_yours_are_told_apart() {
        let data = json!({ "linked_users": [
            { "user_id": "5", "link_status": 2, "requestor_id": "1" },
            { "user_id": "6", "link_status": 1, "requestor_id": "6" },
            { "user_id": "7", "link_status": 4, "requestor_id": "1" },
        ] });
        let links = links(&data, Some(Id(1)));
        assert_eq!(links.iter().map(|l| (l.user.0, l.status, l.mine)).collect::<Vec<_>>(), [(5, 2, true), (6, 1, false)]);
    }

    #[test]
    fn a_link_code_is_renewed_once_a_minute_at_most() {
        use std::time::Duration;
        assert!(!renew_code(None, 100, None), "none there yet");
        assert!(!renew_code(Some(200), 100, None), "still good");
        assert!(renew_code(Some(100), 100, None));
        // The new one looks old as well (the computer's clock is ahead).
        assert!(!renew_code(Some(100), 100, Some(Duration::from_secs(5))));
        assert!(renew_code(Some(100), 100, Some(Duration::from_secs(60))));
    }

    #[test]
    fn each_change_sends_what_discord_takes() {
        assert_eq!(Change::Accept.request(Id(5)), (Method::PATCH, json!({ "linked_user_id": "5", "link_status": 2 })));
        assert_eq!(Change::Disconnect.request(Id(5)).1["link_status"], 3);
        assert_eq!(Change::Decline.request(Id(5)).1["link_status"], 4);
        assert_eq!(Change::Cancel.request(Id(5)), (Method::DELETE, json!({ "linked_user_id": "5" })));
    }

    #[test]
    fn counts_read_as_their_tiles_show_them() {
        let log = json!({ "totals": { "6": 95, "7": 2 }, "total_spend": { "amount": 999, "currency": "usd" } });
        assert_eq!((count_text(&log, 6), count_text(&log, 7), count_text(&log, 3)), ("1h 35m".into(), "$9.99".into(), "0".into()));
    }

    #[test]
    fn more_activity_joins_the_log_once() {
        let mut log = json!({ "actions": [{ "event_id": "1" }] });
        merge_more(&mut log, &json!({ "actions": [{ "event_id": "1" }, { "event_id": "2" }], "users": [{ "id": "3" }] }));
        assert_eq!(log["actions"].as_array().map(Vec::len), Some(2));
        assert_eq!(log["users"][0]["id"], "3");
    }

    #[test]
    fn a_teens_link_and_its_check() {
        assert_eq!(link_url(Id(5), "abc"), "https://discord.com/feature/family-center/my-family/5/abc");
        assert_eq!(prerequisite(&json!({ "ready": {} })), Prerequisite::Ready);
        assert_eq!(prerequisite(&json!({ "verified_teen_blocked": {} })), Prerequisite::TooYoung);
        assert_eq!(prerequisite(&json!({})), Prerequisite::Unknown);
        assert_eq!(expires(&json!("1970-01-01T00:00:01Z")), Some(1000));
    }
}
