//! Discord's in-app reporting: the server sends a menu of pages (`GET
//! /reporting/menu/{type}`), each with its elements, rows and button, and the
//! path taken through them is sent once, on Submit (`POST /reporting/{type}`).

use std::collections::{BTreeMap, HashMap};

use discord::model::{Id, Message};
use eframe::egui::{self, vec2, Color32, Frame, RichText, Sense, Stroke, Ui};
use reqwest::Method;
use serde::Deserialize;
use serde_json::{json, Map, Value};

use super::button::{Button, Look};
use super::chat::UiAction;
use crate::app::RustCord;
use crate::backend::Command;
use crate::i18n::{tr, trf};
use crate::style::{bold, icon, Theme};

const MENU_TAG: &str = "report:menu";
const SEND_TAG: &str = "report:send";

/// Discord's JSON error code for a body it can't place.
const INVALID_FORM_BODY: u64 = 50035;

/// What is being reported.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Target {
    Message { channel: Id, message: Id },
    /// A stranger's first direct message (their DM or message request).
    FirstDm { channel: Id, message: Id },
    User { user: Id, guild: Option<Id> },
    Guild(Id),
    Event { guild: Id, event: Id },
}

impl Target {
    fn kind(self) -> &'static str {
        match self {
            Target::Message { .. } => "message",
            Target::FirstDm { .. } => "first_dm",
            Target::User { .. } => "user",
            Target::Guild(_) => "guild",
            Target::Event { .. } => "guild_scheduled_event",
        }
    }

    /// The fields that name the thing in the submitted report.
    fn fields(self) -> Vec<(&'static str, Id)> {
        match self {
            Target::Message { channel, message } | Target::FirstDm { channel, message } => vec![("channel_id", channel), ("message_id", message)],
            Target::User { user, guild } => std::iter::once(("user_id", user)).chain(guild.map(|g| ("guild_id", g))).collect(),
            Target::Guild(guild) => vec![("guild_id", guild)],
            Target::Event { guild, event } => vec![("guild_id", guild), ("guild_scheduled_event_id", event)],
        }
    }
}

#[derive(Deserialize, Debug, Default)]
pub(super) struct Menu {
    #[serde(default)]
    version: Value,
    #[serde(default)]
    variant: Value,
    #[serde(default)]
    language: Option<String>,
    root_node_id: u64,
    success_node_id: u64,
    nodes: HashMap<String, Node>,
}

impl Menu {
    fn node(&self, id: u64) -> Option<&Node> {
        self.nodes.get(&id.to_string())
    }
}

#[derive(Deserialize, Debug, Default, Clone)]
struct Node {
    id: u64,
    #[serde(default)]
    header: Option<String>,
    #[serde(default)]
    subheader: Option<String>,
    #[serde(default)]
    info: Option<String>,
    #[serde(default)]
    is_auto_submit: bool,
    /// (label, the node it leads to)
    #[serde(default)]
    children: Vec<(String, u64)>,
    #[serde(default)]
    elements: Vec<Element>,
    #[serde(default)]
    button: Option<NodeButton>,
}

impl Node {
    fn element(&self, kind: &str) -> Option<&Element> {
        self.elements.iter().find(|e| e.kind == kind)
    }

    fn button_kind(&self) -> &str {
        self.button.as_ref().map_or("", |b| b.kind.as_str())
    }
}

#[derive(Deserialize, Debug, Default, Clone)]
struct NodeButton {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    target: Option<u64>,
}

#[derive(Deserialize, Debug, Default, Clone)]
struct Element {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    data: Value,
    #[serde(default)]
    should_submit_data: bool,
    #[serde(default)]
    require_all_options: bool,
}

/// Element types that are drawn (or deliberately have nothing to draw here:
/// app, family and Discord-settings offers).
const KNOWN_ELEMENTS: &[&str] = &[
    "success", "skip", "breadcrumbs", "text", "text_line_resource", "external_link", "info_rows", "inline_notice", "message_preview", "user_preview",
    "guild_preview", "guild_scheduled_event_preview", "channel_preview", "guild_directory_entry_preview", "guild_discovery_preview", "widget_preview",
    "app_preview", "checkbox", "radio_group", "dropdown", "country_select", "free_text", "content_url_input", "ignore_users", "block_users",
    "mute_users", "delete_message", "leave_guild", "leave_voice_call", "deauthorize_app", "share_with_parents", "settings_upsells",
];

/// The report that says a first DM is *not* spam: Discord sends its menu's root page unanswered.
pub(super) fn not_spam_body(menu: &Menu, channel: Id, message: Id) -> Value {
    Walk { current: menu.root_node_id, ..Default::default() }.body(menu, Target::FirstDm { channel, message })
}

pub(super) fn parse_menu(v: Value) -> Result<Menu, serde_json::Error> {
    let menu: Menu = serde_json::from_value(v)?;
    for e in menu.nodes.values().flat_map(|n| &n.elements) {
        if !KNOWN_ELEMENTS.contains(&e.kind.as_str()) {
            log::warn!("report menu: unknown element type {:?} left out", e.kind);
        }
    }
    Ok(menu)
}

