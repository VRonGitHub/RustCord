//! Where AI apps connect to in the RustCord with the window, and what a tool
//! works with while it runs.

use super::arrow::Place;
use super::controls::Control;
use super::hand::STOPPED;
use super::pace::Pace;
use super::schema::{Args, Tool};
use super::{pipe, protocol, tools, Ask, Connected, Done, Job, Question, Said};
use crate::app::RustCord;
use crate::backend::{Command, Emitter, Event};
use crate::i18n::{tr, trf};
use discord::model::Id;
use eframe::egui::Vec2;
use rencord::plugins::mcp_server::Mode;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, oneshot, Notify};
use tokio::task::{AbortHandle, JoinHandle, JoinSet};

/// A call answers within this, if only to say that it isn't done: Codex and
/// Claude's desktop app give up on a tool after a minute.
const ANSWERS_WITHIN: Duration = Duration::from_secs(45);
/// How long a message may take to go out, its files included.
const SEND_WITHIN: Duration = Duration::from_secs(30 * 60);
/// How long a question stays up.
const QUESTION_STAYS: Duration = Duration::from_secs(10 * 60);
/// How long you are shown what a tool is about to do, before it does it
/// whether you have seen it or not.
const SHOWN_WITHIN: Duration = Duration::from_secs(4);
/// How long a tool waits by itself when it is going too fast.
const WAITS_ITSELF: Duration = Duration::from_secs(15);
/// The most a tool says in one answer (Claude Code puts more than 50,000
/// characters into a file instead of showing them to Claude).
const LONGEST_ANSWER: usize = 45_000;

const CLOSING: &str = "RustCord is closing, or its McpServer plugin was just switched off.";
const NOT_LOGGED_IN: &str = "RustCord isn't logged in to Discord right now. Ask your user to log in to RustCord first.";

/// What a tool gives back: its words, and a picture (PNG or JPEG) with them.
#[derive(Default)]
pub struct Reply {
    pub text: String,
    pub picture: Option<Vec<u8>>,
    /// What it was about ("#general"), for the plugin's list of what was done.
    pub about: String,
}

impl Reply {
    pub fn about(mut self, about: impl Into<String>) -> Self {
        self.about = about.into();
        self
    }
}

impl From<String> for Reply {
    fn from(text: String) -> Self {
        Self { text, ..Default::default() }
    }
}

impl From<&str> for Reply {
    fn from(text: &str) -> Self {
        text.to_owned().into()
    }
}

/// A tool's answer, or why it wasn't done. Both are for the AI to read.
pub type Answer = Result<Reply, String>;

/// Takes AI apps' connections until it is stopped.
pub async fn serve(em: Emitter) {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    // (Dropped with this, which ends what the AI apps still wanted.)
    let mut apps = JoinSet::new();
    let mut told = false;
    loop {
        // (Another RustCord may have the pipe for a moment longer: the one
        // this one replaces.)
        let mut listener = match pipe::Listener::bind() {
            Ok(listener) => listener,
            Err(e) => {
                if !std::mem::replace(&mut told, true) {
                    log::warn!("mcp: no pipe for AI apps yet ({e})");
                }
                tokio::time::sleep(Duration::from_secs(2)).await;
                continue;
            }
        };
        log::info!("mcp: ready for AI apps");
        loop {
            match listener.accept().await {
                Ok(stream) => {
                    while apps.try_join_next().is_some() {}
                    let (lines, out) = pipe::lines(stream);
                    apps.spawn(talk(lines, out, em.clone(), NEXT.fetch_add(1, Relaxed)));
                }
                Err(e) => {
                    log::warn!("mcp: the pipe for AI apps failed ({e})");
                    tokio::time::sleep(Duration::from_secs(1)).await;
                    break;
                }
            }
        }
    }
}

/// Starts and stops [`serve`].
#[derive(Default)]
pub struct Server(Option<JoinHandle<()>>);

impl Server {
    pub fn set(&mut self, on: bool, em: &Emitter) {
        if on && self.0.is_none() {
            self.0 = Some(tokio::spawn(serve(em.clone())));
        } else if !on {
            if let Some(server) = self.0.take() {
                server.abort();
            }
        }
    }
}

