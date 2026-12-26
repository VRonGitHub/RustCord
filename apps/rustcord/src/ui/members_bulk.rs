//! The Members table's selection, bulk ban and column filters, as Discord's
//! Members page has them. (Its bulk kick, timeout and role actions are behind
//! an experiment that is off for everyone.)

use std::collections::BTreeSet;

use chrono::{DateTime, Local, Months, NaiveDate, TimeZone, Utc};
use discord::model::{Id, Role};
use eframe::egui::{self, vec2, Margin, Rect, RichText, Sense, TextEdit, Ui};
use reqwest::Method;
use serde_json::{json, Value};

use super::button::{Button, Look, Size};
use super::moderation::{label, modal, radio_row, text_box, BAN_HISTORY, BAN_REASONS};
use crate::app::RustCord;
use crate::i18n::{tr, trf};
use crate::store::RoleRank;
use crate::style::{icon, Theme};

const BAN_MEMBERS: u64 = 1 << 2;
const MANAGE_GUILD: u64 = 1 << 5;
/// "Unusual DM activity" counts for two days after Discord's mark.
const DM_ACTIVITY_MS: i64 = 2 * 86_400_000;
/// Discord's epoch, which account ids count from.
const EPOCH_MS: i64 = 1_420_070_400_000;
/// The date filters' choices after "All": (label, hours, months).
const SINCE: [(&str, i64, u32); 6] = [("Past 1 hr", 1, 0), ("Past 24 hrs", 24, 0), ("Past 7 days", 168, 0), ("Past 2 weeks", 336, 0), ("Past 4 weeks", 672, 0), ("Past 3 months", 0, 3)];
/// "Other Join Methods": Discord's join source types and their names.
const SOURCES: [(u64, &str); 6] = [(3, "Server Discovery"), (6, "Vanity URL"), (1, "Bot Invite"), (4, "Student Hub"), (7, "Manual Verification"), (8, "Linked Channel")];

/// What the column headings filter by.
#[derive(Clone, Default, PartialEq, Debug)]
pub struct Filters {
    pub roles: BTreeSet<Id>,
    pub unusual_dm: bool,
    pub timed_out: bool,
    pub unusual_account: bool,
    pub quarantined: bool,
    /// When they joined this server, and Discord.
    pub joined: Option<Since>,
    pub age: Option<Since>,
    pub invite: String,
    pub source: Option<u64>,
}

/// A date filter's choice: one of [`SINCE`], or Discord's Custom Range with
/// its two dates as typed (`YYYY-MM-DD`).
#[derive(Clone, PartialEq, Debug)]
pub enum Since {
    Preset(usize),
    Custom { after: String, before: String },
}

/// Local midnight of a typed date, in Unix milliseconds.
fn day_ms(date: &str) -> Option<i64> {
    let day = NaiveDate::parse_from_str(date.trim(), "%Y-%m-%d").ok()?;
    Local.from_local_datetime(&day.and_hms_opt(0, 0, 0)?).earliest().map(|d| d.timestamp_millis())
}

/// From when, and until when, a date filter looks. (Like Discord's, a range
/// with no "After Date" filters nothing.)
fn bounds(since: &Since, now: DateTime<Utc>) -> Option<(i64, Option<i64>)> {
    match since {
        Since::Preset(choice) => {
            let (_, hours, months) = *SINCE.get(*choice)?;
            let at = now.checked_sub_months(Months::new(months))? - chrono::Duration::hours(hours);
            Some((at.timestamp_millis(), None))
        }
        Since::Custom { after, before } => Some((day_ms(after)?, day_ms(before))),
    }
}

fn range<T: serde::Serialize>(gte: T, lte: Option<T>) -> Value {
    match lte {
        Some(lte) => json!({ "gte": gte, "lte": lte }),
        None => json!({ "gte": gte }),
    }
}