/// What one page has been answered with.
#[derive(Clone, Debug, Default, PartialEq)]
struct Answers {
    /// Ticked checkboxes, in the order ticked: (value, label).
    picked: Vec<(String, String)>,
    /// Radio groups, dropdowns and text boxes by element name.
    inputs: BTreeMap<String, String>,
}

/// A page left behind.
#[derive(Clone, Debug)]
struct Step {
    node: u64,
    /// The row taken ("" for the Next button).
    label: String,
    answers: Answers,
}

#[derive(Default)]
pub struct Walk {
    history: Vec<Step>,
    current: u64,
    answers: Answers,
}

impl Walk {
    /// Go on to `to` by the row `label`. A page holding `skip` is passed
    /// over to where its Next leads.
    fn advance(&mut self, menu: &Menu, label: &str, mut to: u64) {
        let mut seen = 0;
        loop {
            let Some(node) = menu.node(to) else {
                log::warn!("report menu: page {to} doesn't exist");
                return;
            };
            match node.button.as_ref().filter(|b| b.kind == "next" && node.element("skip").is_some()).and_then(|b| b.target) {
                Some(next) if seen < menu.nodes.len() => (to, seen) = (next, seen + 1),
                _ => break,
            }
        }
        let answers = std::mem::take(&mut self.answers);
        self.history.push(Step { node: self.current, label: label.to_string(), answers });
        self.current = to;
        self.answers = menu.node(to).map(defaults).unwrap_or_default();
    }

    fn back(&mut self) {
        if let Some(step) = self.history.pop() {
            self.current = step.node;
            self.answers = step.answers;
        }
    }

    /// The report: the pages gone through (this one too) and everything
    /// answered on them.
    fn body(&self, menu: &Menu, target: Target) -> Value {
        let mut elements = Map::new();
        let pages = self.history.iter().map(|s| (s.node, &s.answers)).chain([(self.current, &self.answers)]);
        let mut breadcrumbs = Vec::new();
        for (id, answers) in pages {
            breadcrumbs.push(id);
            let Some(node) = menu.node(id) else { continue };
            if let Some(boxes) = node.element("checkbox") {
                elements.insert(boxes.name.clone(), answers.picked.iter().map(|(v, _)| json!(v)).collect());
            }
            for (name, value) in &answers.inputs {
                elements.insert(name.clone(), json!(value));
            }
        }
        let mut body = json!({
            "version": menu.version,
            "variant": menu.variant,
            "language": menu.language.as_deref().unwrap_or("en"),
            "breadcrumbs": breadcrumbs,
            "elements": elements,
            "name": target.kind(),
        });
        for (key, id) in target.fields() {
            body[key] = json!(id.to_string());
        }
        body
    }

    /// "Report Category": what was picked on the way here.
    fn breadcrumb_lines(&self) -> Vec<String> {
        let mut lines = Vec::new();
        for step in &self.history {
            if !step.answers.picked.is_empty() {
                lines.push(step.answers.picked.iter().map(|(_, l)| l.as_str()).collect::<Vec<_>>().join(", "));
            }
            if !step.label.is_empty() {
                lines.push(step.label.clone());
            }
        }
        lines
    }
}

/// Checkboxes Discord sends already ticked.
fn defaults(node: &Node) -> Answers {
    let mut answers = Answers::default();
    if let Some(boxes) = node.element("checkbox") {
        for option in checkbox_options(boxes).into_iter().filter(|o| o.3) {
            answers.picked.push((option.0, option.1));
        }
    }
    answers
}

/// (value, label, description, ticked from the start)
fn checkbox_options(e: &Element) -> Vec<(String, String, Option<String>, bool)> {
    let text = |v: Option<&Value>| v.and_then(Value::as_str).map(str::to_string);
    e.data
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|o| Some((text(o.get(0))?, text(o.get(1))?, text(o.get(2)), o.get(3).and_then(Value::as_bool).unwrap_or(false))))
        .collect()
}

/// (value, label) of a radio group or dropdown.
fn options(e: &Element) -> Vec<(String, String)> {
    let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
    let mut list: Vec<_> = e.data["options"].as_array().into_iter().flatten().map(|o| (text(&o["value"]), text(&o["label"]))).collect();
    if e.kind == "country_select" {
        list.sort_by(|a, b| a.1.cmp(&b.1));
    }
    list
}

/// Whether the button waits for something still to be answered.
fn unanswered(node: &Node, answers: &Answers) -> bool {
    node.elements.iter().any(|e| match e.kind.as_str() {
        "free_text" | "radio_group" | "dropdown" | "country_select" => e.should_submit_data && answers.inputs.get(&e.name).is_none_or(|v| v.is_empty()),
        "checkbox" => {
            (e.should_submit_data && answers.picked.is_empty())
                || (e.require_all_options && checkbox_options(e).iter().any(|(v, ..)| !answers.picked.iter().any(|p| &p.0 == v)))
        }
        _ => false,
    })
}