/// One AI app that is connected.
struct Conn {
    id: u64,
    em: Emitter,
    /// Its name as people know it, once it has called something.
    name: Mutex<String>,
    /// What it may do without asking again, until it closes.
    may: Mutex<HashSet<String>>,
    /// Whether you let it in. None: not asked yet.
    let_in: tokio::sync::Mutex<Option<bool>>,
    /// Calls that weren't done in time, for `check_request`.
    late: Mutex<HashMap<String, Late>>,
    saw: Mutex<Option<Arc<Saw>>>,
    /// You pressed Stop: what it is doing ends.
    stop: Arc<Notify>,
}

/// The window as an AI app saw it last: its next clicks count by that.
pub struct Saw {
    /// What it was told is there, numbered from 1.
    pub controls: Vec<Control>,
    /// The window's size in egui's points.
    pub size: Vec2,
    /// So many of the picture's pixels are one of those.
    pub scale: f32,
}

/// A tool that does something. Until this is dropped, the bar in the window
/// says so.
struct Begun(Emitter, u64);

impl Drop for Begun {
    fn drop(&mut self) {
        let conn = self.1;
        self.0.emit(Event::Mcp(Job::new(move |app| app.mcp.hand.ends(conn))));
    }
}

/// A tool at work. Dropped, it stops.
struct Work {
    task: JoinHandle<Answer>,
    now: Arc<Mutex<String>>,
    /// Who hears its news: see [`Call::n`].
    n: Arc<AtomicU64>,
}

impl Drop for Work {
    fn drop(&mut self) {
        self.task.abort();
    }
}

struct Late {
    work: Work,
    tool: &'static Tool,
}

/// An AI app's calls, until it closes.
async fn talk(mut lines: mpsc::Receiver<String>, out: mpsc::Sender<String>, em: Emitter, id: u64) {
    let conn = Arc::new(Conn { id, em: em.clone(), name: Mutex::default(), may: Mutex::default(), let_in: tokio::sync::Mutex::new(None), late: Mutex::default(), saw: Mutex::default(), stop: Arc::default() });
    let mut running = JoinSet::new();
    let mut calls: HashMap<u64, AbortHandle> = HashMap::new();
    while let Some(line) = lines.recv().await {
        while running.try_join_next().is_some() {}
        calls.retain(|_, call| !call.is_finished());
        let Ok(v) = serde_json::from_str::<Value>(&line) else { break };
        if let Some(call) = v["cancel"].as_u64().and_then(|n| calls.remove(&n)) {
            call.abort();
            continue;
        }
        let Some(n) = v["call"].as_u64() else { continue };
        let (conn, out) = (conn.clone(), out.clone());
        calls.insert(n, running.spawn(async move {
            let answer = conn.clone().answer(n, &v, &out).await;
            let _ = out.send(json!({ "call": n, "result": body(answer) }).to_string()).await;
        }));
    }
    em.emit(Event::Mcp(Job::new(move |app| app.mcp.apps.retain(|a| a.conn != id))));
}

/// An answer as `tools/call` returns it.
fn body(answer: Answer) -> Value {
    match answer {
        Ok(mut reply) => {
            if let Some((end, _)) = reply.text.char_indices().nth(LONGEST_ANSWER) {
                reply.text.truncate(end);
                reply.text.push_str("\n… (cut off here: ask for less at once)");
            }
            let mut body = protocol::text(&reply.text, false);
            if let (Some(picture), Some(content)) = (reply.picture, body["content"].as_array_mut()) {
                use base64::Engine;
                let kind = if picture.starts_with(&[0xff, 0xd8]) { "image/jpeg" } else { "image/png" };
                content.push(json!({ "type": "image", "mimeType": kind, "data": base64::engine::general_purpose::STANDARD.encode(picture) }));
            }
            body
        }
        Err(why) => protocol::text(&why, true),
    }
}

/// What people call an AI app that names itself `name`, `title`.
fn known_as(name: &str, title: &str) -> String {
    let plain = name.to_ascii_lowercase();
    match plain.as_str() {
        "claude-code" => "Claude Code".into(),
        "claude-ai" | "claude-desktop" | "claude" => "Claude".into(),
        _ if plain.starts_with("codex") => "Codex".into(),
        _ if !title.is_empty() => title.into(),
        _ if !name.is_empty() => name.into(),
        _ => tr("An AI app").into(),
    }
}

