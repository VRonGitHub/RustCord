//! Who gets into a private channel: Discord's "Add members or roles" (web
//! modules 904630, 86944 and 39255, 2027-01-02). It is the second step of
//! making a channel (`create_channel.rs`) and a window of its own for one
//! there is.

use crate::app::RustCord;
use crate::backend::Command;
use crate::features::ServerDialog;
use crate::i18n::{tr, trf};
use crate::store::{RoleRank, Store};
use crate::style::{bold_font, icon, medium, rgba, Theme};
use super::button::{modal_head, Button};
use super::media_viewer::elided;
use discord::model::{channel_kind, permissions, Channel, Id, PermissionOverwrite};
use eframe::egui::{self, pos2, vec2, Align, Align2, Color32, CursorIcon, FontId, Key, Layout, Margin, Modifiers, Rect, RichText, Sense, Stroke, TextEdit, Ui, UiBuilder, WidgetInfo, WidgetType};
use serde_json::{json, Value};

/// Discord's window of this size, and the room at its sides.
pub(super) const W: f32 = 480.0;
pub(super) const PAD: f32 = 24.0;
/// What its head (with a second line), the field's line, the edge over the
/// buttons and the buttons take of its height.
const AROUND_LIST: f32 = 76.0 + 24.0 + 24.0 + 1.0 + 24.0 + 40.0 + 24.0;
const SECTION: f32 = 32.0;
const ROW: f32 = 40.0;
/// A line of picks in the field, and how tall the field gets.
const LINE: f32 = 32.0;
const FIELD_MAX: f32 = 102.0;
/// How long a name isn't typed on before Discord is asked for it.
const TYPING_PAUSE: f64 = 0.35;

/// A role or somebody.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Who {
    Role(Id),
    Member(Id),
}

impl Who {
    pub fn id(self) -> Id {
        match self {
            Who::Role(id) | Who::Member(id) => id,
        }
    }

    /// The permission overwrite that lets them do `what`.
    pub fn lets(self, what: u64) -> Value {
        self.overwrite(what, 0)
    }

    fn overwrite(self, allow: u64, deny: u64) -> Value {
        json!({ "id": self.id().to_string(), "type": u8::from(matches!(self, Who::Member(_))), "deny": deny.to_string(), "allow": allow.to_string() })
    }

    /// What `channel` says about them by itself.
    fn of(self, channel: &Channel) -> Option<&PermissionOverwrite> {
        channel.permission_overwrites.iter().find(|o| o.id == self.id() && o.is_member() == matches!(self, Who::Member(_)))
    }

    /// Lets them do `what` in a channel there is. Whatever else it allows or
    /// denies them stays (Discord's client clears that).
    fn also_lets(self, channel: &Channel, what: u64) -> Value {
        let (allow, deny) = self.of(channel).map_or((0, 0), |o| (o.allow_bits(), o.deny_bits()));
        self.overwrite(allow | what, deny & !what)
    }
}

/// What being added to a channel of this kind gives: seeing it, and joining
/// it where there may be something to join.
pub fn gives(kind: u8) -> u64 {
    match kind {
        channel_kind::GUILD_VOICE | channel_kind::GUILD_STAGE_VOICE | channel_kind::GUILD_CATEGORY => permissions::VIEW_CHANNEL | permissions::CONNECT,
        _ => permissions::VIEW_CHANNEL,
    }
}

/// What the moderators of a new Stage get: running it.
pub const RUNS_A_STAGE: u64 = permissions::MANAGE_CHANNELS | permissions::MUTE_MEMBERS | permissions::MOVE_MEMBERS;

/// Someone in the list.
#[derive(Clone, Debug)]
struct Row {
    who: Who,
    name: String,
}

