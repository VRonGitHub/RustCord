//! Discord Rich Presence over local IPC: what games use to show "Playing …"
//! with their art, details and elapsed time.
//!
//! RustCord serves Discord's `\\.\pipe\discord-ipc-N` pipe the way the desktop
//! app (and Vesktop's arRPC) does. A game connects, says hello with its
//! application ID, gets READY with your user, and sends SET_ACTIVITY; the
//! activity goes into your presence next to your status and custom status. The
//! first free pipe is used, so with the official app open, games keep talking
//! to it. A game that asked for it (SUBSCRIBE to ACTIVITY_JOIN) is told when
//! you join a friend's party in it ([`crate::game_join`]).
//!
//! Only Rich Presence is served. The rest of the RPC API (OAuth authorize,
//! guild and voice control) answers with an error: it would hand your account
//! to any program on the PC.

use crate::backend::{Emitter, Event};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;

/// Biggest frame RustCord accepts (activities are a few hundred bytes).
const MAX_FRAME: usize = 64 * 1024;

#[derive(Debug, Clone)]
pub enum RpcEvent {
    /// A program set (Some) or cleared (None) its activity.
    Activity { socket: u64, client_id: String, activity: Option<Value> },
    /// It wants to hear of the parties you join, or no longer.
    Joins { socket: u64, client_id: String, on: bool },
    /// It disconnected (its activity goes with it).
    Closed { socket: u64 },
}

/// The user READY reports to games (set once you're logged in).
pub type SharedUser = Arc<Mutex<Value>>;

/// The programs to be told of the parties you join, by connection: for which
/// application, and the way to them.
type Listeners = Arc<Mutex<HashMap<u64, (String, mpsc::Sender<(u32, Value)>)>>>;

/// The pipe as the backend holds it.
#[derive(Default)]
pub struct Pipe {
    user: SharedUser,
    listeners: Listeners,
    server: Option<tokio::task::JoinHandle<()>>,
}

impl Pipe {
    /// Open to programs from now on, as this user; closed again with `Null`.
    pub fn set(&mut self, user: Value, em: &Emitter) {
        if user.is_null() {
            if let Some(server) = self.server.take() {
                server.abort();
            }
            if let Ok(mut l) = self.listeners.lock() {
                l.clear();
            }
        } else if self.server.is_none() {
            let em = em.clone();
            self.server = Some(tokio::spawn(serve(self.user.clone(), self.listeners.clone(), move |e| em.emit(Event::Rpc(e)))));
        }
        if let Ok(mut u) = self.user.lock() {
            *u = user;
        }
    }

    /// Tell the game of application `app` which party you join. False if it
    /// isn't there to hear it.
    pub fn join(&self, app: &str, secret: &str) -> bool {
        tell_of_join(&self.listeners, app, secret)
    }
}

fn tell_of_join(listeners: &Listeners, app: &str, secret: &str) -> bool {
    let Ok(listeners) = listeners.lock() else { return false };
    let join = json!({ "cmd": "DISPATCH", "data": { "secret": secret }, "evt": "ACTIVITY_JOIN", "nonce": Value::Null });
    let mut told = false;
    for (_, to) in listeners.values().filter(|(id, _)| id == app) {
        told |= to.try_send((1, join.clone())).is_ok();
    }
    told
}

#[cfg(windows)]
async fn serve<F>(user: SharedUser, listeners: Listeners, on_event: F)
where
    F: Fn(RpcEvent) + Send + Sync + Clone + 'static,
{
    use tokio::net::windows::named_pipe::ServerOptions;
    let mut chosen = None;
    for n in 0..10 {
        let name = format!(r"\\.\pipe\discord-ipc-{n}");
        if let Ok(server) = ServerOptions::new().first_pipe_instance(true).create(&name) {
            chosen = Some((name, server));
            break;
        }
    }
    let Some((name, mut server)) = chosen else {
        log::warn!("rpc: every discord-ipc pipe is in use; Rich Presence is off");
        return;
    };
    log::info!("rpc: serving Rich Presence on {name}");
    // (Dropped with this task, which hangs up on the games.)
    let mut games = tokio::task::JoinSet::new();
    let mut next = 1u64;
    loop {
        if let Err(e) = server.connect().await {
            log::warn!("rpc: accept failed: {e}");
        } else {
            let id = next;
            next += 1;
            let (user, listeners, on_event) = (user.clone(), listeners.clone(), on_event.clone());
            let conn = server;
            while games.try_join_next().is_some() {}
            games.spawn(async move { handle(conn, id, user, listeners, on_event).await });
        }
        server = match ServerOptions::new().create(&name) {
            Ok(s) => s,
            Err(e) => {
                log::warn!("rpc: couldn't reopen {name}: {e}");
                return;
            }
        };
    }
}

