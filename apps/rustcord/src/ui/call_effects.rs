//! Discord's emoji reactions in calls ("voice channel effects"): the bar by the
//! call's controls that sends them, and everyone's playing over their tile.
//!
//! Discord's animations are its own artwork inside its scripts, so these are
//! RustCord's, on the same 1280×720 canvas (anchored to the tile's bottom),
//! with the same basic / premium split, numbering and rough length.

use crate::app::RustCord;
use crate::features::PickerTarget;
use crate::style::{icon, icon_font, overlay, Theme};
use discord::model::{channel_kind, permissions, Id, ReactionEmoji};
use eframe::egui::{self, pos2, vec2, Align2, Color32, CursorIcon, Frame, Order, Rect, Sense, Stroke, Ui, Vec2};
use serde_json::Value;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// Discord's animation types.
const PREMIUM: u8 = 0;
const BASIC: u8 = 1;
/// How many premium animations Discord's client picks from.
const PREMIUM_ANIMATIONS: u32 = 21;
/// At most this many play at once.
const MAX_PLAYING: usize = 50;
/// Discord's own client stops at this many reactions within [`WINDOW`].
const BURST: usize = 20;
const WINDOW: Duration = Duration::from_secs(10);
/// Recently sent emoji the bar keeps.
const RECENT: usize = 9;
/// Emoji on the bar.
const BAR_EMOJI: usize = 6;
/// With reduced motion, the emoji sits on the tile this long instead.
const BADGE_SECS: f32 = 6.0;

struct Playing {
    user: Id,
    emoji: ReactionEmoji,
    animation: u8,
    number: u32,
    at: Instant,
}

#[derive(Default)]
pub struct CallEffects {
    playing: Vec<Playing>,
    /// The bar: the button it hangs from and the frame it opened.
    pub bar: Option<(Rect, u64)>,
    recent: Vec<ReactionEmoji>,
    sent: VecDeque<Instant>,
    cooldown: Option<Instant>,
    /// Requests awaiting Discord's answer.
    pending: Vec<String>,
    sends: u64,
}

impl CallEffects {
    /// Notes a reaction being sent; `false` while Discord's cooldown runs.
    fn may_send(&mut self, now: Instant) -> bool {
        if self.cooldown.is_some_and(|until| now < until) {
            return false;
        }
        self.sent.push_back(now);
        while self.sent.len() > BURST {
            self.sent.pop_front();
        }
        if let (true, Some(&first)) = (self.sent.len() == BURST, self.sent.front()) {
            if now.duration_since(first) < WINDOW {
                self.cooldown = Some(first + WINDOW);
            }
        }
        true
    }

    fn remember(&mut self, emoji: ReactionEmoji) {
        self.recent.retain(|e| (e.id, &e.name) != (emoji.id, &emoji.name));
        self.recent.insert(0, emoji);
        self.recent.truncate(RECENT);
    }

    fn start(&mut self, playing: Playing) {
        if self.playing.len() < MAX_PLAYING {
            self.playing.push(playing);
        }
    }
}

/// What a VOICE_CHANNEL_EFFECT_SEND shows over its sender's tile.
fn incoming(d: &Value) -> Option<(Id, Id, ReactionEmoji, u8, u32)> {
    let emoji = &d["emoji"];
    let name = emoji["name"].as_str().filter(|n| !n.is_empty())?;
    let emoji = ReactionEmoji { id: Id::from_value(&emoji["id"]), name: Some(name.to_string()), animated: emoji["animated"].as_bool().unwrap_or(false) };
    let animation = u8::try_from(d["animation_type"].as_u64()?).ok()?;
    let number = d["animation_id"].as_u64().unwrap_or(0) as u32;
    Some((Id::from_value(&d["channel_id"])?, Id::from_value(&d["user_id"])?, emoji, animation, number))
}

/// The body of `POST /channels/{id}/voice-channel-effects` for an emoji.
fn send_body(emoji: &ReactionEmoji, premium: bool, roll: u32) -> Value {
    let (animation, number) = if premium { (PREMIUM, roll % PREMIUM_ANIMATIONS) } else { (BASIC, 0) };
    serde_json::json!({
        "emoji_id": emoji.id.map(|id| id.to_string()),
        "emoji_name": emoji.name,
        "animation_type": animation,
        "animation_id": number,
    })
}

