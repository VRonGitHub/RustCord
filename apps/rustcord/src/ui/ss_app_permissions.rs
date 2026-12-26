//! An app's page under Integrations: which roles, members and channels may use
//! its commands, for the whole app and command by command (the web client's
//! `/applications/{app}/guilds/{guild}/commands/{id}/permissions`, where the
//! app's own id stands for the whole app).

use super::super::expression_pages::{dialog, Calls};
use super::super::{Act, Btn, Theme};
use super::Call;
use crate::app::RustCord;
use crate::i18n::{tr, trf};
use crate::store::{RoleRank, Store};
use crate::style::{bold, icon, icon_font, overlay};
use discord::model::{channel_kind, permissions, Id};
use eframe::egui::{self, pos2, vec2, Align, Align2, CursorIcon, FontId, Frame, Layout, Margin, RichText, Sense, Ui};
use reqwest::Method;
use serde_json::{json, Value};
use std::time::Instant;

/// What an entry is about (Discord's ApplicationCommandPermissionType).
pub(super) const ROLE: u8 = 1;
const USER: u8 = 2;
const CHANNEL: u8 = 3;
/// The most entries one list holds.
const MAX_ENTRIES: usize = 100;
const USE_APPLICATION_COMMANDS: u64 = 1 << 31;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Entry {
    pub(super) id: Id,
    pub(super) kind: u8,
    pub(super) allow: bool,
}

impl Entry {
    fn key(&self) -> (u8, Id) {
        (self.kind, self.id)
    }
}

/// Discord's stand-in id for "All Channels".
fn all_channels(g: Id) -> Id {
    Id(g.0.saturating_sub(1))
}

fn parse(list: &Value) -> Vec<Entry> {
    let entry = |v: &Value| {
        let kind = v.get("type").and_then(Value::as_u64).filter(|k| (1..=3).contains(k))? as u8;
        Some(Entry { id: v.get("id").and_then(Id::from_value)?, kind, allow: v.get("permission").and_then(Value::as_bool)? })
    };
    list.as_array().into_iter().flatten().filter_map(entry).collect()
}

/// An app's list always shows @everyone and All Channels, allowed unless said
/// otherwise.
fn with_defaults(g: Id, mut list: Vec<Entry>) -> Vec<Entry> {
    for d in [Entry { id: g, kind: ROLE, allow: true }, Entry { id: all_channels(g), kind: CHANNEL, allow: true }] {
        if !list.iter().any(|e| e.key() == d.key()) {
            list.push(d);
        }
    }
    list
}

/// The PUT body. An app's own list leaves out the two defaults while they
/// still allow; a command's is sent whole.
fn body(g: Id, list: &[Entry], app_wide: bool) -> Value {
    let implied = |e: &Entry| app_wide && e.allow && (e.key() == (ROLE, g) || e.key() == (CHANNEL, all_channels(g)));
    json!({ "permissions": list.iter().filter(|e| !implied(e)).map(|e| json!({ "id": e.id.to_string(), "type": e.kind, "permission": e.allow })).collect::<Vec<_>>() })
}

/// The same entries, in any order.
fn same(a: &[Entry], b: &[Entry]) -> bool {
    a.len() == b.len() && a.iter().all(|e| b.contains(e))
}

/// You, as the permission rules see you.
struct Me {
    guild: Id,
    user: Id,
    roles: Vec<Id>,
    /// Your server-wide permissions.
    perms: u64,
    owner: bool,
}

/// What a list says about you: your own entry, else any of your roles that
/// allows, else @everyone's.
fn rule(me: &Me, list: &[Entry]) -> Option<bool> {
    let find = |kind: u8, id: Id| list.iter().find(|e| e.key() == (kind, id)).map(|e| e.allow);
    if let Some(own) = find(USER, me.user) {
        return Some(own);
    }
    let mine: Vec<bool> = me.roles.iter().filter_map(|r| find(ROLE, *r)).collect();
    if !mine.is_empty() {
        return Some(mine.contains(&true));
    }
    find(ROLE, me.guild)
}

