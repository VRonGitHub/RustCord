//! Calls: voice channels, calls in direct messages, streams, the soundboard
//! and Stages.

use crate::app::RustCord;
use crate::i18n::{tr, trf};
use crate::mcp::arrow::Place;
use crate::mcp::pace::Pace;
use crate::mcp::schema::{may, need, Args, Does, Kind, Tool};
use crate::mcp::server::{Answer, Call, Reply};
use crate::mcp::{find as named, text, Ask};
use crate::store::StageRole;
use crate::ui::soundboard::Sound;
use crate::ui::stage::StageAct;
use discord::model::{channel_kind, permissions, Id};
use reqwest::Method;
use serde_json::json;
use std::fmt::Write;
use std::time::Duration;

/// How long a call, a camera or a stream may take to come up.
const UP_WITHIN: Duration = Duration::from_secs(15);
/// How long Discord may take to list the sounds.
const SOUNDS_WITHIN: Duration = Duration::from_secs(4);
const SET_VOICE_CHANNEL_STATUS: u64 = 1 << 48;
const MENTION_EVERYONE: u64 = 1 << 17;

pub static GET_CALL: Tool = Tool {
    name: "get_call",
    title: "Look at the call",
    about: "The call your user is in: who is there, who speaks, is muted, has the camera on or shares a screen, and your user's own microphone and camera. Also calls that ring now. Or what manage_call can use there: the `sounds` of the soundboard, or the `screens` and windows that can be shared. Who is in other voice channels is in list_channels.",
    does: Does::Looks,
    discord: true,
    fields: &[
        may("what", Kind::OneOf(&["call", "sounds", "screens"]), "`call` unless you say so."),
        may("name", Kind::Text(100), "For `sounds`: only those with this in their name."),
    ],
};

pub async fn get_call(call: Call) -> Answer {
    match call.args.some("what") {
        Some("sounds") => {
            let name = call.args.some("name").map(str::to_lowercase).unwrap_or_default();
            let sounds = sounds(&call).await?;
            call.ui(move |app| {
                let mut out = String::from("The soundboard (manage_call plays one in the call):\n");
                let wanted: Vec<&Sound> = sounds.iter().filter(|s| s.available && s.name.to_lowercase().contains(&name)).collect();
                for s in &wanted {
                    let from = s.guild.and_then(|g| app.store.guilds.get(&g)).map_or("Discord's own".to_owned(), |g| text::short(&g.guild.name, 60));
                    let _ = writeln!(out, "- {} ({}), {from}", text::short(&s.name, 60), s.id);
                }
                if wanted.is_empty() { "There are no such sounds.".into() } else { out.into() }
            })
            .await
        }
        Some("screens") => screens(&call).await,
        _ => call.ui(|app| in_call(app).into()).await,
    }
}

/// The call your user is in, and those that ring.
fn in_call(app: &RustCord) -> String {
    let store = &app.store;
    let mut out = String::new();
    match &app.voice {
        None => out.push_str("Your user isn't in a call.\n"),
        Some(v) => {
            let minutes = v.connected_at.map(|t| t.elapsed().as_secs() / 60);
            let state = match minutes {
                Some(m) if v.connected => format!("connected for {m} min"),
                _ => "still connecting".to_owned(),
            };
            let _ = writeln!(out, "Your user is in {}: {state}.", text::channel(app, v.channel));
            if let Some(status) = store.channels.get(&v.channel).and_then(|c| store.voice_status_of(c)).filter(|s| !s.is_empty()) {
                let _ = writeln!(out, "Its status: {}", text::short(status, 500));
            }
            if let Some(stage) = store.stage_instances.get(&v.channel) {
                let _ = writeln!(out, "The Stage is on: {}", text::short(&stage.topic, 200));
            }
            let (mute, deaf) = app.server_muted_me();
            let mic = if mute { "muted by a moderator" } else if app.mic_off() { "muted" } else { "on" };
            let ears = if deaf { "deafened by a moderator" } else if app.self_deaf { "deafened (they hear nobody)" } else { "on" };
            let _ = writeln!(out, "Your user's microphone: {mic}. Sound: {ears}. Camera: {}.", if app.camera.on.is_some() { "on" } else { "off" });
            if let Some(live) = app.go_live.as_ref().filter(|g| g.connected) {
                let _ = writeln!(out, "Your user shares {}; {} watch.", text::short(&live.source.name, 100), live.viewers.len());
            }
            let people = store.voice_order(v.channel);
            let _ = writeln!(out, "In it ({}):", people.len());
            for user in people {
                let _ = writeln!(out, "- {}", in_it(app, v.channel, user));
            }
        }
    }
    let here = app.voice.as_ref().map(|v| v.channel);
    let me = store.me_id();
    for (channel, call) in &app.calls {
        if Some(*channel) == here {
            let ringing: Vec<String> = call.ringing.iter().filter(|u| Some(**u) != me).map(|u| text::person_by_id(app, *u)).collect();
            if !ringing.is_empty() {
                let _ = writeln!(out, "It rings: {}", ringing.join(", "));
            }
        } else {
            let rings = if app.incoming_call() == Some(*channel) { "rings your user now (accept or decline it with manage_call)" } else { "goes on" };
            let _ = writeln!(out, "A call in {} {rings}.", text::channel(app, *channel));
        }
    }
    out
}

