//! Activities: apps that run inside a call or a chat, for everyone in it.
//! Starting one runs the app's entry-point command, joining one asks Discord
//! to add you; either way Discord then says you're in it, and only then is
//! the app's page opened ([`crate::activity_view`]). What the page asks for is
//! answered here, by the rules in [`crate::activity_rpc`].

use super::button::{Button, Size};
use crate::activity_rpc::{self as rpc, error, Closed, Message, Refusal, Request, Socket};
use crate::activity_view::ActivityView;
use crate::app::RustCord;
use crate::features::CommandDraft;
use crate::i18n::{tr, trf};
use crate::store::EmbeddedActivity;
use crate::style::{icon, icon_font};
use discord::model::{channel_kind, Id, User};
use eframe::egui::{self, pos2, vec2, Align2, Color32, CursorIcon, FontId, Order, Rect, RichText, Sense, Stroke, Ui};
use reqwest::Method;
use serde_json::{json, Value};
use std::time::{Duration, Instant};

/// Discord's permission to start and join them.
const USE_EMBEDDED_ACTIVITIES: u64 = 1 << 39;
/// An app Discord has released as an Activity (`flags`).
const RELEASED: u64 = 1 << 1;
/// How long Discord has to put you in it.
const PATIENCE: Duration = Duration::from_secs(30);
/// Reconnecting forgets the lists for a moment: gone this long, it is over.
const GONE: Duration = Duration::from_secs(6);
/// Its Rich Presence is kept beside those of the games, under this number.
const PRESENCE: u64 = u64::MAX;
/// The most of a presence a page may fill (bytes): Discord takes 4096 with your status and games in it.
const MOST_PRESENCE: usize = 3000;
const TOOLBAR: f32 = 36.0;
const BIG: egui::Vec2 = vec2(400.0, 225.0);

const TICKET: &str = "activity:ticket";
const TICKET_AGAIN: &str = "activity:ticket-again";
const JOIN: &str = "activity:join";
const SIGN_IN: &str = "activity:sign-in";
const ENTITLEMENTS: &str = "activity:entitlements";

/// A request's tag for one app or one launch: the answer to another's mustn't be taken for its own.
fn own_tag(tag: &str, of: impl std::fmt::Display) -> String {
    format!("{tag}:{of}")
}

pub(crate) enum How {
    /// With the app's entry-point command.
    Launch(Box<CommandDraft>),
    Join,
    /// Whichever fits: join it where it runs, else look its command up and
    /// launch it (the shelf, an invite).
    Open,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Step {
    /// What the app is, as Discord knows it.
    App,
    /// Looking up its entry-point command.
    Command,
    /// You're in another one: leave it?
    AskLeave,
    /// It isn't Discord's and new to you: start it?
    AskTrust,
    /// Joining the voice channel it runs in.
    Voice,
    Ticket,
    /// Asked for; Discord puts you in it.
    Sent,
}

/// One on its way.
pub(crate) struct Starting {
    app: Id,
    channel: Id,
    how: How,
    step: Step,
    since: Instant,
    ticket: Option<String>,
}

/// The one you're in.
pub(crate) struct Running {
    app: Id,
    channel: Id,
    guild: Option<Id>,
    launch: String,
    location: String,
    socket: Socket,
    src: String,
    hello: Value,
    view: Option<ActivityView>,
    loaded: bool,
    /// Why its page can't be shown.
    problem: Option<String>,
    /// The page's sign-in through the authorise window, by its nonce.
    authorizing: Option<Value>,
    /// Commands whose answer comes from Discord: the request's tag, and theirs.
    waiting: Vec<(&'static str, String, Value)>,
    gone: Option<Instant>,
    full: bool,
    opened: Option<Instant>,
}

/// Where its page belongs this frame.
#[derive(Clone, Copy)]
struct Place {
    rect: Rect,
    layer: egui::LayerId,
    pass: u64,
    small: bool,
}

#[derive(Default)]
pub struct Activities {
    running: Option<Box<Running>>,
    starting: Option<Starting>,
    place: Option<Place>,
    /// "Start an Activity" is open, for this channel.
    shelf: Option<Id>,
    /// Just joined by an invite to one: it starts once the channel is there.
    invited: Option<(Id, Id, Instant)>,
    /// Its height over a chat, once dragged.
    height: Option<f32>,
}

/// A button of the bar over it.
enum Act {
    Leave,
    Invite,
    Full(bool),
    Back,
}

fn user_json(u: &User) -> Value {
    json!({
        "id": u.id.to_string(), "username": u.username, "discriminator": u.discriminator.as_deref().unwrap_or("0"), "global_name": u.global_name,
        "avatar": u.avatar, "avatar_decoration_data": u.avatar_decoration_data.as_ref().map(|d| json!({ "asset": d.asset, "sku_id": d.sku_id })),
        "bot": u.bot, "flags": u.public_flags, "public_flags": u.public_flags, "premium_type": 0,
    })
}

/// What the page is told about where it is and how Discord looks, in the
/// order Discord's client puts it in the address.
fn parameters(a: &EmbeddedActivity, channel: Id, guild: Option<Id>, ticket: &str, frame: &str, look: Look) -> Vec<(&'static str, String)> {
    let mut q = vec![
        ("instance_id", a.instance.clone().unwrap_or_else(|| a.launch.clone())),
        ("location_id", a.location.clone()),
        ("launch_id", a.launch.clone()),
        ("theme", if look.light { "light" } else { "dark" }.into()),
        ("ui_density", if look.compact { "compact" } else { "default" }.into()),
        ("message_display_compact", look.compact.to_string()),
        ("font_scale", "100".into()),
        ("reduced_motion", look.still.to_string()),
        ("high_contrast", "false".into()),
        ("forced_colors", "false".into()),
        ("underline_links", "false".into()),
        ("hide_personal_information", look.private.to_string()),
        ("discord_proxy_ticket", ticket.to_owned()),
    ];
    q.extend(guild.map(|g| ("guild_id", g.to_string())));
    q.extend([("channel_id", channel.to_string()), ("frame_id", frame.to_owned()), ("platform", "desktop".into()), ("discord_shim", "1".into())]);
    q
}

#[derive(Clone, Copy, Default)]
struct Look {
    light: bool,
    compact: bool,
    still: bool,
    private: bool,
}

impl RustCord {
    /// Is `app`'s Activity in `channel` the one you're in?
    pub(super) fn in_activity(&self, channel: Id, app: Option<Id>) -> bool {
        self.activity.running.as_ref().is_some_and(|r| r.channel == channel && app.is_none_or(|a| r.app == a))
    }