/// Whether you may change a list: only while you could still use what it
/// governs. `required` is a command's default member permissions.
fn may_edit(me: &Me, app: &[Entry], command: Option<&[Entry]>, required: Option<u64>) -> bool {
    if me.owner || me.perms & permissions::ADMINISTRATOR != 0 {
        return true;
    }
    if let Some(allow) = command.and_then(|c| rule(me, c)) {
        return allow;
    }
    rule(me, app) != Some(false) && required.is_none_or(|r| r != 0 && me.perms & r == r)
}

/// Why a change is refused: it would take your own access away.
fn lockout_text(removed: bool, e: &Entry, me: &Me, name: &str) -> String {
    if removed && e.kind == USER {
        tr("You cannot remove the permission for yourself because it will remove your access. Grant access to a role you have or allow @everyone before trying again.").to_string()
    } else if removed {
        trf("You cannot remove the permission for {name} because it will remove your access as well. Grant access to another role or yourself before trying again.", &[("name", &name)])
    } else if e.key() == (USER, me.user) {
        tr("Cannot modify permission to deny yourself access!").to_string()
    } else {
        trf("You cannot deny access for {name} because it will remove your access as well. Grant access to another role or yourself before trying again.", &[("name", &name)])
    }
}

/// The page's state.
#[derive(Clone, Default)]
pub(super) struct PermsUi {
    /// The command being looked at; none: the whole app.
    command: Option<Id>,
    search: String,
    /// The open list's edits (none: as loaded).
    edited: Option<Vec<Entry>>,
    adding: Option<Adding>,
    /// Why the last change was refused.
    refused: Option<String>,
    /// The "View" of a command's needed permissions is open.
    needed: bool,
}

impl PermsUi {
    pub(super) fn unsaved(&self) -> bool {
        self.edited.is_some()
    }

    pub(super) fn in_command(&self) -> bool {
        self.command.is_some()
    }

    /// Discord has the list now.
    pub(super) fn edited_saved(&mut self) {
        self.edited = None;
    }
}

#[derive(Clone)]
struct Adding {
    channels: bool,
    query: String,
    picked: Vec<(u8, Id)>,
}

/// A command as the list shows it.
struct Command {
    id: Id,
    name: String,
    /// 1 slash command, 2 user, 3 message.
    kind: u64,
    required: Option<u64>,
}

/// Commands a server can use, in Discord's order: menu commands before slash
/// commands, then by name.
fn commands(v: &Value) -> Vec<Command> {
    let allows = |c: &Value, key: &str| c.get(key).and_then(Value::as_array).is_none_or(|a| a.iter().any(|v| v.as_u64() == Some(0)));
    let mut out: Vec<Command> = v["application_commands"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|c| allows(c, "integration_types") && allows(c, "contexts"))
        .filter_map(|c| {
            let kind = c.get("type").and_then(Value::as_u64).unwrap_or(1);
            let name = c.get("name_localized").and_then(Value::as_str).or_else(|| c.get("name").and_then(Value::as_str))?;
            let required = c.get("default_member_permissions").and_then(Value::as_str).and_then(|p| p.parse::<u64>().ok());
            // "0" means administrators only.
            let required = required.map(|p| if p == 0 { permissions::ADMINISTRATOR } else { p });
            Some(Command { id: c.get("id").and_then(Id::from_value)?, name: if kind == 1 { format!("/{name}") } else { name.to_string() }, kind, required })
        })
        .collect();
    out.sort_by(|a, b| b.kind.min(2).cmp(&a.kind.min(2)).then_with(|| a.name.cmp(&b.name)));
    out
}

/// The search box: "/" at the start keeps to slash commands.
fn matches(c: &Command, query: &str) -> bool {
    let (slash, query) = match query.trim().strip_prefix('/') {
        Some(rest) => (true, rest),
        None => (false, query.trim()),
    };
    (!slash || c.kind == 1) && c.name.to_lowercase().contains(&query.to_lowercase())
}

/// The overrides Discord has for one command, or for the app itself.
fn overrides(commands: &Value, command: Id) -> Vec<Entry> {
    commands["permissions"].as_array().into_iter().flatten().find(|p| p.get("id").and_then(Id::from_value) == Some(command)).map(|p| parse(&p["permissions"])).unwrap_or_default()
}

