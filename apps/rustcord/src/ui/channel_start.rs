//! What stands over the first message of a server's channel, as in Discord (web modules 314307,
//! 314040 and 909833, 2027-01-02): its name and its topic, for a private channel also who gets in
//! and a way to let in more, and for a thread who started it. The server's first channel and a
//! forum's posts have starts of their own (`chat.rs`).

use super::button::{Button, Size};
use super::chat::UiAction;
use super::viewers::FACE;
use crate::app::RustCord;
use crate::i18n::{tr, trf};
use crate::store::{RoleRank, Store};
use crate::style::{bold, icon, medium, Theme};
use discord::model::{channel_kind, permissions, Channel, Id, Message, Role};
use eframe::egui::{pos2, vec2, Color32, CursorIcon, FontId, Rect, RichText, Sense, Stroke, Ui, WidgetType};

/// A line of who gets in: as high as a role's tag.
const TAG: f32 = 26.0;
const GAP: f32 = 6.0;

/// Who gets into the private `channel`, as far as RustCord knows them: people (the owner first)
/// and roles (the highest first).
fn let_in<'a>(store: &'a Store, guild: Id, channel: &Channel) -> (Vec<Id>, Vec<&'a Role>) {
    let Some(g) = store.guilds.get(&guild).map(|g| &g.guild) else { return Default::default() };
    let everyone = g.roles.iter().find(|r| r.id == guild).map_or(0, |r| r.permission_bits());
    let runs_it = |id: Id| {
        let theirs = if store.me_id() == Some(id) { store.my_roles.get(&guild) } else { store.members.get(&(guild, id)).map(|m| &m.roles) };
        let bits = g.roles.iter().filter(|r| theirs.is_some_and(|ids| ids.contains(&r.id))).fold(everyone, |bits, r| bits | r.permission_bits());
        bits & permissions::ADMINISTRATOR != 0
    };
    let named = channel.permission_overwrites.iter().filter(|o| o.is_member() && Some(o.id) != g.owner_id);
    let named = named.filter(|o| o.allow_bits() & permissions::VIEW_CHANNEL != 0 || runs_it(o.id)).map(|o| o.id);
    let people = g.owner_id.into_iter().chain(named).filter(|id| store.users.contains_key(id)).collect();
    let mut roles: Vec<&Role> = g.roles.iter().filter(|r| r.id != guild && sees(channel, guild, everyone, r)).collect();
    roles.sort_by_key(|r| std::cmp::Reverse(RoleRank::of(r)));
    (people, roles)
}

/// Whether somebody who only has `role` sees `channel`.
fn sees(channel: &Channel, guild: Id, everyone: u64, role: &Role) -> bool {
    let mut bits = everyone | role.permission_bits();
    if bits & permissions::ADMINISTRATOR != 0 {
        return true;
    }
    for id in [guild, role.id] {
        if let Some(o) = channel.permission_overwrites.iter().find(|o| !o.is_member() && o.id == id) {
            bits = bits & !o.deny_bits() | o.allow_bits();
        }
    }
    bits & permissions::VIEW_CHANNEL != 0
}

/// `text` for the renderer of messages, with nothing in it that formats (a channel may be
/// called "_rust_").
fn literal(text: &str) -> String {
    text.chars().fold(String::with_capacity(text.len() + 8), |mut out, c| {
        if matches!(c, '\\' | '*' | '_' | '~' | '`' | '|' | '<' | '>' | '[') {
            out.push('\\');
        }
        out.push(c);
        out
    })
}

