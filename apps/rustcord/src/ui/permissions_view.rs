//! Rencord's PermissionsViewer (Vencord's): who may do what. A window with
//! a server's roles, a member's roles, or a channel's overwrites on the left,
//! and on the right every permission the picked one gives, denies or leaves
//! alone.

use super::server_settings::PERM_GROUPS;
use crate::app::RustCord;
use crate::i18n::tr;
use crate::store::Store;
use crate::style::{bold_font, icon_font};
use crate::ui::icon;
use discord::model::{Id, Role};
use discord::permissions::ADMINISTRATOR;
use eframe::egui::{self, pos2, vec2, Align2, Color32, CursorIcon, FontId, Frame, Key, Order, Rect, Sense, Stroke};
use rencord::plugins::ui_plugins::PERMISSIONS_VIEWER_ID;

const GREEN: Color32 = Color32::from_rgb(0x23, 0xa5, 0x5a);
const RED: Color32 = Color32::from_rgb(0xf2, 0x3f, 0x42);

/// Whose permissions the window shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Subject {
    Server(Id),
    /// (server, member).
    Member(Id, Id),
    Channel(Id),
}

pub struct PermissionsView {
    subject: Subject,
    picked: usize,
    opened: u64,
}

/// One line on the left.
#[derive(Clone, Debug, PartialEq)]
struct Entry {
    name: String,
    /// A role's colour; 0: none.
    color: u32,
    allow: u64,
    /// What an overwrite denies. None: a role, which gives or doesn't.
    deny: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum State {
    Yes,
    No,
    /// An overwrite that says nothing about it.
    Untouched,
}

impl Entry {
    fn role(r: &Role) -> Self {
        Self { name: r.name.clone(), color: r.color, allow: with_admin(r.permission_bits()), deny: None }
    }

