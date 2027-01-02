//! Rencord's PictureInPicture (Vencord's): a video from chat in a small window
//! that stays on top, while you read other channels or use other apps.

use super::chat::UiAction;
use crate::app::RustCord;
use crate::style::{icon, icon_font};
use discord::model::{Id, Message};
use eframe::egui::{self, pos2, vec2, Align2, Color32, CursorIcon, Key, Pos2, Rect, Rounding, Sense, Stroke, Vec2, ViewportCommand, ViewportId, viewport::ResizeDirection};
use rencord::plugins::picture_in_picture::{ID, LOOP};

const MIN: Vec2 = vec2(240.0, 135.0);
/// How big it opens, along the picture's longer side.
const LONG_SIDE: f32 = 420.0;

fn viewport() -> ViewportId {
    ViewportId::from_hash_of("video_pip")
}

/// A video in its own window.
pub(crate) struct VideoPip {
    /// The message it is in, for Back to Chat.
    home: Option<(Id, Id)>,
    /// How it opened. (Not where it is now: a builder that follows the window
    /// asks the desktop to move it again every frame.)
    place: (Option<Pos2>, Vec2),
    /// Where it is, kept for the next time.
    now: Option<[f32; 4]>,
}

/// The window's size for a picture of `picture` px: as wide as last time, or
/// [`LONG_SIDE`] long, always in the picture's shape.
fn window_size(picture: Vec2, last_width: Option<f32>) -> Vec2 {
    let shape = if picture.x > 0.0 && picture.y > 0.0 { picture.x / picture.y } else { 16.0 / 9.0 };
    let width = last_width.unwrap_or(if shape >= 1.0 { LONG_SIDE } else { LONG_SIDE * shape });
    vec2(width, width / shape).max(MIN)
}

/// Whether `m` holds the video at `url`.
fn has_video(m: &Message, url: &str) -> bool {
    m.attachments.iter().any(|a| a.url == url || a.proxy_url == url) || m.embeds.iter().filter_map(|e| e.video.as_ref()).any(|v| v.url == url || v.proxy_url.as_deref() == Some(url))
}

/// The button's picture: a window with a smaller one in its corner.
pub(super) fn paint_icon(p: &egui::Painter, c: Pos2, size: f32, color: Color32) {
    let k = size / 24.0;
    p.rect_stroke(Rect::from_center_size(c, vec2(20.0, 16.0) * k), 2.5 * k, Stroke::new(2.0 * k, color));
    p.rect_filled(Rect::from_min_size(c + vec2(0.0, 0.0) * k, vec2(7.0, 5.0) * k), 1.0 * k, color);
}

/// The window has no frame of its own: its edges resize it.
fn drag_edges(ctx: &egui::Context) {
    let Some(p) = ctx.input(|i| i.pointer.hover_pos()) else { return };
    let r = ctx.screen_rect();
    const E: f32 = 5.0;
    let (l, rt, tp, b) = (p.x - r.left() < E, r.right() - p.x < E, p.y - r.top() < E, r.bottom() - p.y < E);
    let dir = match (l, rt, tp, b) {
        (true, _, true, _) => Some((ResizeDirection::NorthWest, CursorIcon::ResizeNwSe)),
        (_, true, true, _) => Some((ResizeDirection::NorthEast, CursorIcon::ResizeNeSw)),
        (true, _, _, true) => Some((ResizeDirection::SouthWest, CursorIcon::ResizeNeSw)),
        (_, true, _, true) => Some((ResizeDirection::SouthEast, CursorIcon::ResizeNwSe)),
        (true, ..) => Some((ResizeDirection::West, CursorIcon::ResizeHorizontal)),
        (_, true, ..) => Some((ResizeDirection::East, CursorIcon::ResizeHorizontal)),
        (_, _, true, _) => Some((ResizeDirection::North, CursorIcon::ResizeVertical)),
        (.., true) => Some((ResizeDirection::South, CursorIcon::ResizeVertical)),
        _ => None,
    };
    if let Some((d, cursor)) = dir {
        ctx.set_cursor_icon(cursor);
        if ctx.input(|i| i.pointer.primary_pressed()) {
            ctx.send_viewport_cmd(ViewportCommand::BeginResize(d));
        }
    }
}