    pub(crate) fn may_use_activities(&self, channel: Id) -> bool {
        self.store.channels.get(&channel).is_some_and(|c| c.guild_id.is_none() || self.store.channel_perms(c).unwrap_or(0) & USE_EMBEDDED_ACTIVITIES != 0)
    }

    fn activity_app(&self, app: Id) -> Option<&Value> {
        self.api_result(&format!("activity:app:{app}"))?.as_ref().ok()?.get(0)
    }

    fn activity_name(&self, app: Id) -> String {
        self.activity_app(app).and_then(|a| a["name"].as_str()).unwrap_or(tr("Activity")).to_owned()
    }

    /// You were just let in by an invite to `app`'s Activity in `channel`.
    pub(super) fn invited_to_activity(&mut self, channel: Id, app: Id) {
        self.activity.invited = Some((channel, app, Instant::now()));
    }

    /// Discord's "Start an Activity" for the call in `channel`.
    pub(crate) fn open_activity_shelf(&mut self, channel: Id) {
        let (tag, path) = shelf_request(self.store.channels.get(&channel).and_then(|c| c.guild_id));
        if matches!(self.api_results.get(&tag), Some(Err(_))) {
            self.api_results.remove(&tag);
        }
        self.api_get_once(&tag, path);
        self.activity.shelf = Some(channel);
    }

    fn activity_shelf(&mut self, ctx: &egui::Context) {
        let Some(channel) = self.activity.shelf else { return };
        let t = self.theme.clone();
        let (tag, _) = shelf_request(self.store.channels.get(&channel).and_then(|c| c.guild_id));
        let list = self.api_result(&tag);
        let mut picked = None;
        let closed = super::guild_menu::dialog(ctx, &t, tr("Start an Activity"), None, 480.0, |ui| match list {
            None => {
                ui.vertical_centered(|ui| ui.add(egui::Spinner::new().size(24.0).color(t.text_muted)));
            }
            Some(Err(e)) => {
                ui.add(egui::Label::new(RichText::new(trf("Couldn't load Activities: {error}", &[("error", e)])).color(t.danger)).wrap());
            }
            Some(Ok(v)) => {
                let apps = shelf_apps(v);
                if apps.is_empty() {
                    ui.label(RichText::new(tr("There are no Activities to start here.")).color(t.text_muted));
                }
                super::scroll::vertical().max_height(440.0).min_scrolled_height(440.0).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    for app in apps {
                        if super::app_directory::app_row(ui, &t, app) {
                            picked = app["id"].as_str().and_then(|i| i.parse().ok()).map(Id);
                        }
                    }
                });
            }
        });
        if closed || picked.is_some() {
            self.activity.shelf = None;
        }
        if let Some(app) = picked {
            self.start_activity(app, channel, How::Open);
        }
    }

    /// Starts one, or joins one that runs.
    pub(crate) fn start_activity(&mut self, app: Id, channel: Id, how: How) {
        let join = matches!(how, How::Join);
        if self.in_activity(channel, Some(app)) || self.activity.starting.as_ref().is_some_and(|s| s.app == app && s.channel == channel) {
            return;
        }
        let Some(c) = self.store.channels.get(&channel) else { return };
        let allowed = self.may_use_activities(channel);
        let refused = match () {
            _ if channel_kind::is_thread(c.kind) => Some("Activities cannot be launched in Threads at this time"),
            _ if !allowed && join => Some("You cannot join Activities in this channel."),
            _ if !allowed => Some("You cannot launch Activities in this channel."),
            _ => None,
        };
        if let Some(why) = refused {
            self.toast(tr(why), true);
            return;
        }
        let tag = format!("activity:app:{app}");
        if matches!(self.api_results.get(&tag), Some(Err(_))) {
            self.api_results.remove(&tag);
        }
        self.api_get_once(&tag, format!("/applications/public?application_ids={app}"));
        self.activity.starting = Some(Starting { app, channel, how, step: Step::App, since: Instant::now(), ticket: None });
    }

    /// The instance your own session is in, if any.
    fn my_activity(&self) -> Option<(Id, &EmbeddedActivity)> {
        let (me, session) = (self.store.me_id()?, self.store.session_id.as_ref()?);
        self.store.activities.iter().flat_map(|(c, list)| list.iter().map(|a| (*c, a))).find(|(_, a)| a.users.contains(&me) && a.sessions.contains(session))
    }

    /// Leaves it: the page goes, and Discord is told.
    pub(crate) fn leave_activity(&mut self) {
        let Some(r) = self.close_activity() else { return };
        self.sync_rpc_presence();
        if let Some(session) = self.store.session_id.clone() {
            let path = format!("/applications/{}/activities/{}/instances/{}/leave", r.app, r.location, r.launch);
            self.api("activity:leave", Method::POST, path, Some(json!({ "session_id": session })));
        }
        if let Some(list) = self.store.activities.get_mut(&r.channel) {
            let me = self.store.me.as_ref().map(|m| m.id);
            for a in list.iter_mut().filter(|a| a.app == r.app) {
                a.users.retain(|u| Some(*u) != me);
            }
            list.retain(|a| !a.users.is_empty());
        }
    }

    /// The session ends, and its Activity with what it showed on your profile.
    pub(crate) fn drop_activity(&mut self) {
        self.rpc_activities.remove(&PRESENCE);
        self.activity = Default::default();
    }

    fn close_activity(&mut self) -> Option<Box<Running>> {
        let r = self.activity.running.take()?;
        self.rpc_activities.remove(&PRESENCE);
        if self.authorize.is_some() && r.authorizing.is_some() {
            self.close_authorize();
        }
        for tag in [TICKET_AGAIN, SIGN_IN, ENTITLEMENTS] {
            self.api_results.remove(&own_tag(tag, &r.launch));
        }
        Some(r)
    }

