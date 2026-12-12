//! Discord's super (burst) reactions: the pill's colours, and the burst that
//! plays over it when one is added while the message is on screen (and
//! again when the pointer comes onto it). Nothing plays with Reduced Motion.

use discord::model::{Id, Reaction};
use eframe::egui::{self, pos2, vec2, Color32, Pos2, Rect, Stroke};
use std::collections::HashMap;

/// How long one burst plays, in seconds.
const LENGTH: f32 = 1.0;
/// Bursts playing at once: more wait their turn (Discord keeps the count low
/// so a busy chat doesn't fill with them).
pub const PLAYING_LIMIT: usize = 5;
/// Discord's colour for a super reaction whose colours haven't arrived.
const FALLBACK: [u8; 3] = [0xff, 0xd3, 0x00];

/// A super reaction's pill: its fill, edge and count colour.
pub struct Look {
    pub fill: Color32,
    pub edge: Color32,
    pub text: Color32,
}

/// The pill of `r`'s super reactions (`hovered`: the pointer is on it).
pub fn look(r: &Reaction, hovered: bool) -> Look {
    let [red, green, blue] = r.burst_rgb().unwrap_or(FALLBACK);
    let colour = Color32::from_rgb(red, green, blue);
    let fill = Color32::from_rgba_unmultiplied(red, green, blue, if hovered { 82 } else { 61 });
    let edge = if r.me_burst {
        colour
    } else if hovered {
        Color32::from_rgba_unmultiplied(red, green, blue, 102)
    } else {
        Color32::TRANSPARENT
    };
    Look { fill, edge, text: colour.lerp_to_gamma(Color32::WHITE, 0.5) }
}

#[derive(Default)]
pub struct Bursts {
    /// Each laid-out super reaction's count: (pass, count).
    seen: HashMap<(Id, u64), (u64, u32)>,
    /// Bursts playing: message, emoji key, and when they started.
    playing: Vec<(Id, u64, f64)>,
    /// The pill under the pointer.
    hovered: Option<(Id, u64)>,
}

impl Bursts {
    /// Called as a super reaction is laid out: a burst starts when its count
    /// went up since the pass before (a reaction just added, not one already
    /// there when the message came on screen). `limit`: at most this many play
    /// at once (`None`: no limit).
    pub fn note(&mut self, msg: Id, key: u64, count: u32, pass: u64, now: f64, limit: Option<usize>) {
        let (was_pass, was) = self.seen.entry((msg, key)).or_insert((pass, count));
        let grew = *was_pass + 1 >= pass && count > *was;
        (*was_pass, *was) = (pass, count);
        if grew {
            self.start(msg, key, now, limit);
        }
    }

    /// Plays it again when the pointer comes onto its pill.
    pub fn hover(&mut self, msg: Id, key: u64, hovered: bool, now: f64, limit: Option<usize>) {
        match (hovered, self.hovered == Some((msg, key))) {
            (true, false) => {
                self.hovered = Some((msg, key));
                self.start(msg, key, now, limit);
            }
            (false, true) => self.hovered = None,
            _ => {}
        }
    }

    /// Starts its burst.
    pub fn start(&mut self, msg: Id, key: u64, now: f64, limit: Option<usize>) {
        if !super::animating() {
            return;
        }
        self.playing.retain(|&(m, k, at)| (now - at) < f64::from(LENGTH) && (m, k) != (msg, key));
        if limit.is_none_or(|n| self.playing.len() < n) {
            self.playing.push((msg, key, now));
        }
    }

    /// How far its burst has played, 0 to 1 (`None`: not playing).
    pub fn progress(&self, msg: Id, key: u64, now: f64) -> Option<f32> {
        let &(_, _, at) = self.playing.iter().find(|&&(m, k, _)| (m, k) == (msg, key))?;
        let t = ((now - at) as f32) / LENGTH;
        (0.0..1.0).contains(&t).then_some(t)
    }

    /// Forgets messages no longer laid out (`pass`: this one).
    pub fn forget_old(&mut self, pass: u64) {
        if self.seen.len() > 512 {
            self.seen.retain(|_, (p, _)| *p + 1 >= pass);
        }
    }
}

