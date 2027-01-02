//! Discord's Create Channel, Create Category and Duplicate Channel (web
//! module 98593, 2027-01-02): what it is to be and, for a private one, who
//! gets in (`channel_access.rs`).

use crate::app::RustCord;
use crate::features::{PickerTarget, ServerDialog};
use crate::i18n::{tr, trf};
use crate::store::Store;
use crate::style::{icon, medium, rgba, Theme};
use super::button::{modal_head, Button};
use super::channel_access::{channel_line, gives, two_buttons, Picking, Who, PAD, RUNS_A_STAGE, W};
use super::guild_pages::modal_frame;
use discord::model::{channel_kind, permissions, read, Channel, Id};
use eframe::egui::{self, pos2, vec2, Align, Align2, Color32, CursorIcon, FontId, Key, Margin, Rect, RichText, Sense, Stroke, TextEdit, Ui, UiBuilder, WidgetInfo, WidgetType};
use serde_json::{json, Value};

const INNER: f32 = W - 2.0 * PAD;
/// Between the parts of the window.
const GAP: f32 = 20.0;

/// A channel or category in the making.
#[derive(Clone, Debug)]
pub struct NewChannel {
    guild: Id,
    /// Its request: an answer meant for a window closed before isn't its.
    tag: String,
    /// The category it goes into.
    parent: Option<Id>,
    pub name: String,
    kind: u8,
    private: bool,
    /// The one it is a duplicate of.
    like: Option<Id>,
    /// Who gets in, asked on the second page.
    access: Picking,
    second: bool,
    sending: bool,
    error: Option<String>,
}

/// The name field.
pub fn name_id() -> egui::Id {
    egui::Id::new("create_channel_name")
}

/// What a channel of this kind may be called, as Discord's client has it
/// while you type: text channels are lowercase-with-dashes.
fn named(name: &str, kind: u8) -> String {
    if matches!(kind, channel_kind::GUILD_VOICE | channel_kind::GUILD_STAGE_VOICE | channel_kind::GUILD_CATEGORY) {
        return name.to_owned();
    }
    let mut out = String::with_capacity(name.len());
    for c in name.chars() {
        match c {
            // (Any number of them is one dash, and none comes first.)
            c if c.is_whitespace() || matches!(c, '-' | '~') => {
                if !out.is_empty() && !out.ends_with('-') {
                    out.push('-');
                }
            }
            '_' => out.push('_'),
            c if c.is_ascii_punctuation() => {}
            c => out.extend(c.to_lowercase()),
        }
    }
    out
}

/// What can be made in this server, with what Discord says about it.
fn kinds(store: &Store, guild: Id) -> Vec<(u8, &'static str, &'static str)> {
    let mut kinds = vec![
        (channel_kind::GUILD_TEXT, "Text", "Send messages, images, GIFs, emoji, opinions and puns"),
        (channel_kind::GUILD_VOICE, "Voice", "Hang out together with voice, video and screen share"),
        (channel_kind::GUILD_FORUM, "Forum", "Create a space for organised discussions"),
    ];
    let has = |feature| store.guilds.get(&guild).is_some_and(|g| super::guild_pages::has_feature(&g.guild, feature));
    if has("NEWS") {
        kinds.push((channel_kind::GUILD_ANNOUNCEMENT, "Announcement", "Important updates for people in and out of the server"));
    }
    if has("COMMUNITY") && store.has_perm(guild, permissions::MANAGE_ROLES) && store.has_perm(guild, permissions::MANAGE_CHANNELS) {
        kinds.push((channel_kind::GUILD_STAGE_VOICE, "Stage", "Host events, panels, and Q&As for an audience"));
    }
    kinds
}

impl NewChannel {
    fn new(guild: Id, parent: Option<Id>, kind: u8) -> Self {
        Self { guild, tag: crate::app::own_tag("create-channel"), parent, name: String::new(), kind, private: false, like: None, access: Picking::default(), second: false, sending: false, error: None }
    }