    /// Follows what Discord and the page say. Runs every frame; nothing to do
    /// while there is no Activity.
    pub(crate) fn activity_tick(&mut self, ctx: &egui::Context) {
        if let Some(Err(e)) = self.api_take("activity:leave") {
            log::warn!("activity: leaving wasn't confirmed: {e}");
        }
        self.activity_shelf(ctx);
        if let Some((channel, app, since)) = self.activity.invited {
            if self.store.channels.contains_key(&channel) {
                self.activity.invited = None;
                self.start_activity(app, channel, How::Open);
            } else if since.elapsed() > PATIENCE {
                self.activity.invited = None;
            }
        }
        self.activity_starting(ctx);
        let Some(r) = self.activity.running.as_mut() else { return };
        let here = self.store.me.as_ref().map(|m| m.id).is_some_and(|me| self.store.activities.get(&r.channel).is_some_and(|l| l.iter().any(|a| a.app == r.app && a.launch == r.launch && a.users.contains(&me))));
        if here {
            r.gone = None;
        } else if r.gone.get_or_insert_with(Instant::now).elapsed() > GONE {
            self.close_activity();
            self.sync_rpc_presence();
            return;
        } else {
            ctx.request_repaint_after(GONE);
        }
        // (One in a voice channel is left with the call.)
        let (channel, voice) = (r.channel, self.voice.as_ref().map(|v| v.channel));
        if self.store.channels.get(&channel).is_none_or(|c| channel_kind::is_voice(c.kind) && voice != Some(channel)) {
            self.leave_activity();
            return;
        }
        self.activity_answers();
        self.activity_messages(ctx);
    }

    fn activity_starting(&mut self, ctx: &egui::Context) {
        let Some(mut s) = self.activity.starting.take() else { return };
        let failed = |app: &mut Self, why: String| app.toast(format!("{}: {why}", tr("Failed to Launch Activity")), true);
        ctx.request_repaint_after(Duration::from_millis(250));
        match s.step {
            Step::App => match self.api_result(&format!("activity:app:{}", s.app)) {
                None => {}
                Some(Err(e)) => {
                    let e = e.clone();
                    return failed(self, e);
                }
                Some(Ok(_)) if matches!(s.how, How::Open) => {
                    if self.store.activities.get(&s.channel).is_some_and(|l| l.iter().any(|a| a.app == s.app)) {
                        s.how = How::Join;
                    } else {
                        let tag = format!("activity:index:{}", s.app);
                        self.api_results.remove(&tag);
                        self.api_get_once(&tag, format!("/applications/{}/application-command-index", s.app));
                        (s.step, s.since) = (Step::Command, Instant::now());
                    }
                }
                Some(Ok(_)) => s.step = self.before_starting(s.app),
            },
            Step::Command => match self.api_take(&format!("activity:index:{}", s.app)) {
                None => {}
                Some(Err(e)) => return failed(self, e),
                Some(Ok(v)) => {
                    let Some(draft) = super::compose_tools::entry_point(&v, s.app, s.channel) else {
                        return failed(self, tr("This app has no Activity.").to_owned());
                    };
                    s.how = How::Launch(Box::new(draft));
                    s.step = self.before_starting(s.app);
                }
            },
            Step::AskLeave | Step::AskTrust => match self.activity_question(ctx, &s) {
                None => {}
                Some(false) => return,
                Some(true) if s.step == Step::AskLeave => {
                    self.leave_activity();
                    s.step = self.trusted(s.app);
                }
                Some(true) => {
                    self.prefs.tried_activities.push(s.app.0);
                    self.save_prefs();
                    s.step = Step::Voice;
                }
            },
            Step::Voice => {
                let voice = self.store.channels.get(&s.channel).is_some_and(|c| channel_kind::is_voice(c.kind));
                let there = self.voice.as_ref().filter(|v| v.channel == s.channel);
                if !voice || there.is_some_and(|v| v.connected) {
                    self.api(&own_tag(TICKET, format_args!("{}:{}", s.app, s.channel)), Method::POST, format!("/applications/{}/proxy-tickets", s.app), Some(json!({ "use_stateless_ticket": true, "channel_id": s.channel.to_string() })));
                    (s.step, s.since) = (Step::Ticket, Instant::now());
                } else if there.is_none() {
                    self.join_voice(s.channel);
                    s.since = Instant::now();
                    if self.voice.as_ref().is_none_or(|v| v.channel != s.channel) {
                        return;
                    }
                }
            }
            Step::Ticket => match self.api_take(&own_tag(TICKET, format_args!("{}:{}", s.app, s.channel))) {
                None => {}
                Some(Err(e)) => return failed(self, e),
                Some(Ok(v)) => {
                    s.ticket = v["ticket"].as_str().map(String::from);
                    let sent = match &s.how {
                        How::Launch(draft) => self.run_command(draft, &[]),
                        How::Open => Err(tr("The application did not respond.").to_owned()),
                        How::Join => match self.store.session_id.clone() {
                            Some(session) => {
                                let mut body = json!({ "session_id": session });
                                if let Some(g) = self.store.channels.get(&s.channel).and_then(|c| c.guild_id) {
                                    body["guild_id"] = json!(g.to_string());
                                }
                                self.api(&own_tag(JOIN, format_args!("{}:{}", s.app, s.channel)), Method::POST, format!("/activities/{}/{}", s.channel, s.app), Some(body));
                                Ok(())
                            }
                            None => Err(tr("Not connected yet, try again in a moment.").to_owned()),
                        },
                    };
                    if let Err(e) = sent {
                        return failed(self, e);
                    }
                    (s.step, s.since) = (Step::Sent, Instant::now());
                }
            },
            Step::Sent => {
                if let Some(Err(e)) = self.api_take(&own_tag(JOIN, format_args!("{}:{}", s.app, s.channel))) {
                    return failed(self, e);
                }
                if let Some(a) = self.my_activity().filter(|(c, a)| *c == s.channel && a.app == s.app).map(|(_, a)| a.clone()) {
                    self.open_activity(s.channel, &a, s.ticket.as_deref().unwrap_or_default());
                    return;
                }
            }
        }
        if s.since.elapsed() > PATIENCE && !matches!(s.step, Step::AskLeave | Step::AskTrust) {
            return failed(self, tr("The application did not respond.").to_owned());
        }
        self.activity.starting = Some(s);
    }

    fn before_starting(&self, app: Id) -> Step {
        if self.activity.running.is_some() { Step::AskLeave } else { self.trusted(app) }
    }

    /// An app Discord knows, or one you started before, isn't asked about.
    fn trusted(&self, app: Id) -> Step {
        let known = self.activity_app(app).is_some_and(|a| a["is_verified"].as_bool() == Some(true) || a["flags"].as_u64().unwrap_or(0) & RELEASED != 0);
        if known || self.prefs.tried_activities.contains(&app.0) { Step::Voice } else { Step::AskTrust }
    }

