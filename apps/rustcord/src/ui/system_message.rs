//! Drawing Discord's system messages: the icon in the gutter and the line of
//! `system_messages`, its names opening profiles and its links working.

use super::chat::UiAction;
use crate::app::RustCord;
use crate::store::Store;
use crate::style::{icon, icon_font, medium, Theme};
use crate::system_messages::{self, Go, Icon, Line, Part, Place, Spot, Who};
use discord::model::{channel_kind, Id, Message};
use eframe::egui::{self, pos2, vec2, Align2, Color32, CursorIcon, Label, Rect, RichText, Sense, Stroke, Ui};

/// Discord's --status-positive and its boosting pink.
const GREEN: Color32 = Color32::from_rgb(0x23, 0xa5, 0x5a);
const PINK: Color32 = Color32::from_rgb(0xff, 0x73, 0xfa);

/// The icon Discord shows in the gutter of a system message.
pub(super) fn paint(ui: &Ui, t: &Theme, what: Icon, rect: Rect) {
    let c = rect.center();
    let p = ui.painter();
    // Discord's arrows, drawn: 14 px long, pointing in or back out.
    let arrow = |color: Color32, way: f32| {
        let s = Stroke::new(2.0_f32, color);
        p.line_segment([c - vec2(7.0, 0.0), c + vec2(7.0, 0.0)], s);
        for y in [-5.0, 5.0] {
            p.line_segment([c + vec2(2.0 * way, y), c + vec2(7.0 * way, 0.0)], s);
        }
    };
    let glyph = |glyph: &str, size: f32, color: Color32| {
        p.text(c, Align2::CENTER_CENTER, glyph, icon_font(size), color);
    };
    match what {
        Icon::In => arrow(GREEN, 1.0),
        Icon::Out => arrow(t.danger, -1.0),
        Icon::Call => glyph(icon::PHONE_CALL, 18.0, GREEN),
        Icon::MissedCall => glyph(icon::PHONE_CALL, 18.0, t.danger),
        Icon::Pencil => glyph(icon::EDIT, 16.0, t.text_muted),
        Icon::Pin => glyph(icon::PIN, 16.0, t.text_muted),
        Icon::Boost => glyph(icon::BOOST, 16.0, PINK),
        Icon::Live => glyph(icon::TV, 16.0, t.danger),
        Icon::StreamEnded => glyph(icon::TV, 16.0, t.text_muted),
        Icon::Problem => glyph(icon::DENY, 16.0, t.danger),
        Icon::Warning => glyph(icon::CIRCLE_INFO, 16.0, Color32::from_rgb(0xf0, 0xb2, 0x32)),
        Icon::Fine => glyph(icon::CHECK, 16.0, GREEN),
        Icon::Thread => glyph(icon::THREAD, 18.0, t.text_muted),
        Icon::Stage => glyph(icon::STAGE, 18.0, t.text_muted),
        Icon::StageLive => glyph(icon::STAGE, 18.0, GREEN),
        Icon::Hand => glyph(icon::MIC, 16.0, t.text_muted),
        Icon::App => glyph(icon::APPS, 16.0, t.text_muted),
        Icon::Shield => glyph(icon::SHIELD, 16.0, t.accent),
        Icon::Ban => glyph(icon::DENY, 16.0, t.text_muted),
        Icon::Kick => glyph(icon::LEAVE, 16.0, t.text_muted),
        Icon::Timeout => glyph(icon::TIMER, 16.0, t.text_muted),
        Icon::Bin => glyph(icon::DELETE, 16.0, t.text_muted),
        Icon::Tick => glyph(icon::CHECK, 16.0, t.text_muted),
        Icon::Bell => glyph(icon::BELL, 16.0, t.text_muted),
        Icon::Nitro => glyph(icon::NITRO, 16.0, t.header_primary),
        Icon::Synced => glyph(icon::LINK, 16.0, GREEN),
        Icon::Game => glyph(icon::GAME_CONTROLLER, 18.0, t.text_muted),
        Icon::Voice => glyph(icon::VOICE, 18.0, GREEN),
        Icon::Trophy => glyph(icon::CROWN, 16.0, t.text_muted),
        Icon::Music => glyph(icon::MUSIC, 16.0, t.text_muted),
        Icon::Board => glyph(icon::EDIT, 16.0, t.text_muted),
        // Discord's UserCheckIcon (18 px).
        Icon::Friend => {
            egui::Image::new(egui::ImageSource::Bytes { uri: "bytes://user-check.svg".into(), bytes: egui::load::Bytes::Static(super::profile::USER_CHECK_SVG.as_bytes()) })
                .tint(GREEN)
                .paint_at(ui, Rect::from_center_size(c, vec2(18.0, 18.0)));
        }
        // Poll results: Discord's three bars.
        Icon::Poll => {
            for (i, w) in [12.0_f32, 8.0, 10.0].iter().enumerate() {
                let y = c.y - 5.0 + i as f32 * 5.0;
                p.rect_filled(Rect::from_min_size(pos2(c.x - 7.0, y - 1.0), vec2(*w, 2.0)), 1.0, t.text_muted);
            }
        }
        Icon::Unknown => {
            p.circle_filled(c, 2.0, t.text_muted);
        }
    }
}