/// Whether an `inline_notice` shows: always, or when another element has a
/// given value.
fn notice_shown(notice: &Element, node: &Node, answers: &Answers) -> bool {
    let when = &notice.data["visible_when"];
    if when.is_null() {
        return true;
    }
    let element = match when["element_name"].as_str() {
        Some(name) => node.elements.iter().find(|e| e.name == name),
        None => node.element(when["element_type"].as_str().unwrap_or_default()),
    };
    element.is_some_and(|e| answers.inputs.get(&e.name).map(String::as_str) == when["value"].as_str())
}

/// What Discord's dialog says about a refused report.
fn refusal(status: u64, body: &Value) -> &'static str {
    if status == 400 && body["code"].as_u64() == Some(INVALID_FORM_BODY) {
        "We couldn't locate the content you are trying to report. Please review the details of your submission and re-submit."
    } else {
        "There was an error trying to submit this report. Please try again!"
    }
}

pub struct Report {
    target: Target,
    menu: Option<Menu>,
    walk: Walk,
    /// Waiting for Discord's answer to Submit (false for a page that submits
    /// by itself).
    sending: Option<bool>,
    error: Option<String>,
    auto_sent: bool,
    /// Offers on the last page already taken.
    deleted: bool,
    muted: bool,
    leaving: bool,
    confirm_leave: bool,
    send_tag: String,
    /// The DM closes once this report is in.
    close_dm: bool,
}

/// Things the dialog's body asked for, done once it's drawn.
enum Act {
    Row(String, u64),
    Back,
    Primary,
    Block(Id),
    Ignore(Id),
    Mute(Id),
    Delete(Id, Id),
    Leave,
}

impl RustCord {
    /// Open Discord's report dialog for `target`.
    pub fn open_report(&mut self, target: Target) {
        self.api(MENU_TAG, Method::GET, format!("/reporting/menu/{}", target.kind()), None);
        self.report = Some(Report {
            target,
            menu: None,
            walk: Walk::default(),
            sending: None,
            error: None,
            auto_sent: false,
            deleted: false,
            muted: false,
            leaving: false,
            confirm_leave: false,
            send_tag: String::new(),
            close_dm: false,
        });
    }

    /// "Report Spam" on a row of the Spam list.
    pub(super) fn report_spam_request(&mut self, target: Target) {
        self.open_report(target);
        if let Some(report) = self.report.as_mut() {
            report.close_dm = true;
        }
    }

    /// The message "Report Spam" reports in a stranger's DM: the first of
    /// theirs that is loaded.
    pub(super) fn first_dm_report(&self, channel: Id) -> Option<Target> {
        let c = self.store.channels.get(&channel)?;
        let other = c.recipients.first().filter(|u| c.kind == discord::model::channel_kind::DM && !u.system)?;
        let message = self.store.messages.get(&channel)?.list.iter().find(|m| m.author.id == other.id && !m.meta.pending && !m.meta.failed)?.id;
        Some(Target::FirstDm { channel, message })
    }

    pub(super) fn report_ui(&mut self, ctx: &egui::Context) {
        let Some(mut report) = self.report.take() else { return };
        if self.report_answers(&mut report) && self.report_dialog(ctx, &mut report) {
            self.report = Some(report);
        }
    }

    /// Take what Discord answered; false when there is no dialog to keep.
    fn report_answers(&mut self, report: &mut Report) -> bool {
        if report.menu.is_none() {
            if let Some(result) = self.api_take(MENU_TAG) {
                match result.and_then(|v| parse_menu(v).map_err(|e| e.to_string())) {
                    Ok(menu) => {
                        report.walk.current = menu.root_node_id;
                        report.walk.answers = menu.node(menu.root_node_id).map(defaults).unwrap_or_default();
                        report.menu = Some(menu);
                    }
                    Err(e) => {
                        self.toast_failure(trf("Couldn't open the report: {e}", &[("e", &e)]));
                        return false;
                    }
                }
            }
        }
        if let Some(by_button) = report.sending {
            if let Some(result) = self.api_take(&report.send_tag) {
                report.sending = None;
                let error = match result {
                    Ok(answer) => {
                        let status = answer["status"].as_u64().unwrap_or(0);
                        (status == 0 || status >= 300).then(|| tr(refusal(status, &answer["body"])).to_string())
                    }
                    Err(e) => Some(trf("Couldn't send the report: {e}", &[("e", &e)])),
                };
                report.error = error;
                // Reported from the Spam list: the DM is closed with it.
                if report.error.is_none() && report.close_dm {
                    if let Target::FirstDm { channel, .. } = report.target {
                        report.close_dm = false;
                        self.request_preview = None;
                        self.close_dm_channel(channel, false);
                    }
                }
                if let (None, true, Some(menu)) = (&report.error, by_button, &report.menu) {
                    report.walk.advance(menu, "", menu.success_node_id);
                }
            }
        }
        true
    }

    fn send_report(&mut self, report: &mut Report, by_button: bool) {
        let Some(menu) = &report.menu else { return };
        let body = report.walk.body(menu, report.target);
        report.send_tag = format!("{SEND_TAG}:{}", crate::app::now_ms());
        report.sending = Some(by_button);
        report.error = None;
        self.api_raw(&report.send_tag, Method::POST, format!("/reporting/{}", report.target.kind()), Some(body));
    }

