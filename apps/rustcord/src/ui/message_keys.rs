//! Discord's keyboard navigation in the chat. Tab in the message box turns
//! keyboard mode on (any mouse press turns it off again); in it, ↑ in the
//! empty box focuses the newest message, ↑ / ↓ and Home / End move between
//! messages, and the focused one takes Discord's keys: E edit, Backspace
//! delete, P pin, + react, R reply, F forward, S speak, T thread, Ctrl + C
//! copy its text, Alt + Enter mark unread, Esc back to the box.

use crate::app::RustCord;
use crate::features::PickerTarget;
use discord::model::{Id, Message};
use eframe::egui::{self, pos2, vec2, Color32, Key, Modifiers, Rect, Rounding, Stroke, Ui};
use std::cell::{Cell, RefCell};

/// Discord's focus ring (`--focus-primary`).
const RING: Color32 = Color32::from_rgb(0x00, 0xb0, 0xf4);

/// Message flag: a thread was started from it.
const HAS_THREAD: u64 = 1 << 5;

#[derive(Default)]
pub struct MessageFocus {
    /// Keyboard mode: on with Tab in the message box, off with a mouse press.
    pub keyboard: bool,
    /// The focused message: (channel, message).
    pub msg: Option<(Id, Id)>,
    /// Scroll the focused message into sight on the next pass.
    pub(super) reveal: Cell<bool>,
    /// The messages the chat laid out last pass, top to bottom (kept only in
    /// keyboard mode): what ↑ / ↓ step through, so folded and hidden ones
    /// are passed over as they are on screen.
    pub(super) order: RefCell<(Id, Vec<Id>)>,
    /// Where the focused message was last drawn (for Shift + F10).
    pub(super) ring: Cell<Option<Rect>>,
}

impl MessageFocus {
    /// Whether `m` is the focused message.
    pub(super) fn on(&self, m: &Message) -> bool {
        self.keyboard && self.msg == Some((m.channel_id, m.id))
    }

    /// The chat starts laying out `ch`'s messages.
    pub(super) fn begin_list(&self, ch: Id) {
        if self.keyboard {
            *self.order.borrow_mut() = (ch, Vec::new());
        }
    }

    /// `id` was laid out (on screen or not).
    pub(super) fn laid_out(&self, id: Id) {
        if self.keyboard {
            self.order.borrow_mut().1.push(id);
        }
    }

    /// Whether to scroll `id` into sight now (once).
    pub(super) fn take_reveal(&self, id: Id) -> bool {
        self.msg.is_some_and(|(_, m)| m == id) && self.reveal.replace(false)
    }

    /// Discord's ring around the focused message, over the rows next to it
    /// (it reaches 4 px above and below) and inside the chat's clip.
    pub(super) fn paint_ring(&self, ui: &Ui, rect: Rect) {
        self.ring.set(Some(rect.intersect(ui.clip_rect())));
        let ring = Rect::from_min_max(pos2(rect.left() + 2.0, rect.top() - 2.0), pos2(rect.right() - 2.0, rect.bottom() + 2.0));
        let layer = egui::LayerId::new(egui::Order::Middle, egui::Id::new("message_focus_ring"));
        let rounding = Rounding { nw: 2.0, sw: 2.0, ne: 6.0, se: 6.0 };
        ui.ctx().layer_painter(layer).with_clip_rect(ui.clip_rect()).rect_stroke(ring, rounding, Stroke::new(4.0_f32, RING));
    }
}

/// Discord's focus ring around a row outside the chat.
pub(super) fn ring(p: &egui::Painter, rect: Rect) {
    p.rect_stroke(rect, 8.0, Stroke::new(3.0_f32, RING));
}

/// What Escape does in the chat with nothing over it.
#[derive(Debug, PartialEq, Eq)]
enum Escape {
    CloseSearch,
    StopEdit,
    StopReply,
    StopSchedule,
    RemoveFiles,
    CloseNewThread,
    EndKeyboardMode,
    /// Both chats on screen read, or back at their newest messages.
    CatchUp,
    CloseBeside,
    CloseCallChat,
    ToPresent,
}

/// What there is for Escape to leave.
#[derive(Clone, Copy, Debug, Default)]
struct ChatState {
    searching: bool,
    editing: bool,
    replying: bool,
    scheduling: bool,
    /// Files wait in a message box on screen.
    files: bool,
    new_thread: bool,
    keyboard: bool,
    /// Unread messages, or older ones than the newest on screen.
    behind: bool,
    /// A thread or channel beside the open one.
    beside: bool,
    call_chat: bool,
}