impl Conn {
    async fn answer(self: Arc<Self>, n: u64, v: &Value, out: &mpsc::Sender<String>) -> Answer {
        let name = known_as(v["app"]["name"].as_str().unwrap_or_default(), v["app"]["title"].as_str().unwrap_or_default());
        *self.name.lock().unwrap_or_else(PoisonError::into_inner) = name.clone();
        let tool = v["tool"].as_str().unwrap_or_default();
        // (The program the AI app started may be older or newer than this one.)
        let Some(tool) = tools::find(tool) else {
            return Err(format!("This RustCord has no `{tool}`. It was updated while {name} was open: ask your user to restart {name}."));
        };
        let args = tool.read(&v["arguments"])?;
        if tool.name == tools::CHECK {
            return self.check(args.text("id"), n).await;
        }
        let (now, n) = (Arc::new(Mutex::new(String::new())), Arc::new(AtomicU64::new(n)));
        let call = Call { conn: self.clone(), name, tool, args, n: n.clone(), out: out.clone(), now: now.clone(), begun: Arc::default() };
        let work = Work { task: tokio::spawn(call.run()), now, n };
        self.finish(tool, work).await
    }

    /// The answer of a tool at work, or after a while that it isn't done.
    async fn finish(&self, tool: &'static Tool, mut work: Work) -> Answer {
        match tokio::time::timeout(ANSWERS_WITHIN, &mut work.task).await {
            Ok(Ok(answer)) => answer,
            Ok(Err(e)) if e.is_panic() => {
                log::error!("mcp: {} broke off", tool.name);
                Err("Something went wrong in RustCord, so this may or may not have been done. Look before you do it again.".into())
            }
            Ok(Err(_)) => Err(CLOSING.into()),
            Err(_) => {
                let id = format!("{:08x}", rand::random::<u32>());
                let now = work.now.lock().unwrap_or_else(PoisonError::into_inner).clone();
                let now = if now.is_empty() { "It is still at work.".to_owned() } else { now };
                let text = format!("Not done yet. {now}\nCall {} with id \"{id}\" to wait for it. Don't call {} again for the same thing.", tools::CHECK, tool.name);
                self.late.lock().unwrap_or_else(PoisonError::into_inner).insert(id, Late { work, tool });
                Ok(text.into())
            }
        }
    }

    async fn check(&self, id: &str, n: u64) -> Answer {
        let late = self.late.lock().unwrap_or_else(PoisonError::into_inner).remove(id);
        match late {
            Some(late) => {
                late.work.n.store(n, Relaxed);
                self.finish(late.tool, late.work).await
            }
            None => Err(format!("Nothing is waiting under \"{id}\": its answer was given already, or RustCord was restarted since.")),
        }
    }
}

/// One call of a tool: its arguments, and the ways it has to get things done.
#[derive(Clone)]
pub struct Call {
    conn: Arc<Conn>,
    /// The AI app, as people know it.
    pub name: String,
    pub tool: &'static Tool,
    pub args: Args,
    /// The request its news belong to: its own, later the one that waits for it.
    n: Arc<AtomicU64>,
    out: mpsc::Sender<String>,
    /// What it is doing, for an AI app that asks.
    now: Arc<Mutex<String>>,
    /// It was allowed, and does something now.
    begun: Arc<Mutex<Option<Begun>>>,
}

impl Call {
    async fn run(self) -> Answer {
        self.come_in().await?;
        if self.tool.discord && !self.ui(|app| app.store.me.is_some()).await? {
            return Err(NOT_LOGGED_IN.into());
        }
        let answer = tokio::select! {
            answer = tools::run(self.clone()) => answer,
            () = self.conn.stop.notified() => Err(STOPPED.to_owned()),
        };
        // What was done is listed for you, what was only looked at isn't.
        if self.tool.does != super::schema::Does::Looks {
            let (about, worked) = match &answer {
                Ok(reply) => (reply.about.clone(), true),
                Err(_) => (String::new(), false),
            };
            let done = Done { at: chrono::Local::now(), app: self.name.clone(), what: self.tool.title, about, worked };
            log::info!("mcp: {} called {}{}", self.name, self.tool.name, if worked { "" } else { ", which wasn't done" });
            self.ui(move |app| app.mcp.note(done)).await?;
        }
        answer
    }