/// Somebody in a call, and what they do there.
fn in_it(app: &RustCord, channel: Id, user: Id) -> String {
    let flags = app.store.voice_flags_in(channel, user);
    let mut does = Vec::new();
    if app.voice.as_ref().is_some_and(|v| v.speaking.contains(&user.0)) {
        does.push("speaking".to_owned());
    }
    if flags.deafened {
        does.push("deafened".into());
    } else if flags.muted {
        does.push("muted".into());
    }
    if flags.server_mute || flags.server_deaf {
        does.push("muted by a moderator".into());
    }
    if flags.video {
        does.push("camera on".into());
    }
    if flags.streaming {
        does.push(if app.watching.iter().any(|w| w.streamer == user) { "shares a screen, which your user watches" } else { "shares a screen" }.into());
    }
    if app.is_stage(channel) {
        does.push(match flags.stage_role() {
            StageRole::Speaker => "on the Stage",
            StageRole::Requested => "in the audience, hand raised",
            StageRole::Invited => "invited to speak",
            StageRole::Audience => "in the audience",
        }
        .into());
    }
    let volumes = &app.voice_ui.prefs;
    if volumes.local_mutes.contains(&user.0) {
        does.push("your user muted them for themselves".into());
    } else if let Some(v) = volumes.user_volumes.get(&user.0) {
        does.push(format!("your user hears them at {v:.0} %"));
    }
    let who = text::person_by_id(app, user);
    if does.is_empty() { who } else { format!("{who}: {}", does.join(", ")) }
}

/// The sounds your user has: Discord's and those of every server.
async fn sounds(call: &Call) -> Result<Vec<Sound>, String> {
    call.ui(|app| app.ask_for_sounds()).await?;
    call.until(SOUNDS_WITHIN, |app| app.sounds_are_here().then_some(())).await?;
    call.ui(|app| app.all_sounds()).await
}

/// What can be shared: screens and windows, whose titles say what your user does.
async fn screens(call: &Call) -> Answer {
    let app = call.name.clone();
    call.may_see("screens", || Ask {
        title: trf("Let {app} see which windows you have open?", &[("app", &app)]),
        text: trf("Their titles go to {app}, which may send them to the company behind it.", &[("app", &app)]),
        rest: None,
        danger: false,
    })
    .await?;
    let sources = all_screens().await?;
    let mut out = String::from("What can be shared (give manage_call the name or the ID):\n");
    for s in &sources {
        let kind = match (s.is_window, s.system_picker) {
            (_, true) => "your user's desktop asks them which one",
            (true, _) => "window",
            _ => "screen",
        };
        let _ = writeln!(out, "- {} (`{}`), {kind}", text::short(&s.name, 120), s.id);
    }
    Ok(out.into())
}

/// (Listing them takes a moment, off every thread that has something else to do.)
async fn all_screens() -> Result<Vec<voice::ScreenSource>, String> {
    let sources = tokio::task::spawn_blocking(voice::screen_sources).await.map_err(|e| format!("The screens couldn't be listed: {e}"))?;
    sources.map_err(|e| format!("The screens couldn't be listed: {e}"))
}

