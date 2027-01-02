//! "Join" on a friend's game invite, as Discord's desktop app does it:
//! Discord gives out the party's secret, and the game is told it over the
//! Rich Presence pipe ([`crate::rpc`]) if it asked there to hear of joins. A
//! game that isn't running is started first, through the link it registered
//! for its application (`discord-<id>:`), and told once it has asked.
//!
//! Some games are joined through a link of their own instead: Discord then
//! gives out that link.

use crate::app::RustCord;
use crate::backend::Command;
use crate::i18n::{tr, trf};
use discord::model::Id;
use eframe::egui;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

/// How long a game has to start and to ask for joins.
const PATIENCE: Duration = Duration::from_secs(5 * 60);
/// How long Discord has to give out the secret.
const ANSWER: Duration = Duration::from_secs(60);
/// How long what the system said about a game's link counts.
const REMEMBERED: Duration = Duration::from_secs(30);
/// Links a game may be joined through, besides web pages: its own or its
/// launcher's. (Any other could open any program on the computer.)
const GAMES: [&str; 13] = [
    "steam", "com.epicgames.launcher", "battlenet", "riotclient", "uplay", "origin", "origin2", "link2ea",
    "roblox", "minecraft", "fivem", "vrchat", "osu",
];

/// The party you asked to join.
#[derive(Clone, Debug, PartialEq)]
pub struct Wish {
    pub user: Id,
    /// The friend's session the game runs in.
    pub session: String,
    pub app: Id,
    pub game: String,
    pub channel: Id,
    pub message: Id,
}

/// A join under way.
pub struct Joining {
    pub wish: Wish,
    /// The request for the secret.
    tag: String,
    /// What the game is to be told, once Discord has said it.
    secret: Option<String>,
    since: Instant,
}

/// What Discord's answer means.
#[derive(Debug, PartialEq)]
enum Way {
    Link(String),
    Secret(String),
}

fn way(answer: &Value) -> Option<Way> {
    let text = |key: &str| answer[key].as_str().filter(|s| !s.is_empty()).map(str::to_string);
    text("join_url").map(Way::Link).or_else(|| text("secret").map(Way::Secret))
}

/// Where Discord gives out a party's secret (the 1 is "join").
fn path(w: &Wish) -> String {
    format!("/users/{}/sessions/{}/activities/{}/1?channel_id={}&message_id={}", w.user, discord::http::url_encode(&w.session), w.app, w.channel, w.message)
}