fn tag_app(g: Id, app: Id) -> String {
    format!("ss:app-perms:{g}:{app}")
}

fn tag_commands(g: Id, app: Id) -> String {
    format!("ss:app-commands:{g}:{app}")
}

/// The two lists an app's page reads.
pub(super) fn fetches(g: Id, app: Id) -> [(String, String); 2] {
    [
        (tag_app(g, app), format!("/applications/{app}/guilds/{g}/commands/{app}/permissions")),
        (tag_commands(g, app), format!("/guilds/{g}/application-commands/{app}")),
    ]
}

/// Discord saved a list: show what it answered.
pub(super) fn saved(app: &mut RustCord, g: Id, application: Id, command: Id, answer: &Value) {
    let list = answer["permissions"].clone();
    if command == application {
        if let Some(Ok(v)) = app.api_results.get_mut(&tag_app(g, application)) {
            v["permissions"] = list;
        }
    } else if let Some(Ok(v)) = app.api_results.get_mut(&tag_commands(g, application)) {
        if !v["permissions"].is_array() {
            v["permissions"] = json!([]);
        }
        if let Some(all) = v["permissions"].as_array_mut() {
            all.retain(|p| p.get("id").and_then(Id::from_value) != Some(command));
            all.push(json!({ "id": command.to_string(), "permissions": list }));
        }
    }
}

impl RustCord {
    fn me_for_apps(&self, g: Id) -> Option<Me> {
        let guild = self.store.guilds.get(&g)?;
        let user = self.store.me_id()?;
        Some(Me {
            guild: g,
            user,
            roles: self.store.my_roles.get(&g).cloned().unwrap_or_default(),
            perms: self.store.guild_perms(g),
            owner: guild.guild.owner_id == Some(user),
        })
    }

    fn entry_name(&self, g: Id, kind: u8, id: Id) -> String {
        match kind {
            ROLE if id == g => "@everyone".to_string(),
            ROLE => self.store.guilds.get(&g).and_then(|gs| gs.guild.roles.iter().find(|r| r.id == id)).map(|r| r.name.clone()).unwrap_or_else(|| tr("deleted-role").to_string()),
            USER => {
                let nick = self.store.members.get(&(g, id)).and_then(|m| m.nick.clone());
                let user = self.store.users.get(&id);
                nick.or_else(|| user.map(|u| u.display_name().to_string())).unwrap_or_else(|| id.to_string())
            }
            _ if id == all_channels(g) => tr("All Channels").to_string(),
            _ => self.store.channels.get(&id).map(|c| format!("#{}", Store::channel_label(c))).unwrap_or_else(|| tr("deleted-channel").to_string()),
        }
    }

    /// Whether you may change this entry: not for people and roles above you.
    fn entry_writable(&self, me: &Me, e: &Entry) -> bool {
        let g = me.guild;
        let top = self.store.my_top_role(g);
        match e.kind {
            ROLE => {
                let role = self.store.guilds.get(&g).and_then(|gs| gs.guild.roles.iter().find(|r| r.id == e.id));
                e.id == g || me.owner || role.is_some_and(|r| RoleRank::of(r) < top)
            }
            USER => {
                let owner = self.store.guilds.get(&g).and_then(|gs| gs.guild.owner_id);
                let theirs = self.store.guilds.get(&g).zip(self.store.members.get(&(g, e.id))).map(|(gs, m)| RoleRank::highest(&gs.guild.roles, &m.roles));
                me.owner || (me.perms & USE_APPLICATION_COMMANDS != 0 && owner != Some(e.id) && theirs.is_some_and(|r| r < top))
            }
            _ => e.id == all_channels(g) || self.store.channels.get(&e.id).and_then(|c| self.store.channel_perms(c)).is_some_and(|p| p & permissions::VIEW_CHANNEL != 0),
        }
    }