impl RustCord {
    pub(super) fn channel_start(&self, ui: &mut Ui, channel: &Channel, actions: &mut Vec<UiAction>) {
        let Some(guild) = channel.guild_id else { return };
        let t = &self.theme;
        let thread = channel_kind::is_thread(channel.kind);
        let private = !thread && self.store.is_private(channel);
        let label = Store::channel_label(channel);
        // (A voice channel has no "#" before its name, nor has a thread.)
        let voice = channel_kind::is_voice(channel.kind);
        let name = if thread || voice { label } else { format!("#{label}") };
        ui.add_space(if thread { 16.0 } else { 24.0 });
        ui.horizontal(|ui| {
            ui.add_space(16.0);
            ui.vertical(|ui| {
                ui.set_max_width((ui.available_width() - 16.0).max(0.0));
                ui.spacing_mut().item_spacing.y = 6.0;
                let (glyph, ink, size) = match () {
                    _ if thread => (icon::THREAD, t.interactive_normal, vec2(64.0, 32.0)),
                    _ if voice => (icon::CHAT, t.header_primary, vec2(68.0, 42.0)),
                    _ if private => (icon::TEXT_LOCK, t.header_primary, vec2(68.0, 42.0)),
                    _ => (icon::HASH, t.header_primary, vec2(68.0, 42.0)),
                };
                let (circle, _) = ui.allocate_exact_size(vec2(size.x, size.x), Sense::hover());
                ui.painter().circle_filled(circle.center(), size.x / 2.0, t.input_bg);
                super::paint_icon(ui.painter(), Rect::from_center_size(circle.center(), vec2(size.y, size.y)), glyph, ink);
                let title = if thread { name.clone() } else { trf("Welcome to {name}!", &[("name", &name)]) };
                ui.label(bold(title).size(32.0).color(t.header_primary));
                if thread {
                    self.started_by(ui, t, guild, channel, actions);
                    return;
                }
                let start = if private { "This is the start of the {name} private channel." } else { "This is the start of the {name} channel." };
                let text = format!("{} {}", literal(&trf(start, &[("name", &name)])), channel.topic.as_deref().unwrap_or_default().trim());
                let about = Message { guild_id: Some(guild), channel_id: channel.id, ..Default::default() };
                self.render_markdown_sized(ui, &about, text.trim_end(), super::chat_text(), t.text_normal, actions);
                let may = self.store.channel_perms(channel).unwrap_or(0);
                let edits = may & permissions::MANAGE_CHANNELS != 0;
                if edits || private && may & permissions::MANAGE_ROLES != 0 {
                    ui.add_space(12.0 - 6.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                        if private && Button::secondary("Add members or roles").size(Size::Sm).icon(icon::PEOPLE).show(ui, t).clicked() {
                            actions.push(UiAction::LetIn(channel.id));
                        }
                        if Button::secondary("Edit Channel").size(Size::Sm).icon(icon::EDIT).show(ui, t).clicked() {
                            actions.push(UiAction::ChannelSettings(channel.id));
                        }
                    });
                }
                if private {
                    ui.add_space(16.0 - 6.0);
                    self.who_gets_in(ui, t, guild, channel, actions);
                }
            });
        });
        ui.add_space(16.0);
        let y = ui.cursor().top();
        let x = ui.max_rect().x_range();
        ui.painter().hline((x.min + 16.0)..=(x.max - 16.0), y, Stroke::new(1.0_f32, t.bg_hover));
        ui.add_space(4.0);
    }

    /// The people side by side, and a tag for each role. (A click on a tag shows who has the
    /// role. In Discord it does for those who manage the server, on its members page.)
    fn who_gets_in(&self, ui: &mut Ui, t: &Theme, guild: Id, channel: &Channel, actions: &mut Vec<UiAction>) {
        let (people, roles) = let_in(&self.store, guild, channel);
        let name = |id: &Id| self.store.users.get(id).map(|u| self.store.name_in(Some(guild), None, u)).unwrap_or_default();
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(GAP, GAP);
            let font = FontId::proportional(16.0);
            if let ([me], true, true) = (people.as_slice(), roles.is_empty(), people.first().copied() == self.store.me_id()) {
                let (name, only) = (name(me), tr("(Only you can see this channel)"));
                let room = ui.max_rect().width();
                let wide = FACE + 8.0 + super::text_emoji_width(ui, &name, &font);
                let (row, _) = ui.allocate_exact_size(vec2(wide.min(room), TAG), Sense::hover());
                self.face(ui, Rect::from_min_size(pos2(row.left(), row.center().y - FACE / 2.0), vec2(FACE, FACE)), *me);
                let clip = ui.painter_at(row);
                super::paint_text_emoji(ui, &clip, pos2(row.left() + FACE + 8.0, row.center().y), &name, font, t.text_normal);
                ui.add_sized(vec2(0.0, TAG), eframe::egui::Label::new(RichText::new(only).size(16.0).color(t.text_muted)).extend());
                return;
            }
            if !people.is_empty() {
                let wide = super::viewers::faces_width(people.len());
                let (row, resp) = ui.allocate_exact_size(vec2(wide + 12.0 - GAP, TAG), Sense::hover());
                let faces = Rect::from_min_size(pos2(row.left(), row.center().y - FACE / 2.0), vec2(wide, FACE));
                self.face_row(ui, faces, &people, t.bg_primary, (t.bg_tertiary, t.header_secondary));
                let names = people.iter().map(name).collect::<Vec<_>>().join(", ");
                super::a11y(&resp, WidgetType::Label, &names);
                resp.on_hover_text(names);
            }
            for role in roles {
                if role_tag(ui, t, role) {
                    let anchor = Rect::from_center_size(ui.input(|i| i.pointer.interact_pos()).unwrap_or_default(), vec2(1.0, TAG));
                    actions.push(UiAction::OpenRole { guild, role: Some(role.id), anchor });
                }
            }
        });
    }

    /// Who started a thread, and how others get into a private one.
    fn started_by(&self, ui: &mut Ui, t: &Theme, guild: Id, channel: &Channel, actions: &mut Vec<UiAction>) {
        let font = medium(super::chat_text());
        let plain = |text: &str| RichText::new(text).size(super::chat_text()).color(t.text_normal);
        let starter = channel.owner_id.and_then(|id| self.store.users.get(&id));
        let name = starter.map_or_else(|| "???".to_owned(), |u| self.store.name_in(Some(guild), Some(channel.id), u));
        let (before, after) = tr("Started by {name}").split_once("{name}").unwrap_or_default();
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.label(plain(before));
            let wide = super::text_emoji_width(ui, &name, &font).min(ui.available_width());
            let (r, resp) = ui.allocate_exact_size(vec2(wide, ui.available_height().max(20.0)), if starter.is_some() { Sense::click() } else { Sense::hover() });
            let clip = ui.painter_at(r.expand(2.0));
            super::paint_text_emoji(ui, &clip, pos2(r.left(), r.center().y), &name, font, t.header_primary);
            ui.label(plain(after));
            let Some(user) = starter else { return };
            super::a11y(&resp, WidgetType::Link, &name);
            if resp.hovered() {
                ui.painter().hline(r.x_range(), r.bottom() - 1.0, Stroke::new(1.0_f32, t.header_primary));
            }
            if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                actions.push(UiAction::OpenProfile { user: Box::new(user.clone()), guild: Some(guild), pos: r.right_top() + vec2(8.0, 0.0) });
            }
        });
        if channel.kind == channel_kind::PRIVATE_THREAD {
            ui.label(plain(tr("@mention users to add them to this private thread.")));
        }
    }
}