    fn is_category(&self) -> bool {
        self.kind == channel_kind::GUILD_CATEGORY
    }

    /// Who gets in is asked about a private channel, and on a Stage who runs
    /// it. A duplicate has the original's.
    fn asks_who(&self) -> bool {
        self.like.is_none() && (self.private || self.kind == channel_kind::GUILD_STAGE_VOICE)
    }

    fn title(&self) -> &'static str {
        match (self.like, self.is_category()) {
            (Some(_), _) => "Duplicate Channel",
            (_, true) => "Create Category",
            _ => "Create Channel",
        }
    }

    /// Its icon, locked if it's private.
    fn glyph(&self) -> Option<&'static str> {
        let glyph = super::channel_icon(self.kind);
        (!self.is_category()).then(|| if self.private { super::locked_icon(glyph) } else { glyph })
    }

    fn becomes(&mut self, kind: u8) {
        // (Announcements are for everybody, and a Stage asks who runs it.)
        self.private &= !matches!(kind, channel_kind::GUILD_ANNOUNCEMENT | channel_kind::GUILD_STAGE_VOICE);
        self.name = named(&self.name, kind);
        self.kind = kind;
    }

    /// What you miss yourself for a private one, which Discord wouldn't let
    /// you make then.
    fn missing(&self, store: &Store) -> Option<&'static str> {
        let can = |what| store.has_perm(self.guild, what);
        let (sees, joins) = (can(permissions::VIEW_CHANNEL), can(permissions::CONNECT));
        match self.kind {
            _ if !self.private => None,
            channel_kind::GUILD_TEXT if !sees => Some("View Channels permission required to create this private channel."),
            channel_kind::GUILD_VOICE if !(sees && joins) => Some("View Channels and Connect permissions required to create this private channel."),
            channel_kind::GUILD_CATEGORY if !(sees && joins) => Some("View Channels and Connect permissions required to create this private category."),
            _ => None,
        }
    }

    fn ready(&self, store: &Store) -> bool {
        !self.name.trim().is_empty() && self.missing(store).is_none()
    }

    /// Who may do what in it from the start.
    fn overwrites(&self, store: &Store) -> Vec<Value> {
        let everyone = self.guild.to_string();
        let what = if self.kind == channel_kind::GUILD_STAGE_VOICE { RUNS_A_STAGE } else { gives(self.kind) };
        let picks = self.access.picked.iter().map(|who| who.lets(what));
        match self.kind {
            channel_kind::GUILD_ANNOUNCEMENT => vec![json!({ "id": everyone, "type": 0, "deny": permissions::SEND_MESSAGES.to_string(), "allow": "0" })],
            channel_kind::GUILD_STAGE_VOICE => picks.collect(),
            _ if self.private => {
                let mut all = vec![json!({ "id": everyone, "type": 0, "allow": "0", "deny": what.to_string() })];
                all.extend(picks);
                // You get in as well, by yourself unless you do already.
                let roles = store.my_roles.get(&self.guild);
                let already = store.has_perm(self.guild, permissions::ADMINISTRATOR) || self.access.picked.iter().any(|who| matches!(who, Who::Role(id) if roles.is_some_and(|r| r.contains(id))));
                all.extend(store.me_id().filter(|_| !already).map(|me| Who::Member(me).lets(what)));
                all
            }
            _ => Vec::new(),
        }
    }

    /// What Discord's client sends for it.
    fn body(&self, store: &Store) -> Value {
        let like = self.like.and_then(|c| store.channels.get(&c));
        let overwrites = like.map_or_else(|| json!(self.overwrites(store)), |c| json!(c.permission_overwrites));
        let mut body = json!({ "type": self.kind, "name": self.name, "permission_overwrites": overwrites });
        if let Some(bitrate) = like.and_then(|c| c.bitrate).filter(|b| *b != 64_000) {
            body["bitrate"] = json!(bitrate);
        }
        if let Some(limit) = like.map(|c| c.user_limit).filter(|l| *l > 0) {
            body["user_limit"] = json!(limit);
        }
        if let Some(parent) = self.parent.filter(|_| !self.is_category()) {
            body["parent_id"] = json!(parent.to_string());
        }
        body
    }
}