    /// Draw the dialog; false once it's closed.
    fn report_dialog(&mut self, ctx: &egui::Context, report: &mut Report) -> bool {
        let t = self.theme.clone();
        if report.confirm_leave {
            return self.report_leave_confirm(ctx, report);
        }
        let node = report.menu.as_ref().and_then(|m| m.node(report.walk.current)).cloned();
        if node.as_ref().is_some_and(|n| n.is_auto_submit) && !report.auto_sent {
            report.auto_sent = true;
            self.send_report(report, false);
        }
        let header = node.as_ref().and_then(|n| n.header.clone()).unwrap_or_default();
        let mut act = None;
        let mut actions = Vec::new();
        let closed = super::guild_menu::dialog_over(ctx, &t, "report_dialog", &header, None, 392.0, |ui| {
            let Some(node) = &node else {
                ui.vertical_centered(|ui| ui.add(egui::Spinner::new().size(32.0)));
                return;
            };
            let height = (ui.ctx().screen_rect().height() - 260.0).max(160.0);
            crate::ui::scroll::vertical().id_salt(("report_page", node.id)).max_height(height).min_scrolled_height(height).show(ui, |ui| {
                ui.set_width(ui.available_width());
                self.report_page(ui, &t, report, node, &mut act, &mut actions);
            });
            let back = !report.walk.history.is_empty() && node.button_kind() != "done";
            let button = !matches!(node.button_kind(), "" | "cancel");
            if back || button {
                ui.add_space(16.0);
                let sending = report.sending == Some(true);
                super::guild_menu::footer(ui, |ui| {
                    if button {
                        let (look, label) = match node.button_kind() {
                            "submit" => (Look::Critical, "Submit Report"),
                            "next" => (Look::Primary, "Next"),
                            _ => (Look::Primary, "Done"),
                        };
                        let enabled = !sending && !unanswered(node, &report.walk.answers);
                        if Button::new(look, label).enabled(enabled).loading(sending).show(ui, &t).clicked() {
                            act = Some(Act::Primary);
                        }
                    }
                    if back && Button::secondary("Back").enabled(!sending).show(ui, &t).clicked() {
                        act = Some(Act::Back);
                    }
                });
            }
        });
        for action in actions {
            self.apply_action(action);
        }
        match act {
            Some(Act::Row(label, to)) => {
                if let Some(menu) = &report.menu {
                    report.walk.advance(menu, &label, to);
                    report.error = None;
                    report.auto_sent = false;
                }
            }
            Some(Act::Back) => {
                report.walk.back();
                report.error = None;
            }
            Some(Act::Primary) => {
                if let Some(button) = node.and_then(|n| n.button) {
                    match (button.kind.as_str(), button.target, &report.menu) {
                        ("submit", ..) => self.send_report(report, true),
                        ("next", Some(to), Some(menu)) => {
                            report.walk.advance(menu, "", to);
                            report.auto_sent = false;
                        }
                        _ => return false,
                    }
                }
            }
            Some(Act::Block(user)) => self.set_blocked_from(user, true, Some("ReportMenuBlockUser-iOS")),
            Some(Act::Ignore(user)) => self.backend.send(Command::Ignore { user, on: true, location: "web_iar_ignore_user_element" }),
            Some(Act::Mute(channel)) => {
                report.muted = true;
                self.mute_channel(channel, Some(-1));
            }
            Some(Act::Delete(channel, id)) => {
                report.deleted = true;
                self.backend.send(Command::Delete { channel, id });
            }
            Some(Act::Leave) => report.confirm_leave = true,
            None => {}
        }
        !closed
    }

    fn report_leave_confirm(&mut self, ctx: &egui::Context, report: &mut Report) -> bool {
        let Target::Guild(guild) = report.target else { return true };
        let name = self.store.guilds.get(&guild).map(|g| g.guild.name.clone()).unwrap_or_default();
        let t = self.theme.clone();
        let title = trf("Leave '{name}'", &[("name", &name)]);
        let subtitle = trf("Are you sure you want to leave {name}? You won't be able to rejoin this server unless you are re-invited.", &[("name", &name)]);
        let answer = super::button::Alert::new("report_leave", &title, Button::critical("Leave Server")).subtitle(&subtitle).order(egui::Order::Tooltip).show(ctx, &t, |_| {});
        if answer.confirm {
            report.leaving = true;
            self.backend.send(Command::LeaveGuild(guild));
        }
        report.confirm_leave = !(answer.confirm || answer.cancel);
        true
    }

    /// Server text, which may hold bold and links.
    fn report_text(&self, ui: &mut Ui, id: u64, text: &str, size: f32, color: Color32, actions: &mut Vec<UiAction>) {
        // (An id of its own, small enough never to be a real message's, for the parsed-text cache.)
        let message = Message { id: Id(id), ..Default::default() };
        self.render_markdown_sized(ui, &message, text, size, color, actions);
    }