/// Discord's tag of a role in its colour. Whether it was clicked.
fn role_tag(ui: &mut Ui, t: &Theme, role: &Role) -> bool {
    // The edge, 8 px, the dot, 4 px, the name and 8 px more.
    const AROUND: f32 = 1.0 + 8.0 + 8.0 + 4.0 + 8.0 + 1.0;
    let font = FontId::proportional(12.0);
    let name = super::elide_text_emoji(ui, &role.name, &font, (ui.max_rect().width() - AROUND).max(0.0));
    let (rect, resp) = ui.allocate_exact_size(vec2(AROUND + super::text_emoji_width(ui, &name, &font), TAG), Sense::click());
    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
    super::a11y(&resp, WidgetType::Button, &role.name);
    let color = match role.color {
        0 => t.interactive_normal,
        c => Color32::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8),
    };
    let painter = ui.painter();
    painter.rect(rect.shrink(0.5), 8.0, color.gamma_multiply(if resp.hovered() { 0.3 } else { 0.1 }), Stroke::new(1.0_f32, t.border_subtle));
    painter.rect_stroke(rect.shrink(0.5), 8.0, Stroke::new(1.0_f32, color.gamma_multiply(0.2)));
    painter.circle_filled(pos2(rect.left() + 13.0, rect.center().y), 4.0, color);
    super::paint_text_emoji(ui, painter, pos2(rect.left() + 21.0, rect.center().y), &name, font, t.header_primary);
    resp.clicked()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Server 500, owned by 1, where everyone sees what isn't private. "Admins" (602) get in
    /// anywhere; "Mods" (600) stand over "Artists" (601).
    fn store(overwrites: serde_json::Value) -> Store {
        let mut store = Store::default();
        store.load_ready(&json!({
            "user": { "id": "7", "username": "me" },
            "guilds": [{
                "id": "500", "name": "g", "owner_id": "1",
                "roles": [
                    { "id": "500", "name": "@everyone", "position": 0, "permissions": "1024" },
                    { "id": "601", "name": "Artists", "position": 1, "permissions": "0" },
                    { "id": "600", "name": "Mods", "position": 2, "permissions": "0" },
                    { "id": "602", "name": "Admins", "position": 3, "permissions": "8" }
                ],
                "channels": [{ "id": "10", "type": 0, "name": "secret", "permission_overwrites": overwrites }]
            }]
        }));
        for (id, roles) in [(2, json!([])), (3, json!(["602"])), (1, json!([])), (4, json!([]))] {
            store.remember_answered_member(Id(500), &json!({ "roles": roles, "user": { "id": id.to_string(), "username": format!("u{id}") } }), std::time::Instant::now());
        }
        store
    }

    fn who(overwrites: serde_json::Value) -> (Vec<u64>, Vec<String>) {
        let store = store(overwrites);
        let (people, roles) = let_in(&store, Id(500), &store.channels[&Id(10)]);
        (people.iter().map(|id| id.0).collect(), roles.iter().map(|r| r.name.clone()).collect())
    }

    #[test]
    fn who_gets_into_a_private_channel() {
        let closed = json!({ "id": "500", "type": 0, "allow": "0", "deny": "1024" });
        // Nobody was let in: the owner, and the role that gets in anywhere.
        assert_eq!(who(json!([closed])), (vec![1], vec!["Admins".into()]));
        // A role and somebody more, the owner and the highest role first.
        let mods = json!({ "id": "600", "type": 0, "allow": "1024", "deny": "0" });
        let somebody = json!({ "id": "2", "type": 1, "allow": "1024", "deny": "0" });
        assert_eq!(who(json!([somebody, closed, mods])), (vec![1, 2], vec!["Admins".into(), "Mods".into()]));
        // Something else allowed there lets nobody in, except one who gets in anywhere.
        let writes = |id: &str| json!({ "id": id, "type": 1, "allow": "2048", "deny": "0" });
        assert_eq!(who(json!([closed, writes("4"), writes("3")])).0, [1, 3]);
        // (Somebody RustCord doesn't know isn't shown.)
        assert_eq!(who(json!([closed, { "id": "99", "type": 1, "allow": "1024", "deny": "0" }])).0, [1]);
    }

    #[test]
    fn a_role_that_is_kept_out_sees_nothing() {
        // (Everyone is let in, and one role isn't.)
        assert_eq!(who(json!([{ "id": "601", "type": 0, "allow": "0", "deny": "1024" }])).1, ["Admins", "Mods"]);
    }

    #[test]
    fn a_name_formats_nothing() {
        assert_eq!(literal("Welcome to #_rust_*"), "Welcome to #\\_rust\\_\\*");
        assert_eq!(literal("#💬・chat"), "#💬・chat");
    }
}