    /// The first call of an AI app: you are asked whether it may use RustCord
    /// at all, once for each app.
    async fn come_in(&self) -> Result<(), String> {
        let mut let_in = self.conn.let_in.lock().await;
        match *let_in {
            Some(true) => {
                let name = self.name.clone();
                if self.ui(move |app| app.mcp_lets_in(&name)).await? {
                    return Ok(());
                }
                // (You took it off the list since: all it may do is over.)
                self.conn.may.lock().unwrap_or_else(PoisonError::into_inner).clear();
            }
            Some(false) => return Err(self.kept_out()),
            None => {}
        }
        let (conn, name, stop) = (self.conn.id, self.name.clone(), self.conn.stop.clone());
        let (known, mode) = self
            .ui(move |app| {
                app.mcp.apps.retain(|a| a.conn != conn);
                app.mcp.apps.push(Connected { conn, name: name.clone(), stop });
                (app.mcp_lets_in(&name), app.mcp_mode())
            })
            .await?;
        if !known {
            let means = match mode {
                Mode::Look => "It can look at your servers, and RustCord asks you before it reads a direct message. It can't write or change anything.",
                Mode::Ask => "It can look at your servers, and RustCord asks you before it reads a direct message, writes something or changes anything.",
                Mode::All => "It can do everything you can do in RustCord, without asking you: also read direct messages, send, delete, and turn on your microphone, camera or screen share.",
            };
            let ask = Ask {
                title: trf("Let {app} use RustCord?", &[("app", &self.name)]),
                text: format!("{} {}", tr(means), tr("You can change that under Settings → Rencord Plugins → McpServer.")),
                rest: None,
                danger: false,
            };
            match self.question(ask).await? {
                Some(said) if said != Said::No => {
                    let name = self.name.clone();
                    self.ui(move |app| app.mcp_let_in(&name, true)).await?;
                }
                // (Nobody there: the next call asks again.)
                None => return Err(self.nobody_there()),
                Some(_) => {
                    *let_in = Some(false);
                    return Err(self.kept_out());
                }
            }
        }
        *let_in = Some(true);
        Ok(())
    }

    fn kept_out(&self) -> String {
        format!("Your user doesn't let {} use RustCord. Don't try again unless they say so; they can restart {} to be asked again.", self.name, self.name)
    }

    fn nobody_there(&self) -> String {
        "RustCord asked its user, and nobody answered. Tell them that RustCord's question waits for them, and try again when they are back.".into()
    }