/// The roles (highest first) and the people Discord offers for `query`:
/// nobody who gets into `channel` anyway, or into the one you're making.
fn offered(store: &Store, guild: Id, channel: Option<&Channel>, what: u64, query: &str) -> (Vec<Row>, Vec<Row>) {
    let Some(g) = store.guilds.get(&guild).map(|g| &g.guild) else { return Default::default() };
    let query = query.trim();
    let wanted = query.strip_prefix('@').unwrap_or(query).to_lowercase();
    let fits = |name: &str| wanted.is_empty() || name.to_lowercase().contains(&wanted);
    let is_in = |who: Who| match channel {
        Some(c) => who.of(c).is_some_and(|o| o.allow_bits() & what == what),
        None => Some(who) == store.me_id().map(Who::Member),
    };
    let mut roles: Vec<&discord::model::Role> = Vec::new();
    // ("@" looks for people only.)
    if !query.starts_with('@') {
        roles = g.roles.iter().filter(|r| r.id != guild && r.permission_bits() & permissions::ADMINISTRATOR == 0 && !is_in(Who::Role(r.id)) && fits(&r.name)).collect();
        roles.sort_by_key(|r| std::cmp::Reverse(RoleRank::of(r)));
    }
    let mut people: Vec<(String, Row)> = store
        .members
        .keys()
        .filter(|&&(of, user)| of == guild && Some(user) != g.owner_id && !is_in(Who::Member(user)))
        .filter_map(|(_, id)| {
            let user = store.users.get(id)?;
            let name = store.name_in(Some(guild), None, user);
            (fits(&name) || fits(&user.username)).then(|| (name.to_lowercase(), Row { who: Who::Member(*id), name }))
        })
        .collect();
    people.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.who.id().cmp(&b.1.who.id())));
    (roles.into_iter().map(|r| Row { who: Who::Role(r.id), name: r.name.clone() }).collect(), people.into_iter().map(|(_, row)| row).collect())
}

/// What was found, and for what: looked for again when one of these changes.
#[derive(Clone, Debug)]
struct Found {
    query: String,
    known: (usize, usize),
    roles: Vec<Row>,
    people: Vec<Row>,
}

/// Picking who gets in.
#[derive(Clone, Debug, Default)]
pub struct Picking {
    pub picked: Vec<Who>,
    query: String,
    /// The query Discord was asked for last, and when this one was typed.
    asked: Option<String>,
    typed_at: f64,
    /// The row the pointer or the arrow keys are on, roles first.
    at: Option<usize>,
    found: Option<Found>,
}

fn field_id() -> egui::Id {
    egui::Id::new("channel_access_search")
}

impl Picking {
    #[cfg(test)]
    pub fn of(picked: Vec<Who>) -> Self {
        Self { picked, ..Self::default() }
    }

    /// The field for the next name has the keyboard.
    pub fn open(ctx: &egui::Context) {
        ctx.memory_mut(|m| m.request_focus(field_id()));
    }

    /// Pick `who`, or take them out again; the field is ready for the next.
    fn toggle(&mut self, who: Who) {
        match self.picked.iter().position(|p| *p == who) {
            Some(i) => drop(self.picked.remove(i)),
            None => self.picked.push(who),
        }
        // (Without a name the list stays as it is, and so does your row.)
        if !self.query.is_empty() {
            self.query.clear();
            self.at = None;
        }
    }

    fn rows(&self) -> impl Iterator<Item = &Row> {
        self.found.iter().flat_map(|f| f.roles.iter().chain(&f.people))
    }
}

/// How tall the list is in a window of Discord's height, whose field (and
/// error) take `taken`.
fn list_height(screen: f32, taken: f32) -> f32 {
    ((screen - 32.0 - 2.0 * PAD).min(800.0) - AROUND_LIST - taken).max(SECTION + 2.0 * ROW)
}