    /// The order Discord lists entries in: @everyone and All Channels first,
    /// roles from the top, people and channels by name.
    fn sorted_entries(&self, g: Id, list: &[Entry]) -> Vec<Entry> {
        let mut out = list.to_vec();
        out.sort_by_cached_key(|e| {
            let first = e.key() == (ROLE, g) || e.key() == (CHANNEL, all_channels(g));
            let rank = match e.kind {
                ROLE => self.store.guilds.get(&g).and_then(|gs| gs.guild.roles.iter().find(|r| r.id == e.id)).map_or(RoleRank::NONE, RoleRank::of),
                _ => RoleRank::NONE,
            };
            (e.kind, !first, std::cmp::Reverse(rank), self.entry_name(g, e.kind, e.id).to_lowercase())
        });
        out
    }

    /// The app's commands section (its page's header is drawn by the caller).
    pub(super) fn app_permissions(&self, ui: &mut Ui, t: &Theme, acts: &mut Vec<Act>, g: Id, application: Id, s: &mut PermsUi, calls: &mut Calls<Call>) {
        let [(app_tag, app_path), (cmd_tag, cmd_path)] = fetches(g, application);
        let loaded = |tag: &str| match self.api_result(tag) {
            Some(Ok(v)) => Ok(Some(v)),
            Some(Err(e)) => Err(e.clone()),
            None => Ok(None),
        };
        // The app's list answers with its status: 404 means no overrides yet.
        let app = loaded(&app_tag).and_then(|v| match v {
            Some(v) => match v["status"].as_u64() {
                Some(200..=299) => Ok(Some(parse(if v["permissions"].is_array() { &v["permissions"] } else { &v["body"]["permissions"] }))),
                Some(404) => Ok(Some(parse(&v["permissions"]))),
                status => Err(v["body"]["message"].as_str().map_or_else(|| status.unwrap_or(0).to_string(), str::to_string)),
            },
            None => Ok(None),
        });
        let (app, list) = match (app, loaded(&cmd_tag)) {
            (Ok(Some(a)), Ok(Some(c))) => (with_defaults(g, a), c),
            (Err(e), _) | (_, Err(e)) => {
                ui.label(RichText::new(trf("Couldn't load this: {e}", &[("e", &e)])).color(t.danger));
                ui.add_space(8.0);
                if super::super::btn(ui, t, Btn::Secondary, "Try Again", true).clicked() {
                    acts.push(Act::Run(Box::new(move |app: &mut RustCord| {
                        app.api_raw(&app_tag, Method::GET, app_path, None);
                        app.api(&cmd_tag, Method::GET, cmd_path, None);
                    })));
                }
                return;
            }
            _ => {
                super::super::super::chat_placeholder::text_rows(ui, 1, t.text_normal, 4);
                return;
            }
        };
        let Some(me) = self.me_for_apps(g) else { return };
        let all = commands(&list);
        let command = s.command.and_then(|id| all.iter().find(|c| c.id == id));
        let id = command.map_or(application, |c| c.id);
        let original = match command {
            Some(c) => overrides(&list, c.id),
            None => app.clone(),
        };
        let current = s.edited.clone().unwrap_or_else(|| original.clone());

        // Names for listed people RustCord hasn't met.
        let unknown: Vec<Id> = current.iter().filter(|e| e.kind == USER && !self.store.users.contains_key(&e.id) && !self.store.members_requested.contains(&(g, e.id))).map(|e| e.id).collect();
        if !unknown.is_empty() {
            acts.push(Act::Run(Box::new(move |app: &mut RustCord| {
                app.store.members_requested.extend(unknown.iter().map(|u| (g, *u)));
                app.backend.send(crate::backend::Command::RequestMembers { guild: g, users: unknown });
            })));
        }

        if let Some(c) = command {
            if super::super::back_link(ui, t).clicked() {
                if s.edited.is_some() {
                    acts.push(Act::Run(Box::new(|app: &mut RustCord| crate::ui::server_settings::nag_save_bar(&app.ctx))));
                } else {
                    s.command = None;
                    s.needed = false;
                }
            }
            ui.label(bold(&c.name).size(16.0).color(t.header_primary));
        } else {
            ui.label(bold(tr("Command Permissions")).size(16.0).color(t.header_primary));
            super::super::help(ui, t, "Restrict usage of this application's commands to roles, users, and channels.");
        }
        ui.add_space(12.0);

        let required = command.and_then(|c| c.required);
        let access = |list: &[Entry]| match command {
            Some(_) => may_edit(&me, &app, Some(list), required),
            None => may_edit(&me, list, None, None),
        };
        let can = match command {
            Some(_) => may_edit(&me, &app, Some(&original), required),
            None => may_edit(&me, &app, None, None),
        };
        let locked_text = if command.is_some() { "Cannot modify configurations due to not having access to this command" } else { "Cannot modify configurations due to not having access to this application" };
        if let Some(required) = required {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(tr("Members need server permissions to use this command. To override this, add members or roles below.")).size(13.0).color(t.text_muted));
                if super::super::link(ui, "View", t.text_link).clicked() {
                    s.needed = !s.needed;
                }
            });
            if s.needed {
                for p in super::super::PERM_GROUPS.iter().flat_map(|(_, list)| list.iter()).filter(|p| required & p.bit != 0) {
                    ui.label(RichText::new(tr(p.name)).size(14.0).color(t.text_normal));
                }
            }
            ui.add_space(8.0);
        }
        if current.len() > MAX_ENTRIES {
            let n = current.len() - MAX_ENTRIES;
            ui.label(RichText::new(trf("You're at the maximum number of permissions. Remove {n} of them to make further changes.", &[("n", &n)])).color(t.danger));
        }

        // While a save is under way the list stays as it was sent: an edit made
        // now would be dropped once the answer is in.
        let saving = calls.busy(|c| matches!(c, Call::SavePerms(..)));
        if saving {
            ui.disable();
        }
        let mut next: Option<(Vec<Entry>, Entry, bool)> = None;
        let sorted = self.sorted_entries(g, &current);
        let sections = [
            (false, if command.is_some() { "Role & Member Overrides" } else { "Roles & Members" }, "Add Roles or Members", "This command has no role or member overrides"),
            (true, if command.is_some() { "Channel Overrides" } else { "Channels" }, "Add Channels", "This command has no channel overrides"),
        ];
        for (channels, heading, add, none) in sections {
            Frame::none().fill(overlay(0.06)).rounding(8.0).inner_margin(Margin::symmetric(16.0, 10.0)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(bold(tr(heading)).size(14.0).color(t.header_primary));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let enabled = can && current.len() < MAX_ENTRIES;
                        let button = super::super::btn(ui, t, Btn::Secondary, add, enabled);
                        if button.clicked() {
                            s.adding = Some(Adding { channels, query: String::new(), picked: Vec::new() });
                        }
                        if !enabled {
                            button.on_hover_text(tr(if can { "You have reached the maximum number of permission overrides." } else { locked_text }));
                        }
                    });
                });
                let mut any = false;
                for e in sorted.iter().filter(|e| (e.kind == CHANNEL) == channels) {
                    any = true;
                    let writable = can && self.entry_writable(&me, e);
                    let fixed = command.is_none() && (e.key() == (ROLE, g) || e.key() == (CHANNEL, all_channels(g)));
                    let why = if !can {
                        Some(locked_text)
                    } else if writable {
                        None
                    } else {
                        match e.kind {
                            USER if e.id == me.user => Some("Cannot modify permission to deny yourself access!"),
                            USER => Some("Cannot modify permission to explicitly deny a user with a higher role than you!"),
                            ROLE => Some("Cannot modify permission to explicitly deny a role higher or equal to your highest role!"),
                            _ => None,
                        }
                    };
                    ui.horizontal(|ui| {
                        ui.set_min_height(32.0);
                        ui.label(RichText::new(self.entry_name(g, e.kind, e.id)).size(15.0).color(t.text_normal));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            for allow in [true, false] {
                                let r = choice(ui, t, allow, e.allow == allow, writable);
                                if r.clicked() && e.allow != allow {
                                    let changed = Entry { allow, ..*e };
                                    let list = current.iter().map(|x| if x.key() == e.key() { changed } else { *x }).collect();
                                    next = Some((list, changed, false));
                                }
                                if let Some(why) = why {
                                    r.on_hover_text(tr(why));
                                }
                            }
                            if can && !fixed {
                                ui.add_space(8.0);
                                let trash = super::super::icon_button(ui, t, icon::DELETE, true).on_hover_text(tr("Remove this permission configuration entry"));
                                if trash.clicked() {
                                    next = Some((current.iter().copied().filter(|x| x.key() != e.key()).collect(), *e, true));
                                }
                            }
                        });
                    });
                }
                if !any {
                    ui.label(RichText::new(tr(none)).size(14.0).color(t.text_muted));
                }
            });
            ui.add_space(12.0);
        }

        if command.is_none() && !all.is_empty() {
            ui.label(bold(tr("Commands")).size(16.0).color(t.header_primary));
            ui.add_space(8.0);
            let w = ui.available_width();
            super::super::input(ui, t, egui::Id::new("ss_app_command_search"), &mut s.search, "Search", 1, 100, w);
            ui.add_space(8.0);
            for c in all.iter().filter(|c| matches(c, &s.search)) {
                let has = !overrides(&list, c.id).is_empty();
                if command_row(ui, t, c, has) {
                    if s.edited.is_some() {
                        acts.push(Act::Run(Box::new(|app: &mut RustCord| crate::ui::server_settings::nag_save_bar(&app.ctx))));
                    } else {
                        s.command = Some(c.id);
                    }
                }
            }
        } else if command.is_none() {
            super::super::help(ui, t, "This application has no commands.");
        }

        if let Some(adding) = s.adding.as_mut() {
            let out = dialog(ui, t, if adding.channels { "Add Channels" } else { "Add Roles or Members" }, "Add", Btn::Primary, !adding.picked.is_empty(), |ui| {
                self.app_add_body(ui, t, &me, adding, &current);
            });
            if out == Some(true) {
                let added: Vec<Entry> = adding.picked.iter().map(|&(kind, id)| Entry { id, kind, allow: true }).collect();
                if let Some(&first) = added.first() {
                    let mut list = current.clone();
                    list.extend(added);
                    next = Some((list, first, false));
                }
            }
            if out.is_some() {
                s.adding = None;
            }
        }

        if let Some((list, about, removed)) = next {
            if access(&list) {
                s.edited = (!same(&list, &original)).then_some(list);
            } else {
                s.refused = Some(lockout_text(removed, &about, &me, &self.entry_name(g, about.kind, about.id)));
            }
        }
        if let Some(text) = s.refused.clone() {
            let out = dialog(ui, t, "Pretty sure you don't want to do this", "Okay", Btn::Primary, true, |ui| {
                ui.label(RichText::new(&text).size(15.0).color(t.text_normal));
            });
            if out.is_some() {
                s.refused = None;
            }
        }

        if let Some(list) = s.edited.clone() {
            if same(&list, &original) {
                s.edited = None;
                return;
            }
            let (save, reset) = crate::ui::server_settings::page_save_bar(ui, t, saving);
            ui.add_space(80.0);
            if save && !saving {
                let path = format!("/applications/{application}/guilds/{g}/commands/{id}/permissions");
                let body = body(g, &list, command.is_none());
                calls.start(acts, Call::SavePerms(g, application, id), move |app, tag| app.api(tag, Method::PUT, path, Some(body)));
            }
            if reset {
                s.edited = None;
            }
        }
    }

    /// The "Add Channels" / "Add Roles or Members" picker's rows: what can be
    /// added and isn't listed yet.
    fn app_add_body(&self, ui: &mut Ui, t: &Theme, me: &Me, a: &mut Adding, listed: &[Entry]) {
        let g = me.guild;
        let w = ui.available_width();
        let hint = if a.channels { "e.g. #general" } else { "e.g. Moderators, @wumpus" };
        super::super::input(ui, t, egui::Id::new("ss_app_add_search"), &mut a.query, hint, 1, 100, w);
        ui.add_space(8.0);
        let rows = self.app_add_rows(me, a.channels, &a.query);
        if !a.channels {
            // Discord's gateway search finds people RustCord doesn't know yet.
            let q = a.query.trim().trim_start_matches('@').to_lowercase();
            self.member_search.borrow_mut().want(g, &q, 20, Instant::now());
        }
        crate::ui::scroll::vertical().id_salt("ss_app_add_rows").max_height(300.0).show(ui, |ui| {
            for (kind, id, allowed) in rows {
                if listed.iter().any(|e| e.key() == (kind, id)) {
                    continue;
                }
                let at = a.picked.iter().position(|p| *p == (kind, id));
                let full = listed.len() + a.picked.len() >= MAX_ENTRIES;
                let mut on = at.is_some();
                let enabled = allowed && (on || !full);
                let name = self.entry_name(g, kind, id);
                if ui.add_enabled(enabled, egui::Checkbox::new(&mut on, RichText::new(name).size(15.0).color(t.text_normal))).changed() {
                    match at {
                        Some(i) => {
                            a.picked.remove(i);
                        }
                        None => a.picked.push((kind, id)),
                    }
                }
            }
        });
    }

    /// (kind, id, may be added). Roles that already have everything
    /// (Administrator) and apps' own roles aren't choices.
    fn app_add_rows(&self, me: &Me, channels: bool, query: &str) -> Vec<(u8, Id, bool)> {
        let g = me.guild;
        let Some(gs) = self.store.guilds.get(&g) else { return Vec::new() };
        let q = query.trim().trim_start_matches(['#', '@']).to_lowercase();
        let named = |name: &str| name.to_lowercase().contains(&q);
        if channels {
            let kinds = [channel_kind::GUILD_TEXT, channel_kind::GUILD_ANNOUNCEMENT, channel_kind::GUILD_FORUM, channel_kind::GUILD_MEDIA, channel_kind::GUILD_VOICE];
            let mut list: Vec<_> = gs.channels.iter().filter_map(|id| self.store.channels.get(id)).filter(|c| kinds.contains(&c.kind) && named(&Store::channel_label(c))).collect();
            list.sort_by_key(|c| (c.kind == channel_kind::GUILD_VOICE, c.position, c.id));
            let all = named(tr("All Channels")).then_some((CHANNEL, all_channels(g), true));
            let rest = list.into_iter().map(|c| (CHANNEL, c.id, self.store.channel_perms(c).is_some_and(|p| p & permissions::MANAGE_ROLES != 0)));
            return all.into_iter().chain(rest).collect();
        }
        let top = self.store.my_top_role(g);
        let mut roles: Vec<_> = gs.guild.roles.iter().filter(|r| !(r.managed && r.tags.is_some_and(|t| t.bot)) && (r.id == g || named(&r.name))).collect();
        roles.sort_by_key(|r| (r.id != g, std::cmp::Reverse(RoleRank::of(r))));
        if query.trim().starts_with('@') {
            roles.retain(|r| r.id != g || named("everyone"));
        }
        let roles = roles.into_iter().map(|r| (ROLE, r.id, r.permission_bits() & permissions::ADMINISTRATOR == 0 && (me.owner || r.id == g || RoleRank::of(r) < top)));
        let mut people: Vec<(String, Id)> = self
            .store
            .members
            .iter()
            .filter(|((guild, _), _)| *guild == g)
            .filter_map(|((_, id), m)| {
                let u = self.store.users.get(id).filter(|u| !u.bot)?;
                let name = m.nick.clone().unwrap_or_else(|| u.display_name().to_string());
                (named(&name) || named(&u.username)).then_some((name.to_lowercase(), *id))
            })
            .collect();
        people.sort();
        let people = people.into_iter().take(50).map(|(_, id)| (USER, id, self.entry_writable(me, &Entry { id, kind: USER, allow: true })));
        roles.chain(people).collect()
    }
}