impl RustCord {
    /// Ask about a new channel in `guild`, in the category `parent`.
    pub fn open_create_channel(&mut self, guild: Id, parent: Option<Id>, kind: u8) {
        self.open_new_channel(NewChannel::new(guild, parent, kind));
    }

    /// Duplicate Channel: one of the same type with the same permissions, to
    /// be named.
    pub fn open_duplicate_channel(&mut self, channel: Id) {
        let Some(c) = self.store.channels.get(&channel) else { return };
        let Some(guild) = c.guild_id else { return };
        let new = NewChannel { name: Store::channel_label(c), like: Some(channel), ..NewChannel::new(guild, c.parent_id, c.kind) };
        self.open_new_channel(new);
    }

    fn open_new_channel(&mut self, new: NewChannel) {
        // (Selected as a whole, so that typing replaces a duplicate's name.)
        let mut state = TextEdit::load_state(&self.ctx, name_id()).unwrap_or_default();
        let cursor = egui::text::CCursor::new;
        state.cursor.set_char_range(Some(egui::text::CCursorRange::two(cursor(0), cursor(new.name.chars().count()))));
        state.store(&self.ctx, name_id());
        self.ctx.memory_mut(|m| m.request_focus(name_id()));
        self.server_dialog = Some(ServerDialog::CreateChannel(new));
    }

    /// The window. True once it's done.
    pub(super) fn create_channel_ui(&mut self, ctx: &egui::Context, d: &mut NewChannel) -> bool {
        let over = self.create_channel_window(ctx, d);
        if over {
            self.api_forget(&d.tag);
        }
        over
    }