pub static MANAGE_CALL: Tool = Tool {
    name: "manage_call",
    title: "Use calls",
    about: "Joins, starts and leaves calls for your user and does what the buttons there do: microphone, camera, sharing a screen, watching somebody's, how loud somebody is for your user, the soundboard, a voice channel's status, and Stages. You can't hear a call or speak in it. What everybody in the server would notice about others (muting, moving or disconnecting them) is in manage_members.",
    does: Does::Sets,
    discord: true,
    fields: &[
        need(
            "action",
            Kind::OneOf(&[
                "join", "call", "accept", "decline", "leave", "mute", "unmute", "deafen", "undeafen", "camera_on", "camera_off", "share_screen", "stop_sharing", "watch", "stop_watching", "volume", "mute_person",
                "unmute_person", "play_sound", "ring", "stop_ringing", "set_status", "raise_hand", "lower_hand", "speak_on_stage", "leave_stage", "invite_to_speak", "move_to_audience", "start_stage", "set_topic", "end_stage",
            ]),
            "`join` is for a voice channel, `call` rings a friend or a group. `mute` and `deafen` are your user's own; `mute_person` mutes somebody for your user alone.",
        ),
        may("channel", Kind::Thing, "For `join`, `call`, `set_status`, `start_stage`: the voice channel, direct message or group, by ID or name. Left out, it is the one your user is in."),
        may("person", Kind::Thing, "For `call`, `watch`, `stop_watching`, `volume`, `mute_person`, `unmute_person`, `ring`, `stop_ringing`, `invite_to_speak`, `move_to_audience`: ID or name."),
        may("percent", Kind::Whole(0, 200), "For `volume`: 100 is as they come."),
        may("source", Kind::Text(300), "For `share_screen`: the name or ID of a screen or window, from get_call with `screens`."),
        may("sound", Kind::Text(100), "For `play_sound`: the name or ID of a sound, from get_call with `sounds`."),
        may("text", Kind::Text(500), "For `set_status`: the new status, or nothing to take it away. For `start_stage` and `set_topic`: the topic."),
        may("notify", Kind::Flag, "For `start_stage`: tell everybody in the server."),
    ],
};

/// What is done, once it may be.
enum Act {
    Join(Id),
    Call(Id),
    Accept(Id),
    Decline(Id),
    Leave,
    Mic(bool),
    Hear(bool),
    Camera(bool),
    Share(String),
    StopSharing,
    Watch(Id),
    StopWatching(Option<Id>),
    Volume(Id, i64),
    Hush(Id, bool),
    Sound(String),
    Ring(Id, Id),
    Status(Id, String),
    Stage(StageAct),
    StartStage(Id, String, bool),
    Topic(Id, String),
    EndStage(Id),
}

/// What has to be asked first.
enum Asks {
    /// Nobody else notices, or your user is heard and seen less.
    Nothing,
    /// The others in the call notice: what they are told.
    Calls(String),
    /// Your user's microphone, camera or screen goes out: asked each time.
    GoesOut(String, String),
}

struct Plan {
    act: Act,
    asks: Asks,
    /// Where or with whom, for the list of what was done.
    about: String,
}

pub async fn manage_call(call: Call) -> Answer {
    let args = call.args.clone();
    let app_name = call.name.clone();
    let plan = call.tries(move |app| plan(app, &args, &app_name)).await?;
    // (Found before it is asked about: the question names it.)
    let sound = match &plan.act {
        Act::Sound(name) => Some(pick_sound(&call, name).await?),
        _ => None,
    };
    let source = match &plan.act {
        Act::Share(name) => Some(pick_screen(name).await?),
        _ => None,
    };
    let found = sound.as_ref().map(|s| &s.name).or(source.as_ref().map(|s| &s.name)).map(|n| text::short(n, 120));
    match plan.asks {
        Asks::Nothing => call.may_change().await?,
        Asks::Calls(words) => {
            let ask = Ask {
                title: trf("Let {app} use your calls?", &[("app", &call.name)]),
                text: found.map_or(words.clone(), |f| format!("{words}: {f}")),
                rest: Some(("calls".into(), trf("Don't ask again about calls while {app} is open", &[("app", &call.name)]))),
                danger: false,
            };
            call.may_do(ask).await?;
        }
        Asks::GoesOut(title, words) => call.may_do(Ask { title, text: found.unwrap_or(words), rest: None, danger: false }).await?,
    }
    let about = plan.about.clone();
    let said = act(&call, plan.act, sound, source).await?;
    Ok(Reply::from(said).about(about))
}