impl Filters {
    /// Add these filters to a members-search body, where Discord's page puts them.
    pub fn apply(&self, body: &mut Value, now: DateTime<Utc>) {
        if !self.roles.is_empty() {
            body["and_query"]["role_ids"] = json!({ "and_query": self.roles.iter().map(Id::to_string).collect::<Vec<_>>() });
        }
        let mut safety = serde_json::Map::new();
        if self.unusual_dm {
            safety.insert("unusual_dm_activity_until".into(), json!({ "range": { "gte": now.timestamp_millis() - DM_ACTIVITY_MS } }));
        }
        if self.timed_out {
            safety.insert("communication_disabled_until".into(), json!({ "range": { "gte": now.timestamp_millis() } }));
        }
        if self.unusual_account {
            safety.insert("unusual_account_activity".into(), json!(true));
        }
        if self.quarantined {
            safety.insert("automod_quarantined_username".into(), json!(true));
        }
        if !safety.is_empty() {
            body["or_query"]["safety_signals"] = Value::Object(safety);
        }
        if let Some((gte, lte)) = self.joined.as_ref().and_then(|c| bounds(c, now)) {
            body["and_query"]["guild_joined_at"] = json!({ "range": range(gte, lte) });
        }
        if let Some((gte, lte)) = self.age.as_ref().and_then(|c| bounds(c, now)) {
            // Account ids count time from Discord's epoch.
            let first = |ms: i64| (((ms - EPOCH_MS).max(0) as u64) << 22).to_string();
            body["and_query"]["user_id"]["range"] = range(first(gte), lte.map(first));
        }
        let invite = self.invite.trim();
        if !invite.is_empty() {
            body["and_query"]["source_invite_code"] = json!({ "or_query": [invite] });
        }
        if let Some(source) = self.source {
            body["and_query"]["join_source_type"] = json!({ "or_query": [source] });
        }
    }
}

/// Banning many at once takes Manage Server as well as Ban Members.
pub fn can_ban(perms: u64) -> bool {
    perms & (MANAGE_GUILD | BAN_MEMBERS) == MANAGE_GUILD | BAN_MEMBERS
}

/// The bulk ban's dialog: `reason` indexes `BAN_REASONS`; `error` once Ban
/// was pressed without one.
pub struct Dialog {
    guild: Id,
    users: Vec<Id>,
    reason: Option<usize>,
    other: String,
    history: u32,
    error: bool,
}

/// The open dialog and the request in flight (kept in `Moderation`, so an
/// answer is told even after leaving the page).
#[derive(Default)]
pub struct Bulk {
    dialog: Option<Dialog>,
    pending: Option<String>,
    seq: u64,
}

impl RustCord {
    /// Tell of a ban request that failed; its outcome otherwise comes over
    /// the gateway.
    fn bulk_poll(&mut self) {
        let Some(tag) = self.moderation.bulk.pending.clone() else { return };
        let Some(result) = self.api_take(&tag) else { return };
        self.moderation.bulk.pending = None;
        self.moderation.bulk.dialog = None;
        if let Err(e) = result {
            self.toast_failure(format!("{}: {e}", tr("Mass ban failed")));
        }
    }

    /// `GUILD_BULK_BAN_UPDATE`: how a bulk ban went.
    pub(crate) fn bulk_ban_done(&mut self, d: &Value) {
        let Some(guild) = Id::from_value(&d["guild_id"]) else { return };
        let list = |k: &str| d["bulk_ban"][k].as_array().into_iter().flatten().filter_map(Id::from_value).collect::<Vec<_>>();
        let (banned, failed) = (list("banned_users"), list("failed_users"));
        if banned.is_empty() && !failed.is_empty() {
            self.toast_failure(tr("Mass ban failed").to_string());
        } else {
            self.toast_success(tr("Mass ban succesful").to_string());
        }
        if let Some(page) = self.guild_pages.members.as_mut().filter(|m| m.guild == guild) {
            page.drop_members(&banned);
            page.selected.clear();
        }
    }