    fn create_channel_window(&mut self, ctx: &egui::Context, d: &mut NewChannel) -> bool {
        if d.sending {
            if let Some(answer) = self.api_take(&d.tag) {
                d.sending = false;
                match answer {
                    Ok(made) => {
                        self.store.upsert_channel(&made);
                        let opens = |c: &Channel| channel_kind::is_text(c.kind) || channel_kind::is_forum(c.kind);
                        if let Some(c) = read::<Channel>(&made).filter(opens) {
                            self.select_channel(Some(c.id));
                        }
                        return true;
                    }
                    Err(e) => d.error = Some(e),
                }
            }
        }
        let t = self.theme.clone();
        // (The emoji picker lies over it and takes the clicks, also the one
        // that closes it.)
        let picker = self.emoji_picker.as_ref().is_some_and(|p| matches!(p.target, PickerTarget::NewChannelName))
            || ctx.data(|d| d.get_temp::<u64>(super::popups::dismissed_id())) == Some(ctx.cumulative_pass_nr());
        let ready = d.ready(&self.store);
        let (mut close, mut go, mut emoji_at) = (false, false, None);
        let off = if d.second {
            modal_frame(ctx, &t, "create_channel_access", W, |ui| {
                let stage = d.kind == channel_kind::GUILD_STAGE_VOICE;
                close |= modal_head(ui, &t, "create_channel_access", W, tr(if stage { "Add Stage moderators" } else { "Add members or roles" }), None);
                channel_line(ui, &t, d.glyph(), &d.name);
                ui.add_space(PAD);
                if stage {
                    let about = tr("Stage moderators are Speakers who can add and remove other Speakers. They can also start the Stage event. Stage moderators don't have to be mods of the server.");
                    let text = super::button::wrapped(ui, about, FontId::proportional(14.0), 18.0, t.text_normal, INNER);
                    let (row, _) = ui.allocate_exact_size(vec2(W, text.size().y + 8.0), Sense::hover());
                    ui.painter().galley(row.min + vec2(PAD, 0.0), text, t.text_normal);
                }
                self.picking_ui(ui, &t, &mut d.access, d.guild, None, d.kind, d.error.as_deref());
                let make = if d.access.picked.is_empty() { "Skip" } else { d.title() };
                let (back, ok) = two_buttons(ui, &t, true, Button::secondary("Back").enabled(!d.sending), Button::primary(make).enabled(ready || d.sending).loading(d.sending));
                if back {
                    (d.second, d.error) = (false, None);
                }
                go = ok;
            })
        } else {
            modal_frame(ctx, &t, "create_channel", W, |ui| {
                let parent = d.parent.filter(|_| !d.is_category()).and_then(|p| self.store.channels.get(&p)).and_then(|c| c.name.as_ref());
                close |= modal_head(ui, &t, "create_channel", W, tr(d.title()), parent.map(|p| trf("in {p}", &[("p", p)])).as_deref());
                ui.add_space(PAD);
                egui::Frame::none().inner_margin(Margin::symmetric(PAD, 0.0)).show(ui, |ui| {
                    ui.set_width(INNER);
                    if d.like.is_none() && !d.is_category() {
                        kinds_ui(ui, &t, d, &kinds(&self.store, d.guild));
                        ui.add_space(GAP);
                    }
                    go |= name_ui(ui, &t, d, picker, &mut emoji_at);
                    if let Some(original) = d.like.and_then(|c| self.store.channels.get(&c)) {
                        let hash = if channel_kind::is_voice(original.kind) { "" } else { "#" };
                        let note = trf("A new channel will be created with the same permissions, user limit and bitrate as {channel}.", &[("channel", &format!("{hash}{}", Store::channel_label(original)))]);
                        ui.add_space(8.0);
                        ui.add(egui::Label::new(RichText::new(note).size(14.0).line_height(Some(18.0)).color(t.text_muted)).wrap());
                    } else if !matches!(d.kind, channel_kind::GUILD_ANNOUNCEMENT | channel_kind::GUILD_STAGE_VOICE) {
                        ui.add_space(GAP);
                        private_ui(ui, &t, d);
                    }
                    if let Some(wrong) = d.error.as_deref().or(d.missing(&self.store)) {
                        ui.add_space(GAP);
                        super::connections::notice(ui, &t, wrong, true);
                    }
                });
                let main = if d.asks_who() { "Next" } else if d.is_category() { "Create Category" } else { "Create Channel" };
                let (cancel, ok) = two_buttons(ui, &t, false, Button::secondary("Cancel"), Button::primary(main).enabled(ready || d.sending).loading(d.sending));
                close |= cancel;
                go |= ok;
            })
        };
        if let Some(at) = emoji_at {
            self.open_emoji_picker(PickerTarget::NewChannelName, at);
        }
        if go && ready && !d.sending {
            if d.asks_who() && !d.second {
                (d.second, d.error) = (true, None);
                Picking::open(ctx);
            } else {
                (d.sending, d.error) = (true, None);
                let body = d.body(&self.store);
                self.api_form(&d.tag, reqwest::Method::POST, format!("/guilds/{}/channels", d.guild), Some(body));
            }
        }
        // (A click beside it takes nothing away that was typed.)
        close || !picker && (ctx.input(|i| i.key_pressed(Key::Escape)) || off && d.name.is_empty())
    }
}

fn label(ui: &mut Ui, t: &Theme, text: &str) {
    let (row, _) = ui.allocate_exact_size(vec2(INNER, 20.0), Sense::hover());
    ui.painter().text(row.left_center(), Align2::LEFT_CENTER, tr(text), medium(16.0), t.header_primary);
    ui.add_space(8.0);
}