/// What the call's tool was asked for, checked against where your user is.
fn plan(app: &mut RustCord, args: &Args, ai: &str) -> Result<Plan, String> {
    if app.demo {
        return Err("Calls need a real account, and this is RustCord's demo.".into());
    }
    let store = &app.store;
    let here = app.voice.as_ref().map(|v| (v.channel, v.guild));
    let in_call = || here.ok_or_else(|| "Your user isn't in a call.".to_owned());
    let guild = here.and_then(|(_, g)| g);
    let given = args.some("channel").map(|c| named::channel(app, c, None)).transpose()?;
    let person = args.some("person").map(|p| named::person(app, p, guild)).transpose()?;
    let whom = || person.ok_or_else(|| "Say which `person`.".to_owned());
    let somebody_there = || {
        let (user, (channel, _)) = (whom()?, in_call()?);
        match store.voice.get(&channel).is_some_and(|l| l.contains(&user)) {
            true => Ok((user, channel)),
            false => Err(format!("{} isn't in the call.", text::person_by_id(app, user))),
        }
    };
    let place = |c: Id| text::channel_name(app, c);
    let who = |u: Id| text::person_by_id(app, u);
    let calls = |words: String| Asks::Calls(words);
    let may_here = |channel: Id, right: u64| store.channels.get(&channel).and_then(|c| store.channel_perms(c)).is_some_and(|p| p & (right | permissions::ADMINISTRATOR) != 0);
    let stage = || {
        let channel = given.or(here.map(|(c, _)| c)).ok_or("Your user isn't on a Stage.")?;
        if app.is_stage(channel) { Ok(channel) } else { Err(format!("{} isn't a Stage.", place(channel))) }
    };
    let moderated = || {
        let channel = stage()?;
        if app.stage_moderator(channel) { Ok(channel) } else { Err(format!("Your user doesn't moderate the Stage {}.", place(channel))) }
    };
    let words = args.some("text").map(|t| t.trim().to_owned()).unwrap_or_default();
    let topic = || if words.is_empty() { Err("Give the topic as `text`.".to_owned()) } else { Ok(words.chars().take(120).collect::<String>()) };
    let (act, asks, about) = match args.text("action") {
        "join" => {
            let channel = given.ok_or("Say which voice `channel`.")?;
            let c = store.channels.get(&channel).ok_or("RustCord doesn't know that channel.")?;
            if !channel_kind::is_voice(c.kind) {
                return Err(format!("{} isn't a voice channel. Use `call` for a direct message or a group.", place(channel)));
            }
            if here.is_some_and(|(c, _)| c == channel) {
                return Err("Your user is in that one already.".into());
            }
            if let Some(why) = app.join_refused(channel) {
                return Err(why.to_owned());
            }
            (Act::Join(channel), calls(format!("{}: {}", tr("Join Voice"), text::channel(app, channel))), place(channel))
        }
        "call" => {
            let channel = match (given, person) {
                (Some(c), _) => c,
                (None, Some(user)) => named::dm_with(app, user).ok_or_else(|| format!("There is no chat with {} yet. Write to them first.", who(user)))?,
                _ => return Err("Say which `person` to call, or which group as `channel`.".into()),
            };
            if store.channels.get(&channel).is_none_or(|c| c.guild_id.is_some()) {
                return Err("Only a direct message or a group can be called. Use `join` for a voice channel.".into());
            }
            if here.is_some_and(|(c, _)| c == channel) {
                return Err("Your user is in a call there already.".into());
            }
            (Act::Call(channel), calls(format!("{}: {}", tr("Start Voice Call"), place(channel))), place(channel))
        }
        "accept" | "decline" => {
            let channel = app.incoming_call().ok_or("Nobody is calling.")?;
            let yes = args.text("action") == "accept";
            (if yes { Act::Accept(channel) } else { Act::Decline(channel) }, calls(format!("{}: {}", tr(if yes { "Join Call" } else { "Decline" }), place(channel))), place(channel))
        }
        "leave" => {
            let (channel, _) = in_call()?;
            (Act::Leave, calls(format!("{}: {}", tr("Disconnect"), place(channel))), place(channel))
        }
        "mute" => (Act::Mic(false), Asks::Nothing, String::new()),
        "deafen" => (Act::Hear(false), Asks::Nothing, String::new()),
        // (Hearing again can open the microphone too.)
        "unmute" | "undeafen" => {
            let on = args.text("action") == "unmute";
            let title = trf("Let {app} turn on your microphone?", &[("app", &ai)]);
            let hears = here.map_or_else(String::new, |(c, _)| place(c));
            let opens = on || !app.self_mute;
            (if on { Act::Mic(true) } else { Act::Hear(true) }, if opens && here.is_some() { Asks::GoesOut(title, hears) } else { Asks::Nothing }, String::new())
        }
        "camera_on" => {
            let (channel, _) = in_call()?;
            (Act::Camera(true), Asks::GoesOut(trf("Let {app} turn on your camera?", &[("app", &ai)]), place(channel)), place(channel))
        }
        "camera_off" => (Act::Camera(false), Asks::Nothing, String::new()),
        "share_screen" => {
            let (channel, _) = in_call()?;
            if !app.can_go_live() && !app.can_change_stream() {
                return Err("Your user can't share a screen now: the call isn't connected yet, or a share is just starting.".into());
            }
            let source = args.some("source").ok_or("Say which screen or window as `source` (get_call with `screens` lists them).")?;
            (Act::Share(source.to_owned()), Asks::GoesOut(trf("Let {app} share your screen in {place}?", &[("app", &ai), ("place", &place(channel))]), String::new()), place(channel))
        }
        "stop_sharing" => (Act::StopSharing, Asks::Nothing, String::new()),
        "watch" => {
            let (user, channel) = somebody_there()?;
            if !store.voice_flags_in(channel, user).streaming {
                return Err(format!("{} doesn't share a screen.", who(user)));
            }
            (Act::Watch(user), calls(format!("{}: {}", tr("Watch Stream"), who(user))), who(user))
        }
        "stop_watching" => (Act::StopWatching(person), Asks::Nothing, person.map(who).unwrap_or_default()),
        "volume" => {
            let user = whom()?;
            (Act::Volume(user, args.whole("percent").ok_or("Say how loud as `percent`.")?), Asks::Nothing, who(user))
        }
        "mute_person" | "unmute_person" => {
            let user = whom()?;
            (Act::Hush(user, args.text("action") == "mute_person"), Asks::Nothing, who(user))
        }
        "play_sound" => {
            let (channel, _) = in_call()?;
            let sound = args.some("sound").ok_or("Say which `sound` (get_call with `sounds` lists them).")?;
            (Act::Sound(sound.to_owned()), calls(tr("Soundboard").to_owned()), place(channel))
        }
        "ring" | "stop_ringing" => {
            let user = whom()?;
            let (channel, label) = app.ring_action(user).ok_or_else(|| format!("{} can't be rung in this call.", who(user)))?;
            if (label == "Ring") != (args.text("action") == "ring") {
                return Err(if label == "Ring" { "It doesn't ring for them." } else { "It rings for them already." }.into());
            }
            (Act::Ring(channel, user), calls(format!("{}: {}", tr(label), who(user))), who(user))
        }
        "set_status" => {
            let channel = given.or(here.map(|(c, _)| c)).ok_or("Say which voice `channel`.")?;
            if !store.channels.get(&channel).is_some_and(|c| c.kind == channel_kind::GUILD_VOICE) {
                return Err("Only a voice channel has a status.".into());
            }
            if !may_here(channel, SET_VOICE_CHANNEL_STATUS) {
                return Err(format!("Your user may not set the status of {}.", place(channel)));
            }
            let shown = if words.is_empty() { "–".to_owned() } else { words.clone() };
            (Act::Status(channel, words.clone()), calls(format!("{} ({}): {shown}", tr("Set Status"), place(channel))), place(channel))
        }
        "raise_hand" | "lower_hand" | "speak_on_stage" | "leave_stage" => {
            let (channel, role) = app.my_stage().ok_or("Your user isn't on a Stage.")?;
            let (act, label) = match args.text("action") {
                "raise_hand" if role == StageRole::Audience => (StageAct::RequestToSpeak(channel, true), "Request to Speak"),
                "lower_hand" if role == StageRole::Requested => (StageAct::RequestToSpeak(channel, false), "Cancel Request"),
                "speak_on_stage" if role == StageRole::Invited || (role != StageRole::Speaker && app.stage_moderator(channel)) => (StageAct::SpeakOnStage(channel), "Speak on Stage"),
                "leave_stage" if role == StageRole::Speaker => (StageAct::LeaveStage(channel), "Leave the Stage"),
                "speak_on_stage" => return Err("Your user has to be invited to speak first: `raise_hand` asks for it.".into()),
                _ => return Err("That doesn't fit where your user stands on the Stage (get_call says it).".into()),
            };
            // (On the Stage their microphone goes out.)
            let asks = match act {
                StageAct::SpeakOnStage(_) => Asks::GoesOut(trf("Let {app} turn on your microphone?", &[("app", &ai)]), format!("{}: {}", tr(label), place(channel))),
                _ => calls(format!("{}: {}", tr(label), place(channel))),
            };
            (Act::Stage(act), asks, place(channel))
        }
        "invite_to_speak" | "move_to_audience" => {
            let (user, channel) = somebody_there()?;
            let invite = args.text("action") == "invite_to_speak";
            let label = if invite { "Invite to Speak" } else { "Move to Audience" };
            let (_, act) = app.stage_user_items(user, channel).into_iter().find(|(name, _)| *name == label).ok_or_else(|| format!("Your user can't do that with {} on this Stage.", who(user)))?;
            (Act::Stage(act), calls(format!("{}: {}", tr(label), who(user))), who(user))
        }
        "start_stage" => {
            let channel = moderated()?;
            if store.stage_instances.contains_key(&channel) {
                return Err("That Stage is on already. `set_topic` changes its topic.".into());
            }
            let topic = topic()?;
            let notify = args.on("notify") && may_here(channel, MENTION_EVERYONE);
            let all = if notify { format!("\n{}", tr("Notify @everyone")) } else { String::new() };
            (Act::StartStage(channel, topic.clone(), notify), calls(format!("{} ({}): {topic}{all}", tr("Start Stage"), place(channel))), place(channel))
        }
        "set_topic" | "end_stage" => {
            let channel = moderated()?;
            if !store.stage_instances.contains_key(&channel) {
                return Err("That Stage isn't on.".into());
            }
            if args.text("action") == "end_stage" {
                (Act::EndStage(channel), calls(format!("{}: {}", tr("End Stage for Everyone"), place(channel))), place(channel))
            } else {
                let topic = topic()?;
                (Act::Topic(channel, topic.clone()), calls(format!("{} ({}): {topic}", tr("Stage Topic"), place(channel))), place(channel))
            }
        }
        other => return Err(format!("There is no action {other}.")),
    };
    Ok(Plan { act, asks, about })
}

