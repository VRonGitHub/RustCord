//! Linked Roles: roles a server gives to people who linked an account of
//! theirs. The window that lists them and gets you one, and the role
//! editor's "Links" tab, where the requirements are set.

use super::button::{Alert, Button, Size};
use super::{a11y, connections, paint_avatar};
use crate::app::RustCord;
use crate::i18n::{tr, trf};
use crate::style::{icon, icon_font, medium, Theme};
use discord::model::{Id, Role};
use eframe::egui::{self, pos2, vec2, Align2, Color32, CursorIcon, DragValue, FontId, Frame, Label, Margin, Rect, RichText, Sense, Ui};
use reqwest::Method;
use serde_json::{json, Value};

/// Done once the page is drawn.
pub(super) type Later = Box<dyn FnOnce(&mut RustCord)>;

const GET: &str = "linked:get";
const LEAVE: &str = "linked:leave";
const MOST: usize = 10;
const YELLOW: Color32 = Color32::from_rgb(240, 178, 50);
const EQUAL: u64 = 1;
const LESS: u64 = 3;
const MORE: u64 = 4;

/// What can be asked of a platform's account: (platform, field, title, sentence).
/// A number goes where the sentence has {count}; without one it is a yes or no.
const ASKS: &[(&str, &str, &str, &str)] = &[
    ("reddit", "created_at", "Account Age", "Account must be at least {count} days old"),
    ("reddit", "total_karma", "Karma", "Must have at least {count} Karma"),
    ("reddit", "gold", "Reddit Gold", "Must be Reddit Gold"),
    ("reddit", "mod", "Moderator", "Must be a subreddit moderator"),
    ("steam", "created_at", "Account Age", "Account must be at least {count} days old"),
    ("steam", "game_count", "Games", "Must have at least {count} games in library"),
    ("steam", "item_count_tf2", "Team Fortress 2", "Must have at least {count} Team Fortress 2 items in inventory"),
    ("steam", "item_count_dota2", "DOTA 2", "Must have at least {count} DOTA 2 items in inventory"),
    ("bluesky", "created_at", "Account Age", "Account must be at least {count} days old"),
    ("bluesky", "followers_count", "Followers", "Must have at least {count} followers"),
    ("bluesky", "statuses_count", "Posts", "Must have at least {count} posts"),
    ("letterboxd", "watches", "Films watched", "Must have at least {count} films watched"),
    ("letterboxd", "films_in_diary_this_year", "Films this year", "Must have at least {count} films logged this year"),
    ("twitter", "created_at", "Account Age", "Account must be at least {count} days old"),
    ("twitter", "verified", "Verified", "Must be verified"),
    ("twitter", "followers_count", "Followers", "Must have at least {count} followers"),
    ("twitter", "statuses_count", "Posts", "Must have at least {count} posts"),
    ("paypal", "created_at", "Account Age", "Account must be at least {count} days old"),
    ("paypal", "verified", "Verified", "Must have a verified bank account"),
    ("ebay", "created_at", "Account Age", "Account must be at least {count} days old"),
    ("ebay", "top_rated_seller", "Top Rated Seller", "Must be Top Rated Seller"),
    ("ebay", "positive_feedback_percentage", "Positive Ratings", "Must have at least {count}% Positive Ratings"),
    ("ebay", "unique_positive_feedback_count", "Positive Feedback", "Must have at least {count} Positive Feedback Reviews"),
    ("ebay", "unique_negative_feedback_count", "Negative Feedback", "Must have at most {count} Negative Feedback Reviews"),
    ("tiktok", "verified", "Verified", "Must be verified"),
    ("tiktok", "follower_count", "Followers", "Must have at least {count} followers"),
    ("tiktok", "following_count", "Following", "Must have at least {count} following"),
    ("tiktok", "likes_count", "Likes", "Must have at least {count} likes"),
];

/// One rule: an account of a platform (or an app), or something asked of it.
#[derive(Clone, Debug, PartialEq)]
struct Rule {
    kind: String,
    app: Option<String>,
    field: Option<String>,
    operator: Option<u64>,
    value: Option<String>,
}