// ---- the animations ----------------------------------------------------------

/// One emoji of an animation on Discord's 1280×720 canvas.
#[derive(Clone, Copy, Debug)]
struct Sprite {
    pos: egui::Pos2,
    size: Vec2,
    angle: f32,
}

fn length(animation: u8, number: u32) -> f32 {
    if animation != PREMIUM {
        return 1.35;
    }
    match family(number) {
        0 => 2.5,
        1 => 2.0,
        2 => 2.3,
        _ => 1.6,
    }
}

/// The premium animations come in four families of variants.
fn family(number: u32) -> u32 {
    match number % PREMIUM_ANIMATIONS {
        0..=4 => 0,
        5..=9 => 1,
        10..=15 => 2,
        _ => 3,
    }
}

/// Eased value between `(time, value)` keys.
fn keyed(keys: &[(f32, f32)], t: f32) -> f32 {
    let next = keys.iter().position(|k| k.0 > t);
    match next {
        Some(0) => keys[0].1,
        None => keys.last().map_or(0.0, |k| k.1),
        Some(i) => {
            let (a, b) = (keys[i - 1], keys[i]);
            let k = (t - a.0) / (b.0 - a.0);
            egui::lerp(a.1..=b.1, k * k * (3.0 - 2.0 * k))
        }
    }
}

/// A steady pseudo-random number in 0..1 for one sprite of one animation.
fn noise(number: u32, i: u32, salt: u32) -> f32 {
    let mut x = number.wrapping_mul(0x9E37_79B9) ^ i.wrapping_mul(0x85EB_CA6B) ^ salt.wrapping_mul(0xC2B2_AE35);
    x ^= x >> 15;
    x = x.wrapping_mul(0x2C1B_3C6D);
    x ^= x >> 13;
    (x % 10_000) as f32 / 10_000.0
}

/// Where the animation's emoji are, `secs` after it started.
fn sprites(animation: u8, number: u32, secs: f32) -> Vec<Sprite> {
    let total = length(animation, number);
    if !(0.0..total).contains(&secs) {
        return Vec::new();
    }
    let k = secs / total;
    let square = |x: f32, y: f32, s: f32, angle: f32| Sprite { pos: pos2(x, y), size: Vec2::splat(s), angle };
    if animation != PREMIUM {
        // Leaps in from below, settles in the middle, squats and shoots off.
        let y = keyed(&[(0.0, 884.0), (0.17, 296.0), (0.32, 392.0), (0.46, 347.0), (0.6, 360.0), (0.73, 360.0), (0.83, 434.0), (1.0, -160.0)], k);
        let w = keyed(&[(0.0, 185.0), (0.13, 222.0), (0.29, 210.0), (0.51, 207.0), (0.73, 207.0), (0.82, 222.0), (0.9, 196.0), (1.0, 185.0)], k);
        return vec![Sprite { pos: pos2(640.0, y), size: vec2(w, 207.0 * 207.0 / w), angle: 0.0 }];
    }
    let mirror = if number % 2 == 1 { -1.0 } else { 1.0 };
    let across = |x: f32| 640.0 + mirror * (x - 640.0);
    match family(number) {
        // Three hop across the bottom, tumbling.
        0 => (0..3)
            .filter_map(|i| {
                let p = (k - i as f32 * 0.12) / 0.76;
                (0.0..1.0).contains(&p).then(|| {
                    let hop = (p * 4.0 * std::f32::consts::PI).sin().abs();
                    let y = 650.0 - hop * (220.0 + 60.0 * noise(number, i, 1));
                    square(across(-100.0 + p * 1480.0), y, 130.0, mirror * p * std::f32::consts::TAU)
                })
            })
            .collect(),
        // A fountain from the bottom.
        1 => (0..10)
            .map(|i| {
                let vx = (noise(number, i, 1) - 0.5) * 1100.0;
                let vy = 1100.0 + 600.0 * noise(number, i, 2);
                let size = 70.0 + 60.0 * noise(number, i, 3);
                square(640.0 + vx * k, 780.0 - vy * k + 1100.0 * k * k, size, vx / 500.0 * k * 3.0)
            })
            .collect(),
        // A shower from the top.
        2 => (0..28)
            .filter_map(|i| {
                let p = (k - 0.35 * noise(number, i, 1)) / 0.65;
                (0.0..1.0).contains(&p).then(|| {
                    let x = 40.0 + 1200.0 * noise(number, i, 2);
                    square(x, -80.0 + p * p * 900.0, 50.0 + 45.0 * noise(number, i, 3), (noise(number, i, 4) - 0.5) * 2.0 * p)
                })
            })
            .collect(),
        // A ring bursting from the middle.
        _ => {
            let out = 1.0 - (1.0 - k).powi(3);
            (0..8)
                .map(|i| {
                    let a = (i as f32 / 8.0) * std::f32::consts::TAU + noise(number, 0, 1) + mirror * out;
                    let r = 560.0 * out;
                    square(640.0 + r * a.cos(), 360.0 + r * a.sin(), 150.0 * (1.0 - k * k), mirror * out * 2.0)
                })
                .collect()
        }
    }
}