/// Linux and macOS: Discord's `discord-ipc-N` Unix socket, in the runtime folder
/// where games look for it.
#[cfg(unix)]
async fn serve<F>(user: SharedUser, listeners: Listeners, on_event: F)
where
    F: Fn(RpcEvent) + Send + Sync + Clone + 'static,
{
    use tokio::net::UnixListener;
    let dir = ["XDG_RUNTIME_DIR", "TMPDIR", "TMP", "TEMP"]
        .iter()
        .find_map(std::env::var_os)
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| "/tmp".into());
    let mut chosen = None;
    for n in 0..10 {
        let path = dir.join(format!("discord-ipc-{n}"));
        // A socket left behind by a client that quit without cleaning up:
        // nobody answers on it any more, so it can go.
        if path.exists() && std::os::unix::net::UnixStream::connect(&path).is_err() {
            let _ = std::fs::remove_file(&path);
        }
        // Only this user may connect, from the moment the socket is there:
        // without XDG_RUNTIME_DIR it sits in a shared folder. Games run as the
        // same user, so nothing changes for them.
        // SAFETY: the umask only says how private new files are, and is put
        // back at once.
        let before = unsafe { libc::umask(0o077) };
        let bound = UnixListener::bind(&path);
        unsafe { libc::umask(before) };
        if let Ok(listener) = bound {
            chosen = Some((path, listener));
            break;
        }
    }
    let Some((path, listener)) = chosen else {
        log::warn!("rpc: every discord-ipc socket is in use; Rich Presence is off");
        return;
    };
    log::info!("rpc: serving Rich Presence on {}", path.display());
    // (Dropped with this task, which hangs up on the games.)
    let mut games = tokio::task::JoinSet::new();
    let mut next = 1u64;
    loop {
        match listener.accept().await {
            Ok((conn, _)) => {
                let id = next;
                next += 1;
                let (user, listeners, on_event) = (user.clone(), listeners.clone(), on_event.clone());
                while games.try_join_next().is_some() {}
                games.spawn(async move { handle(conn, id, user, listeners, on_event).await });
            }
            Err(e) => {
                log::warn!("rpc: accept failed: {e}");
                tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            }
        }
    }
}

async fn read_frame<S: tokio::io::AsyncRead + Unpin>(s: &mut S) -> std::io::Result<(u32, Value)> {
    use tokio::io::AsyncReadExt;
    let mut head = [0u8; 8];
    s.read_exact(&mut head).await?;
    let op = u32::from_le_bytes([head[0], head[1], head[2], head[3]]);
    let len = u32::from_le_bytes([head[4], head[5], head[6], head[7]]) as usize;
    if len > MAX_FRAME {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "frame too big"));
    }
    let mut body = vec![0u8; len];
    s.read_exact(&mut body).await?;
    Ok((op, serde_json::from_slice(&body).unwrap_or(Value::Null)))
}

async fn write_frame<S: tokio::io::AsyncWrite + Unpin>(s: &mut S, op: u32, payload: &Value) -> std::io::Result<()> {
    use tokio::io::AsyncWriteExt;
    let body = payload.to_string().into_bytes();
    let mut frame = Vec::with_capacity(8 + body.len());
    frame.extend_from_slice(&op.to_le_bytes());
    frame.extend_from_slice(&(body.len() as u32).to_le_bytes());
    frame.extend_from_slice(&body);
    s.write_all(&frame).await?;
    s.flush().await
}

/// One program's connection: handshake, then commands until it goes away.
async fn handle<S, F>(s: S, socket: u64, user: SharedUser, listeners: Listeners, on_event: F)
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
    F: Fn(RpcEvent),
{
    let (from, mut to) = tokio::io::split(s);
    // (Few at a time: a program that doesn't read its answers isn't read either.)
    let (tx, mut rx) = mpsc::channel::<(u32, Value)>(16);
    let answers = async move {
        while let Some((op, body)) = rx.recv().await {
            if write_frame(&mut to, op, &body).await.is_err() {
                break;
            }
        }
    };
    tokio::join!(listen(from, tx, socket, user, listeners, on_event), answers);
}