/// Text, Voice, Forum, …
fn kinds_ui(ui: &mut Ui, t: &Theme, d: &mut NewChannel, kinds: &[(u8, &str, &str)]) {
    label(ui, t, "Channel Type");
    ui.add_space(8.0);
    for (i, (kind, title, about)) in kinds.iter().enumerate() {
        if i > 0 {
            ui.add_space(16.0);
        }
        let on = d.kind == *kind;
        let about = super::button::wrapped(ui, tr(about), FontId::proportional(14.0), 18.0, t.text_muted, INNER - 40.0);
        let (row, resp) = ui.allocate_exact_size(vec2(INNER, 24.0 + about.size().y), Sense::click());
        resp.widget_info(|| WidgetInfo::selected(WidgetType::RadioButton, true, on, tr(title)));
        // (It can be clicked a little around it, up to the next one.)
        let (left, y) = (row.left() + 4.0, row.top() + 10.0);
        let ink = if on || resp.hovered() { t.header_primary } else { t.text_normal };
        super::guild_menu::paint_radio(ui, t, pos2(left + 10.0, y), on);
        let glyph = super::channel_icon(*kind);
        super::paint_icon(ui.painter(), Rect::from_center_size(pos2(left + 42.0, y), vec2(20.0, 20.0)), if d.private { super::locked_icon(glyph) } else { glyph }, ink);
        ui.painter().text(pos2(left + 56.0, y), Align2::LEFT_CENTER, tr(title), medium(16.0), ink);
        ui.painter().galley(pos2(left + 32.0, row.top() + 24.0), about, t.text_muted);
        if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
            d.becomes(*kind);
        }
    }
    ui.add_space(8.0);
}

/// The name, with its emoji. True when Enter says it's done.
fn name_ui(ui: &mut Ui, t: &Theme, d: &mut NewChannel, picker: bool, emoji_at: &mut Option<egui::Pos2>) -> bool {
    label(ui, t, if d.is_category() { "Category Name" } else { "Channel Name" });
    let (field, _) = ui.allocate_exact_size(vec2(INNER, 40.0), Sense::hover());
    let id = name_id();
    let focused = ui.memory(|m| m.has_focus(id));
    ui.painter().rect(field, 8.0, Color32::from_black_alpha(31), Stroke::new(1.0_f32, if focused { t.text_link } else { rgba(151, 151, 159, 61) }));
    let mut left = field.left() + 12.0;
    if let Some(glyph) = d.glyph() {
        super::paint_icon(ui.painter(), Rect::from_center_size(pos2(field.left() + 20.0, field.center().y), vec2(16.0, 16.0)), glyph, t.text_muted);
        left = field.left() + 35.0;
    }
    let button = Rect::from_center_size(pos2(field.right() - 24.0, field.center().y), vec2(24.0, 24.0));
    let hint = match d.kind {
        channel_kind::GUILD_CATEGORY => "New Category",
        channel_kind::GUILD_FORUM => "forum-discussion",
        channel_kind::GUILD_VOICE => "New Voice Channel",
        _ => "new-channel",
    };
    let edit = TextEdit::singleline(&mut d.name).id(id).frame(false).margin(Margin::ZERO).font(FontId::proportional(16.0)).text_color(t.text_normal).char_limit(100).hint_text(RichText::new(tr(hint)).color(t.text_muted)).vertical_align(Align::Center);
    let typed = ui.put(Rect::from_min_max(pos2(left, field.top()), pos2(button.left() - 8.0, field.bottom())), edit);
    if typed.changed() {
        keep_to_names(ui.ctx(), d);
    }
    // (The type can be chosen first: what's typed then is the name.)
    if !focused && d.name.is_empty() && !picker {
        typed.request_focus();
    }
    let emoji = super::emoji_button(&mut ui.new_child(UiBuilder::new().max_rect(button)), t, id.with("emoji"), 24.0);
    if emoji.clicked() && !picker {
        *emoji_at = Some(emoji.rect.right_top() + vec2(20.0, -200.0));
    }
    typed.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter))
}