    /// The bulk ban dialog (called once per frame).
    pub(super) fn bulk_ui(&mut self, ctx: &egui::Context) {
        self.bulk_poll();
        let Some(mut d) = self.moderation.bulk.dialog.take() else { return };
        let t = self.theme.clone();
        let free = self.moderation.bulk.pending.is_none();
        let mut close = ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        let n = d.users.len();
        let title = trf(if n == 1 { "Ban {count} member?" } else { "Ban {count} members?" }, &[("count", &n)]);
        let a = modal(ctx, &t, &title, ("Ban", Look::Critical, free), |ui| {
            label(ui, &t, "Reason for Ban");
            for (i, text) in BAN_REASONS.iter().enumerate() {
                if radio_row(ui, &t, text, d.reason == Some(i)) {
                    d.reason = Some(i);
                    d.error = false;
                }
            }
            if d.reason == Some(BAN_REASONS.len() - 1) {
                ui.add_space(8.0);
                if text_box(ui, &t, egui::Id::new("bulk_ban_reason"), &mut d.other, "", 3, 512).changed() {
                    d.error = false;
                }
            }
            if d.error {
                ui.add_space(6.0);
                ui.label(RichText::new(tr("Ban reason must be provided")).size(13.0).color(t.danger));
            }
            ui.add_space(20.0);
            label(ui, &t, "Delete Message History");
            let current = BAN_HISTORY.iter().find(|(s, _)| *s == d.history).map_or("", |(_, l)| *l);
            crate::ui::select::Select::from_id_salt("bulk_ban_history").width(392.0).field_height(40.0).selected_text(tr(current)).show_ui(ui, |ui| {
                for (s, text) in BAN_HISTORY {
                    crate::ui::select::option_value(ui, &mut d.history, s, tr(text));
                }
            });
        });
        close |= a.cancel;
        let mut sent = false;
        if a.go {
            let why = match d.reason {
                Some(i) if i + 1 < BAN_REASONS.len() => Some(tr(BAN_REASONS[i]).to_string()),
                Some(_) => Some(d.other.trim().to_string()).filter(|s| !s.is_empty()),
                None => None,
            };
            match why {
                Some(why) => {
                    self.moderation.bulk.seq += 1;
                    let tag = format!("bulk:{}", self.moderation.bulk.seq);
                    let body = json!({ "user_ids": d.users.iter().map(Id::to_string).collect::<Vec<_>>(), "delete_message_seconds": d.history });
                    self.api_reason(&tag, Method::POST, format!("/guilds/{}/bulk-ban/v2", d.guild), Some(body), &why);
                    self.moderation.bulk.pending = Some(tag);
                    sent = true;
                }
                None => d.error = true,
            }
        }
        // The dialog stays (its button off) until Discord answers.
        if sent || !close {
            self.moderation.bulk.dialog = Some(d);
        }
    }

    /// "{n} members selected" and the ban for them.
    pub(super) fn bulk_bar(&mut self, ui: &mut Ui, t: &Theme, guild: Id) {
        let Some(page) = self.guild_pages.members.as_mut() else { return };
        let n = page.selected.len();
        if n == 0 {
            return;
        }
        let (mut ban, mut clear) = (false, false);
        egui::Frame::none().inner_margin(Margin::symmetric(32.0, 6.0)).show(ui, |ui| {
            ui.horizontal(|ui| {
                let text = trf(if n == 1 { "{count} member selected" } else { "{count} members selected" }, &[("count", &n)]);
                ui.label(RichText::new(text).size(14.0).color(t.header_primary));
                if ui.link(RichText::new(tr("Clear selection")).size(14.0)).clicked() {
                    clear = true;
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ban = Button::new(Look::Critical, "Ban Members").size(Size::Sm).show(ui, t).clicked();
                });
            });
        });
        if ban && self.moderation.bulk.pending.is_none() {
            let users = page.selected.iter().copied().collect();
            self.moderation.bulk.dialog = Some(Dialog { guild, users, reason: None, other: String::new(), history: 3600, error: false });
        }
        if clear {
            page.selected.clear();
        }
    }
}