/// The sound somebody means, by ID or name.
async fn pick_sound(call: &Call, name: &str) -> Result<Sound, String> {
    let all = sounds(call).await?;
    let name = name.trim();
    let wanted = name.to_lowercase();
    let by_id = name.parse::<u64>().ok().and_then(|id| all.iter().find(|s| s.id == Id(id)));
    let whole = || all.iter().find(|s| s.available && s.name.to_lowercase() == wanted);
    let part = || all.iter().find(|s| s.available && s.name.to_lowercase().contains(&wanted));
    by_id.or_else(whole).or_else(part).cloned().ok_or_else(|| format!("There is no sound called {name}. get_call with `sounds` lists them."))
}

/// The screen or window somebody means, by ID or name.
async fn pick_screen(name: &str) -> Result<voice::ScreenSource, String> {
    let all = all_screens().await?;
    let wanted = name.trim().to_lowercase();
    let by = |fits: &dyn Fn(&voice::ScreenSource) -> bool| all.iter().filter(|s| fits(s)).cloned().collect::<Vec<_>>();
    let mut found = by(&|s| s.id == name.trim() || s.name.to_lowercase() == wanted);
    if found.is_empty() {
        found = by(&|s| s.name.to_lowercase().contains(&wanted));
    }
    match found.len() {
        0 => Err("There is no such screen or window. get_call with `screens` lists them.".into()),
        1 => Ok(found.remove(0)),
        // (Their titles may say more than the AI app was told.)
        n => Err(format!("{n} screens or windows fit that name. Give the ID from get_call with `screens`.")),
    }
}