    /// Runs `f` on the window's thread, with the whole app in hand.
    pub async fn ui<T: Send + 'static>(&self, f: impl FnOnce(&mut RustCord) -> T + Send + 'static) -> Result<T, String> {
        let (tx, rx) = oneshot::channel();
        self.conn.em.emit(Event::Mcp(Job::new(move |app| {
            // (Taken back meanwhile: then it isn't done.)
            if !tx.is_closed() {
                let _ = tx.send(f(app));
            }
        })));
        rx.await.map_err(|_| CLOSING.to_owned())
    }

    /// [`Self::ui`] for something that can fail.
    pub async fn tries<T: Send + 'static>(&self, f: impl FnOnce(&mut RustCord) -> Result<T, String> + Send + 'static) -> Result<T, String> {
        self.ui(f).await?
    }

    /// Looks into the app again and again until `look` finds something, or
    /// `within` is over (None).
    pub async fn until<T: Send + 'static>(&self, within: Duration, look: impl Fn(&mut RustCord) -> Option<T> + Send + Sync + 'static) -> Result<Option<T>, String> {
        let look = Arc::new(look);
        let end = Instant::now() + within;
        loop {
            let look = look.clone();
            if let Some(found) = self.ui(move |app| look(app)).await? {
                return Ok(Some(found));
            }
            if Instant::now() >= end {
                return Ok(None);
            }
            tokio::time::sleep(Duration::from_millis(120)).await;
        }
    }

    /// Hands the backend the command `make` builds for a tag, and waits for
    /// the answer under it.
    pub async fn command(&self, make: impl FnOnce(String) -> Command + Send + 'static) -> Result<Value, String> {
        let (tx, rx) = oneshot::channel();
        self.ui(move |app| {
            let tag = app.mcp.tag(tx);
            app.backend.send(make(tag));
        })
        .await?;
        rx.await.map_err(|_| CLOSING.to_owned())?
    }

    /// Asks Discord for something, or tells it something, as RustCord's own
    /// pages do.
    pub async fn api(&self, method: reqwest::Method, path: impl Into<String>, body: Option<Value>) -> Result<Value, String> {
        let path = path.into();
        self.command(move |tag| Command::Api { tag, method, path, body }).await
    }

    pub async fn get(&self, path: impl Into<String>) -> Result<Value, String> {
        self.api(reqwest::Method::GET, path, None).await
    }

    /// [`Self::api`] about something in `channel`, which is reopened first if
    /// it is an archived thread.
    pub async fn api_in(&self, channel: Id, method: reqwest::Method, path: impl Into<String>, body: Option<Value>) -> Result<Value, String> {
        let path = path.into();
        let (tx, rx) = oneshot::channel();
        self.ui(move |app| {
            let tag = app.mcp.tag(tx);
            app.send_in(channel, Command::Api { tag, method, path, body });
        })
        .await?;
        rx.await.map_err(|_| CLOSING.to_owned())?
    }

    /// [`Self::api`] with where in the client it was clicked, as Discord's
    /// web client tells with some requests (`X-Context-Properties`).
    pub async fn api_context(&self, method: reqwest::Method, path: impl Into<String>, body: Option<Value>, context: Value) -> Result<Value, String> {
        let path = path.into();
        self.command(move |tag| Command::ApiContext { tag, method, path, body, context }).await
    }

    /// [`Self::api`] with a reason for the server's audit log.
    pub async fn api_reason(&self, method: reqwest::Method, path: impl Into<String>, body: Option<Value>, reason: &str) -> Result<Value, String> {
        let (path, reason) = (path.into(), reason.trim().to_owned());
        if reason.is_empty() {
            return self.api(method, path, body).await;
        }
        self.command(move |tag| Command::ApiReason { tag, method, path, body, reason }).await
    }

    /// Does something on the window's thread and waits for the event that
    /// tells how it went: `seen` picks it. `act` may say that it can't be done.
    pub async fn after<T: Send + 'static>(
        &self,
        within: Duration,
        act: impl FnOnce(&mut RustCord) -> Result<(), String> + Send + 'static,
        mut seen: impl FnMut(&Event) -> Option<T> + Send + 'static,
    ) -> Result<Option<T>, String> {
        let (tx, rx) = oneshot::channel();
        let mut tx = Some(tx);
        self.tries(move |app| {
            act(app)?;
            app.mcp.watching.push(Box::new(move |event| {
                if tx.as_ref().is_none_or(oneshot::Sender::is_closed) {
                    return true;
                }
                match seen(event) {
                    Some(found) => {
                        let _ = tx.take().map(|tx| tx.send(found));
                        true
                    }
                    None => false,
                }
            }));
            Ok(())
        })
        .await?;
        match tokio::time::timeout(within, rx).await {
            Ok(Ok(found)) => Ok(Some(found)),
            Ok(Err(_)) => Err(CLOSING.into()),
            Err(_) => Ok(None),
        }
    }

    /// Sends a message and waits until Discord has it. `act` sends it, and
    /// gives back the nonce it went out with.
    pub async fn sent(&self, act: impl FnOnce(&mut RustCord) -> Result<String, String> + Send + 'static) -> Result<Id, String> {
        let nonce = Arc::new(std::sync::OnceLock::new());
        let sent = {
            let nonce = nonce.clone();
            let keep = nonce.clone();
            self.after(
                SEND_WITHIN,
                move |app| {
                    let _ = keep.set(act(app)?);
                    Ok(())
                },
                move |event| match event {
                    Event::MessageSent(m) if m.nonce_string().is_some_and(|n| nonce.get() == Some(&n)) => Some(Ok(m.id)),
                    Event::SendFailed { nonce: n, error, .. } if nonce.get() == Some(n) => Some(Err(error.clone())),
                    _ => None,
                },
            )
            .await?
        };
        match sent {
            Some(Ok(id)) => Ok(id),
            Some(Err(Some(e))) => Err(format!("Discord didn't take the message: {e}")),
            Some(Err(None)) => Err("The message wasn't sent: Discord wanted a captcha for it, and it was closed.".into()),
            None => Err("The message is still on its way. Look at the channel before you send it again.".into()),
        }
    }

    /// Waits its turn for one more of `what` (see [`super::pace`]), or says
    /// how long that would take.
    pub async fn pace(&self, what: Pace) -> Result<(), String> {
        loop {
            match self.ui(move |app| app.mcp.take(what)).await? {
                Ok(()) => return Ok(()),
                Err(wait) if wait <= WAITS_ITSELF => tokio::time::sleep(wait + Duration::from_millis(50)).await,
                Err(wait) => {
                    let secs = wait.as_secs() + 1;
                    return Err(format!("That is too many {} in a short time: Discord locks accounts that go faster than a person. Wait {secs} seconds before the next.", what.name()));
                }
            }
        }
    }

    /// [`Self::pace`] for a tool with a long list to work through: it waits
    /// however long it takes.
    pub async fn pace_all(&self, what: Pace) -> Result<(), String> {
        while let Err(wait) = self.ui(move |app| app.mcp.take(what)).await? {
            tokio::time::sleep(wait + Duration::from_millis(50)).await;
        }
        Ok(())
    }

    /// What it is doing now: for AI apps that show progress, and for the
    /// answer when it takes long.
    pub async fn news(&self, done: usize, total: usize, text: &str) {
        self.now_doing(text);
        // (Not waited for: an AI app that doesn't read doesn't hold it up.)
        let _ = self.out.try_send(json!({ "call": self.n.load(Relaxed), "news": { "done": done, "total": total, "text": text } }).to_string());
    }

    fn now_doing(&self, text: &str) {
        *self.now.lock().unwrap_or_else(PoisonError::into_inner) = text.to_owned();
    }

    /// Asks before something is looked at that is private (`scope` names it:
    /// "dm:123"). Once allowed, it stays so until the AI app closes.
    pub async fn may_see(&self, scope: &str, ask: impl FnOnce() -> Ask) -> Result<(), String> {
        if self.ui(|app| app.mcp_mode()).await? == Mode::All || self.may(scope) {
            return Ok(());
        }
        let ask = ask();
        if ask.rest.as_ref().is_some_and(|(all, _)| self.may(all)) {
            return Ok(());
        }
        self.decide(ask).await?;
        self.let_it(scope);
        Ok(())
    }

    /// For a change that only your user sees, and can undo: it isn't asked
    /// about, but in "Only look" it isn't made either.
    pub async fn may_change(&self) -> Result<(), String> {
        self.may_more_than_look().await?;
        if self.was_stopped().await? {
            let ask = Ask { title: trf("Let {app} go on?", &[("app", &self.name)]), text: tr("You stopped it earlier.").into(), rest: None, danger: false };
            self.decide(ask).await?;
            self.goes_on().await?;
        }
        self.begins().await
    }

    /// Asks before something is done. Not in "Only look", where it isn't.
    pub async fn may_do(&self, ask: Ask) -> Result<(), String> {
        let mode = self.may_more_than_look().await?;
        if self.was_stopped().await? {
            self.decide(ask).await?;
            self.goes_on().await?;
        } else if mode != Mode::All && !ask.rest.as_ref().is_some_and(|(all, _)| self.may(all)) {
            self.decide(ask).await?;
        }
        self.begins().await
    }

    async fn may_more_than_look(&self) -> Result<Mode, String> {
        match self.ui(|app| app.mcp_mode()).await? {
            Mode::Look => Err("RustCord lets AI apps only look: your user chose that under Settings → Rencord Plugins → McpServer. Tell them what you wanted to do.".into()),
            mode => Ok(mode),
        }
    }

    /// You stopped this AI app with the button in the window. Then all it was
    /// allowed is over, and it asks again before it does anything more.
    pub async fn was_stopped(&self) -> Result<bool, String> {
        let conn = self.conn.id;
        let stopped = self.ui(move |app| app.mcp.hand.was_stopped(conn)).await?;
        if stopped {
            self.conn.may.lock().unwrap_or_else(PoisonError::into_inner).clear();
        }
        Ok(stopped)
    }

    /// You let it go on after you had stopped it.
    pub async fn goes_on(&self) -> Result<(), String> {
        let conn = self.conn.id;
        self.ui(move |app| app.mcp.hand.let_again(conn)).await
    }

    /// It is allowed, and begins now: the bar in the window says so, and its
    /// button stops it.
    async fn begins(&self) -> Result<(), String> {
        let (conn, name) = (self.conn.id, self.name.clone());
        {
            let mut begun = self.begun.lock().unwrap_or_else(PoisonError::into_inner);
            if begun.is_some() {
                return Ok(());
            }
            *begun = Some(Begun(self.conn.em.clone(), conn));
        }
        self.ui(move |app| app.mcp.hand.begins(conn, &name)).await
    }

    /// Shows you what is about to be done at `place`, if that is in sight: the
    /// AI app's arrow goes there and presses, and `text` is typed there.
    pub async fn shows(&self, place: Place, text: Option<String>) -> Result<(), String> {
        let conn = self.conn.id;
        if let Some(seen) = self.ui(move |app| app.mcp_show(conn, place, text)).await? {
            // (Without frames it has no end: the window may just have gone.)
            let _ = tokio::time::timeout(SHOWN_WITHIN, seen).await;
        }
        Ok(())
    }

    /// What tells this AI app's connection from others.
    pub fn conn(&self) -> u64 {
        self.conn.id
    }

    /// Asks whatever the plugin is set to: for what you put an end to before.
    pub async fn must_ask(&self, ask: Ask) -> Result<(), String> {
        self.may_more_than_look().await?;
        self.decide(ask).await
    }

    /// What this AI app saw of the window last.
    pub fn saw(&self) -> Option<Arc<Saw>> {
        self.conn.saw.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    pub fn sees(&self, saw: Saw) {
        *self.conn.saw.lock().unwrap_or_else(PoisonError::into_inner) = Some(Arc::new(saw));
    }

    /// You allowed it for as long as the AI app is open.
    pub fn may(&self, scope: &str) -> bool {
        self.conn.may.lock().unwrap_or_else(PoisonError::into_inner).contains(scope)
    }

    fn let_it(&self, scope: &str) {
        self.conn.may.lock().unwrap_or_else(PoisonError::into_inner).insert(scope.to_owned());
    }

    async fn decide(&self, ask: Ask) -> Result<(), String> {
        let rest = ask.rest.as_ref().map(|(scope, _)| scope.clone());
        match self.question(ask).await? {
            Some(Said::Yes) => Ok(()),
            Some(Said::YesFromNowOn) => {
                if let Some(scope) = rest {
                    self.let_it(&scope);
                }
                Ok(())
            }
            Some(Said::No) => Err("Your user said no to this. Don't try to reach it another way; ask them what they want instead.".into()),
            None => Err(self.nobody_there()),
        }
    }

    /// Puts a question up and waits for its answer. None: nobody gave one.
    async fn question(&self, ask: Ask) -> Result<Option<Said>, String> {
        /// The question goes when nobody waits for it any more.
        struct Withdraw(Emitter, u64);
        impl Drop for Withdraw {
            fn drop(&mut self) {
                let id = self.1;
                self.0.emit(Event::Mcp(Job::new(move |app| app.mcp.questions.retain(|q| q.id != id))));
            }
        }
        self.now_doing(&format!("RustCord is asking its user: \"{}\" Nothing happens until they answer; you can tell them so.", ask.title));
        let (tx, rx) = oneshot::channel();
        let app_name = self.name.clone();
        let id = self
            .ui(move |app| {
                let id = app.mcp.next();
                app.mcp.questions.push_back(Question { id, app: app_name, ask, rest: false, answer: Some(tx) });
                id
            })
            .await?;
        let _withdraw = Withdraw(self.conn.em.clone(), id);
        let said = match tokio::time::timeout(QUESTION_STAYS, rx).await {
            Ok(Ok(said)) => Some(said),
            Ok(Err(_)) => return Err(CLOSING.into()),
            Err(_) => None,
        };
        self.now_doing("");
        Ok(said)
    }
}

/// A tool's function, as the table of them keeps it.
pub type Running = std::pin::Pin<Box<dyn Future<Output = Answer> + Send>>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_is_cut_where_it_gets_too_long() {
        let long = body(Ok("ä".repeat(LONGEST_ANSWER + 10).into()));
        let text = long["content"][0]["text"].as_str().unwrap();
        assert!(text.ends_with("ask for less at once)") && text.chars().count() < LONGEST_ANSWER + 60);
        let with_picture = body(Ok(Reply { text: "Here.".into(), picture: Some(vec![1, 2, 3]), ..Default::default() }));
        assert_eq!(with_picture["content"][1], json!({ "type": "image", "mimeType": "image/png", "data": "AQID" }));
        assert_eq!(body(Err("No.".into()))["isError"], true);
    }

    #[test]
    fn ai_apps_go_by_the_names_people_know() {
        assert_eq!(known_as("claude-code", "Claude Code"), "Claude Code");
        assert_eq!(known_as("codex-mcp-client", "Codex"), "Codex");
        assert_eq!(known_as("claude-ai", ""), "Claude");
        assert_eq!(known_as("zed", "Zed"), "Zed");
        assert_eq!(known_as("something", ""), "something");
    }
}