/// What one program says; the answers go to `tx`.
async fn listen<R, F>(mut from: R, tx: mpsc::Sender<(u32, Value)>, socket: u64, user: SharedUser, listeners: Listeners, on_event: F)
where
    R: tokio::io::AsyncRead + Unpin,
    F: Fn(RpcEvent),
{
    let mut client_id: Option<String> = None;
    while let Ok((op, payload)) = read_frame(&mut from).await {
        let reply = match op {
            // Handshake: {"v": 1, "client_id": "…"}
            0 => {
                let id = payload["client_id"].as_str().filter(|c| !c.is_empty() && c.chars().all(|ch| ch.is_ascii_digit())).map(String::from);
                let Some(id) = id else {
                    let _ = tx.send((2, json!({ "code": 4000, "message": "Invalid Client ID" }))).await;
                    break;
                };
                log::info!("rpc: program connected (application {id})");
                client_id = Some(id);
                let u = user.lock().map(|u| u.clone()).unwrap_or(Value::Null);
                Some((1, ready(u)))
            }
            1 => {
                let Some(cid) = client_id.clone() else { break };
                let cmd = payload["cmd"].as_str().unwrap_or("").to_string();
                let nonce = payload["nonce"].clone();
                if tx.send((1, command(&cmd, &payload, nonce, socket, &cid, &on_event))).await.is_err() {
                    break;
                }
                if payload["evt"] == "ACTIVITY_JOIN" && matches!(cmd.as_str(), "SUBSCRIBE" | "UNSUBSCRIBE") {
                    let on = cmd == "SUBSCRIBE";
                    if let Ok(mut l) = listeners.lock() {
                        if on {
                            l.insert(socket, (cid.clone(), tx.clone()));
                        } else {
                            l.remove(&socket);
                        }
                    }
                    on_event(RpcEvent::Joins { socket, client_id: cid, on });
                }
                None
            }
            2 => break,
            // Ping → pong with the same body.
            3 => Some((4, payload)),
            _ => None,
        };
        if let Some(reply) = reply {
            if tx.send(reply).await.is_err() {
                break;
            }
        }
    }
    if let Ok(mut l) = listeners.lock() {
        l.remove(&socket);
    }
    if client_id.is_some() {
        on_event(RpcEvent::Closed { socket });
    }
}

fn ready(user: Value) -> Value {
    json!({
        "cmd": "DISPATCH",
        "evt": "READY",
        "data": {
            "v": 1,
            "config": { "cdn_host": "cdn.discordapp.com", "api_endpoint": "//discord.com/api", "environment": "production" },
            "user": user,
        },
        "nonce": Value::Null,
    })
}

/// Answer one command (SET_ACTIVITY does the work; SUBSCRIBE is acknowledged).
fn command(cmd: &str, payload: &Value, nonce: Value, socket: u64, client_id: &str, on_event: &impl Fn(RpcEvent)) -> Value {
    match cmd {
        "SET_ACTIVITY" => {
            let activity = payload["args"]["activity"].clone();
            let activity = (activity.is_object()).then_some(activity);
            on_event(RpcEvent::Activity { socket, client_id: client_id.to_string(), activity: activity.clone() });
            let mut data = activity.unwrap_or(Value::Null);
            if data.is_object() {
                data["application_id"] = json!(client_id);
                data["type"] = json!(activity_type(&data));
            }
            json!({ "cmd": "SET_ACTIVITY", "data": data, "evt": Value::Null, "nonce": nonce })
        }
        "SUBSCRIBE" | "UNSUBSCRIBE" => json!({ "cmd": cmd, "data": { "evt": payload["evt"] }, "evt": Value::Null, "nonce": nonce }),
        _ => json!({ "cmd": cmd, "evt": "ERROR", "data": { "code": 1000, "message": "RustCord only supports Rich Presence" }, "nonce": nonce }),
    }
}

/// Where [`open_to`] notes its answer in a game's activity.
const OPEN_TO: &str = "rustcord_open_to";

/// Notes in a game's activity who may join its party unasked, if the game
/// opens it to them (`party.privacy` 1): your friends, and whoever is in a
/// voice channel with you, by your settings for that.
pub fn open_to(activity: &mut Value, friends: bool, voice_channel: bool) {
    if let Some(a) = activity.as_object_mut() {
        a.remove(OPEN_TO);
        if a.get("party").is_some_and(|p| p["privacy"] == 1) {
            a.insert(OPEN_TO.into(), json!(u64::from(friends) << 6 | u64::from(voice_channel) << 7));
        }
    }
}

/// Activity types a game may set: Playing, Listening, Watching, Competing.
fn activity_type(a: &Value) -> u64 {
    match a["type"].as_u64() {
        Some(t @ (0 | 2 | 3 | 5)) => t,
        _ => 0,
    }
}

/// The two asset fields that name a picture (the rest are texts and links).
const IMAGE_KEYS: [&str; 2] = ["large_image", "small_image"];