/// Discord's order (web module 92960), one step a press; the files waiting in
/// the message box go once its reply and schedule are gone.
fn escape(s: ChatState) -> Escape {
    [
        (s.searching, Escape::CloseSearch),
        (s.editing, Escape::StopEdit),
        (s.replying, Escape::StopReply),
        (s.scheduling, Escape::StopSchedule),
        (s.files, Escape::RemoveFiles),
        (s.new_thread, Escape::CloseNewThread),
        (s.keyboard, Escape::EndKeyboardMode),
        (s.behind, Escape::CatchUp),
        (s.beside, Escape::CloseBeside),
        (s.call_chat, Escape::CloseCallChat),
    ]
    .into_iter()
    .find_map(|(there, step)| there.then_some(step))
    .unwrap_or(Escape::ToPresent)
}

/// Layers that stay over the chat by themselves: Escape isn't theirs.
const PASSIVE: [&str; 5] = ["chat_export_jobs", "stream_card", "call_effect_bar", "forum_media_row", "application_coachmark"];

/// Whether a menu, list or popout was up as this frame began.
fn menu_up(ctx: &egui::Context) -> bool {
    let layers = ctx.memory(|m| m.areas().visible_layer_ids());
    layers.into_iter().any(|l| {
        l.order == egui::Order::Foreground
            && !PASSIVE.iter().any(|p| l.id == egui::Id::new(p))
            && egui::AreaState::load(ctx, l.id).is_some_and(|a| a.interactable && a.rect().is_positive())
    })
}

/// What a key press does to the focused message.
enum Act {
    Move(Step),
    Back,
    Delete,
    Edit,
    Pin,
    React,
    Reply,
    Forward,
    Speak,
    Thread,
    MarkUnread,
    Copy,
}

#[derive(Clone, Copy)]
enum Step {
    Up,
    Down,
    First,
    Last,
}

/// The action for a key, as Discord's message list reads them: most with no
/// modifier, some with Shift too (P, +, R, F, T), Alt + Enter.
fn act(key: Key, m: Modifiers) -> Option<Act> {
    let plain = m.is_none();
    let shift = m.shift && !(m.alt || m.ctrl || m.command || m.mac_cmd);
    let alt = m.alt && !(m.shift || m.ctrl || m.command || m.mac_cmd);
    Some(match key {
        Key::ArrowUp if plain => Act::Move(Step::Up),
        Key::ArrowDown if plain => Act::Move(Step::Down),
        Key::Home if plain => Act::Move(Step::First),
        Key::End if plain => Act::Move(Step::Last),
        Key::Escape => Act::Back,
        Key::Backspace if plain => Act::Delete,
        Key::E if plain => Act::Edit,
        Key::P if plain || shift => Act::Pin,
        Key::Plus if plain || shift => Act::React,
        Key::Equals if shift => Act::React,
        Key::R if plain || shift => Act::Reply,
        Key::F if plain || shift => Act::Forward,
        Key::S if plain => Act::Speak,
        Key::T if plain || shift => Act::Thread,
        Key::Enter if alt => Act::MarkUnread,
        _ => return None,
    })
}