impl RustCord {
    /// The field with the picks in it, the line under it (and what went
    /// wrong) and the list, as wide as the window. `channel`: the one it is
    /// about, unless you're making it.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn picking_ui(&self, ui: &mut Ui, t: &Theme, p: &mut Picking, guild: Id, channel: Option<&Channel>, kind: u8, error: Option<&str>) {
        let what = gives(kind);
        let now = ui.input(|i| i.time);
        // Discord is asked as you type, and once for the empty field. What
        // it finds becomes known, and is then looked through like the rest.
        if p.asked.as_ref() != Some(&p.query) {
            let wait = p.typed_at + TYPING_PAUSE - now;
            if p.asked.is_none() || wait <= 0.0 {
                let query = p.query.trim();
                self.backend.send(Command::SearchMembers { guild, query: query.strip_prefix('@').unwrap_or(query).to_owned(), limit: 20 });
                p.asked = Some(p.query.clone());
            } else {
                ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(wait));
            }
        }
        let known = (self.store.members.len(), self.store.guilds.get(&guild).map_or(0, |g| g.guild.roles.len()));
        if p.found.as_ref().is_none_or(|f| f.query != p.query || f.known != known) {
            let (roles, people) = offered(&self.store, guild, channel, what, &p.query);
            p.found = Some(Found { query: p.query.clone(), known, roles, people });
            p.at = p.at.filter(|at| *at < p.rows().count());
        }

        let moved = self.picking_keys(ui, p);
        let field = self.picking_field(ui, t, p, guild, now);
        ui.add_space(4.0);
        let (line, _) = ui.allocate_exact_size(vec2(W, 16.0), Sense::hover());
        ui.painter().text(pos2(line.left() + PAD, line.center().y), Align2::LEFT_CENTER, tr("Add individual members by starting with @, or type a role name"), FontId::proportional(12.0), t.text_normal);
        ui.add_space(4.0);
        let mut taken = field;
        if let Some(error) = error {
            let text = ui.painter().layout(error.to_owned(), FontId::proportional(12.0), t.danger, W - 2.0 * PAD);
            let (line, _) = ui.allocate_exact_size(vec2(W, text.size().y + 4.0), Sense::hover());
            ui.painter().galley(line.min + vec2(PAD, 0.0), text, t.danger);
            taken += line.height();
        }
        let height = list_height(ui.ctx().screen_rect().height(), taken);
        self.picking_list(ui, t, p, guild, height, moved);
    }

    /// The keys that are the list's while its field is typed in. True when
    /// the row was changed by them.
    fn picking_keys(&self, ui: &mut Ui, p: &mut Picking) -> bool {
        if !ui.memory(|m| m.has_focus(field_id())) {
            return false;
        }
        let pressed = |key| ui.input_mut(|i| i.consume_key(Modifiers::NONE, key));
        let rows = p.rows().count();
        let was = p.at;
        if pressed(Key::ArrowDown) && rows > 0 {
            p.at = Some(p.at.map_or(0, |at| (at + 1) % rows));
        }
        if pressed(Key::ArrowUp) && rows > 0 {
            p.at = Some(p.at.map_or(rows - 1, |at| (at + rows - 1) % rows));
        }
        let moved = p.at != was;
        if p.query.is_empty() {
            if pressed(Key::Backspace) {
                p.picked.pop();
            }
        } else if pressed(Key::Escape) {
            p.query.clear();
        }
        if pressed(Key::Enter) {
            if let Some(who) = p.at.and_then(|at| p.rows().nth(at)).map(|row| row.who) {
                p.toggle(who);
            }
        }
        moved
    }

    /// Discord's field of tags: the picks (a click takes one out again) and
    /// then the text. How tall it is.
    fn picking_field(&self, ui: &mut Ui, t: &Theme, p: &mut Picking, guild: Id, now: f64) -> f32 {
        const GAP: f32 = 3.0;
        let (font, ink) = (FontId::proportional(16.0), t.text_normal);
        // (Inside the 1 px edge and as much room.)
        let wide = W - 2.0 * PAD - 4.0;
        let mut tags = Vec::with_capacity(p.picked.len());
        let (mut x, mut line) = (GAP, 0.0);
        for who in &p.picked {
            let (name, mark) = match *who {
                Who::Role(id) => {
                    let role = self.store.guilds.get(&guild).and_then(|g| g.guild.roles.iter().find(|r| r.id == id));
                    (role.map(|r| r.name.clone()).unwrap_or_default(), Err(role_color(role, t)))
                }
                Who::Member(id) => {
                    let user = self.store.users.get(&id);
                    (user.map(|u| self.store.name_in(Some(guild), None, u)).unwrap_or_default(), Ok(user.map(|u| u.avatar_or_default(32))))
                }
            };
            // The edge and 8 px, the picture, 6 px, the name, 4 px, the cross.
            let mark_w = if mark.is_ok() { 16.0 } else { 8.0 };
            let rest = 2.0 + 16.0 + mark_w + 6.0 + 4.0 + 12.0;
            let text = elided(ui, &name, font.clone(), ink, wide - 2.0 * GAP - rest);
            let w = text.size().x + rest;
            if x > GAP && x + w > wide {
                (x, line) = (GAP, line + 1.0);
            }
            tags.push((vec2(x, line * LINE + GAP), w, name, text, mark));
            x += w + GAP;
        }
        // (The text has at least 48 px.)
        if x + 48.0 > wide {
            (x, line) = (GAP, line + 1.0);
        }
        let content = (line + 1.0) * LINE;
        let height = (content + 2.0).min(FIELD_MAX - 2.0) + 2.0;
        let (row, _) = ui.allocate_exact_size(vec2(W, height), Sense::hover());
        let field = row.shrink2(vec2(PAD, 0.0));
        let id = field_id();
        let focused = ui.memory(|m| m.has_focus(id));
        ui.painter().rect(field, 8.0, Color32::from_black_alpha(31), Stroke::new(1.0_f32, if focused { t.text_link } else { rgba(151, 151, 159, 61) }));
        let click = ui.interact(field, id.with("box"), Sense::click());
        let mut out = None;
        let mut inside = ui.new_child(UiBuilder::new().max_rect(field.shrink(2.0)).layout(Layout::top_down(Align::Min)));
        super::scroll::vertical().id_salt("channel_access_picks").max_height(height - 4.0).stick_to_bottom(true).show(&mut inside, |ui| {
            let (all, _) = ui.allocate_exact_size(vec2(wide, content), Sense::hover());
            for (i, (at, w, name, text, mark)) in tags.into_iter().enumerate() {
                let tag = Rect::from_min_size(all.min + at, vec2(w, 26.0));
                let resp = ui.interact(tag, id.with(("pick", i)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
                super::a11y(&resp, WidgetType::Button, trf("Remove {name}", &[("name", &name)]));
                let painter = ui.painter();
                painter.rect(tag.shrink(0.5), 5.0, rgba(151, 151, 159, if resp.hovered() { 51 } else { 31 }), Stroke::new(1.0_f32, t.border_subtle));
                let mut x = tag.left() + 9.0;
                match mark {
                    Ok(avatar) => {
                        super::paint_avatar(ui, Rect::from_center_size(pos2(x + 8.0, tag.center().y), vec2(16.0, 16.0)), avatar, &name);
                        x += 22.0;
                    }
                    Err(color) => {
                        painter.circle_filled(pos2(x + 4.0, tag.center().y), 4.0, color);
                        x += 14.0;
                    }
                }
                let y = tag.center().y - text.size().y / 2.0;
                let end = x + text.size().x;
                ui.painter().galley(pos2(x, y), text, ink);
                super::paint_icon(ui.painter(), Rect::from_center_size(pos2(end + 10.0, tag.center().y), vec2(10.0, 10.0)), icon::CLOSE, if resp.hovered() { t.interactive_hover } else { t.interactive_normal });
                if resp.clicked() {
                    out = Some(i);
                }
            }
            let text = Rect::from_min_max(all.min + vec2(x + 5.0, line * LINE), pos2(all.right() - 6.0, all.top() + line * LINE + LINE));
            let hint = if p.picked.is_empty() { tr("e.g. Moderators, @wumpus") } else { "" };
            let edit = TextEdit::singleline(&mut p.query).id(id).frame(false).margin(Margin::ZERO).font(font).text_color(ink).hint_text(RichText::new(hint).color(t.text_muted)).vertical_align(Align::Center);
            if ui.put(text, edit).changed() {
                // (Enter takes the first one it finds.)
                (p.typed_at, p.at) = (now, (!p.query.trim().is_empty()).then_some(0));
            }
        });
        if let Some(i) = out {
            p.picked.remove(i);
        }
        if out.is_some() || click.clicked() {
            ui.memory_mut(|m| m.request_focus(id));
        }
        height
    }

    fn picking_list(&self, ui: &mut Ui, t: &Theme, p: &mut Picking, guild: Id, height: f32, moved: bool) {
        let Some(found) = p.found.take() else { return };
        let gs = self.store.guilds.get(&guild);
        // (A pointer that only lies there doesn't take the row from the keys.)
        let pointed = !moved && ui.input(|i| i.pointer.delta() != egui::Vec2::ZERO || i.smooth_scroll_delta != egui::Vec2::ZERO);
        let mut picked = None;
        let sections = [("Roles", &found.roles), ("Members", &found.people)];
        // A server without roles of its own says so.
        let query = found.query.trim();
        let no_roles = query.is_empty() && gs.is_some_and(|g| g.guild.roles.len() <= 1);
        // (12 px over and under the rows scroll with them.)
        let tall = 24.0 + if no_roles { SECTION + ROW } else { 0.0 } + sections.iter().filter(|(_, rows)| !rows.is_empty()).map(|(_, rows)| SECTION + ROW * rows.len() as f32).sum::<f32>();
        super::scroll::vertical().id_salt("channel_access_list").max_height(height).min_scrolled_height(height).auto_shrink(false).show(ui, |ui| {
            let (all, _) = ui.allocate_exact_size(vec2(W, tall.max(height)), Sense::hover());
            let seen = ui.clip_rect();
            let (left, right) = (all.left() + PAD, all.right() - 28.0);
            let (mut y, mut first) = (all.top() + 12.0, 0);
            if found.roles.is_empty() && found.people.is_empty() && !query.is_empty() {
                let text = ui.painter().layout(trf("There are no members or roles with the name {query}.", &[("query", &query)]), FontId::proportional(14.0), t.text_muted, right - left);
                ui.painter().galley(pos2(left, y + 8.0), text, t.text_muted);
            }
            let title = |ui: &Ui, y: f32, title: &str| ui.painter().text(pos2(left, y + 20.0), Align2::LEFT_CENTER, tr(title), bold_font(12.0), t.text_normal);
            if no_roles {
                title(ui, y, "Roles");
                ui.painter().text(pos2(left + 14.0, y + SECTION + ROW / 2.0), Align2::LEFT_CENTER, tr("You haven't created any roles yet"), medium(14.0), t.text_muted);
                y += SECTION + ROW;
            }
            for (name, rows) in sections {
                if rows.is_empty() {
                    continue;
                }
                title(ui, y, name);
                y += SECTION;
                // (Only those in sight are drawn: a server has thousands.)
                let from = (((seen.top() - y) / ROW).floor().max(0.0) as usize).min(rows.len());
                let to = (((seen.bottom() - y) / ROW).ceil().max(0.0) as usize).min(rows.len());
                for (i, row) in rows.iter().enumerate().take(to).skip(from) {
                    let at = first + i;
                    let r = Rect::from_min_max(pos2(left, y + i as f32 * ROW), pos2(right, y + (i + 1) as f32 * ROW));
                    let resp = ui.interact(r, egui::Id::new(("channel_access", row.who)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
                    if pointed && resp.hovered() {
                        p.at = Some(at);
                    }
                    let on = p.picked.contains(&row.who);
                    resp.widget_info(|| WidgetInfo::selected(WidgetType::Checkbox, true, on, &row.name));
                    if p.at == Some(at) {
                        ui.painter().rect_filled(r, 4.0, t.bg_selected);
                    }
                    super::guild_menu::paint_check(ui, t, Rect::from_min_size(pos2(r.left() + 14.0, r.center().y - 9.0), vec2(18.0, 18.0)), on);
                    let x = r.left() + 40.0;
                    let y = r.center().y;
                    match row.who {
                        Who::Role(id) => {
                            let role = gs.and_then(|g| g.guild.roles.iter().find(|r| r.id == id));
                            super::paint_icon(ui.painter(), Rect::from_min_size(pos2(x, y - 10.0), vec2(20.0, 20.0)), icon::SHIELD, role_color(role, t));
                            let kind = ui.painter().text(pos2(r.right() - 6.0, y), Align2::RIGHT_CENTER, tr("Role"), FontId::proportional(12.0), t.text_muted);
                            let name = elided(ui, &row.name, medium(14.0), t.text_normal, kind.left() - 8.0 - (x + 28.0));
                            ui.painter().galley(pos2(x + 28.0, y - name.size().y / 2.0), name, t.text_normal);
                        }
                        Who::Member(id) => {
                            let Some(user) = self.store.users.get(&id) else { continue };
                            super::paint_avatar(ui, Rect::from_min_size(pos2(x, y - 12.0), vec2(24.0, 24.0)), Some(user.avatar_or_default(48)), &row.name);
                            let badge = super::bot_badge_width(ui.painter(), user);
                            let end = r.right() - 6.0 - badge.map_or(0.0, |w| w + 4.0);
                            let name = elided(ui, &row.name, FontId::proportional(14.0), t.text_normal, end - (x + 32.0));
                            let (name_x, after) = (x + 32.0, x + 32.0 + name.size().x + 8.0);
                            ui.painter().galley(pos2(name_x, y - name.size().y / 2.0), name, t.text_normal);
                            let username = crate::streamer::username(user);
                            let under = elided(ui, &username, FontId::proportional(14.0), t.text_muted, (end - after).max(0.0));
                            let under_w = under.size().x;
                            ui.painter().galley(pos2(after, y - under.size().y / 2.0), under, t.text_muted);
                            if badge.is_some() {
                                super::paint_bot_badge(ui.painter(), after + under_w + 4.0, y, user, t);
                            }
                        }
                    }
                    if resp.clicked() {
                        picked = Some(row.who);
                    }
                }
                // The arrow keys went on: their row comes into view.
                if let Some(at) = p.at.filter(|at| moved && (first..first + rows.len()).contains(at)) {
                    let r = Rect::from_min_size(pos2(left, y + (at - first) as f32 * ROW), vec2(1.0, ROW));
                    ui.scroll_to_rect(r.expand2(vec2(0.0, 8.0)), None);
                }
                y += ROW * rows.len() as f32;
                first += rows.len();
            }
        });
        p.found = Some(found);
        if let Some(who) = picked {
            p.toggle(who);
            ui.memory_mut(|m| m.request_focus(field_id()));
        }
    }
}

/// A role's colour; one without is Discord's grey.
fn role_color(role: Option<&discord::model::Role>, t: &Theme) -> Color32 {
    match role.map_or(0, |r| r.color) {
        0 => t.interactive_normal,
        c => Color32::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8),
    }
}

/// The name of the channel it's about under the window's title, with its icon.
pub(super) fn channel_line(ui: &mut Ui, t: &Theme, glyph: Option<&str>, name: &str) {
    ui.add_space(8.0);
    let (line, _) = ui.allocate_exact_size(vec2(W, 20.0), Sense::hover());
    let mut x = line.left() + PAD;
    if let Some(glyph) = glyph {
        super::paint_icon(ui.painter(), Rect::from_min_size(pos2(x, line.center().y - 8.0), vec2(16.0, 16.0)), glyph, t.header_secondary);
        x += 20.0;
    }
    let name = elided(ui, name, FontId::proportional(16.0), t.header_secondary, line.right() - PAD - x);
    ui.painter().galley(pos2(x, line.center().y - name.size().y / 2.0), name, t.header_secondary);
}

/// Two buttons side by side at the window's bottom, under an edge: which of
/// them was pressed.
pub(super) fn two_buttons(ui: &mut Ui, t: &Theme, edge: bool, first: Button<'_>, second: Button<'_>) -> (bool, bool) {
    let (line, _) = ui.allocate_exact_size(vec2(W, 1.0), Sense::hover());
    if edge {
        ui.painter().rect_filled(line, 0.0, t.border_subtle);
    }
    let (foot, _) = ui.allocate_exact_size(vec2(W, PAD + 40.0 + PAD), Sense::hover());
    let row = Rect::from_min_size(foot.min + vec2(PAD, PAD), vec2(W - 2.0 * PAD, 40.0));
    let half = (row.width() - 8.0) / 2.0;
    let id = ui.id();
    let a = first.show_at(ui, t, row.with_max_x(row.left() + half), id.with("first")).clicked();
    let b = second.show_at(ui, t, row.with_min_x(row.right() - half), id.with("second")).clicked();
    (a, b)
}

/// Letting more people into a channel there is.
#[derive(Clone, Debug)]
pub struct ChannelAccess {
    channel: Id,
    /// Its requests: an answer meant for a window closed before isn't its.
    tag: String,
    picking: Picking,
    /// Who is still to be let in, the last one picked first, as Discord
    /// sends them.
    left: Vec<Who>,
    sending: bool,
    error: Option<String>,
}

impl RustCord {
    pub fn open_channel_access(&mut self, channel: Id) {
        Picking::open(&self.ctx);
        let tag = crate::app::own_tag("channel-access");
        self.server_dialog = Some(ServerDialog::Access(ChannelAccess { channel, tag, picking: Picking::default(), left: Vec::new(), sending: false, error: None }));
    }

    /// "Add members or roles" for a channel there is. True once it's done.
    pub(super) fn channel_access_ui(&mut self, ctx: &egui::Context, d: &mut ChannelAccess) -> bool {
        let over = self.channel_access_window(ctx, d);
        if over {
            self.api_forget(&d.tag);
        }
        over
    }

    fn channel_access_window(&mut self, ctx: &egui::Context, d: &mut ChannelAccess) -> bool {
        let Some(channel) = self.store.channels.get(&d.channel).cloned() else { return true };
        let Some(guild) = channel.guild_id else { return true };
        // One request at a time, like Discord's.
        if d.sending {
            if let Some(answer) = self.api_take(&d.tag) {
                match answer {
                    Ok(_) => {
                        if let Some(who) = d.left.pop() {
                            d.picking.picked.retain(|p| *p != who);
                        }
                        self.let_in_next(d, &channel);
                        if !d.sending {
                            return true;
                        }
                    }
                    Err(e) => (d.sending, d.error) = (false, Some(e)),
                }
            }
        }
        let t = self.theme.clone();
        let (mut close, mut done) = (false, false);
        let off = super::guild_pages::modal_frame(ctx, &t, "channel_access", W, |ui| {
            close |= modal_head(ui, &t, "channel_access", W, tr("Add members or roles"), None);
            channel_line(ui, &t, Some(super::locked_icon(super::channel_icon(channel.kind))), &Store::channel_label(&channel));
            ui.add_space(24.0);
            self.picking_ui(ui, &t, &mut d.picking, guild, Some(&channel), channel.kind, d.error.as_deref());
            let (cancel, ok) = two_buttons(ui, &t, true, Button::secondary("Cancel"), Button::primary("Done").loading(d.sending));
            close |= cancel;
            done = ok;
        });
        close |= ctx.input(|i| i.key_pressed(Key::Escape)) || off && d.picking.picked.is_empty();
        if done && !d.sending {
            if d.picking.picked.is_empty() {
                return true;
            }
            (d.left, d.error) = (d.picking.picked.clone(), None);
            self.let_in_next(d, &channel);
        }
        close
    }

    fn let_in_next(&mut self, d: &mut ChannelAccess, channel: &Channel) {
        d.sending = d.left.last().is_some();
        if let Some(who) = d.left.last() {
            self.api_form(&d.tag, reqwest::Method::PUT, format!("/channels/{}/permissions/{}", channel.id, who.id()), Some(who.also_lets(channel, gives(channel.kind))));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Server 500, owned by 1; you are 7. Roles: 600 "Mods" over 601
    /// "Artists", and 602 "Admins", who get in anywhere.
    fn store() -> Store {
        let mut store = Store::default();
        store.load_ready(&json!({
            "user": { "id": "7", "username": "me" },
            "guilds": [{
                "id": "500", "name": "g", "owner_id": "1",
                "roles": [
                    { "id": "500", "name": "@everyone", "position": 0, "permissions": "0" },
                    { "id": "601", "name": "Artists", "position": 1, "permissions": "0" },
                    { "id": "600", "name": "Mods", "position": 2, "permissions": "0" },
                    { "id": "602", "name": "Admins", "position": 3, "permissions": "8" }
                ],
                "channels": [{ "id": "10", "type": 0, "name": "secret", "permission_overwrites": [
                    { "id": "500", "type": 0, "allow": "0", "deny": "1024" },
                    { "id": "600", "type": 0, "allow": "1024", "deny": "0" },
                    { "id": "2", "type": 1, "allow": "1024", "deny": "0" }
                ] }]
            }]
        }));
        for (id, username, nick) in [(1, "owner", None), (2, "zoe", Some("Art lover")), (3, "bob", None), (4, "alice", Some("Mona")), (7, "me", None)] {
            store.remember_answered_member(Id(500), &json!({ "nick": nick, "roles": [], "user": { "id": id.to_string(), "username": username } }), std::time::Instant::now());
        }
        store
    }

    fn found(store: &Store, channel: Option<&Channel>, query: &str) -> (Vec<String>, Vec<String>) {
        let (roles, people) = offered(store, Id(500), channel, permissions::VIEW_CHANNEL, query);
        let names = |rows: Vec<Row>| rows.into_iter().map(|r| r.name).collect();
        (names(roles), names(people))
    }

    #[test]
    fn nobody_is_offered_who_gets_in_anyway() {
        let store = store();
        // Making one: neither you nor the owner, nor roles that may do
        // everything. The highest role first, people by name.
        assert_eq!(found(&store, None, ""), (vec!["Mods".into(), "Artists".into()], vec!["Art lover".into(), "bob".into(), "Mona".into()]));
        // One there is: without those it lets in.
        let secret = store.channels[&Id(10)].clone();
        assert_eq!(found(&store, Some(&secret), ""), (vec!["Artists".into()], vec!["bob".into(), "me".into(), "Mona".into()]));
    }

    #[test]
    fn a_name_finds_roles_and_people_and_an_at_only_people() {
        let store = store();
        assert_eq!(found(&store, None, "art"), (vec!["Artists".into()], vec!["Art lover".into()]));
        assert_eq!(found(&store, None, " @art"), (vec![], vec!["Art lover".into()]));
        // By username too, whatever they're called here.
        assert_eq!(found(&store, None, "ALICE"), (vec![], vec!["Mona".into()]));
        assert_eq!(found(&store, None, "nobody"), (vec![], vec![]));
    }

    #[test]
    fn a_pick_goes_into_the_field_and_out_again() {
        let mut p = Picking { query: "mo".into(), ..Default::default() };
        p.toggle(Who::Role(Id(600)));
        p.toggle(Who::Member(Id(3)));
        assert_eq!((p.picked.as_slice(), p.query.as_str()), (&[Who::Role(Id(600)), Who::Member(Id(3))][..], ""));
        p.toggle(Who::Role(Id(600)));
        assert_eq!(p.picked, [Who::Member(Id(3))]);
        // The list hasn't changed: the arrow keys go on from there.
        p.at = Some(4);
        p.toggle(Who::Member(Id(3)));
        assert_eq!((p.picked.len(), p.at), (0, Some(4)));
    }

    #[test]
    fn what_is_given_goes_by_the_kind_of_channel() {
        assert_eq!(Who::Role(Id(600)).lets(gives(channel_kind::GUILD_TEXT)).to_string(), r#"{"id":"600","type":0,"deny":"0","allow":"1024"}"#);
        // See and join a voice channel; a category may have some.
        // So too a Stage: running it is for its moderators.
        for kind in [channel_kind::GUILD_VOICE, channel_kind::GUILD_STAGE_VOICE, channel_kind::GUILD_CATEGORY] {
            assert_eq!(Who::Member(Id(3)).lets(gives(kind)).to_string(), r#"{"id":"3","type":1,"deny":"0","allow":"1049600"}"#);
        }
    }

    #[test]
    fn what_a_channel_says_about_them_already_stays() {
        let (view, send) = (permissions::VIEW_CHANNEL, permissions::SEND_MESSAGES);
        let mut secret = store().channels[&Id(10)].clone();
        secret.permission_overwrites.push(PermissionOverwrite { id: Id(601), kind: json!(0), allow: "64".into(), deny: (view | send).to_string() });
        // The role may now see it, and still not write there.
        let role = Who::Role(Id(601)).also_lets(&secret, view);
        assert_eq!((&role["allow"], &role["deny"]), (&json!((64 | view).to_string()), &json!(send.to_string())));
        // Somebody with the same id isn't the role.
        assert_eq!(Who::Member(Id(601)).also_lets(&secret, view), Who::Member(Id(601)).lets(view));
    }

    #[test]
    fn the_list_fits_the_window() {
        // Discord's window is 800 px tall at most, and keeps off the edges.
        assert_eq!(list_height(1200.0, 36.0), 800.0 - AROUND_LIST - 36.0);
        assert_eq!(list_height(700.0, 36.0), 620.0 - AROUND_LIST - 36.0);
        assert_eq!(list_height(300.0, 36.0), 112.0);
    }
}