/// What was typed becomes a name there can be, with the caret where it was.
fn keep_to_names(ctx: &egui::Context, d: &mut NewChannel) {
    let name = named(&d.name, d.kind);
    if name == d.name {
        return;
    }
    if let Some(mut state) = TextEdit::load_state(ctx, name_id()) {
        if let Some(range) = state.cursor.char_range() {
            let before: String = d.name.chars().take(range.primary.index).collect();
            state.cursor.set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(named(&before, d.kind).chars().count()))));
            state.store(ctx, name_id());
        }
    }
    d.name = name;
}

/// The switch "Private Channel".
fn private_ui(ui: &mut Ui, t: &Theme, d: &mut NewChannel) {
    let (title, about) = if d.is_category() {
        ("Private Category", "By making a category private, only selected members and roles will be able to view this category. Synced channels in this category will automatically match to this setting.")
    } else {
        ("Private Channel", "Only selected members and roles will be able to view this channel.")
    };
    let about = super::button::wrapped(ui, tr(about), FontId::proportional(14.0), 18.0, t.text_muted, INNER - 56.0);
    let (row, resp) = ui.allocate_exact_size(vec2(INNER, 28.0 + about.size().y), Sense::click());
    let y = row.top() + 12.0;
    super::paint_icon(ui.painter(), Rect::from_center_size(pos2(row.left() + 8.0, y), vec2(16.0, 16.0)), icon::LOCK, t.header_primary);
    ui.painter().text(pos2(row.left() + 22.0, y), Align2::LEFT_CENTER, tr(title), medium(16.0), t.header_primary);
    ui.painter().galley(pos2(row.left(), row.top() + 28.0), about, t.text_muted);
    let at = Rect::from_min_size(pos2(row.right() - 40.0, row.top()), vec2(40.0, 24.0));
    let switch = super::toggle_switch(&mut ui.new_child(UiBuilder::new().max_rect(at)), &mut d.private, t);
    switch.widget_info(|| WidgetInfo::selected(WidgetType::Checkbox, true, d.private, tr(title)));
    // (The words are the switch's as well.)
    if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
        d.private = !d.private;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Server 500 is owned by 1. You are 7, with the role 600.
    fn store(permissions: u64) -> Store {
        let mut store = Store::default();
        store.load_ready(&json!({
            "user": { "id": "7", "username": "me" },
            "guilds": [{
                "id": "500", "name": "g", "owner_id": "1", "features": ["NEWS"],
                "members": [{ "user": { "id": "7", "username": "me" }, "roles": ["600"] }],
                "roles": [
                    { "id": "500", "name": "@everyone", "position": 0, "permissions": permissions.to_string() },
                    { "id": "600", "name": "Mods", "position": 2, "permissions": "0" }
                ],
                "channels": [
                    { "id": "9", "type": 4, "name": "Rooms" },
                    { "id": "10", "type": 2, "name": "Studio", "parent_id": "9", "bitrate": 96000, "user_limit": 5, "permission_overwrites": [{ "id": "500", "type": 0, "allow": "0", "deny": "1048576" }] }
                ]
            }]
        }));
        store
    }

    fn made(kind: u8, private: bool, picked: Vec<Who>) -> NewChannel {
        NewChannel { name: "den".into(), private, access: Picking::of(picked), ..NewChannel::new(Id(500), Some(Id(9)), kind) }
    }

    const ALL: u64 = permissions::VIEW_CHANNEL | permissions::CONNECT | permissions::MANAGE_CHANNELS;

    #[test]
    fn a_public_channel_says_nothing_about_who_gets_in() {
        let body = made(0, false, vec![]).body(&store(ALL));
        assert_eq!(body.to_string(), r#"{"type":0,"name":"den","permission_overwrites":[],"parent_id":"9"}"#);
        // A category isn't in another one.
        assert_eq!(made(4, false, vec![]).body(&store(ALL)).to_string(), r#"{"type":4,"name":"den","permission_overwrites":[]}"#);
    }

    #[test]
    fn a_private_channel_lets_in_whom_you_picked_and_you() {
        let store = store(ALL);
        let body = made(0, true, vec![Who::Role(Id(601)), Who::Member(Id(2))]).body(&store);
        assert_eq!(
            body["permission_overwrites"],
            json!([
                { "id": "500", "type": 0, "allow": "0", "deny": "1024" },
                { "id": "601", "type": 0, "deny": "0", "allow": "1024" },
                { "id": "2", "type": 1, "deny": "0", "allow": "1024" },
                { "id": "7", "type": 1, "deny": "0", "allow": "1024" }
            ])
        );
        // With a role of yours among them you needn't be.
        let body = made(0, true, vec![Who::Role(Id(600))]).body(&store);
        assert_eq!(body["permission_overwrites"].as_array().map(Vec::len), Some(2));
        // To hear is to join, in a voice channel and a category with some.
        for kind in [2, 4] {
            let body = made(kind, true, vec![]).body(&store);
            assert_eq!(body["permission_overwrites"][0]["deny"], "1049600");
            assert_eq!(body["permission_overwrites"][1], json!({ "id": "7", "type": 1, "deny": "0", "allow": "1049600" }));
        }
    }

    #[test]
    fn announcements_are_read_and_a_stage_has_its_moderators() {
        let store = store(ALL);
        assert_eq!(made(5, false, vec![]).body(&store)["permission_overwrites"], json!([{ "id": "500", "type": 0, "deny": "2048", "allow": "0" }]));
        let stage = made(13, false, vec![Who::Member(Id(2))]);
        assert!(stage.asks_who());
        assert_eq!(stage.body(&store)["permission_overwrites"], json!([{ "id": "2", "type": 1, "deny": "0", "allow": (16 | 1 << 22 | 1 << 24).to_string() }]));
        // Turning into one of them, it isn't private any more.
        let mut d = made(0, true, vec![]);
        d.becomes(5);
        assert!(!d.private && !d.asks_who());
    }

    #[test]
    fn a_duplicate_has_what_the_original_has() {
        let d = NewChannel { like: Some(Id(10)), name: "Studio 2".into(), ..NewChannel::new(Id(500), Some(Id(9)), 2) };
        let body = d.body(&store(ALL));
        assert_eq!((&body["bitrate"], &body["user_limit"], &body["parent_id"]), (&json!(96000), &json!(5), &json!("9")));
        assert_eq!(body["permission_overwrites"][0]["deny"], "1048576");
        assert!(!d.asks_who());
    }

    #[test]
    fn you_cannot_shut_yourself_out() {
        let blind = store(permissions::MANAGE_CHANNELS);
        for (kind, says) in [(0, "create this private channel"), (2, "Connect permissions"), (4, "private category")] {
            assert!(made(kind, true, vec![]).missing(&blind).is_some_and(|m| m.contains(says)), "{kind}");
            assert!(made(kind, false, vec![]).ready(&blind), "{kind}");
            assert!(made(kind, true, vec![]).ready(&store(ALL)), "{kind}");
        }
        assert!(!NewChannel { name: "  ".into(), ..made(0, false, vec![]) }.ready(&blind));
    }

    #[test]
    fn names_are_what_discord_makes_of_them() {
        assert_eq!(named("General  Chat!", 0), "general-chat");
        assert_eq!(named(" - Rules & Info", 15), "rules-info");
        assert_eq!(named("snake_case 🦀", 5), "snake_case-🦀");
        assert_eq!(named("Gaming Room #1", 2), "Gaming Room #1");
        assert_eq!(named("THE BACK ROOM", 4), "THE BACK ROOM");
    }

    #[test]
    fn what_is_offered_goes_by_the_server() {
        assert_eq!(kinds(&store(ALL), Id(500)).iter().map(|k| k.0).collect::<Vec<_>>(), [0, 2, 15, 5]);
    }
}
