//! Claude, Codex and other AI apps using RustCord (the McpServer plugin,
//! crates/rencord/src/plugins/mcp_server.rs).
//!
//! An AI app starts `rustcord --mcp` ([`bridge`]), which speaks the Model
//! Context Protocol with it ([`protocol`]) and hands every call to the
//! RustCord that is open, through a pipe only this user can open ([`pipe`]).
//! There, [`server`] runs the tool: each is a function that works through the
//! window's own code, so what an AI does looks to Discord like what you do by
//! hand. What needs your word waits for it in a small window
//! (`ui/mcp.rs`), which nothing an AI app can do is able to answer.
//!
//! While the plugin is off none of this runs.

pub mod arrow;
pub mod bridge;
mod controls;
mod files;
mod find;
pub mod hand;
pub mod pace;
mod pipe;
mod protocol;
mod schema;
pub mod server;
pub mod setup;
mod text;
mod tools;

use crate::app::{RustCord, Screen};
use crate::backend::{Command, Event};
use eframe::egui::{Context, RawInput, Vec2};
use hand::Rules;
use pace::{Pace, Paces};
use rencord::plugins::mcp_server::{self as plugin, Mode};
use rencord::SettingValue;
use serde_json::Value;
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{oneshot, Notify};

/// What the searches of AI apps are called. The window's own don't wait for
/// them, nor they for the window's.
pub const SEARCH: &str = "mcp:";
/// How many of the things AI apps did the plugin's window lists.
const DONE_KEPT: usize = 50;

/// Something for the window's thread to do, which has the whole app in hand.
pub struct Job(Box<dyn FnOnce(&mut RustCord) + Send>);

impl Job {
    pub fn new(job: impl FnOnce(&mut RustCord) + Send + 'static) -> Self {
        Self(Box::new(job))
    }
}

/// Looks at every event until it has seen the one it waits for (true then).
type Watcher = Box<dyn FnMut(&Event) -> bool + Send>;

/// An AI app that is connected.
#[derive(Clone, Debug)]
pub struct Connected {
    pub conn: u64,
    pub name: String,
    /// Ends what it is doing.
    stop: Arc<Notify>,
}

/// Something an AI app did, for the plugin's window.
#[derive(Clone, Debug)]
pub struct Done {
    pub at: chrono::DateTime<chrono::Local>,
    pub app: String,
    /// The tool's title.
    pub what: &'static str,
    /// Where or to what.
    pub about: String,
    pub worked: bool,
}

/// What an AI app wants to do, for you to allow or not.
pub struct Ask {
    /// The question ("Send a message in #general?").
    pub title: String,
    /// What exactly: the message, the list of changes.
    pub text: String,
    /// "Don't ask again" covers this from then on: its name among what the
    /// app may do, and the words beside the box.
    pub rest: Option<(String, String)>,
    /// It can't be undone: the button is red.
    pub danger: bool,
}

/// An [`Ask`] that waits for its answer.
pub struct Question {
    pub id: u64,
    pub app: String,
    pub ask: Ask,
    /// The box "Don't ask again" is ticked.
    pub rest: bool,
    answer: Option<oneshot::Sender<Said>>,
}