/// An activity's assets as the gateway takes them: texts and links pass
/// through, image URLs and asset keys become media-proxy paths and asset IDs
/// from `assets`. Pictures that aren't in `assets` are left out, as Discord's
/// client does.
fn gateway_assets(a: &Value, assets: &HashMap<String, String>) -> Option<Value> {
    let src = a["assets"].as_object()?;
    let mut dst = serde_json::Map::new();
    for (k, v) in src {
        if !IMAGE_KEYS.contains(&k.as_str()) {
            // Hover texts, and the links the pictures open.
            if matches!(k.as_str(), "large_text" | "small_text" | "large_url" | "small_url") && v.is_string() {
                dst.insert(k.clone(), v.clone());
            }
            continue;
        }
        let Some(key) = v.as_str().filter(|s| !s.is_empty()) else { continue };
        // Already what the gateway takes: an asset ID or a media-proxy path.
        let ready = key.starts_with("mp:") || key.chars().all(|c| c.is_ascii_digit());
        match (ready, assets.get(key)) {
            (true, _) => drop(dst.insert(k.clone(), json!(key))),
            (false, Some(resolved)) => drop(dst.insert(k.clone(), json!(resolved))),
            (false, None) => {}
        }
    }
    if dst.is_empty() { None } else { Some(Value::Object(dst)) }
}

/// Turn an RPC activity into a gateway one: the application's name and ID,
/// timestamps in milliseconds, buttons as labels + `metadata.button_urls`,
/// and its pictures the way the gateway wants them. A game names a picture
/// by the *key* it was uploaded under ("map_forest") or by an image URL;
/// presences carry the asset's ID or an `mp:` external-asset path. `assets`
/// maps both: key → ID (this application's) and URL → `mp:…`. A picture
/// that is in neither is left out, as Discord's client does.
///
/// What others may do is in its `flags`: join you (the game gave a secret for
/// that), and who may do so unasked when the party is open ([`open_to`]).
pub fn to_gateway(client_id: &str, name: &str, a: &Value, assets: &HashMap<String, String>) -> Value {
    let mut out = json!({ "application_id": client_id, "name": name, "type": activity_type(a) });
    for k in ["details", "state", "party", "details_url", "state_url", "status_display_type"] {
        if !a[k].is_null() {
            out[k] = a[k].clone();
        }
    }
    if let Some(party) = out["party"].as_object_mut() {
        party.remove("privacy");
    }
    // (Discord refuses secrets beside buttons.)
    let secrets = a["secrets"].is_object() && !a["buttons"].as_array().is_some_and(|b| !b.is_empty());
    if secrets {
        out["secrets"] = a["secrets"].clone();
    }
    let mut flags = a[OPEN_TO].as_u64().unwrap_or(0);
    if a["instance"].as_bool() == Some(true) {
        flags |= 1;
    }
    if secrets && a["secrets"]["join"].as_str().is_some_and(|s| !s.is_empty()) {
        flags |= 2;
    }
    if flags > 0 {
        out["flags"] = json!(flags);
    }
    let ms = |v: &Value| {
        v.as_f64().map(|t| {
            // Seconds (as most games send) or milliseconds.
            let t = if t < 1e12 { t * 1000.0 } else { t };
            json!(t.round() as i64)
        })
    };
    let mut ts = serde_json::Map::new();
    for k in ["start", "end"] {
        if let Some(v) = ms(&a["timestamps"][k]) {
            ts.insert(k.into(), v);
        }
    }
    if !ts.is_empty() {
        out["timestamps"] = Value::Object(ts);
    }
    if let Some(assets) = gateway_assets(a, assets) {
        out["assets"] = assets;
    }
    if let Some(buttons) = a["buttons"].as_array() {
        // A button is nothing without both its label and its URL: a partial one is
        // left out rather than paired with another's half.
        let (labels, urls): (Vec<&str>, Vec<&str>) = buttons
            .iter()
            .filter_map(|b| Some((b["label"].as_str()?, b["url"].as_str()?)))
            .take(2)
            .unzip();
        if !labels.is_empty() {
            out["buttons"] = json!(labels);
            out["metadata"] = json!({ "button_urls": urls });
        }
    }
    out
}