impl RustCord {
    /// Escape, before anything is drawn: `true` when the chat took it. What
    /// is over the chat, or reads the key itself, goes first.
    pub(super) fn escape_chat(&mut self, ctx: &egui::Context) -> bool {
        if super::covered(ctx) || menu_up(ctx) || self.chat_covered(ctx) {
            return false;
        }
        if self.leave_section() {
            return true;
        }
        let Some(ch) = self.current_channel.filter(|_| !self.guild_page_active() && !self.onboarding_covers_chat()) else { return false };
        let on_message = self.msg_focus.keyboard && self.msg_focus.msg.is_some();
        let reads_it = on_message
            || self.incoming_call().is_some()
            || self.voice_messages.hold.is_some()
            || self.compose.command.is_some()
            || self.compose.text_menu.is_some()
            || self.compose.upload_edit.is_some()
            || self.compose.remove_attachment.is_some()
            || self.forum.drafting()
            || self.moderation.view.is_some()
            || !self.verify.is_empty()
            || !self.picked_msgs.1.is_empty()
            || ctx.input(|i| i.pointer.any_down());
        // (Escape in the search box with no results just leaves the box.)
        let searching = self.search.is_some();
        if reads_it || (!searching && ctx.memory(|m| m.had_focus_last_frame(egui::Id::new("chat_search_input")))) {
            return false;
        }
        let beside = self.split_thread();
        let shown = [Some(ch), beside];
        let on = |c: Id| shown.contains(&Some(c));
        let behind: Vec<Id> = shown.into_iter().flatten().filter(|c| self.behind(*c)).collect();
        // (Not files behind a call, where the message box can't be seen.)
        let call_only = self.showing_call_view() && !self.golive_ui.chat_open;
        let with_files = |c: &Id| self.uploads.get(c).is_some_and(|l| !l.is_empty()) && !(call_only && *c == ch);
        let mut files: Vec<Id> = shown.into_iter().flatten().filter(with_files).collect();
        // The message box being written in goes first.
        files.sort_by_key(|c| !ctx.memory(|m| m.had_focus_last_frame(super::translate_send::composer_id(*c))));
        let step = escape(ChatState {
            searching,
            editing: self.editing.as_ref().is_some_and(|e| on(e.channel)),
            replying: self.reply.as_ref().is_some_and(|r| on(r.channel)),
            scheduling: self.compose.schedule.is_some_and(|(c, _)| on(c)),
            files: !files.is_empty(),
            new_thread: self.compose.new_thread.as_ref().is_some_and(|d| d.channel == ch),
            keyboard: self.msg_focus.keyboard,
            behind: !behind.is_empty(),
            beside: beside.is_some(),
            call_chat: self.showing_call_view() && self.golive_ui.chat_open,
        });
        match step {
            Escape::CloseSearch => self.close_search(),
            Escape::StopEdit => self.apply_action(super::chat::UiAction::CancelEdit),
            Escape::StopReply => {
                self.reply = None;
                self.msg_focus.keyboard = false;
            }
            Escape::StopSchedule => self.compose.schedule = None,
            Escape::RemoveFiles => {
                if let Some(c) = files.first() {
                    self.drop_uploads(*c);
                }
            }
            Escape::CloseNewThread => self.compose.new_thread = None,
            Escape::EndKeyboardMode => self.msg_focus.keyboard = false,
            Escape::CatchUp => {
                for c in behind {
                    if self.store.messages.get(&c).is_some_and(|cm| cm.newer) {
                        self.scroll_to_present(c);
                    }
                    self.mark_channel_read(c);
                }
            }
            Escape::CloseBeside => {
                if let Some(c) = beside {
                    self.close_beside(c);
                }
            }
            Escape::CloseCallChat => self.golive_ui.chat_open = false,
            Escape::ToPresent => self.scroll_to_present(ch),
        }
        // (egui took the caret on Escape; Discord's message box keeps it.)
        self.compose.focus_composer |= self.compose.blurred != Some(ch);
        true
    }

    /// Whether `ch` has something unread, or shows older messages than its newest.
    fn behind(&self, ch: Id) -> bool {
        self.new_since.is_some_and(|n| n.channel == ch)
            || self.unread_marker.contains_key(&ch)
            || self.store.is_unread(ch)
            || self.store.mentions(ch) > 0
            || self.store.messages.get(&ch).is_some_and(|cm| cm.newer)
    }

    /// Whether a dialog, menu or picker over the chat has the keys.
    pub(super) fn chat_covered(&self, ctx: &egui::Context) -> bool {
        self.settings_open
            || self.shortcuts_open
            || self.switcher.is_some()
            || self.context_menu.is_some()
            || self.friend_menu.is_some()
            || self.account_menu.is_some()
            || self.emoji_picker.is_some()
            || self.gif_picker.is_some()
            || self.compose.launcher.is_some()
            || self.profile.is_some()
            || self.full_profile.is_some()
            || self.viewer.is_some()
            || self.inbox.is_some()
            || self.pins.is_some()
            || self.threads_popout.is_some()
            || self.server_dialog.is_some()
            || self.pin_confirm.is_some()
            || self.message_confirm.is_some()
            || ctx.memory(|m| m.any_popup_open())
            || super::shortcuts::other_dialog_up(ctx)
    }

