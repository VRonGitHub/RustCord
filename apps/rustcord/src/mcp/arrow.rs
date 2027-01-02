//! What you see of an AI app while it does something in the window: an arrow
//! with its name on it, which glides to what it clicks, and text that is typed
//! letter by letter. How they move is here; [`super::hand`] says where to, and
//! `crate::ui::mcp` paints them.

use discord::model::Id;
use eframe::egui::{pos2, vec2, Color32, Pos2, Rect, Ui};
use std::cell::Cell;
use std::time::{Duration, Instant};

/// The longest the arrow is on its way, in seconds.
const LONGEST_WAY: f32 = 0.5;
/// Its way bows out by this much of its length.
const BOW: f32 = 0.06;
/// How long it holds the button down.
pub const PRESS: Duration = Duration::from_millis(110);
/// Typing takes this long for each letter, and at most this in all.
const LETTER: Duration = Duration::from_millis(24);
const LONGEST_TYPING: Duration = Duration::from_millis(1300);

/// The arrow: on its way, or where it arrived.
#[derive(Clone, Copy, Debug)]
pub struct Arrow {
    from: Pos2,
    to: Pos2,
    left: Instant,
    takes: Duration,
    /// When it last pressed.
    pub pressed: Option<Instant>,
}

impl Arrow {
    pub fn new(at: Pos2, now: Instant) -> Self {
        Self { from: at, to: at, left: now, takes: Duration::ZERO, pressed: None }
    }

    /// Sends it to `to`, and says how long it takes. `glides`: it can be seen
    /// on its way; else it is there at once.
    pub fn go(&mut self, to: Pos2, now: Instant, glides: bool) -> Duration {
        self.from = self.at(now);
        (self.to, self.left) = (to, now);
        self.takes = if glides { way(self.from.distance(to)) } else { Duration::ZERO };
        self.takes
    }

    /// Where it is: on a slight bow, slow at both ends, as a hand moves a
    /// mouse.
    pub fn at(&self, now: Instant) -> Pos2 {
        let part = if self.takes.is_zero() { 1.0 } else { (now.saturating_duration_since(self.left).as_secs_f32() / self.takes.as_secs_f32()).min(1.0) };
        let part = part * part * part * (10.0 - part * (15.0 - 6.0 * part));
        let way = self.to - self.from;
        self.from + way * part + vec2(way.y, -way.x) * (BOW * 4.0 * part * (1.0 - part))
    }

    pub fn arrived(&self, now: Instant) -> bool {
        now >= self.left + self.takes
    }
}

/// How long the arrow takes for `length`: longer for a longer way, but far
/// less than so many times longer.
fn way(length: f32) -> Duration {
    if length < 2.0 {
        return Duration::ZERO;
    }
    Duration::from_secs_f32((0.12 + 0.07 * (1.0 + length / 40.0).log2()).min(LONGEST_WAY))
}

/// Text on its way in, letter by letter: with a longer beat after a word and
/// after a sentence, and each emoji in one go.
#[derive(Clone, Debug)]
pub struct Typing {
    pub text: String,
    began: Instant,
    takes: Duration,
    /// Of each sign, when it is in (1 is the end) and where it ends.
    signs: Vec<(f32, usize)>,
}

impl Typing {
    pub fn new(text: String, now: Instant) -> Self {
        let mut signs: Vec<(f32, usize)> = Vec::new();
        let (mut beats, mut joined, mut whole) = (0.0, false, 0);
        for (i, c) in text.char_indices() {
            let end = i + c.len_utf8();
            match signs.last_mut() {
                Some(last) if i < whole || joined || joins(c) => last.1 = end,
                _ => {
                    beats += match c {
                        '.' | ',' | ';' | ':' | '!' | '?' | '\n' => 3.0,
                        c if c.is_whitespace() => 1.7,
                        _ => 1.0,
                    };
                    signs.push((beats, end));
                    whole = i + emoji(&text[i..]);
                }
            }
            joined = c == '\u{200d}';
        }
        signs.iter_mut().for_each(|(when, _)| *when /= beats);
        let takes = (LETTER * u32::try_from(signs.len()).unwrap_or(u32::MAX).min(1000)).min(LONGEST_TYPING);
        Self { text, began: now, takes, signs }
    }