/// The burst at `t` (0 to 1) around the pill's emoji at `centre`: the emoji
/// swells and fades over a ring of sparks in the reaction's colours.
pub fn paint(painter: &egui::Painter, centre: Pos2, t: f32, r: &Reaction, emoji: Option<&str>) {
    let [red, green, blue] = r.burst_rgb().unwrap_or(FALLBACK);
    let second = r.burst_colors.get(1).and_then(|h| u32::from_str_radix(h.trim_start_matches('#').get(..6)?, 16).ok());
    let other = second.map_or(Color32::WHITE, |n| Color32::from_rgb((n >> 16) as u8, (n >> 8) as u8, n as u8));
    let fade = 1.0 - t * t;
    // The sparks fly out fast and slow down.
    let out = 1.0 - (1.0 - t).powi(3);
    for i in 0..12 {
        let angle = i as f32 * std::f32::consts::TAU / 12.0 + 0.3;
        let dist = 14.0 + 46.0 * out * if i % 2 == 0 { 1.0 } else { 0.7 };
        let at = centre + vec2(angle.cos(), angle.sin()) * dist;
        let colour = if i % 2 == 0 { Color32::from_rgb(red, green, blue) } else { other };
        painter.circle_filled(at, (3.5 * (1.0 - t)).max(0.5), colour.gamma_multiply(fade));
    }
    painter.circle_stroke(centre, 10.0 + 34.0 * out, Stroke::new(3.0 * (1.0 - t), Color32::from_rgb(red, green, blue).gamma_multiply(fade * 0.6)));
    // The emoji: up to twice its size halfway, back by the end.
    if let Some(url) = emoji {
        let size = 20.0 * (1.0 + (t * std::f32::consts::PI).sin());
        if let Ok(egui::load::TexturePoll::Ready { texture }) = egui::Image::new(url).load_for_size(painter.ctx(), vec2(40.0, 40.0)) {
            let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
            painter.image(texture.id, Rect::from_center_size(centre, vec2(size, size)), uv, Color32::WHITE.gamma_multiply(fade.max(0.3)));
        }
    }
}

/// Discord's super reaction mark: a four-pointed sparkle.
pub fn sparkle(painter: &egui::Painter, centre: Pos2, size: f32, colour: Color32) {
    let (long, short) = (size / 2.0, size / 7.0);
    let points = (0..8)
        .map(|i| {
            let angle = i as f32 * std::f32::consts::FRAC_PI_4 - std::f32::consts::FRAC_PI_2;
            let d = if i % 2 == 0 { long } else { short };
            pos2(centre.x + angle.cos() * d, centre.y + angle.sin() * d)
        })
        .collect();
    painter.add(egui::Shape::convex_polygon(points, colour, Stroke::NONE));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_burst_plays_only_when_one_is_added() {
        super::super::set_animating(true);
        let mut b = Bursts::default();
        b.note(Id(1), 7, 3, 10, 0.0, Some(PLAYING_LIMIT));
        assert_eq!(b.progress(Id(1), 7, 0.1), None, "already there when it came on screen");
        b.note(Id(1), 7, 4, 11, 1.0, Some(PLAYING_LIMIT));
        assert_eq!(b.progress(Id(1), 7, 1.5), Some(0.5), "one more");
        assert_eq!(b.progress(Id(1), 7, 2.5), None, "over");
        b.note(Id(1), 7, 5, 40, 3.0, Some(PLAYING_LIMIT));
        assert_eq!(b.progress(Id(1), 7, 3.1), None, "off screen for a while: as it is");
    }

    #[test]
    fn only_so_many_play_at_once() {
        super::super::set_animating(true);
        let mut b = Bursts::default();
        for key in 0..3 {
            b.start(Id(1), key, 0.0, Some(2));
        }
        assert!(b.progress(Id(1), 1, 0.5).is_some());
        assert_eq!(b.progress(Id(1), 2, 0.5), None, "a third waits");
        b.start(Id(1), 2, 0.0, None);
        assert!(b.progress(Id(1), 2, 0.5).is_some(), "without a limit it plays");
    }
}