    fn report_page(&self, ui: &mut Ui, t: &Theme, report: &mut Report, node: &Node, act: &mut Option<Act>, actions: &mut Vec<UiAction>) {
        let base = node.id * 16;
        if node.element("success").is_some() {
            ui.vertical_centered(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(72.0, 72.0), Sense::hover());
                ui.painter().circle_filled(r.center(), 36.0, super::button::POSITIVE[0]);
                super::paint_icon(ui.painter(), r.shrink(18.0), icon::CHECK, Color32::WHITE);
            });
            ui.add_space(12.0);
        }
        if let Some(s) = node.subheader.as_deref().filter(|_| node.header.as_deref() != Some("")) {
            self.report_text(ui, base + 1, s, 16.0, t.header_secondary, actions);
        }
        if node.button_kind() == "submit" {
            ui.add_space(4.0);
            ui.add(egui::Label::new(
                RichText::new(tr("By submitting this report you confirm that it is truthful and made in good faith. Please follow our Community Guidelines and do not submit false or duplicate reports."))
                    .size(14.0)
                    .color(t.text_normal),
            )
            .wrap());
        }
        if let Some(info) = node.info.as_deref() {
            ui.add_space(8.0);
            card(ui, t, |ui| self.report_text(ui, base + 2, info, 14.0, t.text_normal, actions));
        }
        if let Some(e) = node.element("text_line_resource").filter(|e| localised(e)) {
            ui.add_space(12.0);
            heading(ui, t, field(e, "title"));
            self.report_text(ui, base + 3, field(e, "body"), 14.0, t.text_normal, actions);
            let line = field(e, "sms");
            card(ui, t, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(line).size(16.0).color(t.header_primary));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let id = egui::Id::new(("report_copied", line));
                        let copied = ui.data(|d| d.get_temp::<bool>(id).unwrap_or(false));
                        if Button::secondary(if copied { "Copied" } else { "Copy" }).size(super::button::Size::Sm).show(ui, t).clicked() {
                            ui.ctx().copy_text(line.to_string());
                            ui.data_mut(|d| d.insert_temp(id, true));
                        }
                    });
                });
            });
        }
        if let Some(e) = node.element("text").filter(|e| localised(e)) {
            ui.add_space(12.0);
            heading(ui, t, field(e, "header"));
            self.report_text(ui, base + 4, field(e, "body"), 16.0, t.header_secondary, actions);
        }
        self.report_preview(ui, t, report.target, node);
        if let Some(e) = node.element("info_rows").filter(|e| localised(e)) {
            ui.add_space(12.0);
            heading(ui, t, field(e, "header"));
            for row in e.data["rows"].as_array().into_iter().flatten() {
                ui.label(RichText::new(row["title"].as_str().unwrap_or_default()).font(crate::style::medium(14.0)).color(t.header_primary));
                ui.add(egui::Label::new(RichText::new(row["description"].as_str().unwrap_or_default()).size(12.0).color(t.text_muted)).wrap());
                ui.add_space(6.0);
            }
            if let Some(footer) = e.data["footer"].as_str() {
                self.report_text(ui, base + 5, footer, 12.0, t.text_muted, actions);
            }
        }
        if node.element("breadcrumbs").is_some() {
            let lines = report.walk.breadcrumb_lines();
            if !lines.is_empty() {
                ui.add_space(12.0);
                heading(ui, t, tr("Report Category"));
                for line in lines {
                    ui.add(egui::Label::new(RichText::new(format!("•  {line}")).size(14.0).color(t.text_normal)).wrap());
                }
            }
        }
        self.report_offers(ui, t, report, node, act);
        report_inputs(ui, t, &mut report.walk.answers, node);
        for (label, to) in &node.children {
            ui.add_space(4.0);
            let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 44.0), Sense::click());
            let galley = super::elide_text_emoji(ui, label, &crate::style::medium(15.0), r.width() - 40.0);
            ui.painter().rect_filled(r, 8.0, if resp.hovered() { t.bg_hover } else { t.bg_secondary });
            super::paint_text_emoji(ui, ui.painter(), egui::pos2(r.left() + 12.0, r.center().y), &galley, crate::style::medium(15.0), t.header_primary);
            ui.painter().text(egui::pos2(r.right() - 14.0, r.center().y), egui::Align2::CENTER_CENTER, icon::CHEVRON, crate::style::icon_font(12.0), t.interactive_normal);
            super::a11y(&resp, egui::WidgetType::Button, label);
            if resp.on_hover_text(label).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                *act = Some(Act::Row(label.clone(), *to));
            }
        }
        let links: Vec<&Element> = node.elements.iter().filter(|e| e.kind == "external_link" && localised(e)).collect();
        if !links.is_empty() {
            ui.add_space(12.0);
            if !links.iter().any(|e| e.data["is_header_hidden"] == true) {
                heading(ui, t, tr("Learn More"));
            }
            for e in links {
                if super::button::text_button(ui, field(e, "link_text"), 14.0, t.text_link).clicked() {
                    actions.push(UiAction::OpenUrl(field(e, "url").to_string()));
                }
                if let Some(d) = e.data["link_description"].as_str().filter(|d| !d.is_empty()) {
                    ui.add(egui::Label::new(RichText::new(d).size(12.0).color(t.text_muted)).wrap());
                }
            }
        }
        if let Some(error) = &report.error {
            ui.add_space(12.0);
            ui.add(egui::Label::new(RichText::new(error).size(14.0).color(t.danger)).wrap());
        }
    }

    /// The card showing what is reported.
    fn report_preview(&self, ui: &mut Ui, t: &Theme, target: Target, node: &Node) {
        let (title, lines) = match target {
            Target::Message { channel, message } | Target::FirstDm { channel, message } if node.element("message_preview").is_some() => {
                let Some(m) = self.store.message(channel, message) else { return };
                let mut body = m.content.clone();
                if body.is_empty() {
                    body = m.attachments.iter().map(|a| a.filename.as_str()).collect::<Vec<_>>().join(", ");
                }
                ("Selected Message", vec![crate::streamer::name(&m.author).into_owned(), body])
            }
            Target::User { user, .. } if node.element("user_preview").is_some() => {
                let Some(u) = self.store.users.get(&user) else { return };
                ("Selected User", vec![crate::streamer::name(u).into_owned(), crate::streamer::username(u).into_owned()])
            }
            Target::Guild(guild) if node.element("guild_preview").is_some() => {
                let Some(g) = self.store.guilds.get(&guild) else { return };
                ("Selected Server", vec![g.guild.name.clone()])
            }
            Target::Event { guild, event } if node.element("guild_scheduled_event_preview").is_some() => {
                let server = self.store.guilds.get(&guild).map(|g| g.guild.name.clone()).unwrap_or_default();
                let Some(e) = self.store.guild_events(guild).iter().find(|e| e.id == event) else { return };
                ("Selected Event", vec![server, e.name.clone()])
            }
            _ => return,
        };
        ui.add_space(12.0);
        heading(ui, t, tr(title));
        card(ui, t, |ui| {
            for (i, line) in lines.iter().enumerate() {
                let text = if i == 0 { bold(line.as_str()).color(t.header_primary) } else { RichText::new(line.as_str()).color(t.text_normal) };
                ui.add(egui::Label::new(text.size(14.0)).wrap());
            }
        });
    }

    /// "More you can do": ignore, block, mute, delete, leave.
    fn report_offers(&self, ui: &mut Ui, t: &Theme, report: &Report, node: &Node, act: &mut Option<Act>) {
        let has = |kind: &str| node.element(kind).is_some();
        let message = match report.target {
            Target::Message { channel, message } | Target::FirstDm { channel, message } => Some((channel, message)),
            _ => None,
        };
        let user = match report.target {
            Target::User { user, .. } => Some(user),
            _ => message.and_then(|(c, m)| self.store.message(c, m)).map(|m| m.author.id),
        };
        let channel = message.map(|m| m.0);
        let mut offers: Vec<(String, String, &str, bool, Look, Act)> = Vec::new();
        if let Some(user) = user {
            let name = self.store.users.get(&user).map(|u| crate::streamer::name(u).into_owned()).unwrap_or_default();
            let relation = self.store.relationships.get(&user);
            let blocked = relation.is_some_and(|r| r.kind == 2);
            if has("ignore_users") {
                let done = blocked || relation.is_some_and(|r| r.user_ignored);
                offers.push((trf("Ignore {username}", &[("username", &name)]), tr("Get space without letting them know").into(), if done { "Ignored" } else { "Ignore" }, done, Look::Primary, Act::Ignore(user)));
            }
            if has("block_users") {
                offers.push((trf("Block {username}", &[("username", &name)]), tr("Stop seeing their messages").into(), if blocked { "Blocked" } else { "Block" }, blocked, Look::Critical, Act::Block(user)));
            }
            // (Muting is offered where ignoring isn't, and only for a DM that exists.)
            let dm = self.store.channels.values().find(|c| c.kind == discord::model::channel_kind::DM && c.recipients.first().is_some_and(|u| u.id == user)).map(|c| c.id);
            if let Some(dm) = dm.filter(|_| has("mute_users") && !has("ignore_users")) {
                let done = report.muted || self.store.muted_channels.contains(&dm);
                offers.push((trf("Mute {username}", &[("username", &name)]), tr("Stop seeing their message notifications").into(), if done { "Muted" } else { "Mute" }, done, Look::Primary, Act::Mute(dm)));
            }
        }
        if let Some((c, m)) = message.filter(|_| has("delete_message")) {
            let in_server = self.store.channels.get(&c).is_some_and(|c| c.guild_id.is_some());
            if in_server && channel.is_some_and(|c| self.can_manage_messages(c)) {
                let done = report.deleted || self.store.message(c, m).is_none_or(|m| m.meta.deleted);
                offers.push((tr("Delete message").into(), tr("Prevents others from seeing this message").into(), if done { "Deleted" } else { "Delete" }, done, Look::Critical, Act::Delete(c, m)));
            }
        }
        if let Target::Guild(guild) = report.target {
            if let Some(g) = self.store.guilds.get(&guild).filter(|_| has("leave_guild")) {
                let done = report.leaving;
                offers.push((tr("Leave the server").into(), trf("Leaves {guildName}", &[("guildName", &g.guild.name)]), if done { "Left Server" } else { "Leave" }, done, Look::Critical, Act::Leave));
            }
        }
        if offers.is_empty() {
            return;
        }
        ui.add_space(12.0);
        heading(ui, t, tr("More you can do"));
        for (title, description, label, done, look, offer) in offers {
            card(ui, t, |ui| {
                ui.horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if Button::new(look, label).size(super::button::Size::Sm).enabled(!done).show(ui, t).clicked() {
                            *act = Some(offer);
                        }
                        ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                            ui.add(egui::Label::new(RichText::new(title).font(crate::style::medium(14.0)).color(t.header_primary)).wrap());
                            ui.add(egui::Label::new(RichText::new(description).size(12.0).color(t.text_muted)).wrap());
                        });
                    });
                });
            });
            ui.add_space(6.0);
        }
    }
}