/// Does it, and says what came of it.
async fn act(call: &Call, act: Act, sound: Option<Sound>, source: Option<voice::ScreenSource>) -> Result<String, String> {
    let refused = |e: String| format!("Discord refused: {e}");
    match act {
        Act::Join(channel) => {
            call.pace(Pace::Call).await?;
            call.shows(Place::Channel(channel), None).await?;
            call.ui(move |app| app.join_voice_inner(channel, true)).await?;
            up(call, channel).await
        }
        Act::Call(channel) => {
            call.pace(Pace::Call).await?;
            call.shows(Place::Channel(channel), None).await?;
            call.ui(move |app| app.start_dm_call(channel, true)).await?;
            up(call, channel).await
        }
        Act::Accept(channel) => {
            call.ui(move |app| app.accept_call(channel)).await?;
            up(call, channel).await
        }
        Act::Decline(channel) => {
            call.ui(move |app| app.decline_call(channel)).await?;
            Ok("Declined the call.".into())
        }
        Act::Leave => {
            call.ui(|app| app.leave_voice()).await?;
            Ok("Left the call.".into())
        }
        Act::Mic(on) => {
            let muted = call
                .ui(move |app| {
                    // (Deafened is muted too; speaking again undeafens, as its button does.)
                    if on == (app.self_mute || app.self_deaf) {
                        app.toggle_self_mute();
                    }
                    app.server_muted_me().0
                })
                .await?;
            Ok(match (on, muted) {
                (true, true) => "Your user's microphone is on, but a moderator muted them in this call.".into(),
                (true, false) => "Your user's microphone is on.".into(),
                _ => "Your user is muted.".into(),
            })
        }
        Act::Hear(on) => {
            call.ui(move |app| {
                if on == app.self_deaf {
                    app.toggle_self_deaf();
                }
            })
            .await?;
            Ok(if on { "Your user hears the call again." } else { "Your user is deafened: they hear nobody and nobody hears them." }.into())
        }
        Act::Camera(false) => {
            call.ui(|app| app.stop_camera()).await?;
            Ok("The camera is off.".into())
        }
        Act::Camera(true) => {
            let looks_first = call
                .tries(|app| {
                    if app.camera.on.is_some() {
                        return Err("The camera is on already.".into());
                    }
                    if app.my_stage().is_some_and(|(_, role)| role != StageRole::Speaker) {
                        return Err("The audience of a Stage has no camera.".into());
                    }
                    app.toggle_camera();
                    Ok(app.camera.confirm)
                })
                .await?;
            if looks_first {
                return Ok("RustCord shows your user the camera's picture first, and they turn it on there.".into());
            }
            let on = call.until(UP_WITHIN, |app| if app.camera.pending { None } else { Some(app.camera.on.is_some()) }).await?;
            match on {
                Some(true) => Ok("The camera is on.".into()),
                Some(false) => Err("The camera couldn't be turned on. RustCord's window says why.".into()),
                None => Ok("The camera is still starting.".into()),
            }
        }
        Act::Share(_) => {
            let source = source.ok_or("There is no such screen.")?;
            let asks_them = source.needs_pick();
            call.ui(move |app| app.share_as_usual(source)).await?;
            if asks_them {
                return Ok("Your user's desktop now asks them which screen or window to share.".into());
            }
            let live = call.until(UP_WITHIN, |app| app.go_live.as_ref().map(|g| g.connected).map_or(Some(false), |up| up.then_some(true))).await?;
            match live {
                Some(true) => Ok("Your user's stream is on.".into()),
                Some(false) => Err("The stream didn't start. RustCord's window says why.".into()),
                None => Ok("The stream is still starting (get_call says when it is on).".into()),
            }
        }
        Act::StopSharing => {
            let was = call
                .ui(|app| {
                    let was = app.go_live.is_some();
                    app.stop_go_live();
                    was
                })
                .await?;
            Ok(if was { "Stopped sharing." } else { "Nothing was shared." }.into())
        }
        Act::Watch(user) => {
            call.ui(move |app| {
                app.watch_stream(user);
                app.open_call_view();
            })
            .await?;
            let on = call.until(UP_WITHIN, move |app| app.watching.iter().find(|w| w.streamer == user).map_or(Some(false), |w| w.connected.then_some(true))).await?;
            match on {
                Some(true) => Ok("RustCord shows the stream now. see_window lets you see it.".into()),
                Some(false) => Err("The stream didn't open. RustCord's window may ask your user about it, or say why.".into()),
                None => Ok("The stream is still opening.".into()),
            }
        }
        Act::StopWatching(user) => {
            call.ui(move |app| match user {
                Some(user) => app.stop_watch(user),
                None => app.stop_watching(),
            })
            .await?;
            Ok("Stopped watching.".into())
        }
        Act::Volume(user, percent) => {
            call.ui(move |app| app.set_user_volume(user, percent as f32, true)).await?;
            Ok(format!("Your user hears them at {percent} % now."))
        }
        Act::Hush(user, hush) => {
            call.ui(move |app| {
                if app.voice_ui.prefs.local_mutes.contains(&user.0) != hush {
                    app.toggle_local_mute(user);
                }
            })
            .await?;
            Ok(if hush { "Your user doesn't hear them any more. Nobody else notices." } else { "Your user hears them again." }.into())
        }
        Act::Sound(_) => {
            let sound = sound.ok_or("There is no such sound.")?;
            call.pace(Pace::Sound).await?;
            let name = text::short(&sound.name, 60);
            call.tries(move |app| app.play_in_call(&sound).map_err(|why| why.to_owned())).await?;
            Ok(format!("Played {name}."))
        }
        Act::Ring(channel, user) => {
            call.pace(Pace::Call).await?;
            call.ui(move |app| app.ring_person(channel, user)).await?;
            Ok("Done.".into())
        }
        Act::Status(channel, status) => {
            call.pace(Pace::Change).await?;
            call.api(Method::PUT, format!("/channels/{channel}/voice-status"), Some(json!({ "status": status }))).await.map_err(refused)?;
            Ok(if status.is_empty() { "Took the status away." } else { "Set the status." }.into())
        }
        Act::Stage(act) => {
            call.pace(Pace::Change).await?;
            call.ui(move |app| app.stage_act(act)).await?;
            Ok("Done. get_call shows who stands where on the Stage.".into())
        }
        Act::StartStage(channel, topic, notify) => {
            call.pace(Pace::Change).await?;
            call.ui(move |app| app.start_stage(channel, &topic, notify)).await?;
            match call.until(UP_WITHIN, move |app| app.store.stage_instances.contains_key(&channel).then_some(())).await? {
                Some(()) => Ok("The Stage is on, and your user is on it.".into()),
                None => Err("The Stage didn't start. RustCord's window says why.".into()),
            }
        }
        Act::Topic(channel, topic) => {
            call.pace(Pace::Change).await?;
            call.ui(move |app| app.edit_stage(channel, &topic)).await?;
            Ok("Changed the topic.".into())
        }
        Act::EndStage(channel) => {
            call.ui(move |app| app.end_stage(channel)).await?;
            Ok("Ended the Stage for everyone.".into())
        }
    }
}