fn is_web(link: &str) -> bool {
    link.split_once("://").is_some_and(|(scheme, _)| scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http"))
}

/// Whether a link is one of [`GAMES`].
fn is_games(link: &str) -> bool {
    link.split_once(':').is_some_and(|(scheme, _)| GAMES.iter().any(|g| scheme.eq_ignore_ascii_case(g)))
}

/// Whether the game can be started, as far as is known: the system is asked
/// on a thread of its own, and the window drawn again once it has answered.
fn can_be_started(ctx: &egui::Context, app: Id) -> bool {
    static KNOWN: Mutex<Option<HashMap<Id, (bool, Instant)>>> = Mutex::new(None);
    fn note(app: Id, starts: bool) -> Option<bool> {
        KNOWN.lock().unwrap_or_else(PoisonError::into_inner).get_or_insert_with(HashMap::new).insert(app, (starts, Instant::now())).map(|(before, _)| before)
    }
    let known = KNOWN.lock().unwrap_or_else(PoisonError::into_inner).as_ref().and_then(|k| k.get(&app).copied());
    let starts = known.is_some_and(|(starts, _)| starts);
    if known.is_none_or(|(_, at)| at.elapsed() > REMEMBERED) {
        note(app, starts);
        let ctx = ctx.clone();
        let asked = std::thread::Builder::new().name("game-link".into()).spawn(move || {
            let now = crate::app_links::starts_game(app);
            if note(app, now) != Some(now) {
                ctx.request_repaint();
            }
        });
        if let Err(e) = asked {
            log::warn!("game: couldn't look for its link: {e}");
        }
    }
    starts
}

impl RustCord {
    /// Whether this computer can bring you into a party of this game: it's
    /// running and listens for joins, or can be started.
    pub(crate) fn can_join_game(&self, app: Id) -> bool {
        self.joinable_games.values().any(|a| *a == app) || can_be_started(&self.ctx, app)
    }

    /// "Join" was clicked. Another party you were joining is given up.
    pub(crate) fn join_game(&mut self, wish: Wish) {
        log::info!("game: asking for the way into a party of application {}", wish.app);
        if let Some(before) = self.joining_game.take() {
            self.api_forget(&before.tag);
        }
        let tag = crate::app::own_tag("game-join");
        self.api(&tag, reqwest::Method::GET, &path(&wish), None);
        self.joining_game = Some(Joining { wish, tag, secret: None, since: Instant::now() });
    }

    /// Called every frame: a join goes on as soon as Discord, or the game,
    /// has said what it waits for.
    pub(crate) fn game_join_tick(&mut self) {
        let Some(joining) = &self.joining_game else { return };
        let app = joining.wish.app;
        let listens = self.joinable_games.values().any(|a| *a == app);
        let waited = joining.since.elapsed();
        if let Some(secret) = &joining.secret {
            if listens {
                let secret = secret.clone();
                self.joining_game = None;
                self.backend.send(Command::JoinGame { app, secret });
            } else if waited >= PATIENCE {
                self.join_failed(None);
            } else {
                self.ctx.request_repaint_after(PATIENCE - waited);
            }
            return;
        }
        let tag = joining.tag.clone();
        match self.api_take(&tag) {
            None if waited >= ANSWER => {
                self.api_forget(&tag);
                self.join_failed(Some("Discord didn't answer"));
            }
            None => self.ctx.request_repaint_after(ANSWER - waited),
            Some(Err(e)) => self.join_failed(Some(&e)),
            Some(Ok(answer)) => match way(&answer) {
                Some(Way::Link(link)) if is_web(&link) => {
                    self.joining_game = None;
                    crate::ui::leaving::open_link(&self.ctx, &link);
                }
                Some(Way::Link(link)) if is_games(&link) => {
                    self.joining_game = None;
                    crate::app_links::start(link);
                }
                Some(Way::Link(link)) => self.join_failed(Some(&format!("its link isn't opened: {}", crate::login_view::short(&link)))),
                Some(Way::Secret(secret)) => {
                    // (Running already, it may just not have asked yet.)
                    if !listens && !self.rpc_activities.values().any(|(id, _)| *id == app.to_string()) {
                        log::info!("game: starting it");
                        crate::app_links::start(format!("discord-{app}://"));
                    }
                    if let Some(joining) = &mut self.joining_game {
                        joining.secret = Some(secret);
                    }
                    self.ctx.request_repaint();
                }
                None => self.join_failed(Some("no secret in the answer")),
            },
        }
    }

    fn join_failed(&mut self, why: Option<&str>) {
        let Some(joining) = self.joining_game.take() else { return };
        log::warn!("game: not joined: {}", why.unwrap_or("it didn't ask for joins in time"));
        let text = match why {
            Some(_) => trf("Couldn't join {game}.", &[("game", &joining.wish.game)]),
            None => tr("The game didn't answer. Start it yourself, then click Join again.").to_string(),
        };
        self.toast(text, true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn asks_for_the_secret_as_discord_does() {
        let wish = Wish { user: Id(5), session: "a/b".into(), app: Id(7), game: "Crab Rave".into(), channel: Id(8), message: Id(9) };
        assert_eq!(path(&wish), "/users/5/sessions/a%2Fb/activities/7/1?channel_id=8&message_id=9");
    }

    #[test]
    fn a_link_goes_before_a_secret() {
        assert_eq!(way(&json!({ "secret": "s", "join_url": null })), Some(Way::Secret("s".into())));
        assert_eq!(way(&json!({ "secret": "s", "join_url": "steam://joinlobby/1" })), Some(Way::Link("steam://joinlobby/1".into())));
        assert_eq!(way(&json!({ "secret": "" })), None);
    }

    #[test]
    fn only_web_pages_and_games_are_opened() {
        assert!(is_web("https://example.com/join") && !is_games("https://example.com/join"));
        for good in ["steam://joinlobby/730/1/2", "ROBLOX://placeId=1", "com.epicgames.launcher://apps/x"] {
            assert!(is_games(good) && !is_web(good), "{good}");
        }
        for bad in ["file:///C:/Windows/System32/calc.exe", "ms-msdt:/id x", "search-ms:query=x", "C:\\x.exe", "javascript:alert(1)", "steam", "", "httpsx://a", "discord-1://"] {
            assert!(!is_games(bad) && !is_web(bad), "{bad}");
        }
    }
}