/// The page's checkboxes, choices, text boxes and notice.
fn report_inputs(ui: &mut Ui, t: &Theme, answers: &mut Answers, node: &Node) {
    for e in &node.elements {
        match e.kind.as_str() {
            "checkbox" => {
                ui.add_space(8.0);
                for (value, label, description, _) in checkbox_options(e) {
                    let on = answers.picked.iter().any(|p| p.0 == value);
                    if choice_row(ui, t, &label, description.as_deref(), on, false) {
                        if on {
                            answers.picked.retain(|p| p.0 != value);
                        } else {
                            answers.picked.push((value, label));
                        }
                    }
                }
            }
            "radio_group" | "dropdown" | "country_select" => {
                ui.add_space(8.0);
                required_heading(ui, t, field(e, "title"), e.should_submit_data);
                for (value, label) in options(e) {
                    if choice_row(ui, t, &label, None, answers.inputs.get(&e.name) == Some(&value), true) {
                        answers.inputs.insert(e.name.clone(), value);
                    }
                }
            }
            "free_text" => {
                ui.add_space(8.0);
                required_heading(ui, t, field(e, "title"), e.should_submit_data);
                if let Some(d) = e.data["description"].as_str() {
                    ui.add(egui::Label::new(RichText::new(d).size(14.0).color(t.text_muted)).wrap());
                }
                let mut text = answers.inputs.get(&e.name).cloned().unwrap_or_default();
                let rows = e.data["rows"].as_u64().unwrap_or(1) as usize;
                let edit = if rows <= 1 { egui::TextEdit::singleline(&mut text) } else { egui::TextEdit::multiline(&mut text).desired_rows(rows) };
                let limit = e.data["character_limit"].as_u64().map_or(usize::MAX, |n| n as usize);
                if ui.add(edit.char_limit(limit).hint_text(field(e, "placeholder")).desired_width(f32::INFINITY)).changed() {
                    answers.inputs.insert(e.name.clone(), text);
                }
                if let Some(s) = e.data["subtitle"].as_str() {
                    ui.add(egui::Label::new(RichText::new(s).size(12.0).color(t.text_muted)).wrap());
                }
            }
            _ => {}
        }
    }
    if let Some(e) = node.element("inline_notice").filter(|e| notice_shown(e, node, answers)) {
        ui.add_space(8.0);
        card(ui, t, |ui| ui.add(egui::Label::new(RichText::new(field(e, "body")).size(14.0).color(t.text_normal)).wrap()));
    }
}