/// Waits for a call that was just joined to be up.
async fn up(call: &Call, channel: Id) -> Result<String, String> {
    let up = call
        .until(UP_WITHIN, move |app| match &app.voice {
            Some(v) if v.channel == channel => v.connected.then_some(true),
            // (Discord is still asked whether they can be called at all.)
            _ if app.call_check.is_some_and(|(c, _)| c == channel) => None,
            _ => Some(false),
        })
        .await?;
    match up {
        Some(true) => call.ui(move |app| format!("Your user is in the call.\n{}", in_call(app))).await,
        Some(false) => Err("RustCord didn't join. Its window may ask your user something first (see_window shows it), or say why.".into()),
        None => Ok("Still connecting (get_call says when it is up).".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every action the tool offers has its branch: none ends in "There is
    /// no action".
    #[test]
    fn every_action_is_known() {
        let Some(Kind::OneOf(actions)) = MANAGE_CALL.fields.iter().find(|f| f.name == "action").map(|f| &f.kind) else { panic!("no actions") };
        let source = include_str!("calls.rs");
        let plan = &source[source.find("fn plan(").unwrap()..source.find("async fn pick_sound").unwrap()];
        for action in *actions {
            assert!(plan.contains(&format!("\"{action}\"")), "{action}");
        }
    }
}