impl Rule {
    fn parse(v: &Value) -> Option<Rule> {
        let text = |k: &str| v[k].as_str().map(String::from).or_else(|| v[k].as_u64().map(|n| n.to_string()));
        Some(Rule { kind: text("connection_type")?, app: text("application_id"), field: text("connection_metadata_field"), operator: v["operator"].as_u64(), value: text("value") })
    }

    fn json(&self) -> Value {
        let mut v = json!({ "connection_type": self.kind });
        for (key, text) in [("connection_metadata_field", &self.field), ("application_id", &self.app), ("value", &self.value)] {
            if let Some(text) = text {
                v[key] = json!(text);
            }
        }
        if let Some(op) = self.operator {
            v["operator"] = json!(op);
        }
        v
    }

    fn account(&self) -> (&str, Option<&str>) {
        (&self.kind, self.app.as_deref())
    }
}

/// The number people read ("at least 5"), of the bound that is sent ("more than 4").
fn shown(operator: u64, value: &str) -> i64 {
    let n = value.parse::<f64>().map_or(0, |n| n.round() as i64);
    match operator {
        MORE => n + 1,
        LESS => n - 1,
        _ => n,
    }
    .max(0)
}

fn bound(operator: u64, n: i64) -> String {
    match operator {
        MORE => (n - 1).max(0),
        LESS => (n + 1).max(1),
        _ => n,
    }
    .to_string()
}

fn operator_of(field: &str, sentence: &str) -> u64 {
    match (field, sentence.contains("{count}")) {
        ("unique_negative_feedback_count", _) => LESS,
        (_, true) => MORE,
        _ => EQUAL,
    }
}

/// What a rule asks, in words (None: only that the account is linked).
fn wording(v: &Value) -> Option<String> {
    let rule = Rule::parse(v)?;
    let (field, op) = (rule.field?, rule.operator?);
    let n = shown(op, rule.value.as_deref().unwrap_or("0"));
    if let Some(said) = v["description"].as_str() {
        return Some(if matches!(op, LESS | MORE) { format!("{} - {n}", said) } else { said.to_owned() });
    }
    let (.., sentence) = ASKS.iter().find(|a| a.0 == rule.kind && a.1 == field)?;
    Some(trf(sentence, &[("count", &n)]))
}

/// Discord's shape: every list is a way to get the role, all rules of a list together.
fn grouped(rules: &[Rule], all: bool) -> Value {
    if all {
        return if rules.is_empty() { json!([]) } else { json!([rules.iter().map(Rule::json).collect::<Vec<_>>()]) };
    }
    let mut ways: Vec<Vec<&Rule>> = Vec::new();
    for r in rules {
        match ways.iter_mut().find(|w| w[0].account() == r.account()) {
            Some(w) => w.push(r),
            None => ways.push(vec![r]),
        }
    }
    json!(ways.iter().map(|w| w.iter().map(|r| r.json()).collect()).collect::<Vec<Vec<Value>>>())
}

#[derive(Default)]
pub struct LinkedRoles {
    open: Option<Id>,
    role: Option<Id>,
    /// "Finish" was pressed: the role comes over the gateway.
    finishing: bool,
    /// Role requirements being saved: the server and the role.
    saving: Vec<(Id, Id)>,
}

fn configurations(g: Id) -> String {
    format!("linked:roles:{g}")
}
fn eligibility(role: Id) -> String {
    format!("linked:eligibility:{role}")
}
fn configuration(role: Id) -> String {
    format!("linked:rules:{role}")
}
fn saving(role: Id) -> String {
    format!("linked:rules:save:{role}")
}

/// Whether a member needs one of several sets of accounts, one of them more than a single account:
/// the page's two choices, "at least one" and "all", can't say that.
fn mixed(ways: &[&Vec<Value>]) -> bool {
    ways.len() > 1 && ways.iter().any(|w| w.iter().filter_map(Rule::parse).map(|r| (r.kind, r.app)).collect::<std::collections::HashSet<_>>().len() > 1)
}

enum Act {
    Open(Option<Id>),
    Connect(String, Option<String>),
    Finish(Id),
    Leave(Id),
    Again(String, String),
    Close,
}