    /// Before the chat is drawn: keyboard mode's end and the focused
    /// message's keys (taken out of the input, so nothing else sees them).
    pub(super) fn message_keys(&mut self, ch: Id) {
        let ctx = self.ctx.clone();
        // (Not by the right click Shift + F10 makes.)
        if self.queued_input.is_empty() && ctx.input(|i| i.pointer.any_pressed()) {
            self.msg_focus.keyboard = false;
        }
        let Some((c, id)) = self.msg_focus.msg else { return };
        if !self.msg_focus.keyboard || c != ch {
            self.msg_focus.msg = None;
            return;
        }
        // A dialog, menu or picker up keeps the focus for after it, as on
        // Discord, but has the keys (and maybe a focused button of its own).
        if self.editing.is_some() || self.chat_covered(&ctx) {
            return;
        }
        // A text box (an edit, the message box) took the keys.
        if ctx.memory(|m| m.focused().is_some()) {
            self.msg_focus.msg = None;
            return;
        }
        let Some(m) = self.store.message(ch, id).cloned() else {
            self.msg_focus.msg = None;
            return;
        };
        let mut acts = Vec::new();
        ctx.input_mut(|i| {
            i.events.retain(|e| match e {
                egui::Event::Key { key, pressed, modifiers, .. } => match act(*key, *modifiers) {
                    Some(a) => {
                        if *pressed {
                            acts.push(a);
                        }
                        false
                    }
                    None => true,
                },
                // Ctrl / ⌘ + C arrives as a copy.
                egui::Event::Copy => {
                    acts.push(Act::Copy);
                    false
                }
                _ => true,
            });
        });
        let me = self.store.me_id();
        // (A thread's first message stands for one sent elsewhere.)
        let starter = m.kind == crate::system_messages::THREAD_STARTER;
        let mine = Some(m.author.id) == me && !starter;
        let live = !m.meta.deleted && !m.meta.pending && !m.meta.failed && !starter;
        for a in acts {
            match a {
                Act::Move(step) => self.step_message_focus(ch, id, step),
                Act::Back => {
                    self.msg_focus.msg = None;
                    self.compose.focus_composer = true;
                }
                Act::Delete => {
                    if !m.meta.deleted && (mine || m.meta.failed || (live && self.can_manage_messages(ch))) {
                        self.ask_delete(m.clone());
                    }
                }
                Act::Edit => {
                    if live && mine && super::chat::editable(&m) {
                        self.start_edit(ch, id);
                    }
                }
                Act::Pin => {
                    if live && self.can_pin(ch) {
                        self.ask_pin(m.clone(), !m.pinned);
                    }
                }
                Act::React => {
                    if live && self.can_add_reactions(ch) {
                        self.open_emoji_picker(PickerTarget::React { channel: ch, msg: id }, self.reaction_picker_at(&m));
                    }
                }
                Act::Reply => {
                    if live && self.can_reply(ch) {
                        self.start_reply(ch, id);
                    }
                }
                Act::Forward => {
                    if live {
                        self.start_forward(ch, id);
                    }
                }
                Act::Speak => {
                    if live && !m.content.is_empty() {
                        if self.is_speaking_message(id) {
                            self.stop_speaking();
                        } else {
                            self.speak(ch, id);
                        }
                    }
                }
                // Discord: a new thread from it where you may start one, else
                // its thread if it has one.
                Act::Thread => {
                    if live && self.can_create_thread(&m) {
                        self.start_thread_from(&m, "Message Shortcut");
                    } else if m.flags & HAS_THREAD != 0 {
                        self.apply_action(super::chat::UiAction::OpenThread(Id(m.id.0)));
                    }
                }
                Act::MarkUnread => {
                    if live {
                        self.mark_unread(ch, id);
                    }
                }
                Act::Copy => {
                    if !m.content.is_empty() {
                        ctx.copy_text(m.content.clone());
                    }
                }
            }
        }
    }

    /// The message box's ↑ in keyboard mode: the newest message focused.
    pub(super) fn focus_newest_message(&mut self, ch: Id) {
        let laid = {
            let order = self.msg_focus.order.borrow();
            (order.0 == ch).then(|| order.1.last().copied()).flatten()
        };
        let newest = laid.or_else(|| self.store.messages.get(&ch).and_then(|cm| cm.list.iter().rev().find(|m| !m.meta.deleted).map(|m| m.id)));
        if let Some(id) = newest {
            self.msg_focus.msg = Some((ch, id));
            self.msg_focus.reveal.set(true);
        }
    }