/// Turn a CustomRPC activity (Vencord's local Activity shape) into a gateway
/// one. Unlike a game's RPC activity, it keeps the configured application
/// name, streaming URL, flags, clickable text links and already-millisecond
/// timestamps. Its buttons are labels with `metadata.button_urls`, and its
/// pictures resolve through `assets` like a game's.
pub fn custom_to_gateway(a: &Value, assets: &HashMap<String, String>) -> Value {
    let kind = a["type"].as_u64().filter(|t| matches!(t, 0 | 1 | 2 | 3 | 5)).unwrap_or(0);
    let mut out = serde_json::Map::new();
    out.insert("application_id".into(), json!(a["application_id"].as_str().unwrap_or("0")));
    out.insert("name".into(), json!(a["name"].as_str().unwrap_or("")));
    out.insert("type".into(), json!(kind));
    for k in ["details", "state", "details_url", "state_url", "url"] {
        if let Some(v) = a[k].as_str().filter(|s| !s.is_empty()) {
            out.insert(k.into(), json!(v));
        }
    }
    if let Some(flags) = a["flags"].as_u64() {
        out.insert("flags".into(), json!(flags));
    }
    if let Some(ts) = a["timestamps"].as_object() {
        let mut copy = serde_json::Map::new();
        for k in ["start", "end"] {
            if let Some(v) = ts.get(k).and_then(Value::as_u64) {
                copy.insert(k.into(), json!(v));
            }
        }
        if !copy.is_empty() {
            out.insert("timestamps".into(), Value::Object(copy));
        }
    }
    if let Some(assets) = gateway_assets(a, assets) {
        out.insert("assets".into(), assets);
    }
    if let Some(party) = a["party"].as_object().filter(|p| !p.is_empty()) {
        out.insert("party".into(), Value::Object(party.clone()));
    }
    let labels: Vec<Value> = a["buttons"].as_array().into_iter().flatten().filter_map(Value::as_str).take(2).map(|s| json!(s)).collect();
    let urls: Vec<Value> = a["metadata"]["button_urls"].as_array().into_iter().flatten().filter_map(Value::as_str).take(2).map(|s| json!(s)).collect();
    if !labels.is_empty() && labels.len() == urls.len() {
        out.insert("buttons".into(), Value::Array(labels));
        out.insert("metadata".into(), json!({ "button_urls": urls }));
    }
    Value::Object(out)
}

/// Image URLs an activity uses (they need converting to external assets).
pub fn image_urls(a: &Value) -> Vec<String> {
    IMAGE_KEYS.iter().filter_map(|k| a["assets"][k].as_str()).filter(|s| s.starts_with("http")).map(String::from).collect()
}

/// Does the activity name a picture by its key (to look up among the
/// application's uploaded assets)?
pub fn names_asset_keys(a: &Value) -> bool {
    IMAGE_KEYS
        .iter()
        .filter_map(|k| a["assets"][k].as_str())
        .any(|s| !s.is_empty() && !s.starts_with("http") && !s.starts_with("mp:") && !s.chars().all(|c| c.is_ascii_digit()))
}

/// An application's uploaded pictures (`GET /oauth2/applications/{id}/assets`)
/// as key → asset ID.
pub fn asset_ids(list: &Value) -> HashMap<String, String> {
    list.as_array().into_iter().flatten().filter_map(|a| Some((a["name"].as_str()?.to_string(), a["id"].as_str()?.to_string()))).collect()
}

/// "Listening to Spotify", as Discord's own client builds it from Spotify's "currently
/// playing" object: the track, its artists, the album art, when it started and ends.
/// `None` when nothing is playing (or it isn't a track: podcasts aren't shown).
pub fn spotify_activity(playing: &Value, user: u64, now_ms: u64) -> Option<Value> {
    if playing["is_playing"].as_bool() != Some(true) || playing["currently_playing_type"].as_str().is_some_and(|t| t != "track") {
        return None;
    }
    let item = &playing["item"];
    let id = item["id"].as_str()?;
    let name = item["name"].as_str()?;
    let duration = item["duration_ms"].as_u64()?;
    let start = now_ms.saturating_sub(playing["progress_ms"].as_u64().unwrap_or(0));
    let artists: Vec<&str> = item["artists"].as_array().into_iter().flatten().filter_map(|a| a["name"].as_str()).collect();
    let artist_ids: Vec<&str> = item["artists"].as_array().into_iter().flatten().filter_map(|a| a["id"].as_str()).collect();
    let mut assets = json!({});
    if let Some(album) = item["album"]["name"].as_str() {
        assets["large_text"] = json!(album);
    }
    // Album art: Discord names it by Spotify's image id.
    if let Some(art) = item["album"]["images"][0]["url"].as_str().and_then(|u| u.rsplit('/').next()).filter(|a| !a.is_empty()) {
        assets["large_image"] = json!(format!("spotify:{art}"));
    }
    let mut activity = json!({
        "type": 2,
        "name": "Spotify",
        "details": name,
        "assets": assets,
        "timestamps": { "start": start, "end": start + duration },
        "party": { "id": format!("spotify:{user}") },
        "sync_id": id,
        // Sync + Play: the "Listen Along" and "Play on Spotify" buttons.
        "flags": 48,
        "metadata": { "context_uri": playing["context"]["uri"], "album_id": item["album"]["id"], "artist_ids": artist_ids },
    });
    if !artists.is_empty() {
        activity["state"] = json!(artists.join("; "));
    }
    Some(activity)
}