/// A canvas sprite on a tile: the canvas covers the tile, bottoms together.
fn on_tile(sprite: Sprite, tile: Rect) -> (Rect, f32) {
    let s = (tile.width() / 1280.0).max(tile.height() / 720.0);
    let at = pos2(tile.center().x + (sprite.pos.x - 640.0) * s, tile.bottom() + (sprite.pos.y - 720.0) * s);
    (Rect::from_center_size(at, sprite.size * s), sprite.angle)
}

fn emoji_image(emoji: &ReactionEmoji) -> Option<egui::Image<'static>> {
    let url = match (emoji.id, emoji.name.as_deref()) {
        (Some(id), _) => super::emoji_img(id, emoji.animated, 96),
        (None, Some(name)) => crate::emoji::twemoji_url(name),
        (None, None) => return None,
    };
    Some(egui::Image::new(url))
}

impl CallEffects {
    /// Draws what `user` sent over their tile.
    pub(crate) fn paint(&self, ui: &mut Ui, tile: Rect, user: Id) {
        let mut playing = self.playing.iter().filter(|p| p.user == user).peekable();
        if playing.peek().is_none() {
            return;
        }
        let reduced = super::REDUCED_MOTION.load(std::sync::atomic::Ordering::Relaxed);
        let before = ui.clip_rect();
        ui.set_clip_rect(tile.intersect(before));
        for p in playing {
            let Some(image) = emoji_image(&p.emoji) else { continue };
            let secs = p.at.elapsed().as_secs_f32();
            if reduced {
                let at = Rect::from_center_size(pos2(tile.right() - 28.0, tile.top() + 28.0), Vec2::splat(32.0));
                image.paint_at(ui, at);
                continue;
            }
            for sprite in sprites(p.animation, p.number, secs) {
                let (rect, angle) = on_tile(sprite, tile);
                image.clone().rotate(angle, Vec2::splat(0.5)).paint_at(ui, rect);
            }
        }
        ui.set_clip_rect(before);
    }
}

impl RustCord {
    /// VOICE_CHANNEL_EFFECT_SEND with an emoji (a reaction, or a soundboard
    /// sound's own), in the call you're in.
    pub(crate) fn call_effect_dispatch(&mut self, d: &Value) {
        let Some((channel, user, emoji, animation, number)) = incoming(d) else { return };
        if self.voice.as_ref().is_some_and(|v| v.channel == channel) {
            self.call_effects.start(Playing { user, emoji, animation, number, at: Instant::now() });
        }
    }

    /// Whether you may react in the call: servers need Add Reactions.
    pub(crate) fn may_react_in_call(&self, channel: Id) -> bool {
        self.store.channels.get(&channel).is_some_and(|c| {
            c.guild_id.is_none() && matches!(c.kind, channel_kind::DM | channel_kind::GROUP_DM)
                || self.store.channel_perms(c).is_none_or(|p| p & permissions::ADD_REACTIONS != 0)
        })
    }