    /// "You sure?" about leaving the other one, or "Heads Up!" about a new app.
    fn activity_question(&self, ctx: &egui::Context, s: &Starting) -> Option<bool> {
        let t = self.theme.clone();
        let (title, text, yes) = match (&s.step, &self.activity.running) {
            (Step::AskLeave, Some(r)) => {
                let place = self.store.channels.get(&r.channel).map(|c| c.name.clone().unwrap_or_else(|| c.recipients.iter().map(|u| u.display_name().to_owned()).collect::<Vec<_>>().join(", ")));
                let names = [("currentApplicationName", &self.activity_name(r.app) as &dyn std::fmt::Display), ("currentApplicationChannelName", &place.unwrap_or_else(|| tr("its current channel").to_owned()))];
                ("You sure?", trf("Are you sure you want to disconnect from {currentApplicationName} in {currentApplicationChannelName}?", &names), "Confirm")
            }
            (Step::AskLeave, None) => return Some(true),
            _ => ("Heads Up!", trf("You're about to test {activityName} for the first time. This app is not made by Discord. Only test apps from developers you trust.", &[("activityName", &self.activity_name(s.app))]), "Continue"),
        };
        let mut answer = None;
        let closed = super::guild_menu::dialog(ctx, &t, title, None, 400.0, |ui| {
            ui.add(egui::Label::new(RichText::new(text).size(16.0).color(t.text_normal)).wrap());
            ui.add_space(24.0);
            ui.columns(2, |c| {
                if Button::secondary("Cancel").width(188.0).show(&mut c[0], &t).clicked() {
                    answer = Some(false);
                }
                if Button::primary(yes).width(188.0).show(&mut c[1], &t).clicked() {
                    answer = Some(true);
                }
            });
        });
        answer.or(closed.then_some(false))
    }

    fn open_activity(&mut self, channel: Id, a: &EmbeddedActivity, ticket: &str) {
        let guild = self.store.channels.get(&channel).and_then(|c| c.guild_id);
        let frame = crate::browser_login::new_key();
        let still = super::REDUCED_MOTION.load(std::sync::atomic::Ordering::Relaxed);
        let look = Look { light: self.theme.light, compact: self.prefs.compact_chat, still, private: crate::streamer::hides_personal() };
        let q = parameters(a, channel, guild, ticket, &frame, look);
        let address = url::form_urlencoded::Serializer::new(String::new()).extend_pairs(&q).finish();
        let hello = json!([rpc::HELLO, q.iter().map(|(k, v)| ((*k).to_owned(), json!(v))).collect::<serde_json::Map<_, _>>()]);
        log::info!("activity: opening {} in {channel}", a.app);
        self.activity.running = Some(Box::new(Running {
            app: a.app,
            channel,
            guild,
            launch: a.launch.clone(),
            location: a.location.clone(),
            socket: Socket::new(a.app, frame),
            src: format!("{}/?{address}", crate::activity_view::origin(a.app)),
            hello,
            view: None,
            loaded: false,
            problem: None,
            authorizing: None,
            waiting: Vec::new(),
            gone: None,
            full: false,
            opened: None,
        }));
    }

    // ---- the page's requests ------------------------------------------------

    /// What the page said, answered; then what it asked to hear about.
    fn activity_messages(&mut self, ctx: &egui::Context) {
        let Some(r) = self.activity.running.as_mut() else { return };
        let Some(view) = &r.view else { return };
        let mut requests = Vec::new();
        for text in view.said() {
            if text == "loaded" {
                r.loaded = true;
                continue;
            }
            match r.socket.read(&text) {
                Ok(Message::Greeting) => {
                    r.loaded = true;
                    r.waiting.clear();
                    view.tell(&rpc::ready());
                }
                Ok(Message::Request(q)) => requests.push(q),
                Err(c) => {
                    self.activity_closed(c);
                    return;
                }
            }
        }
        for q in requests {
            let allowed = self.activity.running.as_ref().map(|r| r.socket.check(&q));
            let answer = match allowed {
                None => return,
                Some(Err(e)) => Some(Err(e)),
                Some(Ok(())) => self.activity_request(ctx, &q),
            };
            if let Some(answer) = answer {
                self.tell_activity(&rpc::answer(&q.cmd, &q.nonce, answer));
            }
        }
        let Some(mut r) = self.activity.running.take() else { return };
        let seen = Seen { app: r.app, channel: r.channel, guild: r.guild, small: self.activity.place.is_some_and(|p| p.small) };
        let news = r.socket.news(|evt, args| self.activity_state(&seen, evt, args));
        self.activity.running = Some(r);
        for n in news {
            self.tell_activity(&n);
        }
    }

    fn tell_activity(&self, message: &Value) {
        if let Some(v) = self.activity.running.as_ref().and_then(|r| r.view.as_ref()) {
            v.tell(message);
        }
    }

    /// The page ended the talk, or broke its rules: you leave, and hear why
    /// unless it just said goodbye.
    fn activity_closed(&mut self, c: Closed) {
        self.tell_activity(&rpc::close(&c));
        let name = self.activity.running.as_ref().map(|r| self.activity_name(r.app)).unwrap_or_default();
        self.leave_activity();
        log::info!("activity: closed by its page or a broken rule, {}: {}", c.0, c.1);
        if c.0 != rpc::CLOSE_NORMAL {
            let why = if c.1.is_empty() { c.0.to_string() } else { c.1 };
            self.toast(format!("{name}: {why}"), true);
        }
    }

