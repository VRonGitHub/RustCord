//! Shortcuts that work in any app on Linux, on Wayland too. The desktop keeps
//! them: its GlobalShortcuts portal (KDE Plasma, GNOME 48, Hyprland…) asks you
//! which keys they are the first time, remembers them, and says when one goes
//! down or up. (After Project Phoenix's `hotkey.rs`: THIRD_PARTY_NOTICES.md.)

use crate::hotkey::{self, Toggle};
use std::collections::HashMap;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use tokio::time::Instant;
use zbus::export::futures_core::Stream;
use zbus::zvariant::{ObjectPath, OwnedValue, Value};
use zbus::Proxy;

const PORTAL: &str = "org.freedesktop.portal.Desktop";
const PATH: &str = "/org/freedesktop/portal/desktop";
/// RustCord's desktop entry: the portal files the keys under it.
const APP_ID: &str = "rustcord";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shortcut {
    PushToTalk,
    PushToMute,
    PrioritySpeaker,
    SoundboardHold,
    Toggle(Toggle),
}

/// How many keys are held rather than pressed.
const HELD: usize = 4;

/// Each with the name the desktop files its keys under (never to change) and its title.
pub const SHORTCUTS: [(Shortcut, &str, &str); HELD + Toggle::ALL.len()] = {
    let mut all = [(Shortcut::PushToTalk, "push-to-talk", "Push to Talk"); HELD + Toggle::ALL.len()];
    all[1] = (Shortcut::PushToMute, "push-to-mute", "Push to Mute");
    all[2] = (Shortcut::PrioritySpeaker, "priority-speaker", "Priority Speaker");
    all[3] = (Shortcut::SoundboardHold, "soundboard-hold", "Open Soundboard (Hold)");
    let mut i = 0;
    while i < Toggle::ALL.len() {
        let which = Toggle::ALL[i];
        all[HELD + i] = (Shortcut::Toggle(which), which.name(), which.title());
        i += 1;
    }
    all
};

fn by_name(name: &str) -> Option<Shortcut> {
    SHORTCUTS.iter().find(|(_, id, _)| *id == name).map(|(which, _, _)| *which)
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum State {
    #[default]
    Off,
    /// The desktop has been asked, and may be asking you.
    Asking,
    /// The shortcuts that have keys, as the desktop words them ("Ctrl+F9").
    On(Vec<(Shortcut, String)>),
    Failed(String),
}

#[derive(Default)]
struct Link {
    state: State,
    /// While the desktop is listened to: asks it to show its window for changing the keys.
    change: Option<UnboundedSender<()>>,
}

static LINK: Mutex<Link> = Mutex::new(Link { state: State::Off, change: None });
/// The state changed since the app last looked.
static CHANGED: AtomicBool = AtomicBool::new(false);

fn link() -> MutexGuard<'static, Link> {
    LINK.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn state() -> State {
    link().state.clone()
}

/// The keys of `which`, once it has some.
pub fn keys(which: Shortcut) -> Option<String> {
    match &link().state {
        State::On(list) => list.iter().find(|(s, _)| *s == which).map(|(_, keys)| keys.clone()),
        _ => None,
    }
}

pub fn take_changed() -> bool {
    CHANGED.swap(false, Ordering::AcqRel)
}

fn set(state: State) {
    link().state = state;
    CHANGED.store(true, Ordering::Release);
    hotkey::wake_window();
}

/// Hand the shortcuts to the desktop and listen for them; it asks you for the
/// keys of those it doesn't know yet.
pub fn start() {
    let (tx, rx) = unbounded_channel();
    {
        let mut link = link();
        if link.change.is_some() {
            return;
        }
        link.change = Some(tx);
    }
    set(State::Asking);
    let spawned = std::thread::Builder::new().name("rustcord-shortcuts".into()).spawn(move || {
        let end = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| e.to_string()).and_then(|rt| rt.block_on(serve(rx)));
        stop(end.map_or_else(State::Failed, |()| State::Off));
    });
    if let Err(e) = spawned {
        stop(State::Failed(e.to_string()));
    }
}

/// Not listening any more: no key may stay held.
fn stop(state: State) {
    if let State::Failed(e) = &state {
        log::warn!("shortcuts: the desktop doesn't keep them: {e}");
    }
    let_go();
    link().change = None;
    set(state);
}

/// No key is held any more, as far as can be known.
fn let_go() {
    for which in [Shortcut::PushToTalk, Shortcut::PushToMute, Shortcut::PrioritySpeaker, Shortcut::SoundboardHold] {
        key(which, false);
    }
}

/// The desktop's own window for changing the keys.
pub fn change() {
    if let Some(change) = &link().change {
        let _ = change.send(());
    }
}