/// Allow (tick) or Deny (cross), Discord's two-part switch.
fn choice(ui: &mut Ui, t: &Theme, allow: bool, selected: bool, enabled: bool) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(vec2(32.0, 24.0), if enabled { Sense::click() } else { Sense::hover() });
    let fill = match (selected, allow) {
        (false, _) => overlay(0.08),
        (true, true) => t.toast.status_positive,
        (true, false) => t.danger,
    };
    let fill = if enabled { fill } else { fill.gamma_multiply(0.5) };
    ui.painter().rect_filled(r, 4.0, fill);
    let color = if selected { egui::Color32::WHITE } else { t.interactive_normal };
    ui.painter().text(r.center(), Align2::CENTER_CENTER, if allow { icon::CHECK } else { icon::CLOSE }, icon_font(12.0), color);
    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::RadioButton, enabled, selected, tr(if allow { "Allow" } else { "Deny" })));
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// One command of the list; true when clicked.
fn command_row(ui: &mut Ui, t: &Theme, c: &Command, has_overrides: bool) -> bool {
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(r, 6.0, overlay(0.06));
    }
    ui.painter().text(pos2(r.left() + 12.0, r.center().y), Align2::LEFT_CENTER, &c.name, FontId::proportional(15.0), t.text_normal);
    if has_overrides {
        ui.painter().text(pos2(r.right() - 12.0, r.center().y), Align2::RIGHT_CENTER, tr("Has Overrides"), FontId::proportional(13.0), t.text_muted);
    }
    resp.on_hover_cursor(CursorIcon::PointingHand).clicked()
}