impl RustCord {
    pub(super) fn has_linked_roles(&self, g: Id) -> bool {
        self.store.guilds.get(&g).is_some_and(|s| s.guild.roles.iter().any(linked))
    }

    pub(super) fn open_linked_roles(&mut self, g: Id) {
        self.api_results.remove(&configurations(g));
        self.api_get_once(&configurations(g), format!("/guilds/{g}/roles/connections-configurations"));
        (self.linked_roles.open, self.linked_roles.role, self.linked_roles.finishing) = (Some(g), None, false);
    }

    fn check_linked_role(&mut self, g: Id, role: Id) {
        self.api(&eligibility(role), Method::GET, format!("/guilds/{g}/roles/{role}/connections/eligibility"), None);
    }

    /// An account was linked or unlinked: what you may get is asked again.
    pub(crate) fn linked_accounts_changed(&mut self) {
        if let (Some(g), Some(role)) = (self.linked_roles.open, self.linked_roles.role) {
            self.check_linked_role(g, role);
        }
    }

    /// Discord's answers to Save Changes and Leave, also when their page is closed.
    pub(crate) fn linked_roles_tick(&mut self) {
        for (g, role) in std::mem::take(&mut self.linked_roles.saving) {
            match self.api_take(&saving(role)) {
                None => self.linked_roles.saving.push((g, role)),
                // The requirements as saved; asked for again if the answer doesn't hold them.
                Some(Ok(v)) if v.is_array() => drop(self.api_results.insert(configuration(role), Ok(v))),
                Some(Ok(_)) => drop(self.api_results.remove(&configuration(role))),
                Some(Err(e)) => self.toast(e, true),
            }
        }
        for tag in [GET, LEAVE] {
            if let Some(Err(e)) = self.api_take(tag) {
                self.linked_roles.finishing = false;
                self.toast(e, true);
            }
        }
    }

    pub(crate) fn linked_roles_ui(&mut self, ctx: &egui::Context) {
        let Some(g) = self.linked_roles.open else { return };
        let Some(roles) = self.store.guilds.get(&g).map(|s| {
            let mut roles: Vec<Role> = s.guild.roles.iter().filter(|r| linked(r)).cloned().collect();
            roles.sort_by_key(|r| std::cmp::Reverse((r.position, r.id)));
            roles
        }) else {
            (self.linked_roles.open, self.linked_roles.role, self.linked_roles.finishing) = (None, None, false);
            return;
        };
        let mine = self.store.my_roles.get(&g).cloned().unwrap_or_default();
        if let Some(role) = self.linked_roles.role.filter(|r| self.linked_roles.finishing && mine.contains(r)) {
            (self.linked_roles.role, self.linked_roles.finishing) = (None, false);
            let name = roles.iter().find(|r| r.id == role).map(|r| r.name.clone()).unwrap_or_default();
            self.toast_success(trf("You now have the role {role}.", &[("role", &name)]));
        }
        let t = self.theme.clone();
        let act = match self.linked_roles.role.and_then(|id| roles.iter().find(|r| r.id == id)) {
            Some(role) => self.linked_role_dialog(ctx, &t, g, role),
            None => self.linked_roles_list(ctx, &t, g, &roles, &mine),
        };
        match act {
            Some(Act::Open(role)) => {
                self.linked_roles.role = role;
                self.linked_roles.finishing = false;
                if let Some(role) = role {
                    self.check_linked_role(g, role);
                }
            }
            Some(Act::Connect(kind, url)) => match url {
                Some(url) => super::leaving::open_link(ctx, &url),
                None => self.link_platform(ctx, &kind),
            },
            Some(Act::Finish(role)) => {
                self.linked_roles.finishing = true;
                self.api(GET, Method::POST, format!("/guilds/{g}/roles/{role}/connections/assign"), None);
            }
            Some(Act::Leave(role)) => self.api(LEAVE, Method::POST, format!("/guilds/{g}/roles/{role}/connections/unassign"), None),
            Some(Act::Again(tag, path)) => self.api(&tag, Method::GET, path, None),
            Some(Act::Close) => (self.linked_roles.open, self.linked_roles.role, self.linked_roles.finishing) = (None, None, false),
            None => {}
        }
    }