    /// Send `emoji` to the call you're in.
    pub(crate) fn send_call_reaction(&mut self, channel: Id, emoji: ReactionEmoji) {
        if self.voice.as_ref().is_none_or(|v| v.channel != channel) || !self.may_react_in_call(channel) || !self.call_effects.may_send(Instant::now()) {
            return;
        }
        let premium = self.has_nitro() && !self.voice_ui.prefs.basic_reactions;
        let body = send_body(&emoji, premium, rand::random::<u32>());
        self.call_effects.remember(emoji);
        self.call_effects.sends += 1;
        let tag = format!("call-reaction:{}", self.call_effects.sends);
        self.api(&tag, reqwest::Method::POST, format!("/channels/{channel}/voice-channel-effects"), Some(body));
        self.call_effects.pending.push(tag);
    }

    /// The bar, the requests' answers and the animations' clock; once a frame.
    pub(crate) fn call_effects_ui(&mut self, ctx: &egui::Context) {
        let mut failed = None;
        for tag in std::mem::take(&mut self.call_effects.pending) {
            match self.api_take(&tag) {
                Some(Err(e)) => failed = Some(e),
                Some(Ok(_)) => {}
                None => self.call_effects.pending.push(tag),
            }
        }
        if let Some(e) = failed {
            self.toast(e, true);
        }
        let reduced = super::REDUCED_MOTION.load(std::sync::atomic::Ordering::Relaxed);
        self.call_effects.playing.retain(|p| p.at.elapsed().as_secs_f32() < if reduced { BADGE_SECS } else { length(p.animation, p.number) });
        if !self.call_effects.playing.is_empty() {
            ctx.request_repaint_after(Duration::from_millis(if reduced { 250 } else { 16 }));
        }
        self.call_effect_bar(ctx);
    }