/// A column heading that opens its filters below; `on` marks it as filtering.
pub(super) fn filter_heading(ui: &mut Ui, t: &Theme, at: Rect, text: &str, on: bool, body: impl FnOnce(&mut Ui)) {
    let id = ui.make_persistent_id(("members_filter", text));
    let font = crate::style::bold_font(12.5);
    let color = if on { t.text_link } else { t.header_secondary };
    let name = ui.painter().text(at.left_center(), egui::Align2::LEFT_CENTER, tr(text), font, color);
    ui.painter().text(name.right_center() + vec2(10.0, 0.0), egui::Align2::CENTER_CENTER, icon::FILTERS, crate::style::icon_font(11.0), if on { t.accent } else { t.text_muted });
    let hit = ui.interact(name.expand2(vec2(14.0, 8.0)).translate(vec2(10.0, 0.0)), id.with("hit"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
    if hit.clicked() {
        ui.memory_mut(|m| m.toggle_popup(id));
    }
    egui::popup_below_widget(ui, id, &hit, egui::PopupCloseBehavior::CloseOnClickOutside, |ui| {
        ui.set_min_width(220.0);
        ui.spacing_mut().item_spacing.y = 0.0;
        body(ui);
    });
}

/// A row of a filter list, ticked when `on`.
fn choice(ui: &mut Ui, t: &Theme, text: &str, on: bool) -> bool {
    super::ctx_row(ui, t, None, text, on.then_some(icon::CHECK), false, true).clicked()
}

/// "All", the date ranges and Custom Range. True when a date was typed into
/// (searches wait for typing to stop).
pub(super) fn since_menu(ui: &mut Ui, t: &Theme, value: &mut Option<Since>) -> bool {
    if choice(ui, t, "All", value.is_none()) {
        *value = None;
    }
    for (i, (text, ..)) in SINCE.iter().enumerate() {
        if choice(ui, t, text, *value == Some(Since::Preset(i))) {
            *value = Some(Since::Preset(i));
        }
    }
    let custom = matches!(value, Some(Since::Custom { .. }));
    if choice(ui, t, "Custom Range", custom) && !custom {
        *value = Some(Since::Custom { after: String::new(), before: String::new() });
    }
    let mut typed = false;
    if let Some(Since::Custom { after, before }) = value {
        for (name, date) in [("After Date", after), ("Before Date", before)] {
            ui.add_space(4.0);
            ui.label(RichText::new(tr(name)).size(12.0).color(t.text_muted));
            typed |= ui.add(TextEdit::singleline(date).hint_text("YYYY-MM-DD").char_limit(10).desired_width(204.0)).changed();
        }
    }
    typed
}

pub(super) fn signals_menu(ui: &mut Ui, t: &Theme, f: &mut Filters) {
    for (text, on) in [("Unusual DM Activity", &mut f.unusual_dm), ("Timed Out", &mut f.timed_out), ("Unusual Account Activity", &mut f.unusual_account), ("Quarantined", &mut f.quarantined)] {
        if choice(ui, t, text, *on) {
            *on = !*on;
        }
    }
}

pub(super) fn roles_menu(ui: &mut Ui, t: &Theme, roles: &[Role], guild: Id, f: &mut Filters) {
    let id = ui.make_persistent_id("members_role_search");
    let mut search: String = ui.data(|d| d.get_temp(id)).unwrap_or_default();
    ui.add(TextEdit::singleline(&mut search).hint_text(tr("Select a role")).desired_width(204.0));
    ui.add_space(4.0);
    let q = search.to_lowercase();
    ui.data_mut(|d| d.insert_temp(id, search));
    let mut shown: Vec<&Role> = roles.iter().filter(|r| r.id != guild && r.name.to_lowercase().contains(&q)).collect();
    shown.sort_by_key(|r| std::cmp::Reverse(RoleRank::of(r)));
    crate::ui::scroll::vertical().max_height(260.0).min_scrolled_height(260.0).show(ui, |ui| {
        for r in shown {
            if choice(ui, t, &r.name, f.roles.contains(&r.id)) && !f.roles.remove(&r.id) {
                f.roles.insert(r.id);
            }
        }
    });
}

/// Invite code, the server's invites and the other ways in. True when the
/// code was typed into (searches wait for typing to stop).
pub(super) fn join_menu(ui: &mut Ui, t: &Theme, invites: Option<&Result<Vec<String>, String>>, f: &mut Filters) -> bool {
    let typed = ui.add(TextEdit::singleline(&mut f.invite).hint_text(tr("Enter invite code...")).desired_width(204.0)).changed();
    if typed {
        f.source = None;
    }
    ui.add_space(4.0);
    if choice(ui, t, "All", f.invite.is_empty() && f.source.is_none()) {
        (f.invite, f.source) = (String::new(), None);
    }
    match invites {
        Some(Ok(codes)) => {
            crate::ui::scroll::vertical().max_height(150.0).min_scrolled_height(150.0).show(ui, |ui| {
                for code in codes {
                    if choice(ui, t, code, f.invite == *code) {
                        (f.invite, f.source) = (code.clone(), None);
                    }
                }
            });
        }
        Some(Err(e)) => {
            ui.label(RichText::new(e).size(12.0).color(t.danger));
        }
        None => {
            ui.spinner();
        }
    }
    ui.add_space(4.0);
    ui.label(RichText::new(tr("Other Join Methods")).size(12.0).color(t.text_muted));
    for (source, text) in SOURCES {
        if choice(ui, t, text, f.source == Some(source)) {
            f.source = (f.source != Some(source)).then_some(source);
            f.invite.clear();
        }
    }
    typed
}

/// The Signals column's marks: (glyph, what it means, urgent).
pub(super) fn signals(unusual_dm: Option<DateTime<Utc>>, timeout: Option<DateTime<Utc>>, spammer: bool, member_flags: u64, now: DateTime<Utc>) -> Vec<(&'static str, &'static str, bool)> {
    let mut out = Vec::new();
    if unusual_dm.is_some_and(|u| u.timestamp_millis() >= now.timestamp_millis() - DM_ACTIVITY_MS) {
        out.push((icon::CHAT, "Sent excessive DMs to non-friend server members in last 24 hrs", false));
    }
    if timeout.is_some_and(|u| u > now) {
        out.push((icon::TIMER, "Timed out for", true));
    }
    if spammer {
        out.push((icon::SHIELD, "Engaged in suspected spam activity", true));
    }
    // AutoMod quarantine: name, profile or server tag.
    if member_flags & (128 | 256 | 1024) != 0 {
        out.push((icon::CHAT_X, "User can't talk in server until they change their member name", false));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_go_where_discord_puts_them() {
        let now = DateTime::parse_from_rfc3339("2026-12-25T00:00:00Z").unwrap().with_timezone(&Utc);
        let f = Filters { roles: [Id(7)].into(), timed_out: true, joined: Some(Since::Preset(1)), age: Some(Since::Preset(0)), source: Some(6), ..Default::default() };
        let mut body = json!({ "or_query": {}, "and_query": { "user_id": { "or_query": ["1"] } } });
        f.apply(&mut body, now);
        assert_eq!(body["and_query"]["role_ids"], json!({ "and_query": ["7"] }));
        assert_eq!(body["or_query"]["safety_signals"]["communication_disabled_until"]["range"]["gte"], json!(now.timestamp_millis()));
        assert_eq!(body["and_query"]["guild_joined_at"]["range"]["gte"], json!(now.timestamp_millis() - 86_400_000));
        let first = ((now.timestamp_millis() - 3_600_000 - EPOCH_MS) as u64) << 22;
        assert_eq!(body["and_query"]["user_id"], json!({ "or_query": ["1"], "range": { "gte": first.to_string() } }));
        assert_eq!(body["and_query"]["join_source_type"], json!({ "or_query": [6] }));
        let mut plain = json!({ "or_query": {}, "and_query": {} });
        Filters::default().apply(&mut plain, now);
        assert_eq!(plain, json!({ "or_query": {}, "and_query": {} }));
    }

    #[test]
    fn a_custom_range_needs_its_after_date() {
        let now = Utc::now();
        let day = |d| day_ms(d).unwrap();
        let range = |after: &str, before: &str| Some(Since::Custom { after: after.into(), before: before.into() });
        let mut body = json!({ "and_query": {} });
        Filters { joined: range("2026-01-02", "2026-02-03"), age: range("", "2026-02-03"), ..Default::default() }.apply(&mut body, now);
        assert_eq!(body["and_query"], json!({ "guild_joined_at": { "range": { "gte": day("2026-01-02"), "lte": day("2026-02-03") } } }));
        assert_eq!(bounds(&range("2026-01-02", "2026-0").unwrap(), now), Some((day("2026-01-02"), None)));
    }

    #[test]
    fn banning_many_needs_both_permissions() {
        assert!(!can_ban(BAN_MEMBERS) && !can_ban(MANAGE_GUILD));
        assert!(can_ban(MANAGE_GUILD | BAN_MEMBERS));
    }
}