    fn step_message_focus(&mut self, ch: Id, id: Id, step: Step) {
        let next = {
            let order = self.msg_focus.order.borrow();
            let list = if order.0 == ch { order.1.as_slice() } else { &[] };
            let at = list.iter().position(|x| *x == id);
            match (step, at) {
                (Step::First, _) => list.first(),
                (Step::Last, _) => list.last(),
                (Step::Up, Some(i)) => i.checked_sub(1).and_then(|i| list.get(i)),
                (Step::Down, Some(i)) => list.get(i + 1),
                // No longer in the list (deleted): the one before it.
                (_, None) => list.iter().rev().find(|x| **x < id).or(list.first()),
            }
            .copied()
        };
        if let Some(next) = next {
            self.msg_focus.msg = Some((ch, next));
            self.msg_focus.reveal.set(true);
            self.ctx.request_repaint();
        }
    }

    /// Where the reaction picker opens for `m`: by its toolbar's Add
    /// Reaction button, as a click there opens it.
    fn reaction_picker_at(&self, m: &Message) -> egui::Pos2 {
        match self.hover_toolbar.get().filter(|(id, _)| *id == m.id) {
            Some((_, bar)) => {
                let cell = bar.left() + 2.0 + 32.0 * self.quick_reactions(3).len() as f32;
                // (The cell's bottom: 2 px inside the bar.)
                pos2(cell, bar.bottom() - 2.0) + vec2(-360.0, 4.0)
            }
            None => self.ctx.screen_rect().center() - vec2(200.0, 200.0),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escape_takes_one_step_at_a_time_in_discords_order() {
        let mut s = ChatState { searching: true, editing: true, replying: true, scheduling: true, files: true, new_thread: true, keyboard: true, behind: true, beside: true, call_chat: true };
        let mut steps = Vec::new();
        loop {
            let step = escape(s);
            match step {
                Escape::CloseSearch => s.searching = false,
                Escape::StopEdit => s.editing = false,
                Escape::StopReply => s.replying = false,
                Escape::StopSchedule => s.scheduling = false,
                Escape::RemoveFiles => s.files = false,
                Escape::CloseNewThread => s.new_thread = false,
                Escape::EndKeyboardMode => s.keyboard = false,
                Escape::CatchUp => s.behind = false,
                Escape::CloseBeside => s.beside = false,
                Escape::CloseCallChat => s.call_chat = false,
                Escape::ToPresent => break,
            }
            steps.push(step);
        }
        use Escape::*;
        assert_eq!(steps, [CloseSearch, StopEdit, StopReply, StopSchedule, RemoveFiles, CloseNewThread, EndKeyboardMode, CatchUp, CloseBeside, CloseCallChat]);
    }

    #[test]
    fn a_menu_takes_escape_and_a_passive_card_does_not() {
        let up = |id: &'static str, order: egui::Order| {
            let ctx = egui::Context::default();
            let mut seen = false;
            for _ in 0..3 {
                let _ = ctx.run(Default::default(), |ctx| {
                    seen = menu_up(ctx);
                    egui::Area::new(egui::Id::new(id)).order(order).fixed_pos(pos2(5.0, 5.0)).show(ctx, |ui| ui.allocate_space(vec2(50.0, 50.0)));
                });
            }
            seen
        };
        assert!(up("server_menu", egui::Order::Foreground));
        assert!(!up("chat_export_jobs", egui::Order::Foreground));
        assert!(!up("new_messages_bar", egui::Order::Middle));
    }

    #[test]
    fn keys_as_discord_reads_them() {
        let none = Modifiers::NONE;
        let shift = Modifiers::SHIFT;
        let alt = Modifiers::ALT;
        let ctrl = Modifiers::COMMAND;
        assert!(matches!(act(Key::E, none), Some(Act::Edit)));
        assert!(act(Key::E, shift).is_none());
        assert!(matches!(act(Key::Backspace, none), Some(Act::Delete)));
        assert!(act(Key::Backspace, ctrl).is_none());
        for k in [Key::P, Key::R, Key::F, Key::T] {
            assert!(act(k, none).is_some() && act(k, shift).is_some() && act(k, alt).is_none());
        }
        // "+" with or without Shift (Shift + = on most layouts).
        assert!(matches!(act(Key::Plus, none), Some(Act::React)));
        assert!(matches!(act(Key::Equals, shift), Some(Act::React)));
        assert!(act(Key::Equals, none).is_none());
        assert!(matches!(act(Key::Enter, alt), Some(Act::MarkUnread)));
        assert!(act(Key::Enter, none).is_none());
        assert!(matches!(act(Key::ArrowUp, none), Some(Act::Move(Step::Up))));
        // Alt + ↑ stays the channel key.
        assert!(act(Key::ArrowUp, alt).is_none());
        assert!(matches!(act(Key::Escape, none), Some(Act::Back)));
    }
}