    /// One command's answer; None: it comes later.
    fn activity_request(&mut self, ctx: &egui::Context, q: &Request) -> Option<Result<Value, Refusal>> {
        let r = self.activity.running.as_mut()?;
        let (app, channel, guild) = (r.app, r.channel, r.guild);
        let refuse = |code: u32, why: &str| Some(Err(Refusal::new(code, why)));
        Some(Ok(match q.cmd.as_str() {
            "SUBSCRIBE" => {
                if let Err(e) = r.socket.subscribe(&q.evt, &q.args) {
                    return Some(Err(e));
                }
                json!({ "evt": q.evt })
            }
            "UNSUBSCRIBE" => {
                if let Err(e) = r.socket.unsubscribe(&q.evt, &q.args) {
                    return Some(Err(e));
                }
                json!({ "evt": q.evt })
            }
            "AUTHORIZE" => {
                if r.socket.signed_in() || r.socket.asking {
                    return refuse(error::INVALID_COMMAND, if r.socket.signed_in() { "Already authenticated" } else { "Already authing" });
                }
                if q.args["client_id"].as_str() != Some(&app.to_string()) {
                    return refuse(error::INVALID_CLIENT, "Application does not match the connection's");
                }
                let ask = match super::authorize::Ask::page(app, &q.args) {
                    Ok(ask) => ask,
                    Err(e) => return refuse(error::INVALID_COMMAND, &e),
                };
                // (Your own open window isn't taken away by a page.)
                if self.authorize.is_some() {
                    return refuse(error::OAUTH2, "Another authorization is open");
                }
                r.socket.asking = true;
                r.authorizing = Some(q.nonce.clone());
                self.open_authorize(ask);
                return None;
            }
            "AUTHENTICATE" => {
                if r.socket.signed_in() || r.socket.asking {
                    return refuse(error::INVALID_COMMAND, if r.socket.signed_in() { "Already authenticated" } else { "Already authenticating" });
                }
                let Some(token) = q.args["access_token"].as_str().filter(|t| !t.is_empty() && t.len() < 1024 && t.bytes().all(|b| b.is_ascii_graphic())) else {
                    return refuse(error::INVALID_TOKEN, "No access token provided");
                };
                r.socket.asking = true;
                r.waiting.push((SIGN_IN, q.cmd.clone(), json!({ "nonce": q.nonce, "token": token })));
                let tag = own_tag(SIGN_IN, &r.launch);
                self.api_results.remove(&tag);
                self.api_pending.insert(tag.clone());
                self.backend.send(crate::backend::Command::AppSignIn { tag, access_token: token.to_owned() });
                return None;
            }
            "REQUEST_PROXY_TICKET_REFRESH" | "GET_ENTITLEMENTS_EMBEDDED" => {
                let ticket = q.cmd.starts_with("REQUEST");
                let tag = if ticket { TICKET_AGAIN } else { ENTITLEMENTS };
                let first = !r.waiting.iter().any(|(t, ..)| *t == tag);
                r.waiting.push((tag, q.cmd.clone(), q.nonce.clone()));
                let tag = own_tag(tag, &r.launch);
                if first && ticket {
                    self.api(&tag, Method::POST, format!("/applications/{app}/proxy-tickets"), Some(json!({ "use_stateless_ticket": true, "channel_id": channel.to_string() })));
                } else if first {
                    self.api(&tag, Method::GET, format!("/users/@me/applications/{app}/entitlements?exclude_consumed=true"), None);
                }
                return None;
            }
            "GET_CONTEXT" => json!({ "surface": { "type": 0, "channel_id": channel.to_string(), "guild_id": guild.map(|g| g.to_string()) }, "launch": {}, "platform": "desktop" }),
            "GET_CURRENT_USER" => self.store.me.as_ref().map_or(Value::Null, user_json),
            // (Only people it can see anyway: whom else you know isn't its business.)
            "GET_USER" => {
                let id = q.args["id"].as_str().and_then(|i| i.parse().ok()).map(Id);
                let seen = id.filter(|i| self.store.me_id() == Some(*i) || self.activity_people(channel, app).contains(i) || self.store.voice.get(&channel).is_some_and(|v| v.contains(i)));
                seen.and_then(|i| self.store.users.get(&i)).map_or(Value::Null, user_json)
            }
            "GET_ACTIVITY_INSTANCE_CONNECTED_PARTICIPANTS" => self.participants(channel, app),
            "GET_CHANNEL" => {
                let id = q.args["channel_id"].as_str().and_then(|i| i.parse().ok()).map(Id);
                let Some(c) = id.and_then(|i| self.store.channels.get(&i)).filter(|c| c.guild_id.is_some() && c.guild_id == guild && self.store.channel_perms(c).unwrap_or(0) & discord::model::permissions::VIEW_CHANNEL != 0) else {
                    return refuse(error::INVALID_CHANNEL, "Invalid channel");
                };
                let people = self.store.voice.get(&c.id).cloned().unwrap_or_default();
                json!({
                    "id": c.id.to_string(), "name": c.name, "type": c.kind, "topic": c.topic, "bitrate": c.bitrate, "user_limit": c.user_limit, "guild_id": guild.map(|g| g.to_string()),
                    "position": c.position, "messages": [], "voice_states": people.iter().map(|u| self.voice_state_json(guild, c.id, *u)).collect::<Vec<_>>(),
                })
            }
            "GET_CHANNEL_PERMISSIONS" => {
                let Some(perms) = self.store.channels.get(&channel).and_then(|c| self.store.channel_perms(c)) else {
                    return refuse(error::INVALID_CHANNEL, "Invalid channel");
                };
                json!({ "permissions": perms.to_string() })
            }
            "GET_RELATIONSHIPS" => json!({ "relationships": self.relationships_json() }),
            "USER_SETTINGS_GET_LOCALE" => json!({ "locale": super::app_directory::directory_locale() }),
            "GET_PLATFORM_BEHAVIORS" => json!({ "iosKeyboardResizesView": true }),
            "ENCOURAGE_HW_ACCELERATION" => json!({ "enabled": true }),
            "SET_CONFIG" => json!({ "use_interactive_pip": q.args["use_interactive_pip"].as_bool().unwrap_or(false) }),
            "SET_ACTIVITY" => {
                let a = &q.args["activity"];
                if let Some(part) = crate::rpc::too_long(a) {
                    return refuse(error::INVALID_PAYLOAD, &format!("activity.{part} is too long"));
                }
                if crate::rpc::to_gateway(&app.to_string(), "", a, &Default::default()).to_string().len() > MOST_PRESENCE {
                    return refuse(error::INVALID_PAYLOAD, "activity is too long");
                }
                match a {
                    Value::Object(_) => drop(self.rpc_activities.insert(PRESENCE, (app.to_string(), a.clone()))),
                    _ => drop(self.rpc_activities.remove(&PRESENCE)),
                }
                self.sync_rpc_presence();
                a.clone()
            }
            "OPEN_INVITE_DIALOG" => {
                if self.invite.is_none() {
                    self.open_activity_invite(channel, app);
                }
                Value::Null
            }
            "OPEN_EXTERNAL_LINK" => {
                let Some(url) = q.args["url"].as_str().filter(|u| u.len() <= 8000 && crate::embed_view::is_web(u)) else {
                    return refuse(error::INVALID_COMMAND, "Invalid URL");
                };
                // (Always asked, a site you trust too: nobody clicked this link. The page isn't told the answer.)
                let busy = self.leaving.is_some() || !self.activity_shown(ctx);
                if !busy {
                    self.ask_before_leaving(url.to_owned());
                }
                json!({ "opened": if busy { json!(false) } else { Value::Null } })
            }
            // Its statistics go nowhere, and a screen on a desk has one way up.
            "SEND_ANALYTICS_EVENT" | "SET_ORIENTATION_LOCK_STATE" => Value::Null,
            "CAPTURE_LOG" => {
                log::debug!("activity {app}: {}", q.args["message"].as_str().unwrap_or_default().chars().take(1000).collect::<String>());
                Value::Null
            }
            _ => return refuse(error::INVALID_COMMAND, "Unsupported command"),
        }))
    }