    fn state(&self, bit: u64) -> State {
        match self.deny {
            _ if self.allow & bit != 0 => State::Yes,
            Some(deny) if deny & bit == 0 => State::Untouched,
            _ => State::No,
        }
    }
}

/// Administrator is every permission.
fn with_admin(bits: u64) -> u64 {
    if bits & ADMINISTRATOR != 0 { u64::MAX } else { bits }
}

/// A server's roles, highest first (@everyone, at the bottom, included).
fn roles(store: &Store, guild: Id) -> Vec<&Role> {
    let mut roles: Vec<&Role> = store.guilds.get(&guild).map(|g| g.guild.roles.iter().collect()).unwrap_or_default();
    roles.sort_by_key(|r| (r.id == guild, std::cmp::Reverse(r.position), r.id));
    roles
}

/// Someone's name in `guild` (their ID while nothing is known of them).
fn person(store: &Store, guild: Id, user: Id) -> String {
    store.users.get(&user).map_or_else(|| user.to_string(), |u| store.name_in(Some(guild), None, u))
}

/// The window's title and its lines.
fn entries(store: &Store, subject: Subject) -> (String, Vec<Entry>) {
    match subject {
        Subject::Server(g) => {
            let name = store.guilds.get(&g).map(|g| g.guild.name.clone()).unwrap_or_default();
            (name, roles(store, g).into_iter().map(Entry::role).collect())
        }
        Subject::Member(g, user) => {
            let member = store.members.get(&(g, user));
            let mine: Vec<&Role> = roles(store, g).into_iter().filter(|r| r.id == g || member.is_some_and(|m| m.roles.contains(&r.id))).collect();
            let owner = store.guilds.get(&g).is_some_and(|x| x.guild.owner_id == Some(user));
            // What they add up to first, then where it comes from.
            let all = if owner { u64::MAX } else { with_admin(mine.iter().fold(0, |p, r| p | r.permission_bits())) };
            let mut out = vec![Entry { name: tr(if owner { "Server Owner" } else { "All roles together" }).to_string(), color: 0, allow: all, deny: None }];
            out.extend(mine.into_iter().map(Entry::role));
            (person(store, g, user), out)
        }
        Subject::Channel(c) => {
            let Some(ch) = store.channels.get(&c) else { return Default::default() };
            let guild = ch.guild_id.unwrap_or_default();
            let ranked = roles(store, guild);
            // Roles as they rank, then people.
            let mut found: Vec<(usize, Entry)> = ch
                .permission_overwrites
                .iter()
                .map(|o| {
                    let (allow, deny) = (o.allow_bits(), Some(o.deny_bits()));
                    if o.is_member() {
                        return (usize::MAX, Entry { name: person(store, guild, o.id), color: 0, allow, deny });
                    }
                    let at = ranked.iter().position(|r| r.id == o.id);
                    let role = at.map(|i| ranked[i]);
                    let name = role.map_or_else(|| tr("Unknown Role").to_string(), |r| r.name.clone());
                    (at.unwrap_or(usize::MAX - 1), Entry { name, color: role.map_or(0, |r| r.color), allow, deny })
                })
                .collect();
            found.sort_by(|(a, x), (b, y)| a.cmp(b).then_with(|| x.name.cmp(&y.name)));
            (format!("#{}", ch.name.clone().unwrap_or_default()), found.into_iter().map(|(_, e)| e).collect())
        }
    }
}

/// ✓, ✕ or / in a small box.
fn paint_state(p: &egui::Painter, c: egui::Pos2, state: State, neutral: Color32) {
    let color = match state {
        State::Yes => GREEN,
        State::No => RED,
        State::Untouched => neutral,
    };
    let s = Stroke::new(2.0_f32, color);
    match state {
        State::Yes => {
            p.add(egui::Shape::line(vec![c + vec2(-6.0, 0.5), c + vec2(-2.0, 4.5), c + vec2(6.0, -4.5)], s));
        }
        State::No => {
            p.line_segment([c + vec2(-4.5, -4.5), c + vec2(4.5, 4.5)], s);
            p.line_segment([c + vec2(-4.5, 4.5), c + vec2(4.5, -4.5)], s);
        }
        State::Untouched => {
            p.line_segment([c + vec2(-3.0, 5.0), c + vec2(3.0, -5.0)], s);
        }
    }
}

impl RustCord {
    /// Whether menus offer "Permissions".
    pub(super) fn permissions_viewer(&self) -> bool {
        self.rencord.enabled(PERMISSIONS_VIEWER_ID).is_some()
    }

    pub(super) fn open_permissions(&mut self, subject: Subject) {
        self.permissions_view = Some(PermissionsView { subject, picked: 0, opened: self.ctx.cumulative_pass_nr() });
    }