    /// How far it is by `now`, in bytes of the text.
    pub fn typed(&self, now: Instant) -> usize {
        if self.done(now) {
            return self.text.len();
        }
        let part = now.saturating_duration_since(self.began).as_secs_f32() / self.takes.as_secs_f32();
        let signs = self.signs.partition_point(|(when, _)| *when <= part);
        signs.checked_sub(1).map_or(0, |last| self.signs[last].1)
    }

    pub fn done(&self, now: Instant) -> bool {
        now >= self.began + self.takes
    }
}

/// `c` belongs to the sign before it: an accent, or part of an emoji.
fn joins(c: char) -> bool {
    matches!(c, '\u{300}'..='\u{36f}' | '\u{200d}' | '\u{20e3}' | '\u{fe0e}' | '\u{fe0f}' | '\u{1f3fb}'..='\u{1f3ff}' | '\u{e0020}'..='\u{e007f}')
}

/// How long the server's emoji is that `s` begins with ("<:crab:123>"). 0: it
/// begins with none.
fn emoji(s: &str) -> usize {
    let Some((emoji, _)) = s.split_once('>') else { return 0 };
    let parts = emoji.strip_prefix("<a:").or_else(|| emoji.strip_prefix("<:")).and_then(|e| e.split_once(':'));
    let is_one = parts.is_some_and(|(name, id)| !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '_') && !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()));
    if is_one { emoji.len() + 1 } else { 0 }
}

/// The colour people know an AI app by. None: the theme's.
pub fn color(app: &str) -> Option<Color32> {
    match app {
        "Claude" | "Claude Code" => Some(Color32::from_rgb(0xc1, 0x5f, 0x3c)),
        "Codex" | "ChatGPT" => Some(Color32::from_rgb(0x0f, 0x83, 0x67)),
        _ => None,
    }
}

/// Something in the window the arrow goes to when a tool does something to it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// A server's icon.
    Server(Id),
    /// A channel, chat or thread in the list beside the chat.
    Channel(Id),
    Message(Id),
    /// Somebody in the member list.
    Person(Id),
    /// The box messages are written in, of this chat.
    Box(Id),
}

impl Place {
    /// Where in `rect`, which it takes up, the arrow points.
    pub fn aim(self, rect: Rect) -> Pos2 {
        match self {
            Place::Server(_) => rect.center() + vec2(2.0, 4.0),
            Place::Channel(_) | Place::Person(_) | Place::Box(_) => pos2(rect.left() + (rect.width() * 0.45).min(180.0), rect.center().y + 2.0),
            Place::Message(_) => pos2(rect.left() + (rect.width() * 0.4).min(240.0), rect.bottom() - (rect.height() * 0.4).min(18.0)),
        }
    }
}

thread_local! {
    /// What the arrow is about to go to, and where that was drawn.
    static LOOKS_FOR: Cell<Option<(Place, Option<Rect>)>> = const { Cell::new(None) };
}

/// From now on `place` is noted when it is drawn. None: nothing is.
pub fn look_for(place: Option<Place>) {
    LOOKS_FOR.set(place.map(|place| (place, None)));
}

/// Where what is looked for was drawn, as far as you can see it.
pub fn found() -> Option<Rect> {
    LOOKS_FOR.get().and_then(|(_, at)| at)
}