    fn activity_shown(&self, ctx: &egui::Context) -> bool {
        self.activity.place.is_some_and(|p| p.pass + 1 >= ctx.cumulative_pass_nr())
    }

    /// Discord's answers to what the page asked through RustCord.
    fn activity_answers(&mut self) {
        let Some(r) = self.activity.running.as_mut() else { return };
        let launch = r.launch.clone();
        let (ready, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut r.waiting).into_iter().partition(|(tag, ..)| self.api_results.contains_key(&own_tag(tag, &launch)));
        r.waiting = rest;
        if ready.is_empty() {
            return;
        }
        let (app, mut taken) = (r.app, std::collections::HashMap::new());
        for (tag, cmd, nonce) in ready {
            let result = taken.entry(tag).or_insert_with(|| self.api_results.remove(&own_tag(tag, &launch)).unwrap_or_else(|| Err(String::new()))).clone();
            let (nonce, answer) = match tag {
                SIGN_IN => (nonce["nonce"].clone(), self.activity_signed_in(app, nonce["token"].as_str().unwrap_or_default(), result)),
                TICKET_AGAIN => (nonce, result.ok().filter(|v| v["ticket"].is_string()).map(|v| json!({ "ticket": v["ticket"] })).ok_or_else(|| Refusal::new(error::UNKNOWN, "Failed to create proxy ticket"))),
                _ => (nonce, result.map(|v| json!({ "entitlements": v })).map_err(|_| Refusal::new(error::UNKNOWN, "Unknown Error"))),
            };
            self.tell_activity(&rpc::answer(&cmd, &nonce, answer));
        }
    }

    /// The app showed a token of its own: it must be this app's, and yours.
    fn activity_signed_in(&mut self, app: Id, token: &str, result: Result<Value, String>) -> Result<Value, Refusal> {
        let me = self.store.me_id();
        let Some(r) = self.activity.running.as_mut() else { return Err(Refusal::new(error::UNKNOWN, "Unknown Error")) };
        r.socket.asking = false;
        let v = result.map_err(|_| Refusal::new(error::INVALID_TOKEN, "Invalid access token"))?;
        let scopes = sign_in(&v, app, me)?;
        r.socket.sign_in(scopes.into_iter());
        Ok(json!({ "application": v["application"], "user": v["user"], "access_token": token, "expires": v["expires"], "scopes": v["scopes"] }))
    }

    /// The authorise window's end, for the page that asked.
    pub(super) fn activity_authorized(&mut self, code: Result<String, String>) {
        let Some(r) = self.activity.running.as_mut() else { return };
        let Some(nonce) = r.authorizing.take() else { return };
        r.socket.asking = false;
        let answer = code.map(|c| json!({ "code": c })).map_err(|e| Refusal::new(error::OAUTH2, e));
        self.tell_activity(&rpc::answer("AUTHORIZE", &nonce, answer));
    }

    // ---- what the page may know ---------------------------------------------

    fn activity_people(&self, channel: Id, app: Id) -> Vec<Id> {
        self.store.activities.get(&channel).and_then(|l| l.iter().find(|a| a.app == app)).map(|a| a.users.clone()).unwrap_or_default()
    }

    fn participants(&self, channel: Id, app: Id) -> Value {
        let guild = self.store.channels.get(&channel).and_then(|c| c.guild_id);
        let person = |id: &Id| {
            let mut u = user_json(self.store.users.get(id).or(self.store.me.as_ref().filter(|m| m.id == *id))?);
            if let Some(nick) = self.store.nick_in(guild, Some(channel), *id) {
                u["nickname"] = json!(nick);
            }
            Some(u)
        };
        json!({ "participants": self.activity_people(channel, app).iter().filter_map(person).collect::<Vec<_>>() })
    }

    fn voice_state_json(&self, guild: Option<Id>, channel: Id, user: Id) -> Value {
        let f = self.store.voice_flags_in(channel, user);
        let person = self.store.users.get(&user).or(self.store.me.as_ref().filter(|m| m.id == user));
        json!({
            "channel_id": channel.to_string(), "nick": self.store.nick_in(guild, Some(channel), user).or_else(|| person.map(|u| u.display_name().to_owned())).unwrap_or_default(),
            "mute": false, "volume": 100, "pan": { "left": 1, "right": 1 },
            "voice_state": { "mute": f.server_mute, "deaf": f.server_deaf, "self_mute": f.muted, "self_deaf": f.deafened, "suppress": f.suppress },
            "user": person.map(user_json),
        })
    }

    fn relationships_json(&self) -> Vec<Value> {
        let known = self.store.relationships.values().filter(|r| r.kind != 0);
        known.filter_map(|r| {
            let status = self.store.presences.get(&r.id).map_or("offline", |p| p.status.as_str());
            Some(json!({ "type": r.kind, "user": user_json(self.store.users.get(&r.id)?), "presence": { "status": status, "activity": null } }))
        })
        .collect()
    }

    /// What an event the page listens to would say now.
    fn activity_state(&self, r: &Seen, evt: &str, args: &Value) -> Option<Value> {
        // (Voice is only told of the channel it runs in.)
        let here = args["channel_id"].as_str().is_none_or(|c| c == r.channel.to_string());
        let people = || self.store.voice.get(&r.channel).cloned().unwrap_or_default();
        match evt {
            "ACTIVITY_LAYOUT_MODE_UPDATE" => Some(json!({ "layout_mode": u8::from(r.small) })),
            "ACTIVITY_INSTANCE_PARTICIPANTS_UPDATE" => Some(self.participants(r.channel, r.app)),
            "CURRENT_USER_UPDATE" => self.store.me.as_ref().map(user_json),
            "VOICE_STATE_UPDATE" if here => Some(people().iter().map(|u| self.voice_state_json(r.guild, r.channel, *u)).collect()),
            "SPEAKING_START" | "SPEAKING_STOP" if here => {
                Some(people().iter().filter(|u| self.is_speaking(**u)).map(|u| json!({ "channel_id": r.channel.to_string(), "user_id": u.to_string() })).collect())
            }
            "CURRENT_GUILD_MEMBER_UPDATE" => {
                let guild = r.guild.filter(|g| args["guild_id"].as_str() == Some(&g.to_string()))?;
                let me = self.store.me_id()?;
                let m = self.store.members.get(&(guild, me)).filter(|m| m.roles_known)?;
                Some(json!({ "user_id": me.to_string(), "guild_id": guild.to_string(), "nick": m.nick, "roles": m.roles.iter().map(|r| r.to_string()).collect::<Vec<_>>() }))
            }
            _ => None,
        }
    }