    fn call_effect_bar(&mut self, ctx: &egui::Context) {
        let Some((anchor, opened)) = self.call_effects.bar else { return };
        // The bar goes with the call's controls.
        let shown = self.voice_ui.menu_drawn + 1 >= ctx.cumulative_pass_nr();
        let Some(channel) = self.voice.as_ref().map(|v| v.channel).filter(|_| shown) else {
            self.call_effects.bar = None;
            return;
        };
        self.want_frecency();
        let t: Theme = self.theme.clone();
        let mut emoji = self.call_effects.recent.clone();
        for e in self.quick_reactions(BAR_EMOJI) {
            if !emoji.iter().any(|r| r.id.is_none() && r.name.as_deref() == Some(e.as_str())) {
                emoji.push(ReactionEmoji::unicode(&e));
            }
        }
        emoji.truncate(BAR_EMOJI);
        let cooling = self.call_effects.cooldown.is_some_and(|until| Instant::now() < until);
        let nitro = self.has_nitro();
        let basic = self.voice_ui.prefs.basic_reactions;
        let (mut send, mut more, mut toggle) = (None, false, false);
        let count = emoji.len() + 1 + usize::from(nitro);
        let size = vec2(count as f32 * 40.0 + 12.0, 52.0);
        let area = egui::Area::new(egui::Id::new("call_effect_bar"))
            .order(Order::Foreground)
            .fixed_pos(pos2(anchor.center().x - size.x / 2.0, anchor.top() - size.y - 12.0))
            .constrain(true)
            .show(ctx, |ui| {
                Frame::none().fill(t.surface_high).rounding(12.0).stroke(Stroke::new(1.0_f32, t.border_subtle)).show(ui, |ui| {
                    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
                    let cell = |i: usize| Rect::from_min_size(pos2(rect.left() + 6.0 + i as f32 * 40.0, rect.top() + 6.0), Vec2::splat(40.0));
                    let button = |ui: &mut Ui, r: Rect, id: egui::Id| {
                        let resp = ui.interact(r, id, Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
                        if resp.hovered() {
                            ui.painter().rect_filled(r, 8.0, overlay(0.12));
                        }
                        resp
                    };
                    for (i, e) in emoji.iter().enumerate() {
                        let resp = button(ui, cell(i), egui::Id::new(("call_effect", i)));
                        if let Some(image) = emoji_image(e) {
                            let image = if cooling { image.tint(Color32::from_white_alpha(90)) } else { image };
                            super::paint_contained(ui, cell(i).shrink(6.0), image);
                        }
                        let name = e.name.clone().unwrap_or_default();
                        if resp.on_hover_text(name).clicked() && !cooling {
                            send = Some(e.clone());
                        }
                    }
                    let plus = cell(emoji.len());
                    let resp = button(ui, plus, egui::Id::new("call_effect_more"));
                    ui.painter().text(plus.center(), Align2::CENTER_CENTER, icon::EMOJI, icon_font(20.0), t.interactive_normal);
                    more = resp.on_hover_text(crate::i18n::tr("Emoji")).clicked();
                    if nitro {
                        let star = cell(emoji.len() + 1);
                        let resp = button(ui, star, egui::Id::new("call_effect_animation"));
                        ui.painter().text(star.center(), Align2::CENTER_CENTER, "\u{2728}", egui::FontId::proportional(20.0), if basic { t.text_muted } else { t.accent });
                        toggle = resp.on_hover_text(crate::i18n::tr(if basic { "Turn on premium animations" } else { "Turn off premium animations" })).clicked();
                    }
                });
            });
        if toggle {
            self.voice_ui.prefs.basic_reactions = !basic;
            self.voice_ui.changed();
        }
        if let Some(e) = send {
            self.send_call_reaction(channel, e);
        }
        if more {
            self.call_effects.bar = None;
            self.open_emoji_picker(PickerTarget::CallReaction { channel }, anchor.left_top() - vec2(200.0, crate::ui::expression::REACT_H + 12.0));
            return;
        }
        let on_anchor = ctx.input(|i| i.pointer.interact_pos()).is_some_and(|p| anchor.contains(p));
        let escape = ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        if escape || (area.response.clicked_elsewhere() && !on_anchor && ctx.cumulative_pass_nr() > opened + 1) {
            self.call_effects.bar = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_reaction_is_read_from_the_dispatch_and_needs_its_animation() {
        let mut d = json!({ "channel_id": "5", "user_id": "7", "emoji": { "id": "9", "name": "party", "animated": true }, "animation_type": 0, "animation_id": 12 });
        let (channel, user, emoji, animation, number) = incoming(&d).unwrap();
        assert_eq!((channel, user, emoji.id, animation, number), (Id(5), Id(7), Some(Id(9)), PREMIUM, 12));
        d["animation_type"] = Value::Null;
        assert!(incoming(&d).is_none());
        d["emoji"] = Value::Null;
        assert!(incoming(&d).is_none());
    }

    #[test]
    fn the_body_names_the_emoji_and_the_animation() {
        let body = send_body(&ReactionEmoji::unicode("👍"), false, 5);
        assert_eq!(body, json!({ "emoji_id": null, "emoji_name": "👍", "animation_type": 1, "animation_id": 0 }));
        let body = send_body(&ReactionEmoji { id: Some(Id(3)), name: Some("kek".into()), animated: false }, true, 25);
        assert_eq!(body, json!({ "emoji_id": "3", "emoji_name": "kek", "animation_type": 0, "animation_id": 4 }));
    }

    #[test]
    fn twenty_in_ten_seconds_starts_the_cooldown() {
        let mut fx = CallEffects::default();
        let start = Instant::now();
        for i in 0..20 {
            assert!(fx.may_send(start + Duration::from_millis(i * 100)), "{i}");
        }
        assert!(!fx.may_send(start + Duration::from_secs(5)));
        assert!(fx.may_send(start + Duration::from_secs(10)));
    }

    #[test]
    fn slow_sending_never_cools_down() {
        let mut fx = CallEffects::default();
        let start = Instant::now();
        for i in 0..60 {
            assert!(fx.may_send(start + Duration::from_secs(i)));
        }
    }

    #[test]
    fn recent_emoji_move_to_the_front_and_stop_at_nine() {
        let mut fx = CallEffects::default();
        for i in 0..12 {
            fx.remember(ReactionEmoji::unicode(&i.to_string()));
        }
        fx.remember(ReactionEmoji::unicode("5"));
        assert_eq!(fx.recent.len(), RECENT);
        assert_eq!(fx.recent[0].name.as_deref(), Some("5"));
        assert_eq!(fx.recent.iter().filter(|e| e.name.as_deref() == Some("5")).count(), 1);
    }

    #[test]
    fn every_animation_shows_something_and_ends() {
        for animation in [BASIC, PREMIUM] {
            for number in 0..PREMIUM_ANIMATIONS {
                let total = length(animation, number);
                assert!(!sprites(animation, number, total * 0.5).is_empty(), "{animation} {number}");
                assert!(sprites(animation, number, total).is_empty());
            }
        }
    }
}