    pub(super) fn permissions_view_ui(&mut self, ctx: &egui::Context) {
        let Some(mut view) = self.permissions_view.take() else { return };
        let (title, list) = entries(&self.store, view.subject);
        let t = &self.theme;
        let screen = ctx.screen_rect();
        let size = vec2(720.0_f32.min(screen.width() - 32.0), 560.0_f32.min(screen.height() - 32.0));
        let mut close = ctx.input(|i| i.key_pressed(Key::Escape));
        close |= crate::style::backdrop(ctx, "permissions_dim", Order::Foreground, 178).clicked() && ctx.cumulative_pass_nr() > view.opened + 1;
        view.picked = view.picked.min(list.len().saturating_sub(1));
        egui::Area::new(egui::Id::new("permissions_view")).order(Order::Tooltip).anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0)).show(ctx, |ui| {
            Frame::none().fill(t.bg_floating).rounding(12.0).stroke(Stroke::new(1.0_f32, t.border_subtle)).show(ui, |ui| {
                ui.set_width(size.x);
                ui.set_height(size.y);
                ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                let (head, _) = ui.allocate_exact_size(vec2(size.x, 56.0), Sense::hover());
                let title = crate::i18n::trf("Permissions: {name}", &[("name", &title)]);
                ui.painter_at(head.with_max_x(head.right() - 52.0)).text(pos2(head.left() + 16.0, head.center().y), Align2::LEFT_CENTER, title, bold_font(20.0), t.header_primary);
                let x = Rect::from_center_size(pos2(head.right() - 28.0, head.center().y), vec2(32.0, 32.0));
                let xr = ui.interact(x, ui.id().with("close"), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
                super::a11y(&xr, egui::WidgetType::Button, tr("Close"));
                ui.painter().text(x.center(), Align2::CENTER_CENTER, icon::CLOSE, icon_font(14.0), if xr.hovered() { t.interactive_hover } else { t.interactive_normal });
                close |= xr.clicked();
                ui.painter().hline(head.x_range(), head.bottom(), Stroke::new(1.0_f32, t.border_subtle));
                if list.is_empty() {
                    let c = pos2(head.center().x, head.top() + size.y / 2.0);
                    ui.painter().text(c, Align2::CENTER_CENTER, tr("Nobody has special permissions in this channel."), FontId::proportional(16.0), t.text_muted);
                    return;
                }
                let height = size.y - 57.0;
                let left_w = (size.x * 0.34).min(240.0);
                let top = head.left_bottom() + vec2(0.0, 1.0);
                let left = Rect::from_min_size(top, vec2(left_w, height));
                let right = Rect::from_min_size(top + vec2(left_w, 0.0), vec2(size.x - left_w, height));
                ui.painter().vline(right.left(), right.y_range(), Stroke::new(1.0_f32, t.border_subtle));
                let mut lui = ui.new_child(egui::UiBuilder::new().max_rect(left));
                super::scroll::vertical().id_salt(("permissions_left", view.opened)).auto_shrink([false, false]).show(&mut lui, |ui| {
                    ui.add_space(8.0);
                    for (i, e) in list.iter().enumerate() {
                        let (row, r) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::click());
                        let r = r.on_hover_cursor(CursorIcon::PointingHand);
                        let pill = row.shrink2(vec2(8.0, 1.0));
                        if i == view.picked || r.hovered() {
                            ui.painter().rect_filled(pill, 6.0, if i == view.picked { t.bg_selected } else { t.bg_hover });
                        }
                        super::a11y(&r, egui::WidgetType::Button, &e.name);
                        let color = if e.color == 0 { t.interactive_normal } else { Color32::from_rgb((e.color >> 16) as u8, (e.color >> 8) as u8, e.color as u8) };
                        ui.painter().circle_filled(pos2(pill.left() + 14.0, row.center().y), 5.0, color);
                        let clip = Rect::from_min_max(pos2(pill.left() + 28.0, row.top()), pos2(pill.right() - 6.0, row.bottom()));
                        ui.painter_at(clip).text(pos2(clip.left(), row.center().y), Align2::LEFT_CENTER, &e.name, crate::style::medium(14.0), if i == view.picked { t.header_primary } else { t.interactive_normal });
                        if r.clicked() {
                            view.picked = i;
                        }
                    }
                    ui.add_space(8.0);
                });
                let Some(picked) = list.get(view.picked) else { return };
                // (Its own scrolling for each: a new pick starts at the top.)
                let mut rui = ui.new_child(egui::UiBuilder::new().max_rect(right));
                super::scroll::vertical().id_salt(("permissions_right", view.opened, view.picked)).auto_shrink([false, false]).show(&mut rui, |ui| {
                    ui.add_space(12.0);
                    let channel = matches!(view.subject, Subject::Channel(_));
                    for (group, perms) in PERM_GROUPS {
                        // (A channel can't change what only counts in the whole server.)
                        let shown: Vec<_> = perms.iter().filter(|p| !channel || p.scope != 0).collect();
                        if shown.is_empty() {
                            continue;
                        }
                        let (h, _) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::hover());
                        ui.painter().text(pos2(h.left() + 16.0, h.center().y), Align2::LEFT_CENTER, tr(group), bold_font(12.0), t.header_secondary);
                        for p in shown {
                            let (row, r) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::hover());
                            if r.hovered() {
                                ui.painter().rect_filled(row.shrink2(vec2(8.0, 0.0)), 6.0, t.bg_hover);
                            }
                            let state = picked.state(p.bit);
                            paint_state(ui.painter(), pos2(row.left() + 28.0, row.center().y), state, t.text_muted);
                            let name = tr(if channel { p.channel_name } else { p.name });
                            ui.painter().text(pos2(row.left() + 48.0, row.center().y), Align2::LEFT_CENTER, name, FontId::proportional(15.0), if state == State::Untouched { t.text_muted } else { t.text_normal });
                            r.on_hover_text(tr(p.desc));
                        }
                        ui.add_space(10.0);
                    }
                });
            });
        });
        if !close {
            self.permissions_view = Some(view);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const G: Id = Id(1);

    fn store() -> Store {
        let mut s = Store::default();
        s.load_ready(&json!({
            "user": { "id": "50", "username": "boss" },
            "users": [{ "id": "50", "username": "boss" }, { "id": "60", "username": "mod" }, { "id": "70", "username": "guest" }],
            "guilds": [{
                "id": "1", "properties": { "name": "Place", "owner_id": "50" },
                "roles": [
                    { "id": "1", "name": "@everyone", "position": 0, "permissions": "1024" },
                    { "id": "2", "name": "Mod", "position": 2, "color": 255, "permissions": "8192" },
                    { "id": "3", "name": "Admin", "position": 3, "permissions": "8" },
                ],
                "channels": [{ "id": "9", "type": 0, "name": "rules", "permission_overwrites": [
                    { "id": "70", "type": 1, "allow": "2048", "deny": "0" },
                    { "id": "1", "type": 0, "allow": "0", "deny": "2048" },
                    { "id": "2", "type": 0, "allow": "2048", "deny": "64" },
                    { "id": "404", "type": 0, "allow": "0", "deny": "0" },
                ] }],
            }],
        }));
        s.members.insert((G, Id(60)), crate::store::MemberInfo { roles: vec![Id(2)], ..Default::default() });
        s
    }

    fn names(list: &[Entry]) -> Vec<&str> {
        list.iter().map(|e| e.name.as_str()).collect()
    }

    #[test]
    fn a_servers_roles_by_rank() {
        let (title, list) = entries(&store(), Subject::Server(G));
        assert_eq!((title.as_str(), names(&list)), ("Place", vec!["Admin", "Mod", "@everyone"]));
        assert_eq!(list[0].state(1 << 2), State::Yes, "Administrator is every permission");
        assert_eq!((list[1].state(8192), list[1].state(1 << 2)), (State::Yes, State::No));
    }

    #[test]
    fn a_members_roles_and_their_sum() {
        let (_, list) = entries(&store(), Subject::Member(G, Id(60)));
        assert_eq!(names(&list), ["All roles together", "Mod", "@everyone"]);
        assert_eq!((list[0].state(1024), list[0].state(8192), list[0].state(1 << 2)), (State::Yes, State::Yes, State::No));
        let (_, owner) = entries(&store(), Subject::Member(G, Id(50)));
        assert_eq!((names(&owner)[0], owner[0].state(1 << 2)), ("Server Owner", State::Yes));
        assert_eq!(names(&entries(&store(), Subject::Member(G, Id(999))).1), ["All roles together", "@everyone"], "someone not loaded");
    }

    #[test]
    fn a_channels_overwrites_say_yes_no_or_nothing() {
        let (title, list) = entries(&store(), Subject::Channel(Id(9)));
        assert_eq!(title, "#rules");
        assert_eq!(names(&list), ["Mod", "@everyone", "Unknown Role", "guest"], "roles by rank, a deleted one, then people");
        assert_eq!((list[0].state(2048), list[0].state(64), list[0].state(1024)), (State::Yes, State::No, State::Untouched));
        assert_eq!(list[1].state(2048), State::No);
        assert!(entries(&store(), Subject::Channel(Id(12345))).1.is_empty());
    }
}