impl RustCord {
    /// What a system message says here; `None` for ordinary ones and for
    /// those the chat draws by itself.
    pub(crate) fn system_line(&self, m: &Message) -> Option<Line> {
        if !system_messages::is_system(m) {
            return None;
        }
        let guild = self.guild_of(m);
        let server = |id: Id| self.store.guilds.get(&id).map(|g| g.guild.name.as_str());
        let spot = match self.store.channels.get(&m.channel_id).map(|c| c.kind) {
            Some(channel_kind::GROUP_DM) => Spot::Group,
            Some(k) if channel_kind::is_thread(k) && self.is_post(m.channel_id) => Spot::Post,
            Some(k) if channel_kind::is_thread(k) => Spot::Thread,
            _ => Spot::Channel,
        };
        let in_call = self.voice.as_ref().is_some_and(|v| v.channel == m.channel_id);
        let playing = self.store.presences.get(&m.author.id).and_then(|p| p.activities.iter().find(|a| a.kind == 0)).map(|a| a.name.as_str());
        let peer = self.store.channels.get(&m.channel_id).filter(|c| c.kind == channel_kind::DM).and_then(|c| c.recipients.first()).map(|u| self.store.name_in(None, Some(m.channel_id), u));
        system_messages::line(
            m,
            &Place {
                me: self.store.me_id(),
                spot,
                server: guild.and_then(server),
                author: &self.author_name(m),
                name: &|u| self.store.name_in(guild, Some(m.channel_id), u),
                person: &|id| self.store.users.get(&id).map(|u| self.store.name_in(guild, Some(m.channel_id), u)),
                channel: &|id| self.store.channels.get(&id).map(Store::channel_label),
                server_named: &|id| server(id).map(str::to_string),
                joinable: !in_call && self.calls.contains_key(&m.channel_id),
                playing,
                peer: peer.as_deref(),
            },
        )
    }

    /// The icon in a system message's gutter.
    pub(super) fn system_icon(&self, m: &Message) -> Icon {
        match m.kind {
            system_messages::THREAD_CREATED => Icon::Thread,
            system_messages::POLL_RESULT => Icon::Poll,
            system_messages::FRIEND_REQUEST_ACCEPTED => Icon::Friend,
            _ => self.system_line(m).map_or(Icon::Unknown, |l| l.icon),
        }
    }

    /// The line, muted, with the time after it.
    pub(super) fn system_message_ui(&self, ui: &mut Ui, m: &Message, line: &Line, actions: &mut Vec<UiAction>) {
        let t = &self.theme;
        let px = super::chat_text();
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            for part in &line.parts {
                match part {
                    Part::Text(s) => {
                        ui.label(RichText::new(s).size(px).color(t.text_muted));
                    }
                    Part::Strong(s) => {
                        ui.label(RichText::new(s).font(medium(px)).color(t.header_primary));
                    }
                    Part::Person(name, who) => {
                        // Opens their profile, as in a normal message.
                        let (user, color, font) = match who {
                            Who::Author => (Some(&m.author), self.name_color(m), self.author_font(m, medium(px))),
                            Who::User(id) => (m.mentions.iter().chain(m.actor.as_deref()).find(|u| u.id == *id).or_else(|| self.store.users.get(id)), t.header_primary, medium(px)),
                        };
                        let label = Label::new(RichText::new(name).font(font).color(color)).sense(Sense::click());
                        let r = if *who == Who::Author { self.name_label(ui, m, label, Some(false)) } else { ui.add(label.selectable(false)) };
                        let r = r.on_hover_cursor(CursorIcon::PointingHand);
                        if r.hovered() {
                            ui.painter().hline(r.rect.x_range(), r.rect.bottom() - 2.0, Stroke::new(1.0_f32, color));
                        }
                        let Some(user) = user else { continue };
                        if super::pressed_with_mouse(&r) {
                            self.profiles_wanted.borrow_mut().push((user.id, self.guild_of(m)));
                        }
                        if r.clicked() {
                            let at = r.interact_pointer_pos().unwrap_or(r.rect.left_bottom());
                            actions.push(UiAction::OpenProfile { user: Box::new(user.clone()), guild: self.guild_of(m), pos: at + vec2(12.0, -40.0) });
                        }
                    }
                    Part::Link(s, go) => {
                        // (Discord's action links are its link blue, the rest bold.)
                        let color = if matches!(go, Go::Channel(_)) { t.header_primary } else { t.text_link };
                        let r = ui.add(Label::new(RichText::new(s).font(medium(px)).color(color)).selectable(false).sense(Sense::click())).on_hover_cursor(CursorIcon::PointingHand);
                        super::a11y(&r, egui::WidgetType::Link, s.as_str());
                        if r.hovered() {
                            ui.painter().hline(r.rect.x_range(), r.rect.bottom() - 2.0, Stroke::new(1.0_f32, color));
                        }
                        if r.clicked() {
                            actions.push(UiAction::SystemLink { go: *go, channel: m.channel_id });
                        }
                    }
                }
            }
            ui.add_space(4.0);
            ui.label(RichText::new(&*super::format_timestamp(&m.timestamp)).font(medium(12.0)).color(t.text_muted));
        });
    }

    /// A link in a system message of `channel`.
    pub(super) fn system_link(&mut self, go: Go, channel: Id) {
        match go {
            Go::EditGroup => self.open_group_edit(channel),
            Go::JoinCall => self.start_dm_call(channel),
            Go::Stream { user, channel } => self.watch_from_list(user, channel),
            Go::Channel(id) => self.apply_action(UiAction::SelectChannel(id)),
            Go::ServerSettings => {
                if let Some(g) = self.store.channels.get(&channel).and_then(|c| c.guild_id) {
                    self.open_server_settings(g);
                }
            }
            Go::Url(url) => super::leaving::open_link(&self.ctx.clone(), url),
        }
    }
}