impl Question {
    pub fn answer(&mut self, said: Said) {
        if let Some(answer) = self.answer.take() {
            let _ = answer.send(said);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Said {
    Yes,
    /// Yes, and no more questions about the same.
    YesFromNowOn,
    No,
}

/// The plugin's part of the app. Empty while it is off.
#[derive(Default)]
pub struct State {
    /// The plugin is on and its pipe is open.
    on: bool,
    /// Requests the tools made, by tag: who waits for the answer.
    answers: HashMap<String, oneshot::Sender<Result<Value, String>>>,
    /// Counts requests and questions.
    count: u64,
    watching: Vec<Watcher>,
    pub questions: VecDeque<Question>,
    pub window: crate::ui::mcp::QuestionWindow,
    pub hand: hand::Hand,
    pub apps: Vec<Connected>,
    pub done: VecDeque<Done>,
    paces: Paces,
}

impl State {
    fn next(&mut self) -> u64 {
        self.count += 1;
        self.count
    }

    /// A tag for a request whose answer goes to a tool.
    fn tag(&mut self, answer: oneshot::Sender<Result<Value, String>>) -> String {
        let tag = format!("mcp:{}", self.next());
        self.answers.insert(tag.clone(), answer);
        tag
    }

    fn take(&mut self, what: Pace) -> Result<(), Duration> {
        self.paces.take(what, Instant::now())
    }

    fn note(&mut self, done: Done) {
        self.done.push_front(done);
        self.done.truncate(DONE_KEPT);
    }
}

impl RustCord {
    /// Each frame: AI apps can connect while the plugin is on.
    pub(crate) fn mcp_tick(&mut self) {
        self.mcp_keep_rules();
        let on = self.rencord.enabled(plugin::ID).is_some();
        if on == self.mcp.on {
            return;
        }
        log::info!("mcp: AI apps can {}", if on { "connect" } else { "no longer connect" });
        // (Switched off, whatever they still wanted is over, questions too.)
        self.mcp.hand.over(&self.ctx);
        crate::clipboard::keep_from_window(false);
        self.mcp = State { on, ..Default::default() };
        self.backend.send(Command::Mcp(on));
    }

    /// An event passes by the tools first. None: it was for one of them.
    pub(crate) fn mcp_hears(&mut self, event: Event) -> Option<Event> {
        let mcp = &mut self.mcp;
        if !mcp.watching.is_empty() {
            mcp.watching.retain_mut(|watcher| !watcher(&event));
        }
        match event {
            Event::Mcp(Job(job)) => {
                // (One that was on its way when the plugin was switched off.)
                if self.mcp.on {
                    job(self);
                }
                None
            }
            Event::Api { tag, result } => match self.mcp.answers.remove(&tag) {
                Some(answer) => {
                    let _ = answer.send(result);
                    None
                }
                None => Some(Event::Api { tag, result }),
            },
            other => Some(other),
        }
    }

    /// Before a frame: an AI app that uses the window does its part.
    pub(crate) fn mcp_input(&mut self, ctx: &Context, raw: &mut RawInput) {
        if self.mcp.on {
            let held = self.mcp_window_held();
            self.mcp_sees();
            self.mcp.hand.input(ctx, raw, held);
            crate::clipboard::keep_from_window(self.mcp.hand.at_work());
            if let Some(conn) = self.mcp.hand.stops.take() {
                self.mcp.apps.iter().filter(|a| a.conn == conn).for_each(|a| a.stop.notify_waiters());
            }
        }
    }

    /// Whether you see what AI apps do, and it moves.
    fn mcp_sees(&mut self) {
        let shows = self.rencord.enabled(plugin::ID).is_some_and(|e| e.settings.bool(plugin::SHOWS));
        let moves = shows && crate::ui::motion::enabled() && self.mcp_window_is_up().is_ok();
        (self.mcp.hand.shows, self.mcp.hand.moves) = (shows, moves);
    }

    /// Shows you what a tool is about to do at `place` (see
    /// [`hand::Hand::show`]).
    fn mcp_show(&mut self, conn: u64, place: arrow::Place, text: Option<String>) -> Option<oneshot::Receiver<()>> {
        self.mcp_sees();
        let seen = self.mcp.hand.show(conn, place, text)?;
        self.ctx.request_repaint();
        Some(seen)
    }

    /// After a frame: what is in the window now, for the AI app that wants to
    /// know.
    pub(crate) fn mcp_drawn(&mut self, ctx: &Context) {
        if self.mcp.on {
            self.mcp.hand.drawn(ctx);
        }
    }

    /// Why no AI app may touch the window now, in its words: something in it
    /// is for you alone.
    pub(crate) fn mcp_window_held(&self) -> Option<&'static str> {
        if self.screen != Screen::Main {
            Some("RustCord isn't logged in to Discord. Your user has to do that themselves.")
        } else if self.account_held() || self.checks.is_up() {
            Some("Discord wants something from your user in RustCord's window: a captcha, a check or an agreement. Only they can do that. Ask them to, and go on afterwards.")
        } else if self.mcp.window.inside && !self.mcp.questions.is_empty() {
            Some("RustCord is asking your user something in its window. Wait until they have answered.")
        } else if crate::hibernate::active() {
            Some("RustCord rests while a game is open (its Game Mode), so there is nothing in its window to use.")
        } else {
            None
        }
    }

    /// The window can be looked at and used: nothing holds it, and it is
    /// drawn.
    pub(crate) fn mcp_window_is_up(&self) -> Result<(), String> {
        if let Some(why) = self.mcp_window_held() {
            return Err(why.into());
        }
        if self.is_out_of_sight(&self.ctx) {
            return Err("RustCord's window is minimized or in the notification area, where nothing is drawn. open_in_rustcord with show: true brings it to the front, if your user is fine with that.".into());
        }
        Ok(())
    }

    /// Has an AI app's steps done in the window, which was `size` large when
    /// it looked at it.
    pub(crate) fn mcp_use_window(&mut self, conn: u64, app: &str, steps: Vec<hand::Step>, size: Vec2) -> Result<oneshot::Receiver<Result<(), String>>, String> {
        self.mcp_window_is_up()?;
        if (self.ctx.screen_rect().size() - size).length() > 1.0 {
            return Err("RustCord's window has another size than when you looked at it, so the places are others now. Look again with see_window.".into());
        }
        let done = self.mcp.hand.begin(conn, app, steps)?;
        self.ctx.request_repaint();
        Ok(done)
    }

    /// The plugin's switch and settings as they are.
    fn mcp_rules(&self) -> Option<(usize, Rules)> {
        let i = self.rencord.entries().iter().position(|e| e.meta.id == plugin::ID)?;
        let e = &self.rencord.entries()[i];
        Some((i, Rules { on: e.on(), mode: e.settings.text(plugin::MODE), shows: e.settings.bool(plugin::SHOWS), apps: plugin::apps(&e.settings) }))
    }

    /// What AI apps may do is for you to say. One that uses the window could
    /// click its way to the plugin (or to a plugin profile that changes it):
    /// whatever it changes there is put back at once.
    fn mcp_keep_rules(&mut self) {
        let Some((i, now)) = self.mcp_rules() else { return };
        let Some(before) = self.mcp.hand.changed(&now) else { return };
        log::warn!("mcp: an AI app tried to change what AI apps may do");
        if now.mode != before.mode {
            self.rencord.set_setting(i, plugin::MODE, SettingValue::Text(before.mode));
        }
        if now.shows != before.shows {
            self.rencord.set_setting(i, plugin::SHOWS, SettingValue::Bool(before.shows));
        }
        if now.apps != before.apps {
            self.rencord.set_setting(i, plugin::APPS, plugin::kept(&before.apps));
        }
        if now.on != before.on {
            self.rencord.set_enabled(i, before.on);
        }
    }

    fn mcp_mode(&self) -> Mode {
        self.rencord.enabled(plugin::ID).map_or(Mode::Look, |e| Mode::of(&e.settings))
    }

    /// Whether you let this AI app in before.
    fn mcp_lets_in(&self, app: &str) -> bool {
        self.rencord.enabled(plugin::ID).is_some_and(|e| plugin::apps(&e.settings).iter().any(|known| known == app))
    }

    /// Lets an AI app in from now on, or no longer.
    pub(crate) fn mcp_let_in(&mut self, app: &str, on: bool) {
        let Some(i) = self.rencord.entries().iter().position(|e| e.meta.id == plugin::ID) else { return };
        let mut apps = plugin::apps(&self.rencord.entries()[i].settings);
        apps.retain(|known| known != app);
        if on {
            apps.push(app.to_owned());
        }
        self.rencord.set_setting(i, plugin::APPS, plugin::kept(&apps));
    }
}

/// The tests that use the real pipe take turns.
#[cfg(all(test, windows))]
fn one_at_a_time() -> std::sync::MutexGuard<'static, ()> {
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    ONE.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}