#[cfg(test)]
mod tests {
    use super::*;

    const G: Id = Id(100);

    fn entry(kind: u8, id: u64, allow: bool) -> Entry {
        Entry { id: Id(id), kind, allow }
    }

    fn me(perms: u64) -> Me {
        Me { guild: G, user: Id(1), roles: vec![Id(5), Id(6)], perms, owner: false }
    }

    #[test]
    fn an_apps_own_list_leaves_out_the_defaults_that_allow() {
        let list = with_defaults(G, vec![entry(ROLE, 5, false)]);
        assert_eq!(list.len(), 3);
        assert_eq!(body(G, &list, true), json!({ "permissions": [{ "id": "5", "type": 1, "permission": false }] }));
        let denied = with_defaults(G, vec![entry(ROLE, 100, false)]);
        assert_eq!(body(G, &denied, true), json!({ "permissions": [{ "id": "100", "type": 1, "permission": false }] }));
        // A command's list is sent whole.
        assert_eq!(body(G, &[entry(CHANNEL, 99, true)], false), json!({ "permissions": [{ "id": "99", "type": 3, "permission": true }] }));
    }

    #[test]
    fn you_cannot_shut_yourself_out() {
        let everyone_no = [entry(ROLE, 100, false)];
        assert!(!may_edit(&me(0), &everyone_no, None, None));
        // A role of yours that allows beats one that denies; your own entry beats both.
        let mixed = [entry(ROLE, 100, false), entry(ROLE, 5, false), entry(ROLE, 6, true)];
        assert!(may_edit(&me(0), &mixed, None, None));
        assert!(!may_edit(&me(0), &[entry(USER, 1, false), entry(ROLE, 6, true)], None, None));
        assert!(may_edit(&me(permissions::ADMINISTRATOR), &everyone_no, None, None));
        // A command's own rule wins over the app's; without one its required permissions count.
        assert!(may_edit(&me(0), &everyone_no, Some(&[entry(ROLE, 5, true)]), None));
        assert!(!may_edit(&me(0), &[], Some(&[]), Some(permissions::MANAGE_GUILD)));
        assert!(may_edit(&me(permissions::MANAGE_GUILD), &[], Some(&[]), Some(permissions::MANAGE_GUILD)));
    }

    #[test]
    fn commands_are_the_servers_own_menu_ones_first() {
        let v = json!({ "application_commands": [
            { "id": "1", "name": "zed" }, { "id": "2", "name": "ask", "default_member_permissions": "0" },
            { "id": "3", "name": "Report", "type": 3 }, { "id": "4", "name": "dm", "contexts": [1] },
            { "id": "5", "name": "me", "integration_types": [1] },
        ] });
        let all = commands(&v);
        assert_eq!(all.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["Report", "/ask", "/zed"]);
        assert_eq!(all[1].required, Some(permissions::ADMINISTRATOR));
        assert_eq!(all.iter().filter(|c| matches(c, "/")).count(), 2);
        assert_eq!(all.iter().filter(|c| matches(c, "rep")).count(), 1);
    }
}
