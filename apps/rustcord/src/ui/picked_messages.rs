//! Rencord's MessageSelect: deleting all the selected messages. One after the
//! other, with a pause after each: Discord takes a row of quick deletions for
//! a bot's work, and limits or locks the account it came from.

use super::button::{Alert, Button};
use crate::app::RustCord;
use crate::backend::Command;
use crate::i18n::{tr, trf};
use discord::model::Id;
use eframe::egui;
use rencord::plugins::message_select;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// A message, by its channel.
type Picked = (Id, Id);

/// What is being done about the selected messages.
#[derive(Default)]
pub struct PickedMessages {
    /// "Delete 5 Messages" was picked in the menu, and waits for a yes.
    ask: Option<Ask>,
    run: Option<Run>,
}

struct Ask {
    messages: Vec<Picked>,
    /// How many selected ones can't be deleted by you.
    others: usize,
}

/// The deletions under way.
struct Run {
    left: VecDeque<Picked>,
    /// The one under way, and whether Discord has said it's gone.
    sent: Option<Picked>,
    answered: bool,
    done: usize,
    /// When the next one goes.
    next: Instant,
    pause: Duration,
}

impl Run {
    fn all(&self) -> usize {
        self.done + usize::from(self.sent.is_some()) + self.left.len()
    }

    /// The next message's turn: once Discord has answered for the one
    /// before, and the pause after it is over.
    fn turn(&mut self, now: Instant, longer: f64) -> Option<Picked> {
        if self.sent.is_some() {
            if !self.answered {
                return None;
            }
            self.sent = None;
            self.done += 1;
            // (From the answer on, and never quite as long as the last.)
            self.next = now + self.pause.mul_f64(1.0 + longer.clamp(0.0, 1.0) * 0.3);
        }
        if now < self.next {
            return None;
        }
        (self.sent, self.answered) = (self.left.pop_front(), false);
        self.sent
    }

    fn is_over(&self) -> bool {
        self.sent.is_none() && self.left.is_empty()
    }
}

impl PickedMessages {
    /// Whether this message is about to be deleted.
    pub(super) fn leaves(&self, channel: Id, msg: Id) -> bool {
        self.run.as_ref().is_some_and(|run| run.left.contains(&(channel, msg)))
    }

    /// How far it has come, if messages of `channel` are still to go: how many
    /// are gone, and of how many.
    pub(super) fn progress(&self, channel: Id) -> Option<(usize, usize)> {
        let run = self.run.as_ref()?;
        let here = run.left.iter().chain(&run.sent).any(|(ch, _)| *ch == channel);
        here.then(|| (run.done, run.all()))
    }

    pub(super) fn stop(&mut self) {
        self.run = None;
    }

    /// Whether its question is up.
    pub(super) fn asks(&self) -> bool {
        self.ask.is_some()
    }

    /// Somebody else has deleted it meanwhile.
    pub fn gone(&mut self, channel: Id, msg: Id) {
        if let Some(run) = &mut self.run {
            run.left.retain(|m| *m != (channel, msg));
        }
    }

    /// Discord has answered for a deletion: the message is gone, or it
    /// refused, and the rest stays as well. Whether it was the one under way.
    pub fn answered(&mut self, channel: Id, msg: Id, gone: bool) -> bool {
        let Some(run) = self.run.as_mut().filter(|run| run.sent == Some((channel, msg))) else { return false };
        if gone {
            run.answered = true;
        } else {
            self.run = None;
        }
        true
    }
}

/// What the menu's row and the question call it.
pub(super) fn delete_label(n: usize) -> String {
    if n == 1 { tr("Delete 1 Message").into() } else { trf("Delete {n} Messages", &[("n", &n)]) }
}

/// About how long `n` deletions take, in words.
fn takes(n: usize, pause: Duration) -> String {
    let seconds = pause.as_secs_f32() * 1.15 * n.saturating_sub(1) as f32;
    match (seconds / 60.0).round() as u32 {
        0 => tr("That takes less than a minute.").into(),
        1 => tr("That takes about a minute.").into(),
        minutes => trf("That takes about {minutes} minutes.", &[("minutes", &minutes)]),
    }
}

impl RustCord {
    /// The pause between two deletions, as chosen in the plugin.
    fn picked_pause(&self) -> Duration {
        let chosen = self.rencord.enabled(message_select::ID).map_or(0, |plugin| plugin.settings.number(message_select::PAUSE) as u64);
        Duration::from_secs(chosen.max(message_select::SHORTEST))
    }

    /// Of several selected messages, if `msg` is one of them: those you can
    /// delete, oldest first, and how many there are in all.
    pub(super) fn picked_with(&self, channel: Id, msg: Id) -> Option<(Vec<Id>, usize)> {
        let (place, picked) = &self.picked_msgs;
        if *place != channel || picked.len() < 2 || !picked.contains_key(&msg) {
            return None;
        }
        let moderates = self.can_manage_messages(channel);
        let deletable = |(id, mine): (&Id, &bool)| {
            // (One that has been scrolled out of memory is still there.)
            let may = self.store.message(channel, *id).map_or(*mine || moderates, |m| self.can_delete(m));
            (may && !self.picked.leaves(channel, *id)).then_some(*id)
        };
        Some((picked.iter().filter_map(deletable).collect(), picked.len()))
    }

    /// Check a message off, or take it out again.
    pub(super) fn pick_message(&mut self, channel: Id, msg: Id) {
        if self.picked_msgs.0 != channel {
            self.picked_msgs = (channel, Default::default());
        }
        if self.picked_msgs.1.remove(&msg).is_none() {
            let me = self.store.me_id();
            let mine = self.store.message(channel, msg).is_some_and(|m| Some(m.author.id) == me);
            self.picked_msgs.1.insert(msg, mine);
        }
    }