    fn linked_roles_list(&self, ctx: &egui::Context, t: &Theme, g: Id, roles: &[Role], mine: &[Id]) -> Option<Act> {
        let mut act = None;
        let subtitle = tr("Connect your accounts or apps to get Linked Roles in this server.");
        let known = self.api_result(&configurations(g)).and_then(|r| r.as_ref().ok()).and_then(Value::as_array);
        let answer = Alert::new("linked_roles", tr("Linked Roles"), Button::secondary("Close")).alone().subtitle(subtitle).show(ctx, t, |ui| {
            super::scroll::vertical().id_salt("linked_roles_list").max_height(360.0).min_scrolled_height(360.0).auto_shrink([false, true]).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 6.0;
                for role in roles {
                    let has = mine.contains(&role.id);
                    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), if role.description.is_some() { 52.0 } else { 44.0 }), Sense::click());
                    a11y(&resp, egui::WidgetType::Button, &role.name);
                    ui.painter().rect_filled(r, 8.0, if resp.hovered() && !has { t.bg_hover } else { t.bg_secondary });
                    let color = role_colour(role, t);
                    ui.painter().text(pos2(r.left() + 22.0, r.center().y), Align2::CENTER_CENTER, if has { icon::CHECK } else { icon::LINK }, icon_font(18.0), color);
                    let p = ui.painter().with_clip_rect(r.with_max_x(r.right() - 90.0));
                    let y = if role.description.is_some() { r.center().y - 9.0 } else { r.center().y };
                    p.text(pos2(r.left() + 44.0, y), Align2::LEFT_CENTER, &role.name, medium(15.0), t.header_primary);
                    if let Some(about) = &role.description {
                        p.text(pos2(r.left() + 44.0, r.center().y + 10.0), Align2::LEFT_CENTER, about, FontId::proportional(12.0), t.text_muted);
                    }
                    if has {
                        let at = Rect::from_center_size(pos2(r.right() - 42.0, r.center().y), vec2(70.0, Size::Sm.height()));
                        if Button::secondary("Leave").size(Size::Sm).enabled(!self.api_busy(LEAVE)).show_at(ui, t, at, egui::Id::new(("linked_leave", role.id))).clicked() {
                            act = Some(Act::Leave(role.id));
                        }
                        continue;
                    }
                    // The logos of what it asks for.
                    let rules = known.and_then(|k| k.iter().find(|c| Id::from_value(&c["role_id"]) == Some(role.id))).map(|c| c["rules"].as_array().into_iter().flatten().filter_map(Value::as_array).flatten().filter_map(Rule::parse).collect::<Vec<_>>());
                    let mut kinds: Vec<String> = rules.unwrap_or_default().into_iter().filter(|r| r.app.is_none()).map(|r| r.kind).collect();
                    kinds.dedup();
                    for (i, logo) in kinds.iter().filter_map(|k| connections::logo(k)).take(3).enumerate() {
                        egui::Image::new(logo).paint_at(ui, Rect::from_center_size(pos2(r.right() - 20.0 - 24.0 * i as f32, r.center().y), vec2(20.0, 20.0)));
                    }
                    if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                        act = Some(Act::Open(Some(role.id)));
                    }
                }
            });
        });
        if answer.confirm || answer.cancel {
            act = Some(Act::Close);
        }
        act
    }

    /// "Connect your accounts": what a role asks for, and Finish once it is met.
    fn linked_role_dialog(&self, ctx: &egui::Context, t: &Theme, g: Id, role: &Role) -> Option<Act> {
        let mut act = None;
        let tag = eligibility(role.id);
        let answer = self.api_result(&tag);
        let ways: Vec<&Vec<Value>> = answer.and_then(|r| r.as_ref().ok()).and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_array).collect();
        let met = |rules: &[&Value]| rules.iter().all(|r| r["result"].as_bool() == Some(true));
        let eligible = ways.iter().any(|w| met(&w.iter().collect::<Vec<_>>()));
        let sentence = match ways.as_slice() {
            [one] if one.len() == 1 => "You must verify the following account to get the role {roleName}",
            [_] | [] => "You must verify all of the following accounts to get the role {roleName}",
            _ => "You must verify at least one of the following accounts to get the role {roleName}",
        };
        let subtitle = trf(sentence, &[("roleName", &role.name)]);
        let finish = Button::primary("Finish").enabled(eligible && !self.linked_roles.finishing);
        let done = Alert::new("linked_role", tr("Connect your accounts"), finish).cancel("Back").subtitle(&subtitle).show(ctx, t, |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            match answer {
                None => drop(ui.vertical_centered(|ui| ui.spinner())),
                Some(Err(e)) => {
                    ui.add(Label::new(RichText::new(e).size(14.0).color(t.danger)).wrap());
                    if Button::secondary("Retry").size(Size::Sm).show(ui, t).clicked() {
                        act = Some(Act::Again(tag.clone(), format!("/guilds/{g}/roles/{}/connections/eligibility", role.id)));
                    }
                }
                Some(Ok(_)) => {
                    let mut accounts: Vec<Vec<&Value>> = Vec::new();
                    let key = |v: &Value| (v["connection_type"].clone(), v["application_id"].clone());
                    for v in ways.iter().flat_map(|w| w.iter()) {
                        match accounts.iter_mut().find(|a| key(a[0]) == key(v)) {
                            Some(a) => a.push(v),
                            None => accounts.push(vec![v]),
                        }
                    }
                    for rules in &accounts {
                        if let Some(connect) = account_row(ui, t, rules, met(rules)) {
                            act = Some(connect);
                        }
                    }
                }
            }
            let note = tr("This information will be used to verify your identity to the server, and in accordance with Discord's Privacy Policy. You can manage apps and connections by going to Authorized Apps or Connections in user settings.");
            ui.add(Label::new(RichText::new(note).size(12.0).color(t.text_muted)).wrap());
        });
        if done.confirm {
            act = Some(Act::Finish(role.id));
        } else if done.cancel {
            act = Some(Act::Open(None));
        }
        act
    }

    /// The role editor's "Links" tab.
    pub(super) fn ss_role_links(&self, ui: &mut Ui, t: &Theme, acts: &mut Vec<Later>, g: Id, role: Id, members: u64, editable: bool) {
        let tag = configuration(role);
        let path = format!("/guilds/{g}/roles/{role}/connections/configuration");
        // They are saved whole, so each time the tab opens they are loaded afresh.
        let (seen, now) = (egui::Id::new("linked_tab_seen"), ui.ctx().cumulative_pass_nr());
        let before = ui.data_mut(|d| std::mem::replace(d.get_temp_mut_or_default::<(Id, u64)>(seen), (role, now)));
        if before.0 != role || before.1 + 1 < now {
            if !self.api_busy(&tag) {
                acts.push(Box::new(move |app| app.api(&tag, Method::GET, path, None)));
            }
            ui.spinner();
            return;
        }
        let saved = match self.api_result(&tag) {
            Some(Ok(v)) => v,
            Some(Err(e)) => {
                ui.add(Label::new(RichText::new(e).size(14.0).color(t.danger)).wrap());
                if Button::secondary("Retry").size(Size::Sm).show(ui, t).clicked() {
                    acts.push(Box::new(move |app| app.api(&tag, Method::GET, path, None)));
                }
                return;
            }
            None => {
                ui.spinner();
                if !self.api_busy(&tag) {
                    acts.push(Box::new(move |app| app.api(&tag, Method::GET, path, None)));
                }
                return;
            }
        };
        let ways: Vec<&Vec<Value>> = saved.as_array().into_iter().flatten().filter_map(Value::as_array).collect();
        let mixed = mixed(&ways);
        let editable = editable && !mixed;
        let was = (ways.iter().flat_map(|w| w.iter()).filter_map(Rule::parse).collect::<Vec<_>>(), ways.len() < 2);
        let id = egui::Id::new(("linked_editor", role));
        let (mut rules, mut all) = ui.data(|d| d.get_temp::<(Vec<Rule>, bool)>(id)).unwrap_or_else(|| was.clone());
        ui.label(RichText::new(tr("Create Linked Role")).font(medium(16.0)).color(t.header_primary));
        ui.add(Label::new(RichText::new(tr("Linking a connection or app requires members to connect their accounts before being added to the role.")).size(14.0).color(t.text_muted)).wrap());
        ui.add_space(12.0);
        if mixed {
            ui.add(Label::new(RichText::new(tr("This role's requirements combine accounts in a way this page can't show, so they can't be changed here.")).size(14.0).color(YELLOW)).wrap());
            ui.add_space(12.0);
        }
        // Discord takes new requirements only while nobody has the role.
        let may_add = editable && members == 0;
        if members > 0 {
            let text = "Adding connection or app requirements to an existing role is only possible if the role has no members. Consider creating a new role instead.";
            ui.add(Label::new(RichText::new(tr(text)).size(14.0).color(YELLOW)).wrap());
            ui.add_space(12.0);
        }
        let mut accounts: Vec<(String, Option<String>)> = Vec::new();
        for r in &rules {
            if !accounts.iter().any(|(k, a)| (k.as_str(), a.as_deref()) == r.account()) {
                accounts.push((r.kind.clone(), r.app.clone()));
            }
        }
        if accounts.len() > 1 {
            ui.add_enabled_ui(editable, |ui| {
                for (label, each) in [("Must connect at least one", false), ("Must connect all", true)] {
                    if super::report::choice_row(ui, t, tr(label), None, all == each, true) {
                        all = each;
                    }
                }
            });
            ui.add_space(8.0);
        }
        for (kind, app) in &accounts {
            Frame::none().fill(t.bg_secondary).rounding(8.0).inner_margin(Margin::same(12.0)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                let name = connections::platform_name(kind).or(app.as_deref()).unwrap_or(kind);
                ui.horizontal(|ui| {
                    if let Some(logo) = connections::logo(kind) {
                        ui.add(egui::Image::new(logo).fit_to_exact_size(vec2(24.0, 24.0)));
                    }
                    ui.label(RichText::new(trf("Must connect {platformName} account", &[("platformName", &name)])).font(medium(15.0)).color(t.header_primary));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if Button::secondary("Remove").size(Size::Sm).enabled(editable).show(ui, t).clicked() {
                            rules.retain(|r| r.account() != (kind.as_str(), app.as_deref()));
                        }
                    });
                });
                for (_, field, title, sentence) in ASKS.iter().filter(|a| a.0 == kind) {
                    ask_row(ui, t, &mut rules, (kind, field, title, sentence), editable);
                }
            });
            ui.add_space(8.0);
        }
        ui.horizontal(|ui| {
            if may_add && accounts.len() < MOST {
                let popup = egui::Id::new(("linked_platforms", role));
                let r = Button::secondary("Add requirement").size(Size::Sm).show(ui, t);
                if r.clicked() {
                    ui.memory_mut(|m| m.toggle_popup(popup));
                }
                egui::popup::popup_above_or_below_widget(ui, popup, &r, egui::AboveOrBelow::Above, egui::PopupCloseBehavior::CloseOnClick, |ui| {
                    super::scroll::vertical().id_salt("linked_platforms").max_height(280.0).min_scrolled_height(280.0).show(ui, |ui| {
                        ui.set_width(240.0);
                        for (kind, name) in connections::linkable().filter(|(k, _)| !accounts.iter().any(|a| a.0 == *k)) {
                            if super::select::option(ui, false, name).clicked() {
                                rules.push(Rule { kind: kind.into(), app: None, field: None, operator: None, value: None });
                            }
                        }
                    });
                });
            }
            if (rules.clone(), all) != was {
                let busy = self.api_busy(&tag) || self.linked_roles.saving.contains(&(g, role));
                if Button::primary("Save Changes").size(Size::Sm).enabled(editable && !busy).show(ui, t).clicked() {
                    let body = grouped(&rules, all || accounts.len() < 2);
                    let path = path.clone();
                    acts.push(Box::new(move |app| {
                        app.linked_roles.saving.push((g, role));
                        app.api(&saving(role), Method::PUT, path, Some(body));
                    }));
                }
                if Button::secondary("Reset").size(Size::Sm).enabled(!busy).show(ui, t).clicked() {
                    (rules, all) = was.clone();
                }
            }
        });
        // (What is saved comes back from Discord, so only changes are kept.)
        ui.data_mut(|d| if (rules.clone(), all) == was { d.remove::<(Vec<Rule>, bool)>(id) } else { d.insert_temp(id, (rules, all)) });
    }
}

