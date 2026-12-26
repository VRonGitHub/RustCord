//! Discord's F6: the keyboard goes round the parts of the window (the
//! servers, the channels, the chat, the members). Then the arrow keys move
//! from row to row, Enter opens one, Shift + F10 is its right-click menu and
//! Escape goes back to the message box.

use crate::app::RustCord;
use eframe::egui::{self, vec2, Event, PointerButton, Pos2, Response};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Mutex;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Section {
    Servers,
    Channels,
    Chat,
    Members,
}

const ORDER: [Section; 4] = [Section::Servers, Section::Channels, Section::Chat, Section::Members];

impl Section {
    /// The part after this one, or before it.
    fn beside(self, next: bool) -> Self {
        let n = ORDER.len();
        ORDER[(self as usize + if next { 1 } else { n - 1 }) % n]
    }
}

/// The part F6 is waiting on, plus one (0: none), so that a row drawn at any
/// other time costs one look at this.
static WANTED: AtomicU8 = AtomicU8::new(0);
/// The row it goes to: the open server or channel, else the first drawn.
static BEST: Mutex<Option<(egui::Id, bool)>> = Mutex::new(None);

/// A row of `section`, as it's drawn: F6 stops on the `open` one.
pub(super) fn offer(resp: &Response, section: Section, open: bool) {
    if WANTED.load(Ordering::Relaxed) == section as u8 + 1 {
        let mut best = BEST.lock().unwrap_or_else(|e| e.into_inner());
        if best.is_none_or(|(_, was_open)| open && !was_open) {
            *best = Some((resp.id, open));
        }
    }
}

#[derive(Default)]
pub struct Sections {
    /// Where F6 last went; `None` once the mouse or Escape took over.
    at: Option<Section>,
    /// The row that had the keyboard last.
    row: Option<egui::Id>,
    /// Being looked for: the part, which way round, and how many are left to try.
    seeking: Option<(Section, bool, u8)>,
}

/// A right click at `at`, a frame after the pointer gets there (egui looks
/// for what is under it as a frame begins), then back to `home`. Pressed and
/// let go in one, so that a moving mouse can't come between.
fn right_click(at: Pos2, home: Option<Pos2>) -> Vec<Vec<Event>> {
    let button = |pressed| Event::PointerButton { pos: at, button: PointerButton::Secondary, pressed, modifiers: Default::default() };
    vec![vec![Event::PointerMoved(at)], vec![Event::PointerMoved(at), button(true), button(false)], vec![home.map_or(Event::PointerGone, Event::PointerMoved)]]
}

impl RustCord {
    /// F6 (Shift + F6: the other way round).
    pub(super) fn step_section(&mut self, ctx: &egui::Context, next: bool) {
        let from = self.sections.at.unwrap_or(Section::Chat);
        self.seek_section(from.beside(next), next, ORDER.len() as u8 - 1);
        ctx.request_repaint();
    }

    fn seek_section(&mut self, to: Section, next: bool, left: u8) {
        *BEST.lock().unwrap_or_else(|e| e.into_inner()) = None;
        WANTED.store(to as u8 + 1, Ordering::Relaxed);
        self.sections.seeking = Some((to, next, left));
    }

    /// Whether F6 has the keyboard outside the chat; Escape gives it back.
    pub(super) fn leave_section(&mut self) -> bool {
        let away = self.sections.at.take().is_some_and(|s| s != Section::Chat);
        self.compose.focus_composer |= away;
        away
    }

    /// After the window's parts are drawn: F6's row gets the keyboard, and
    /// Discord's ring shows where it is.
    pub(super) fn sections_end(&mut self, ctx: &egui::Context) {
        if let Some((to, next, left)) = self.sections.seeking.take() {
            WANTED.store(0, Ordering::Relaxed);
            let row = BEST.lock().unwrap_or_else(|e| e.into_inner()).take();
            if to == Section::Chat && self.current_channel.is_some() {
                self.sections.at = Some(to);
                self.compose.blurred = None;
                self.compose.focus_composer = true;
                ctx.request_repaint();
            } else if let Some((id, _)) = row {
                self.sections.at = Some(to);
                ctx.memory_mut(|m| m.request_focus(id));
                ctx.request_repaint();
            } else if left > 0 {
                // (No members beside a DM, no message box on Friends.)
                self.seek_section(to.beside(next), next, left - 1);
                ctx.request_repaint();
            }
            return;
        }
        // (The quick switcher or a dialog over it all has a look of its own.)
        if self.sections.at.is_none_or(|s| s == Section::Chat) || self.switcher.is_some() || super::covered(ctx) {
            return;
        }
        // (The right click Shift + F10 makes isn't the mouse.)
        let mouse = self.queued_input.is_empty() && ctx.input(|i| i.pointer.any_pressed());
        let mut focused = ctx.memory(|m| m.focused());
        // A menu the row opened closed on Escape, which took the row's focus too.
        if let Some(row) = self.sections.row.filter(|_| focused.is_none() && !mouse && ctx.input(|i| i.key_pressed(egui::Key::Escape))) {
            ctx.memory_mut(|m| m.request_focus(row));
            focused = Some(row);
        }
        self.sections.row = focused;
        match focused.and_then(|id| ctx.read_response(id)).filter(|_| !mouse) {
            Some(r) => super::message_keys::ring(&ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::new("section_ring"))), r.interact_rect.shrink(2.0)),
            None => self.sections.at = None,
        }
    }

    /// Discord's Shift + F10: the right-click menu of what has the keyboard
    /// (a message, a row F6 went to, a text box).
    pub(super) fn open_menu_with_keyboard(&mut self, ctx: &egui::Context) {
        let message = self.msg_focus.ring.get().filter(|_| self.msg_focus.keyboard && self.msg_focus.msg.is_some());
        let at = match message {
            // (Past its text and pictures, which have menus of their own.)
            Some(rect) => Some(rect.right_center() - vec2(24.0, 0.0)),
            None => ctx.memory(|m| m.focused()).and_then(|id| ctx.read_response(id)).map(|r| match r.interact_rect {
                text if text.width() > 300.0 => text.left_center() + vec2(8.0, 0.0),
                row => row.center(),
            }),
        };
        if let Some(at) = at {
            self.queued_input.extend(right_click(at, ctx.input(|i| i.pointer.latest_pos())));
            ctx.request_repaint();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{pos2, CentralPanel, Sense};

    #[test]
    fn f6_goes_round_both_ways() {
        assert_eq!(Section::Chat.beside(true), Section::Members);
        assert_eq!(Section::Members.beside(true), Section::Servers);
        assert_eq!(Section::Servers.beside(false), Section::Members);
        let round = (0..4).fold(Section::Chat, |s, _| s.beside(true));
        assert_eq!(round, Section::Chat);
    }

    #[test]
    fn the_keyboards_right_click_is_one_to_egui() {
        let ctx = egui::Context::default();
        let mut clicked = false;
        let mut draw = |events: Vec<Event>| {
            let _ = ctx.run(egui::RawInput { events, ..Default::default() }, |ctx| {
                CentralPanel::default().show(ctx, |ui| {
                    clicked |= ui.interact(egui::Rect::from_min_size(pos2(10.0, 10.0), vec2(100.0, 40.0)), egui::Id::new("row"), Sense::click()).secondary_clicked();
                });
            });
        };
        draw(Vec::new());
        for events in right_click(pos2(50.0, 30.0), Some(pos2(500.0, 500.0))) {
            draw(events);
        }
        assert!(clicked);
    }
}