pub(super) fn choice_row(ui: &mut Ui, t: &Theme, label: &str, description: Option<&str>, on: bool, radio: bool) -> bool {
    let width = ui.available_width();
    let inner = ui.horizontal(|ui| {
        let (r, _) = ui.allocate_exact_size(vec2(22.0, 22.0), Sense::hover());
        if radio {
            ui.painter().circle_stroke(r.center(), 9.0, Stroke::new(2.0_f32, if on { t.accent } else { t.interactive_normal }));
            if on {
                ui.painter().circle_filled(r.center(), 5.0, t.accent);
            }
        } else {
            super::guild_menu::paint_check(ui, t, r.shrink(1.0), on);
        }
        ui.vertical(|ui| {
            ui.set_width(width - 40.0);
            ui.add(egui::Label::new(RichText::new(label).size(15.0).color(t.header_primary)).selectable(false).wrap());
            if let Some(d) = description {
                ui.add(egui::Label::new(RichText::new(d).size(12.0).color(t.text_muted)).selectable(false).wrap());
            }
        });
    });
    let resp = ui.interact(inner.response.rect, ui.id().with(("report_choice", label)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
    super::a11y(&resp, if radio { egui::WidgetType::RadioButton } else { egui::WidgetType::Checkbox }, label);
    ui.add_space(6.0);
    resp.clicked()
}

fn localised(e: &Element) -> bool {
    e.data["is_localized"] == true
}

fn field<'a>(e: &'a Element, key: &str) -> &'a str {
    e.data[key].as_str().unwrap_or_default()
}