fn linked(role: &Role) -> bool {
    role.tags.is_some_and(|t| t.linked)
}

fn role_colour(role: &Role, t: &Theme) -> Color32 {
    match role.color {
        0 => t.interactive_normal,
        c => Color32::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8),
    }
}

/// An account a role asks for; a click links it.
fn account_row(ui: &mut Ui, t: &Theme, rules: &[&Value], met: bool) -> Option<Act> {
    let kind = rules[0]["connection_type"].as_str().unwrap_or_default();
    let app = rules.iter().map(|r| &r["application"]).find(|a| a.is_object());
    let name = connections::platform_name(kind).or(app.and_then(|a| a["name"].as_str())).unwrap_or(kind).to_owned();
    let lines: Vec<(String, bool)> = rules.iter().filter_map(|r| Some((wording(r)?, r["result"].as_bool() == Some(true)))).collect();
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 44.0 + 18.0 * lines.len() as f32), Sense::click());
    a11y(&resp, egui::WidgetType::Button, &name);
    ui.painter().rect_filled(r, 8.0, if resp.hovered() && !met { t.bg_hover } else { t.bg_secondary });
    let face = Rect::from_center_size(pos2(r.left() + 24.0, r.top() + 22.0), vec2(24.0, 24.0));
    match (connections::logo(kind), app) {
        (Some(logo), None) => egui::Image::new(logo).paint_at(ui, face),
        (_, app) => {
            let picture = app.and_then(|a| Some(format!("https://cdn.discordapp.com/app-icons/{}/{}.png?size=64", a["id"].as_str()?, a["icon"].as_str()?)));
            paint_avatar(ui, face, picture, &name);
        }
    }
    let p = ui.painter().with_clip_rect(r);
    p.text(pos2(r.left() + 46.0, r.top() + 22.0), Align2::LEFT_CENTER, &name, medium(15.0), t.header_primary);
    for (i, (line, ok)) in lines.iter().enumerate() {
        p.text(pos2(r.left() + 46.0, r.top() + 42.0 + 18.0 * i as f32), Align2::LEFT_CENTER, line, FontId::proportional(13.0), if *ok { t.text_normal } else { t.danger });
    }
    p.text(pos2(r.right() - 20.0, r.top() + 22.0), Align2::CENTER_CENTER, if met { icon::CHECK } else { icon::LINK }, icon_font(18.0), if met { Color32::from_rgb(0x23, 0xa5, 0x5a) } else { t.interactive_normal });
    let url = app.and_then(|a| a["role_connections_verification_url"].as_str()).filter(|u| u.starts_with("https://")).map(String::from);
    (resp.on_hover_cursor(if met { CursorIcon::Default } else { CursorIcon::PointingHand }).clicked() && !met).then(|| Act::Connect(kind.to_owned(), url))
}