/// Is `b` the same listening as `a` (same track, started within three seconds)? Polls
/// jitter by a second or so; a seek or a new track is a change.
pub fn spotify_same(a: Option<&Value>, b: Option<&Value>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => {
            a["sync_id"] == b["sync_id"]
                && a["timestamps"]["start"].as_u64().zip(b["timestamps"]["start"].as_u64()).is_some_and(|(x, y)| x.abs_diff(y) < 3000)
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Any program on this PC can send a frame: what it packs into one only
    /// costs as much as the frame is big. (serde_json 1.0.154 went one call
    /// deeper for each of these layers, past the end of the stack: it took its
    /// own name for a raw value from others, too.)
    #[test]
    fn layers_in_a_frame_do_no_harm() {
        const NAME: &str = "$serde_json::private::RawValue";
        let mut frame = String::from("null");
        for _ in 0..68 {
            let inside = format!("{}{frame}{}", "[".repeat(120), "]".repeat(120)).replace('\\', "\\u005c").replace('"', "\\u0022");
            let layer = format!("{{\"{NAME}\":\"{inside}\"}}");
            if layer.len() > MAX_FRAME {
                break;
            }
            frame = layer;
        }
        assert!(frame.len() > MAX_FRAME / 2);
        let read = std::thread::Builder::new().stack_size(2 << 20).spawn(move || serde_json::from_str::<Value>(&frame).is_ok());
        assert!(read.unwrap().join().is_ok());
    }

    #[test]
    fn spotify_tracks_become_listening_activities() {
        let playing = json!({
            "is_playing": true, "currently_playing_type": "track", "progress_ms": 30_000,
            "context": { "uri": "spotify:playlist:abc" },
            "item": {
                "id": "track1", "name": "Song", "duration_ms": 200_000,
                "artists": [{ "name": "One", "id": "a1" }, { "name": "Two", "id": "a2" }],
                "album": { "id": "al1", "name": "Album", "images": [{ "url": "https://i.scdn.co/image/ab67616d0000b273deadbeef" }] }
            }
        });
        let a = spotify_activity(&playing, 42, 1_000_000).unwrap();
        assert_eq!(a["type"], 2);
        assert_eq!(a["name"], "Spotify");
        assert_eq!(a["details"], "Song");
        assert_eq!(a["state"], "One; Two");
        assert_eq!(a["assets"]["large_image"], "spotify:ab67616d0000b273deadbeef");
        assert_eq!(a["assets"]["large_text"], "Album");
        assert_eq!(a["timestamps"]["start"], 970_000);
        assert_eq!(a["timestamps"]["end"], 1_170_000);
        assert_eq!(a["party"]["id"], "spotify:42");
        assert_eq!(a["sync_id"], "track1");
        // Paused, or a podcast: nothing to show.
        let mut paused = playing.clone();
        paused["is_playing"] = json!(false);
        assert!(spotify_activity(&paused, 42, 1_000_000).is_none());
        let mut episode = playing.clone();
        episode["currently_playing_type"] = json!("episode");
        assert!(spotify_activity(&episode, 42, 1_000_000).is_none());
        // A second look a moment later is the same listening; a seek or a new track is not.
        let later = spotify_activity(&playing, 42, 1_001_200).unwrap();
        assert!(spotify_same(Some(&a), Some(&later)));
        let sought = spotify_activity(&playing, 42, 1_060_000).unwrap();
        assert!(!spotify_same(Some(&a), Some(&sought)));
        assert!(!spotify_same(Some(&a), None));
        assert!(spotify_same(None, None));
    }

    #[test]
    fn activities_convert_like_discords_client() {
        let a = json!({
            "details": "Ranked", "state": "In queue", "type": 7,
            "timestamps": { "start": 1_700_000_000u64 },
            "assets": { "large_image": "map_icon", "small_image": "https://example.com/a.png", "large_text": "Map", "large_url": "https://example.com/map" },
            "buttons": [{ "label": "Watch", "url": "https://example.com/w" }],
            "instance": true,
        });
        assert!(names_asset_keys(&a));
        let mut assets = asset_ids(&json!([{ "id": "555", "type": 1, "name": "map_icon" }, { "id": "556", "type": 1, "name": "other" }]));
        assets.insert("https://example.com/a.png".to_string(), "mp:external/abc".to_string());
        let g = to_gateway("123", "Some Game", &a, &assets);
        assert_eq!(g["name"], "Some Game");
        assert_eq!(g["application_id"], "123");
        assert_eq!(g["type"], 0, "unknown types fall back to Playing");
        assert_eq!(g["timestamps"]["start"], 1_700_000_000_000i64);
        // The key becomes the asset's ID; the link stays a link.
        assert_eq!(g["assets"]["large_image"], "555");
        assert_eq!(g["assets"]["large_text"], "Map");
        assert_eq!(g["assets"]["large_url"], "https://example.com/map");
        // A key the application never uploaded is left out; IDs pass through.
        let bare = to_gateway("123", "Some Game", &json!({ "assets": { "large_image": "nope", "small_image": "987654321" } }), &assets);
        assert!(bare["assets"]["large_image"].is_null());
        assert_eq!(bare["assets"]["small_image"], "987654321");
        assert_eq!(g["assets"]["small_image"], "mp:external/abc");
        assert_eq!(g["buttons"], json!(["Watch"]));
        assert_eq!(g["metadata"]["button_urls"], json!(["https://example.com/w"]));
        assert_eq!(g["flags"], 1);
        assert_eq!(image_urls(&a), vec!["https://example.com/a.png".to_string()]);
    }

    #[test]
    fn rpc_buttons_need_both_a_label_and_a_url() {
        let assets = HashMap::new();
        // A label without a URL and a URL without a label don't make a button between them.
        let split = json!({ "buttons": [{ "label": "One" }, { "url": "https://example.com/two" }] });
        let g = to_gateway("123", "Some Game", &split, &assets);
        assert!(g["buttons"].is_null());
        assert!(g["metadata"]["button_urls"].is_null());

        // An incomplete button is skipped; the complete ones keep their own label and URL, up to two.
        let mixed = json!({ "buttons": [
            { "label": "One", "url": "https://example.com/1" },
            { "label": "Two" },
            { "label": "Three", "url": "https://example.com/3" },
            { "label": "Four", "url": "https://example.com/4" },
        ] });
        let g = to_gateway("123", "Some Game", &mixed, &assets);
        assert_eq!(g["buttons"], json!(["One", "Three"]));
        assert_eq!(g["metadata"]["button_urls"], json!(["https://example.com/1", "https://example.com/3"]));
    }

    #[test]
    fn custom_rpc_activity_keeps_its_links_buttons_and_resolves_pictures() {
        let a = json!({
            "application_id": "123",
            "name": "My App",
            "type": 1,
            "flags": 1,
            "details": "Line 1",
            "details_url": "https://example.com/one",
            "state": "Line 2",
            "state_url": "https://example.com/two",
            "url": "https://twitch.tv/channel",
            "timestamps": { "start": 1_700_000_000_000u64, "end": 1_700_003_600_000u64 },
            "assets": {
                "large_image": "big_asset",
                "large_text": "Large",
                "large_url": "https://example.com/big",
                "small_image": "https://i.imgur.com/abc.png",
                "small_text": "Small",
            },
            "buttons": ["One", "Two"],
            "metadata": { "button_urls": ["https://example.com/1", "https://example.com/2"] },
            "party": { "size": [2, 5] },
        });
        let mut assets = HashMap::new();
        assets.insert("big_asset".into(), "555".into());
        assets.insert("https://i.imgur.com/abc.png".into(), "mp:external/abc".into());
        let g = custom_to_gateway(&a, &assets);
        assert_eq!(g["application_id"], "123");
        assert_eq!(g["name"], "My App");
        assert_eq!(g["type"], 1);
        assert_eq!(g["flags"], 1);
        assert_eq!(g["details"], "Line 1");
        assert_eq!(g["details_url"], "https://example.com/one");
        assert_eq!(g["state"], "Line 2");
        assert_eq!(g["state_url"], "https://example.com/two");
        assert_eq!(g["url"], "https://twitch.tv/channel");
        assert_eq!(g["timestamps"], json!({ "start": 1_700_000_000_000u64, "end": 1_700_003_600_000u64 }));
        assert_eq!(g["assets"]["large_image"], "555");
        assert_eq!(g["assets"]["large_text"], "Large");
        assert_eq!(g["assets"]["large_url"], "https://example.com/big");
        assert_eq!(g["assets"]["small_image"], "mp:external/abc");
        assert_eq!(g["buttons"], json!(["One", "Two"]));
        assert_eq!(g["metadata"]["button_urls"], json!(["https://example.com/1", "https://example.com/2"]));
        assert_eq!(g["party"], json!({ "size": [2, 5] }));
        // A picture that didn't resolve is left out; mismatched buttons are dropped.
        let bare = json!({
            "application_id": "123",
            "name": "App",
            "assets": { "large_image": "missing" },
            "buttons": ["One", "Two"],
            "metadata": { "button_urls": ["https://example.com/1"] },
        });
        let g = custom_to_gateway(&bare, &assets);
        assert!(g["assets"].is_null());
        assert!(g["buttons"].is_null());
        assert_eq!(g["application_id"], "123");
        assert_eq!(g["name"], "App");
    }

    #[tokio::test]
    async fn handshake_then_set_activity_round_trip() {
        let (mut client, server) = tokio::io::duplex(4096);
        let user: SharedUser = Arc::new(Mutex::new(json!({ "id": "1", "username": "me" })));
        let seen = Arc::new(Mutex::new(Vec::new()));
        let s2 = seen.clone();
        let task = tokio::spawn(handle(server, 7, user, Default::default(), move |e| s2.lock().unwrap().push(e)));
        write_frame(&mut client, 0, &json!({ "v": 1, "client_id": "42" })).await.unwrap();
        let (op, ready) = read_frame(&mut client).await.unwrap();
        assert_eq!(op, 1);
        assert_eq!(ready["evt"], "READY");
        assert_eq!(ready["data"]["user"]["username"], "me");
        write_frame(&mut client, 1, &json!({ "cmd": "SET_ACTIVITY", "args": { "pid": 1, "activity": { "state": "hi" } }, "nonce": "n1" })).await.unwrap();
        let (_, reply) = read_frame(&mut client).await.unwrap();
        assert_eq!(reply["nonce"], "n1");
        assert_eq!(reply["data"]["application_id"], "42");
        write_frame(&mut client, 1, &json!({ "cmd": "AUTHORIZE", "args": {}, "nonce": "n2" })).await.unwrap();
        let (_, err) = read_frame(&mut client).await.unwrap();
        assert_eq!(err["evt"], "ERROR");
        drop(client);
        task.await.unwrap();
        let seen = seen.lock().unwrap();
        assert!(matches!(&seen[0], RpcEvent::Activity { socket: 7, client_id, activity: Some(_) } if client_id == "42"));
        assert!(matches!(seen.last(), Some(RpcEvent::Closed { socket: 7 })));
    }

    #[tokio::test]
    async fn a_game_that_asked_is_told_of_the_party_you_join() {
        let (mut client, server) = tokio::io::duplex(4096);
        let listeners: Listeners = Default::default();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let s2 = seen.clone();
        let task = tokio::spawn(handle(server, 7, Default::default(), listeners.clone(), move |e| s2.lock().unwrap().push(e)));
        write_frame(&mut client, 0, &json!({ "v": 1, "client_id": "42" })).await.unwrap();
        read_frame(&mut client).await.unwrap();
        assert!(!tell_of_join(&listeners, "42", "party"), "it hasn't asked yet");
        write_frame(&mut client, 1, &json!({ "cmd": "SUBSCRIBE", "evt": "ACTIVITY_JOIN", "nonce": "n1" })).await.unwrap();
        let (_, reply) = read_frame(&mut client).await.unwrap();
        assert_eq!((&reply["nonce"], &reply["data"]["evt"]), (&json!("n1"), &json!("ACTIVITY_JOIN")));
        // (Noted right after the answer: the next one comes after that.)
        write_frame(&mut client, 3, &json!({ "ping": 1 })).await.unwrap();
        assert_eq!(read_frame(&mut client).await.unwrap().0, 4);
        assert!(!tell_of_join(&listeners, "43", "party"), "another game's party");
        assert!(tell_of_join(&listeners, "42", "party"));
        let (op, join) = read_frame(&mut client).await.unwrap();
        assert_eq!(op, 1);
        assert_eq!(join, json!({ "cmd": "DISPATCH", "data": { "secret": "party" }, "evt": "ACTIVITY_JOIN", "nonce": null }));
        drop(client);
        task.await.unwrap();
        assert!(!tell_of_join(&listeners, "42", "party"), "it's gone");
        let seen = seen.lock().unwrap();
        assert!(matches!(&seen[0], RpcEvent::Joins { socket: 7, client_id, on: true } if client_id == "42"));
        assert!(matches!(seen.last(), Some(RpcEvent::Closed { socket: 7 })));
    }

    #[test]
    fn a_game_with_a_secret_can_be_joined() {
        let none = HashMap::new();
        let mut a = json!({ "instance": true, "party": { "id": "p", "size": [1, 4], "privacy": 1 }, "secrets": { "join": "s" } });
        let g = to_gateway("123", "Some Game", &a, &none);
        assert_eq!(g["flags"], 1 | 2);
        assert_eq!(g["party"], json!({ "id": "p", "size": [1, 4] }));
        assert_eq!(g["secrets"]["join"], "s");
        assert!(g["instance"].is_null());
        // An open party: who may come unasked is up to your settings.
        open_to(&mut a, true, false);
        assert_eq!(to_gateway("123", "Some Game", &a, &none)["flags"], 1 | 2 | 64);
        open_to(&mut a, true, true);
        assert_eq!(to_gateway("123", "Some Game", &a, &none)["flags"], 1 | 2 | 64 | 128);
        a["party"]["privacy"] = json!(0);
        open_to(&mut a, true, true);
        assert_eq!(to_gateway("123", "Some Game", &a, &none)["flags"], 1 | 2);
        // Discord refuses secrets beside buttons, and a party without one can't be joined.
        a["buttons"] = json!([{ "label": "Watch", "url": "https://example.com/w" }]);
        let g = to_gateway("123", "Some Game", &a, &none);
        assert_eq!((&g["flags"], &g["secrets"]), (&json!(1), &Value::Null));
        assert!(to_gateway("123", "Some Game", &json!({ "party": { "id": "p" } }), &none)["flags"].is_null());
    }
}