fn heading(ui: &mut Ui, t: &Theme, text: &str) {
    if !text.is_empty() {
        ui.add(egui::Label::new(bold(text).size(13.0).color(t.header_secondary)).wrap());
        ui.add_space(4.0);
    }
}

fn required_heading(ui: &mut Ui, t: &Theme, title: &str, required: bool) {
    let title = if required { format!("{title} *") } else { title.to_string() };
    heading(ui, t, &title);
}

fn card<R>(ui: &mut Ui, t: &Theme, body: impl FnOnce(&mut Ui) -> R) {
    Frame::none().fill(t.bg_secondary).rounding(8.0).inner_margin(12.0).show(ui, |ui| {
        ui.set_width(ui.available_width());
        body(ui);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn menu() -> Menu {
        parse_menu(json!({
            "name": "message", "version": "1.0", "variant": "3", "language": "en-GB",
            "root_node_id": 1, "success_node_id": 9, "fail_node_id": 10,
            "nodes": {
                "1": { "id": 1, "children": [["Spam", 2]] },
                "2": { "id": 2, "elements": [{ "type": "skip", "name": "s" }], "button": { "type": "next", "target": 3 } },
                "3": { "id": 3, "button": { "type": "next", "target": 4 }, "elements": [
                    { "type": "checkbox", "name": "why", "should_submit_data": true, "data": [["a", "Ads", "", false], ["b", "Bots", null, true]] },
                    { "type": "radio_group", "name": "when", "should_submit_data": true, "data": { "options": [{ "label": "Now", "value": "now" }] } }
                ] },
                "4": { "id": 4, "button": { "type": "submit" }, "elements": [{ "type": "breadcrumbs", "name": "b" }] },
                "9": { "id": 9, "button": { "type": "done" } }
            }
        }))
        .unwrap()
    }

    fn walked(menu: &Menu) -> Walk {
        let mut walk = Walk { current: menu.root_node_id, ..Default::default() };
        walk.advance(menu, "Spam", 2);
        walk.answers.inputs.insert("when".into(), "now".into());
        walk.advance(menu, "", 4);
        walk
    }

    #[test]
    fn a_skip_page_is_passed_over_and_left_out_of_the_path() {
        let menu = menu();
        let walk = walked(&menu);
        assert_eq!(walk.history.iter().map(|s| s.node).collect::<Vec<_>>(), [1, 3]);
        assert_eq!(walk.current, 4);
        assert_eq!(walk.breadcrumb_lines(), ["Spam", "Bots"]);
    }

    #[test]
    fn the_report_names_the_path_the_answers_and_the_thing() {
        let menu = menu();
        let body = walked(&menu).body(&menu, Target::Message { channel: Id(5), message: Id(6) });
        assert_eq!(
            body,
            json!({
                "version": "1.0", "variant": "3", "language": "en-GB", "breadcrumbs": [1, 3, 4],
                "elements": { "why": ["b"], "when": "now" },
                "name": "message", "channel_id": "5", "message_id": "6"
            })
        );
        let user = Target::User { user: Id(7), guild: None };
        assert_eq!(user.fields(), [("user_id", Id(7))]);
    }

    #[test]
    fn back_restores_the_page_and_its_answers() {
        let menu = menu();
        let mut walk = walked(&menu);
        walk.back();
        assert_eq!((walk.current, walk.answers.inputs.get("when").map(String::as_str)), (3, Some("now")));
    }

    #[test]
    fn next_waits_for_every_required_answer() {
        let menu = menu();
        let node = menu.node(3).unwrap();
        let mut answers = defaults(node);
        assert!(unanswered(node, &answers));
        answers.inputs.insert("when".into(), "now".into());
        assert!(!unanswered(node, &answers));
        answers.picked.clear();
        assert!(unanswered(node, &answers));
    }

    #[test]
    fn a_notice_shows_for_the_value_it_names() {
        let notice = Element { kind: "inline_notice".into(), data: json!({ "visible_when": { "element_type": "radio_group", "value": "now" } }), ..Default::default() };
        let node = Node { elements: vec![Element { kind: "radio_group".into(), name: "when".into(), ..Default::default() }], ..Default::default() };
        let mut answers = Answers::default();
        assert!(!notice_shown(&notice, &node, &answers));
        answers.inputs.insert("when".into(), "now".into());
        assert!(notice_shown(&notice, &node, &answers));
    }

    #[test]
    fn forwarding_a_message_that_is_not_spam_submits_the_root_page_alone() {
        let menu = parse_menu(json!({ "version": "1.0", "variant": "v", "root_node_id": 5, "success_node_id": 6, "nodes": { "5": { "id": 5 } } })).unwrap();
        let body = not_spam_body(&menu, Id(2), Id(3));
        assert_eq!(body, json!({ "version": "1.0", "variant": "v", "language": "en", "breadcrumbs": [5], "elements": {}, "name": "first_dm", "channel_id": "2", "message_id": "3" }));
    }
}