/// One thing that can be asked of an account: a switch, and its number.
fn ask_row(ui: &mut Ui, t: &Theme, rules: &mut Vec<Rule>, (kind, field, title, sentence): (&str, &str, &str, &str), editable: bool) {
    let operator = operator_of(field, sentence);
    let at = rules.iter().position(|r| r.kind == kind && r.field.as_deref() == Some(field));
    let number = sentence.contains("{count}");
    ui.add_enabled_ui(editable, |ui| {
        ui.horizontal(|ui| {
            let (tick, resp) = ui.allocate_exact_size(vec2(20.0, 20.0), Sense::click());
            super::guild_menu::paint_check(ui, t, tick, at.is_some());
            a11y(&resp, egui::WidgetType::Checkbox, tr(title));
            let words = ui.add(Label::new(RichText::new(tr(title)).size(14.0).color(t.header_primary)).selectable(false).sense(Sense::click()));
            if resp.union(words).on_hover_cursor(CursorIcon::PointingHand).clicked() {
                match at {
                    Some(i) => drop(rules.remove(i)),
                    None => rules.push(Rule { kind: kind.into(), app: None, field: Some(field.into()), operator: Some(operator), value: Some(if number { bound(operator, 1) } else { "1".into() }) }),
                }
            }
            let mut n = 1;
            if let Some(r) = rules.iter_mut().find(|r| r.kind == kind && r.field.as_deref() == Some(field)).filter(|_| number) {
                n = shown(operator, r.value.as_deref().unwrap_or("0"));
                if ui.add(DragValue::new(&mut n).range(i64::from(operator == MORE)..=1_000_000_000)).changed() {
                    r.value = Some(bound(operator, n));
                }
            }
            ui.add(Label::new(RichText::new(trf(sentence, &[("count", &n)])).size(13.0).color(t.text_muted)).truncate());
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(kind: &str, ask: Option<(&str, u64, &str)>) -> Rule {
        Rule { kind: kind.into(), app: None, field: ask.map(|a| a.0.into()), operator: ask.map(|a| a.1), value: ask.map(|a| a.2.into()) }
    }

    #[test]
    fn requirements_are_grouped_as_discord_keeps_them() {
        let rules = [rule("steam", None), rule("reddit", None), rule("steam", Some(("game_count", MORE, "9")))];
        let steam = json!({ "connection_type": "steam" });
        let games = json!({ "connection_type": "steam", "connection_metadata_field": "game_count", "operator": 4, "value": "9" });
        let reddit = json!({ "connection_type": "reddit" });
        assert_eq!(grouped(&rules, false), json!([[steam, games], [reddit]]));
        assert_eq!(grouped(&rules, true), json!([[steam, reddit, games]]));
        assert_eq!((grouped(&[], true), grouped(&[], false)), (json!([]), json!([])));
        assert_eq!(Rule::parse(&games).unwrap(), rules[2]);
    }

    /// The page would save "Steam and Reddit, or Twitch" as any one of the three.
    #[test]
    fn requirements_the_page_cant_say_are_told_apart() {
        let of = |v: Value| mixed(&v.as_array().unwrap().iter().filter_map(Value::as_array).collect::<Vec<_>>());
        let account = |kind: &str| json!({ "connection_type": kind });
        let games = json!({ "connection_type": "steam", "connection_metadata_field": "game_count", "operator": 4, "value": "9" });
        assert!(of(json!([[account("steam"), account("reddit")], [account("twitch")]])));
        assert!(!of(json!([[account("steam"), games], [account("reddit")]])));
        assert!(!of(json!([[account("steam"), account("reddit")]])) && !of(json!([])));
    }

    #[test]
    fn at_least_five_is_sent_as_more_than_four() {
        assert_eq!((bound(MORE, 5), shown(MORE, "4")), ("4".into(), 5));
        assert_eq!((bound(LESS, 2), shown(LESS, "3")), ("3".into(), 2));
        assert_eq!((operator_of("game_count", "at least {count}"), operator_of("gold", "Must be Reddit Gold")), (MORE, EQUAL));
        let asked = json!({ "connection_type": "steam", "connection_metadata_field": "game_count", "operator": 4, "value": "9" });
        assert_eq!(wording(&asked).unwrap(), "Must have at least 10 games in library");
        assert_eq!(wording(&json!({ "connection_type": "steam" })), None);
    }

    #[test]
    fn a_linked_role_is_known_by_its_tag() {
        let role = |tags: Value| serde_json::from_value::<Role>(json!({ "id": "1", "name": "a", "tags": tags })).unwrap();
        assert!(linked(&role(json!({ "guild_connections": null }))) && !linked(&role(json!({ "bot_id": "5" }))));
        // (Kept over a restart, in the saved copy of the servers.)
        assert!(linked(&serde_json::from_value(serde_json::to_value(role(json!({ "guild_connections": null }))).unwrap()).unwrap()));
    }
}