    /// "Delete 5 Messages" in the menu of a selected message.
    pub(super) fn ask_delete_picked(&mut self, channel: Id, msg: Id) {
        let Some((messages, all)) = self.picked_with(channel, msg) else { return };
        let others = all - messages.len();
        self.picked.ask = Some(Ask { messages: messages.into_iter().map(|id| (channel, id)).collect(), others });
    }

    /// The question before they go.
    pub(super) fn picked_ask_ui(&mut self, ctx: &egui::Context) {
        let Some(ask) = self.picked.ask.take() else { return };
        let (n, pause) = (ask.messages.len(), self.picked_pause());
        let mut said = vec![trf("RustCord deletes them one at a time and waits {seconds} seconds after each, so that Discord doesn't take you for a bot.", &[("seconds", &pause.as_secs())])];
        // (Behind those that are on their way already.)
        let before = self.picked.run.as_ref().map_or(0, |run| run.left.len());
        said.push(takes(n + before, pause));
        said.push(tr("You can stop it at any time.").into());
        if ask.others > 0 {
            said.push(trf("Selected messages you can't delete: {n}. They stay.", &[("n", &ask.others)]));
        }
        let title = delete_label(n);
        let answer = Alert::new("delete_picked", &title, Button::critical("Delete")).subtitle(&said.join(" ")).enter_confirms().show(ctx, &self.theme, |_| {});
        if answer.confirm {
            self.picked_msgs.1.clear();
            let run = self.picked.run.get_or_insert_with(|| Run { left: VecDeque::new(), sent: None, answered: false, done: 0, next: Instant::now(), pause });
            run.pause = pause;
            run.left.extend(ask.messages);
        } else if !answer.cancel {
            self.picked.ask = Some(ask);
        }
    }

    /// The next deletion, when it is its turn.
    pub(crate) fn picked_tick(&mut self) {
        let Some(run) = &mut self.picked.run else { return };
        let now = Instant::now();
        let turn = run.turn(now, rand::random());
        if run.is_over() {
            let n = run.done;
            self.picked.run = None;
            self.toast_success(if n == 1 { tr("Deleted 1 message").to_string() } else { trf("Deleted {n} messages", &[("n", &n)]) });
            return;
        }
        // (Also with the window in the background: an answer wakes it, and so does this.)
        self.ctx.request_repaint_after(run.next.saturating_duration_since(now).max(Duration::from_millis(50)));
        if let Some((channel, id)) = turn {
            if self.store.message(channel, id).is_some() {
                self.delete_message(channel, id);
                // (One that never reached Discord is gone without asking it.)
                if !self.awaits_deletion(id) {
                    self.picked.answered(channel, id, true);
                }
            } else {
                // (Too far up by now for RustCord to have kept it.)
                self.backend.send(Command::Delete { channel, id });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(n: u64) -> Run {
        Run { left: (1..=n).map(|m| (Id(1), Id(m))).collect(), sent: None, answered: false, done: 0, next: Instant::now(), pause: Duration::from_secs(8) }
    }

    #[test]
    fn one_goes_at_a_time_and_a_pause_after_each() {
        let mut run = run(3);
        let start = run.next;
        let at = |seconds: f64| start + Duration::from_secs_f64(seconds);
        assert_eq!(run.turn(at(0.0), 0.0), Some((Id(1), Id(1))));
        // Discord takes its time: the next one waits for that, then pauses.
        assert_eq!(run.turn(at(20.0), 0.0), None);
        run.answered = true;
        assert_eq!(run.turn(at(21.0), 1.0), None);
        assert_eq!((run.done, run.all()), (1, 3));
        assert_eq!(run.turn(at(21.0 + 10.3), 0.0), None);
        assert_eq!(run.turn(at(21.0 + 10.5), 0.0), Some((Id(1), Id(2))));
        assert_eq!(run.turn(at(31.9), 0.0), None);
        run.answered = true;
        assert_eq!(run.turn(at(32.0), 0.0), None);
        assert_eq!(run.turn(at(39.9), 0.0), None);
        assert_eq!(run.turn(at(40.0), 0.0), Some((Id(1), Id(3))));
        assert!(!run.is_over());
        run.answered = true;
        assert_eq!(run.turn(at(41.0), 0.0), None);
        assert!(run.is_over() && run.done == 3);
    }

    #[test]
    fn the_pause_stays_below_what_the_spam_warnings_count() {
        // (They speak up at ten deletions in a minute.)
        assert!(60 / message_select::SHORTEST < 9);
    }

    #[test]
    fn a_refused_deletion_ends_it_and_one_done_by_others_is_skipped() {
        let mut picked = PickedMessages { ask: None, run: Some(run(4)) };
        picked.gone(Id(1), Id(3));
        let start = Instant::now() + Duration::from_secs(1);
        picked.run.as_mut().expect("running").turn(start, 0.0);
        assert_eq!(picked.progress(Id(1)), Some((0, 3)));
        assert_eq!(picked.progress(Id(2)), None);
        assert!(picked.leaves(Id(1), Id(2)) && !picked.leaves(Id(1), Id(1)) && !picked.leaves(Id(1), Id(3)));
        // (Another one's refusal is none of its business.)
        assert!(!picked.answered(Id(1), Id(2), false));
        assert!(picked.run.as_ref().is_some_and(|run| !run.answered));
        assert!(picked.answered(Id(1), Id(1), true));
        assert!(picked.run.as_ref().is_some_and(|run| run.answered && run.done == 0));
        assert!(picked.answered(Id(1), Id(1), false));
        assert!(picked.run.is_none());
    }
}