impl RustCord {
    /// Whether videos have the button.
    pub(super) fn picture_in_picture(&self) -> bool {
        self.rencord.enabled(ID).is_some()
    }

    /// The button on a video in chat, in its top right corner (`left` px
    /// further in, for Download's place), while the pointer is on it.
    pub(super) fn video_pip_button(&self, ui: &mut egui::Ui, video: Rect, left: f32, url: &str, actions: &mut Vec<UiAction>) {
        if !self.picture_in_picture() || self.popped_out(url) || video.width() < 120.0 || !eframe::pointer_over(ui, video) {
            return;
        }
        let t = &self.theme;
        let button = Rect::from_min_size(pos2(video.right() - 36.0 - left, video.top() + 4.0), vec2(32.0, 32.0));
        let r = ui.interact(button, ui.id().with(("video_pip", url)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        let label = crate::i18n::tr("Picture in Picture");
        super::a11y(&r, egui::WidgetType::Button, label);
        ui.painter().rect_filled(button, 5.0, t.bg_secondary_alt);
        if r.hovered() {
            ui.painter().rect_filled(button, 5.0, t.bg_hover);
        }
        paint_icon(ui.painter(), button.center(), 20.0, if r.hovered() { t.interactive_hover } else { t.interactive_normal });
        if r.on_hover_text(label).clicked() {
            actions.push(UiAction::VideoPip(url.to_string()));
        }
    }

    /// Is `url` playing in the small window?
    pub(super) fn popped_out(&self, url: &str) -> bool {
        self.video_pip.is_some() && self.video_player.as_ref().is_some_and(|p| p.url == url)
    }

    /// The video at `url` into the small window, playing, or back to chat.
    pub(super) fn toggle_video_pip(&mut self, url: String) {
        if self.popped_out(&url) {
            self.back_from_pip();
            return;
        }
        if self.video_player.as_ref().is_none_or(|p| p.url != url) {
            self.apply_action(UiAction::VideoToggle(url.clone()));
        }
        let Some(player) = &mut self.video_player else { return };
        player.fullscreen = false;
        let state = player.state();
        if !state.playing && !state.loading {
            player.toggle();
        }
        let picture = player.texture.as_ref().map_or(Vec2::ZERO, |t| t.size_vec2());
        let last = self.prefs.pip_window;
        let size = window_size(picture, last.map(|p| p[2]));
        // First time: over the corner of RustCord's own window.
        let corner = self.ctx.input(|i| i.viewport().outer_rect).map(|r| r.right_bottom() - size - vec2(24.0, 24.0));
        let home = self.video_channel.and_then(|c| Some((c, self.store.messages.get(&c)?.list.iter().find(|m| has_video(m, &url))?.id)));
        self.video_pip = Some(VideoPip { home, place: (last.map(|p| pos2(p[0], p[1])).or(corner), size), now: None });
    }

    /// Back to Chat: the video goes on where it was sent.
    fn back_from_pip(&mut self) {
        let Some(pip) = self.close_video_pip() else { return };
        if let Some((channel, msg)) = pip.home.filter(|(c, _)| Some(*c) != self.current_channel) {
            self.jump_to(channel, msg);
        }
        self.ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Focus);
    }

    fn close_video_pip(&mut self) -> Option<VideoPip> {
        let pip = self.video_pip.take()?;
        if let Some(now) = pip.now.filter(|now| self.prefs.pip_window != Some(*now)) {
            self.prefs.pip_window = Some(now);
            self.save_prefs();
        }
        Some(pip)
    }

    /// The small window, after everything in the main one is drawn.
    pub(crate) fn video_pip_ui(&mut self, ctx: &egui::Context) {
        let Some((at, size)) = self.video_pip.as_ref().map(|p| p.place) else { return };
        let (Some(url), Some(looped)) = (self.video_player.as_ref().map(|p| p.url.clone()), self.rencord.enabled(ID).map(|p| p.settings.bool(LOOP))) else {
            self.close_video_pip();
            return;
        };
        if let Some(player) = self.video_player.as_mut().filter(|p| looped && p.finished()) {
            player.toggle();
        }
        let mut builder = egui::ViewportBuilder::default()
            .with_title(format!("{} - RustCord", crate::i18n::tr("Picture in Picture")))
            .with_app_id("rustcord")
            .with_decorations(false)
            .with_always_on_top()
            .with_min_inner_size(MIN)
            .with_inner_size(size);
        if let Some(at) = at {
            builder = builder.with_position(at);
        }
        let (mut close, mut actions, mut now) = (false, Vec::new(), None);
        ctx.show_viewport_immediate(viewport(), builder, |ctx, class| {
            if class != egui::ViewportClass::Immediate || ctx.input(|i| i.viewport().close_requested() || i.key_pressed(Key::Escape)) {
                close = true;
                return;
            }
            now = ctx.input(|i| Some((i.viewport().outer_rect?.min, i.viewport().inner_rect?.size()))).map(|(p, s)| [p.x, p.y, s.x, s.y]);
            egui::CentralPanel::default().frame(egui::Frame::none().fill(Color32::BLACK)).show(ctx, |ui| {
                let rect = ui.max_rect();
                let resp = ui.interact(rect, egui::Id::new("video_pip_picture"), Sense::click_and_drag());
                let picture = self.video_player.as_ref().and_then(|p| p.texture.as_ref());
                if let Some(tex) = picture {
                    let ts = tex.size_vec2();
                    let scale = (rect.width() / ts.x).min(rect.height() / ts.y);
                    egui::Image::from_texture(tex).paint_at(ui, Rect::from_center_size(rect.center(), ts * scale));
                }
                self.video_overlay(ui, rect, &resp, &url, 0.0, picture.is_none(), &mut actions);
                if resp.drag_started() {
                    ctx.send_viewport_cmd(ViewportCommand::StartDrag);
                }
                if eframe::pointer_over(ui, rect) {
                    let b = Rect::from_min_size(pos2(rect.right() - 36.0, rect.top() + 4.0), vec2(32.0, 32.0));
                    let r = ui.interact(b, egui::Id::new("video_pip_close"), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
                    super::a11y(&r, egui::WidgetType::Button, crate::i18n::tr("Close"));
                    ui.painter().rect_filled(b, Rounding::same(6.0), Color32::from_black_alpha(if r.hovered() { 200 } else { 143 }));
                    ui.painter().text(b.center(), Align2::CENTER_CENTER, icon::CLOSE, icon_font(13.0), Color32::WHITE);
                    close |= r.clicked();
                }
            });
            drag_edges(ctx);
        });
        if let (Some(pip), Some(now)) = (&mut self.video_pip, now) {
            pip.now = Some(now);
        }
        for action in actions {
            self.apply_action(action);
        }
        // Closed with ✕, it waits in chat where it stopped.
        if close && self.close_video_pip().is_some() {
            if let Some(player) = self.video_player.as_mut().filter(|p| p.state().playing) {
                player.toggle();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_has_the_pictures_shape() {
        assert_eq!(window_size(vec2(1920.0, 1080.0), None), vec2(420.0, 236.25));
        assert_eq!(window_size(vec2(1080.0, 1920.0), None).y, 420.0, "a portrait video is as tall as a wide one is wide");
        assert_eq!(window_size(vec2(1000.0, 500.0), Some(600.0)), vec2(600.0, 300.0), "as wide as last time");
        assert_eq!(window_size(Vec2::ZERO, None), vec2(420.0, 236.25), "nothing decoded yet");
        assert_eq!(window_size(vec2(4000.0, 100.0), None).y, MIN.y);
    }

    #[test]
    fn a_video_is_found_in_its_message() {
        let m: Message = serde_json::from_value(serde_json::json!({
            "id": "1", "channel_id": "2",
            "attachments": [{ "id": "3", "url": "https://cdn/a.mp4", "proxy_url": "https://media/a.mp4" }],
            "embeds": [{ "video": { "url": "https://x/b.mp4", "proxy_url": "https://media/b.mp4" } }],
        }))
        .unwrap();
        for url in ["https://cdn/a.mp4", "https://media/a.mp4", "https://media/b.mp4"] {
            assert!(has_video(&m, url), "{url}");
        }
        assert!(!has_video(&m, "https://cdn/c.mp4"));
    }
}