/// `place` is drawn at `rect`. (Next to nothing to do, unless an AI app is
/// about to do something there.)
pub fn drawn(ui: &Ui, place: Place, rect: Rect) {
    if LOOKS_FOR.get().is_some_and(|(wanted, _)| wanted == place) {
        let seen = rect.intersect(ui.clip_rect());
        if seen.width() >= 12.0 && seen.height() >= 12.0 {
            LOOKS_FOR.set(Some((place, Some(seen))));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    #[test]
    fn the_arrow_glides_there_and_stays() {
        let start = Instant::now();
        let mut arrow = Arrow::new(pos2(100.0, 100.0), start);
        let takes = arrow.go(pos2(500.0, 100.0), start, true);
        assert!(takes > 200 * MS && takes <= Duration::from_secs_f32(LONGEST_WAY));
        // Never back, and never a jump: slow at both ends, a little off the
        // straight line between them.
        let mut last = arrow.at(start);
        assert_eq!(last, pos2(100.0, 100.0));
        for i in 1..=20 {
            let at = arrow.at(start + takes * i / 20);
            assert!(at.x >= last.x && at.x - last.x < 400.0 * 0.11, "{last:?} -> {at:?}");
            assert!((at.y - 100.0).abs() <= 400.0 * BOW + 0.1);
            last = at;
        }
        assert!(arrow.at(start + takes / 20).x - 100.0 < 2.0);
        assert_eq!(arrow.at(start + takes), pos2(500.0, 100.0));
        assert!(!arrow.arrived(start + takes / 2) && arrow.arrived(start + takes));
        // Sent on halfway, it goes on from where it is.
        let half = start + takes / 2;
        let was = arrow.at(half);
        arrow.go(pos2(100.0, 300.0), half, true);
        assert_eq!(arrow.at(half), was);
        // Nothing moves: it is there.
        assert_eq!(arrow.go(pos2(9.0, 9.0), half, false), Duration::ZERO);
        assert_eq!(arrow.at(half), pos2(9.0, 9.0));
    }

    #[test]
    fn typing_goes_through_the_text_once_and_ends() {
        let start = Instant::now();
        let typing = Typing::new("Hi there. 👍🏽 née\u{301}e <:crab:123> 1 < 2 👨‍👩‍👧!".into(), start);
        let (mut last, mut steps) = (0, 0);
        for i in 0..=1400 {
            let at = typing.typed(start + MS * i);
            assert!(at >= last && typing.text.is_char_boundary(at));
            if at > last {
                steps += 1;
                // Whole signs only.
                let next = typing.text[at..].chars().next();
                let so_far = &typing.text[..at];
                assert!(!next.is_some_and(joins) && !so_far.ends_with('\u{200d}') && (!so_far.contains("<:") || so_far.contains("123>")), "{so_far:?}");
            }
            last = at;
        }
        assert!(steps > 20 && last == typing.text.len());
        assert!(typing.done(start + LONGEST_TYPING));
        // However long it is, you don't wait long.
        let long = Typing::new("word ".repeat(700), start);
        assert!(long.typed(start + LONGEST_TYPING / 2) > 1000 && !long.done(start + LONGEST_TYPING / 2));
        assert!(long.done(start + LONGEST_TYPING));
        assert!(Typing::new(String::new(), start).done(start));
    }

    #[test]
    fn a_place_is_found_where_you_can_see_it() {
        use eframe::egui::{CentralPanel, Context, RawInput, ScrollArea};
        let screen = Rect::from_min_size(Pos2::ZERO, vec2(400.0, 300.0));
        let frame = |offset: f32| {
            let _ = Context::default().run(RawInput { screen_rect: Some(screen), ..Default::default() }, |ctx| {
                CentralPanel::default().show(ctx, |ui| {
                    ScrollArea::vertical().vertical_scroll_offset(offset).show(ui, |ui| {
                        for i in 1..=40 {
                            let (rect, _) = ui.allocate_exact_size(vec2(200.0, 40.0), eframe::egui::Sense::hover());
                            drawn(ui, Place::Message(Id(i)), rect);
                        }
                    });
                });
            });
            found()
        };
        assert_eq!(frame(0.0), None);
        look_for(Some(Place::Message(Id(2))));
        let at = frame(0.0).expect("in view");
        assert!(at.height() == 40.0 && at.contains(Place::Message(Id(2)).aim(at)));
        look_for(Some(Place::Message(Id(30))));
        assert_eq!(frame(0.0), None);
        look_for(Some(Place::Channel(Id(2))));
        assert_eq!(frame(0.0), None);
        look_for(None);
        assert_eq!(frame(0.0), None);
    }
}