    // ---- on screen ----------------------------------------------------------

    /// The Activity in `area`: its bar, and the place its page goes.
    pub(super) fn activity_stage(&mut self, ui: &mut Ui, area: Rect, small: bool) {
        let Some(r) = self.activity.running.as_ref() else { return };
        let t = self.theme.clone();
        let (app, channel, full, loaded, problem) = (r.app, r.channel, r.full, r.loaded, r.problem.clone());
        let name = self.activity_name(app);
        let bar = area.with_max_y(area.top() + TOOLBAR);
        let body = area.with_min_y(bar.bottom());
        ui.painter().rect_filled(area, 8.0, Color32::BLACK);
        let mut act = None;
        let mut right = bar.right() - 4.0;
        let mut button = |ui: &mut Ui, glyph: &str, tip: &str, color: Color32| {
            let b = Rect::from_min_max(pos2(right - 30.0, bar.center().y - 15.0), pos2(right, bar.center().y + 15.0));
            right = b.left() - 2.0;
            let resp = ui.interact(b, ui.id().with(("activity", tip)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
            super::a11y(&resp, egui::WidgetType::Button, tr(tip));
            if resp.hovered() {
                ui.painter().rect_filled(b, 6.0, t.bg_hover);
            }
            ui.painter().text(b.center(), Align2::CENTER_CENTER, glyph, icon_font(18.0), color);
            resp.on_hover_text(tr(tip)).clicked()
        };
        if button(ui, icon::CLOSE, "Leave Activity", t.danger) {
            act = Some(Act::Leave);
        }
        if small {
            if button(ui, crate::golive::FULLSCREEN, "Back to Activity", t.interactive_normal) {
                act = Some(Act::Back);
            }
        } else {
            let (glyph, tip) = if full { (crate::golive::EXIT_FULLSCREEN, "Exit Full Screen") } else { (crate::golive::FULLSCREEN, "Full Screen") };
            if button(ui, glyph, tip, t.interactive_normal) {
                act = Some(Act::Full(!full));
            }
            if button(ui, super::call::ADD_PERSON, "Invite To Activity", t.interactive_normal) {
                act = Some(Act::Invite);
            }
        }
        let clip = ui.painter_at(bar.with_max_x(right));
        clip.text(pos2(bar.left() + 12.0, bar.center().y), Align2::LEFT_CENTER, &name, crate::style::medium(14.0), t.header_primary);
        if let Some(why) = &problem {
            ui.painter().text(body.center(), Align2::CENTER_CENTER, why, FontId::proportional(15.0), t.danger);
        } else if !loaded {
            ui.put(Rect::from_center_size(body.center(), vec2(32.0, 32.0)), egui::Spinner::new().size(32.0).color(t.text_muted));
        }
        // (A window of its own, such as the call's, can't hold it: it stays in the main one.)
        if ui.ctx().viewport_id() == egui::ViewportId::ROOT && problem.is_none() {
            self.activity.place = Some(Place { rect: body, layer: ui.layer_id(), pass: ui.ctx().cumulative_pass_nr(), small });
        }
        match act {
            Some(Act::Leave) => self.leave_activity(),
            Some(Act::Invite) => self.open_activity_invite(channel, app),
            Some(Act::Full(on)) => {
                if let Some(r) = self.activity.running.as_mut() {
                    r.full = on;
                }
            }
            Some(Act::Back) => self.jump_to_channel(channel),
            None => {}
        }
    }

    /// Over a chat (a call has its own place for it): the Activity above the
    /// messages, its lower edge dragged for more or less room.
    pub(super) fn activity_over_chat(&mut self, ui: &mut Ui, channel: Id) {
        if !self.in_activity(channel, None) || self.activity.running.as_ref().is_some_and(|r| r.full) {
            return;
        }
        let available = ui.available_height();
        let most = (available - 160.0).max(200.0);
        let height = self.activity.height.unwrap_or(available * 0.62).clamp(200.0, most);
        let area = egui::TopBottomPanel::top("activity_area")
            .show_separator_line(false)
            .exact_height(height)
            .frame(egui::Frame::none().fill(Color32::BLACK))
            .show_inside(ui, |ui| self.activity_stage(ui, ui.max_rect(), false))
            .response
            .rect;
        let edge = Rect::from_min_max(pos2(area.left(), area.bottom() - 2.0), pos2(area.right(), area.bottom() + 6.0));
        let drag = ui.interact(edge, egui::Id::new("activity_resize"), Sense::drag()).on_hover_cursor(CursorIcon::ResizeVertical);
        if drag.dragged() {
            self.activity.height = Some((height + drag.drag_delta().y).clamp(200.0, most));
        }
    }

    /// Everywhere else: full screen, or a small one you can move, while you
    /// read other channels. Then the page is put where this frame left room.
    pub(crate) fn activity_ui(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        let pass = ctx.cumulative_pass_nr();
        let Some(r) = self.activity.running.as_ref() else {
            self.activity.place = None;
            return;
        };
        let screen = ctx.screen_rect();
        let mut dropped = None;
        // (Game Mode draws nothing, so its page stays out of sight too.)
        let away = crate::hibernate::active();
        if r.full && !away {
            egui::Area::new(egui::Id::new("activity_full")).order(Order::Middle).fixed_pos(screen.min).show(ctx, |ui| {
                ui.expand_to_include_rect(screen);
                ui.interact(screen, ui.id().with("ground"), Sense::click());
                self.activity_stage(ui, screen, false);
            });
        } else if !away && self.activity.place.is_none_or(|p| p.pass != pass) && !self.settings_open && !self.server_settings_shown {
            let t = self.theme.clone();
            let size = BIG.min(screen.size() * 0.5) + vec2(0.0, TOOLBAR);
            let corner = screen.right_bottom() - size - vec2(24.0, 96.0);
            let shown = egui::Area::new(egui::Id::new("activity_small")).order(Order::Middle).default_pos(corner).constrain(true).movable(true).show(ctx, |ui| {
                let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
                ui.painter().rect_stroke(rect.expand(1.0), 9.0, Stroke::new(1.0_f32, super::modal_border(&t)));
                self.activity_stage(ui, rect, true);
            });
            dropped = Some(shown.response);
        }
        // (Not over it while it is being dragged: its window would trail behind.)
        let dragged = dropped.is_some_and(|d| d.dragged());
        let place = self.activity.place.filter(|p| p.pass == pass && !dragged);
        let Some(r) = self.activity.running.as_mut() else { return };
        let Some(place) = place else {
            if let Some(v) = r.view.as_mut() {
                v.hide();
            }
            return;
        };
        if r.view.is_none() && r.problem.is_none() {
            match ActivityView::open(frame, r.app, &r.src, &r.hello) {
                Ok(v) => (r.view, r.opened) = (Some(v), Some(Instant::now())),
                Err(e) => {
                    log::warn!("activity: {e}");
                    r.problem = Some(e);
                }
            }
        }
        if !r.loaded && r.opened.is_some_and(|o| o.elapsed() > PATIENCE) {
            r.problem = Some(tr("The app's page couldn't be loaded.").to_owned());
            r.view = None;
        }
        // What the page says comes without an event of the window's.
        ctx.request_repaint_after(Duration::from_millis(if r.loaded { 100 } else { 50 }));
        if let Some(v) = r.view.as_mut() {
            v.place(place.rect, &over(ctx, place.layer), ctx.pixels_per_point(), ctx.zoom_factor());
        }
    }

    fn jump_to_channel(&mut self, channel: Id) {
        let guild = self.store.channels.get(&channel).and_then(|c| c.guild_id);
        self.current_guild = guild;
        self.select_channel(Some(channel));
    }

    /// "Join Activity", where one runs that you're not in. True once pressed.
    pub(super) fn join_activity_button(&mut self, ui: &mut Ui, channel: Id) {
        let t = self.theme.clone();
        let Some(app) = self.store.activities.get(&channel).and_then(|l| l.first()).map(|a| a.app) else { return };
        if self.in_activity(channel, Some(app)) {
            return;
        }
        let busy = self.activity.starting.is_some();
        if Button::secondary("Join Activity").size(Size::Sm).enabled(!busy).loading(busy).show(ui, &t).clicked() {
            self.start_activity(app, channel, How::Join);
        }
    }
}

/// The Activities you can start, in a server or a DM, and where that is kept.
fn shelf_request(guild: Option<Id>) -> (String, String) {
    match guild {
        Some(g) => (format!("activity:shelf:{g}"), format!("/activities/shelf?guild_id={g}")),
        None => ("activity:shelf".to_owned(), "/activities/shelf".to_owned()),
    }
}

/// The shelf's apps in its order; one Discord doesn't describe isn't shown.
fn shelf_apps(v: &Value) -> Vec<&Value> {
    let apps = v["applications"].as_array().map(Vec::as_slice).unwrap_or_default();
    v["activities"].as_array().into_iter().flatten().filter_map(|a| apps.iter().find(|app| app["id"].is_string() && app["id"] == a["application_id"])).collect()
}

/// The part of [`Running`] an event's state is made from.
struct Seen {
    app: Id,
    channel: Id,
    guild: Option<Id>,
    small: bool,
}

/// The scopes of a sign-in that is this app's and yours.
fn sign_in(v: &Value, app: Id, me: Option<Id>) -> Result<Vec<String>, Refusal> {
    if v["application"]["id"].as_str() != Some(&app.to_string()) {
        return Err(Refusal::new(error::INVALID_CLIENT, "Application does not match the connection's"));
    }
    if me.is_none() || v["user"]["id"].as_str() != me.map(|m| m.to_string()).as_deref() {
        return Err(Refusal::new(error::INVALID_TOKEN, "Token does not match current user"));
    }
    Ok(v["scopes"].as_array().into_iter().flatten().filter_map(Value::as_str).map(String::from).collect())
}

/// What is drawn over `layer` now: menus, dialogs, tooltips.
fn over(ctx: &egui::Context, layer: egui::LayerId) -> Vec<Rect> {
    ctx.memory(|m| {
        let above = |l: &egui::LayerId| *l != layer && l.order != Order::Background && l.order >= layer.order;
        m.areas().visible_layer_ids().into_iter().filter(above).filter_map(|l| m.area_rect(l.id)).filter(|r| r.is_positive()).collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_is_told_where_it_is_as_discords_client_says_it() {
        let a = EmbeddedActivity { app: Id(7), launch: "5".into(), instance: Some("i-5-gc-1-11".into()), location: "gc-1-11".into(), ..Default::default() };
        let q = parameters(&a, Id(11), Some(Id(1)), "t", "f", Look { still: true, ..Look::default() });
        let text = url::form_urlencoded::Serializer::new(String::new()).extend_pairs(&q).finish();
        assert_eq!(text, "instance_id=i-5-gc-1-11&location_id=gc-1-11&launch_id=5&theme=dark&ui_density=default&message_display_compact=false&font_scale=100&reduced_motion=true&high_contrast=false&forced_colors=false&underline_links=false&hide_personal_information=false&discord_proxy_ticket=t&guild_id=1&channel_id=11&frame_id=f&platform=desktop&discord_shim=1");
        // An older one has no name of its own for the instance; a DM no server.
        let q = parameters(&EmbeddedActivity { instance: None, ..a }, Id(11), None, "t", "f", Look::default());
        assert!(q[0].1 == "5" && !q.iter().any(|(k, _)| *k == "guild_id"));
    }

    #[test]
    fn the_shelf_keeps_discords_order() {
        let v = json!({ "activities": [{ "application_id": "2" }, { "application_id": "9" }, { "application_id": "1" }], "applications": [{ "id": "1" }, { "id": "2" }] });
        assert_eq!(shelf_apps(&v), [&json!({ "id": "2" }), &json!({ "id": "1" })]);
        assert!(shelf_apps(&Value::Null).is_empty());
        assert_eq!(shelf_request(Some(Id(5))).1, "/activities/shelf?guild_id=5");
        assert_eq!(shelf_request(None).1, "/activities/shelf");
    }

    #[test]
    fn only_this_apps_token_for_you_signs_in() {
        let v = |app: &str, user: &str| json!({ "application": { "id": app }, "user": { "id": user }, "scopes": ["identify", "guilds"] });
        assert_eq!(sign_in(&v("7", "1"), Id(7), Some(Id(1))).unwrap(), ["identify", "guilds"]);
        assert_eq!(sign_in(&v("8", "1"), Id(7), Some(Id(1))).unwrap_err().0, error::INVALID_CLIENT);
        assert_eq!(sign_in(&v("7", "2"), Id(7), Some(Id(1))).unwrap_err().0, error::INVALID_TOKEN);
        assert!(sign_in(&json!({}), Id(7), None).is_err());
    }
}