fn key(which: Shortcut, down: bool) {
    match which {
        Shortcut::PushToTalk => hotkey::talk_key(down),
        Shortcut::PushToMute => voice::set_push_to_mute(down),
        Shortcut::PrioritySpeaker => voice::set_priority_speaker(down),
        Shortcut::SoundboardHold => hotkey::soundboard_key(down),
        Shortcut::Toggle(toggle) if down => {
            hotkey::queue_shortcut(toggle);
            hotkey::wake_window();
        }
        Shortcut::Toggle(_) => {}
    }
}

/// Listens until you say no to the desktop's question. A portal that goes away
/// (it was updated) is handed the shortcuts again.
async fn serve(mut change: UnboundedReceiver<()>) -> Result<(), String> {
    loop {
        let again = listen(&mut change).await;
        // (Nobody says any more when a key that was held goes up.)
        let_go();
        if !again? {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
}

async fn next<S: Stream>(stream: &mut S) -> Option<S::Item>
where
    S: Unpin,
{
    std::future::poll_fn(|cx| Pin::new(&mut *stream).poll_next(cx)).await
}

/// `Ok(false)`: you said no. `Ok(true)`: the portal has gone.
async fn listen(change: &mut UnboundedReceiver<()>) -> Result<bool, String> {
    let bus = zbus::Connection::session().await.map_err(told)?;
    // (Only newer portals; the others go by the process or the session's name.)
    let registry = Proxy::new(&bus, PORTAL, PATH, "org.freedesktop.host.portal.Registry").await.map_err(told)?;
    if let Err(e) = registry.call_method("Register", &(APP_ID, HashMap::<&str, Value>::new())).await {
        log::info!("shortcuts: the portal didn't take RustCord's name: {e}");
    }
    let portal = Proxy::new(&bus, PORTAL, PATH, "org.freedesktop.portal.GlobalShortcuts").await.map_err(told)?;
    // (Listened for first, so that no change is missed; one stream for all, so
    // that a key going down and up again is heard in that order.)
    let mut signals = portal.receive_all_signals().await.map_err(told)?;
    let mut owner = portal.receive_owner_changed().await.map_err(told)?;

    let options = HashMap::from([("handle_token", Value::from("rustcord_session")), ("session_handle_token", Value::from(APP_ID))]);
    let Some(made) = ask(&bus, &portal, "CreateSession", "rustcord_session", &(options,)).await? else { return Ok(false) };
    let session = made.get("session_handle").and_then(|v| <&str>::try_from(v).ok()).and_then(|s| ObjectPath::try_from(s.to_string()).ok()).ok_or("the portal gave no session")?;
    let wanted: Vec<(&str, HashMap<&str, Value>)> = SHORTCUTS.iter().map(|(_, id, title)| (*id, HashMap::from([("description", Value::from(crate::i18n::tr(title)))]))).collect();
    let options = HashMap::from([("handle_token", Value::from("rustcord_bind"))]);
    let Some(bound) = ask(&bus, &portal, "BindShortcuts", "rustcord_bind", &(&session, wanted, "", options)).await? else { return Ok(false) };
    set(State::On(bound.get("shortcuts").map(keys_of).unwrap_or_default()));

    // Push to Talk goes on for its release delay.
    let mut release: Option<Instant> = None;
    loop {
        tokio::select! {
            signal = next(&mut signals) => {
                let Some(m) = signal else { return Ok(true) };
                match m.header().member().map(|name| name.as_str()) {
                    Some("Activated") => if let Some(which) = named(&m) {
                        release = release.filter(|_| which != Shortcut::PushToTalk);
                        key(which, true);
                    },
                    Some("Deactivated") => match named(&m) {
                        Some(Shortcut::PushToTalk) => release = Some(Instant::now() + hotkey::release_delay()),
                        Some(which) => key(which, false),
                        None => {}
                    },
                    Some("ShortcutsChanged") => match m.body().deserialize::<(ObjectPath, Vec<(String, HashMap<String, OwnedValue>)>)>() {
                        Ok((_, list)) => {
                            // (A key taken away while it was held never goes up.)
                            let_go();
                            release = None;
                            set(State::On(worded(list)));
                        }
                        Err(e) => log::warn!("shortcuts: the desktop's change couldn't be read: {e}"),
                    },
                    _ => {}
                }
            }
            () = tokio::time::sleep_until(release.unwrap_or_else(Instant::now)), if release.is_some() => {
                release = None;
                key(Shortcut::PushToTalk, false);
            }
            _ = next(&mut owner) => return Ok(true),
            Some(()) = change.recv() => {
                if let Err(e) = portal.call_method("ConfigureShortcuts", &(&session, "", HashMap::<&str, Value>::new())).await {
                    log::warn!("shortcuts: the desktop has no window for changing them: {e}");
                }
            }
        }
    }
}

fn told(e: zbus::Error) -> String {
    e.to_string()
}

/// The shortcut a signal is about.
fn named(m: &zbus::Message) -> Option<Shortcut> {
    match m.body().deserialize::<(ObjectPath, String, u64, HashMap<String, OwnedValue>)>() {
        Ok((_, name, _, _)) => by_name(&name),
        Err(e) => {
            log::warn!("shortcuts: the desktop's word couldn't be read: {e}");
            None
        }
    }
}

/// One portal request. Its answer is a signal of an object whose path is agreed on
/// beforehand (`token`), listened for before asking. `None`: you said no.
async fn ask<B>(bus: &zbus::Connection, portal: &Proxy<'_>, method: &str, token: &str, body: &B) -> Result<Option<HashMap<String, OwnedValue>>, String>
where
    B: serde::Serialize + zbus::zvariant::DynamicType,
{
    let name = bus.unique_name().ok_or("the bus gave RustCord no name")?.trim_start_matches(':').replace('.', "_");
    let request = Proxy::new(bus, PORTAL, format!("{PATH}/request/{name}/{token}"), "org.freedesktop.portal.Request").await.map_err(told)?;
    let mut answers = request.receive_signal("Response").await.map_err(told)?;
    portal.call_method(method, body).await.map_err(told)?;
    let answer = next(&mut answers).await.ok_or("the portal went away")?;
    let (code, results) = answer.body().deserialize::<(u32, HashMap<String, OwnedValue>)>().map_err(told)?;
    match code {
        0 => Ok(Some(results)),
        1 => Ok(None),
        _ => Err(format!("{method} was refused")),
    }
}

/// The shortcuts in a portal's answer that have keys.
fn keys_of(list: &OwnedValue) -> Vec<(Shortcut, String)> {
    match list.try_clone().ok().and_then(|v| Vec::<(String, HashMap<String, OwnedValue>)>::try_from(v).ok()) {
        Some(list) => worded(list),
        None => {
            log::warn!("shortcuts: the desktop's list couldn't be read");
            Vec::new()
        }
    }
}

fn worded(list: Vec<(String, HashMap<String, OwnedValue>)>) -> Vec<(Shortcut, String)> {
    list.into_iter()
        .filter_map(|(name, about)| {
            let keys = <&str>::try_from(about.get("trigger_description")?).ok()?.trim().to_string();
            Some((by_name(&name)?, keys)).filter(|(_, keys)| !keys.is_empty())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shortcut_without_keys_is_not_set() {
        let about = |keys: &str| HashMap::from([("trigger_description".to_string(), OwnedValue::try_from(Value::from(keys)).unwrap()), ("description".to_string(), OwnedValue::try_from(Value::from("x")).unwrap())]);
        let list = vec![("push-to-talk".to_string(), about("Ctrl+F9")), ("toggle-mute".to_string(), about("")), ("someone-elses".to_string(), about("F1")), ("push-to-mute".to_string(), HashMap::new())];
        assert_eq!(worded(list), [(Shortcut::PushToTalk, "Ctrl+F9".to_string())]);
    }

    /// The portal went away while Push to Talk was held: nobody will say that
    /// the key went up.
    #[test]
    fn a_held_key_is_let_go_when_the_portal_goes() {
        hotkey::set_push_to_talk(Some(hotkey::DESKTOP_KEY));
        hotkey::take_push_to_talk_changes();
        key(Shortcut::PushToTalk, true);
        let_go();
        assert_eq!(hotkey::take_push_to_talk_changes(), [true, false]);
        let_go();
        assert!(hotkey::take_push_to_talk_changes().is_empty(), "let go once");
        hotkey::set_push_to_talk(None);
    }

    #[test]
    fn open_soundboard_hold_is_told_down_and_up() {
        hotkey::take_soundboard_changes();
        key(Shortcut::SoundboardHold, true);
        // (The desktop repeating itself is no second press.)
        key(Shortcut::SoundboardHold, true);
        assert_eq!(hotkey::take_soundboard_changes(), [true]);
        let_go();
        assert_eq!(hotkey::take_soundboard_changes(), [false]);
        let_go();
        assert!(hotkey::take_soundboard_changes().is_empty(), "nothing was held");
    }

    #[test]
    fn every_shortcut_has_a_name_of_its_own() {
        for (which, name, _) in SHORTCUTS {
            assert_eq!(by_name(name), Some(which));
        }
    }
}
