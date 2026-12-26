//! Joining a friend's game: "Ask to Join" sends them the request in your DM, "Join" on an
//! invite (or at once, where they let friends in) fetches the party's secret and hands it to
//! the game, which has to be running (`rpc.rs`). RustCord doesn't start games.

use crate::app::RustCord;
use crate::i18n::{tr, trf};
use discord::model::{channel_kind, message_activity, Activity, Id};
use std::time::{Duration, Instant};

const TAG: &str = "game-join";
/// Activity flags: a party others can ask into, or that lets friends or the people of the
/// voice channel in without asking; and one played inside Discord, which is joined there.
const JOIN: u32 = 1 << 1;
const FRIENDS: u32 = 1 << 6;
const VOICE_CHANNEL: u32 = 1 << 7;
const EMBEDDED: u32 = 1 << 8;
/// How long a request waits for its DM; later it would come as a surprise.
const ASK_WAITS: Duration = Duration::from_secs(20);
/// Servers bigger than this never let the voice channel in, as Discord has it.
const SMALL_SERVER: u64 = 100;

/// The party to join: whose, and the invite it's from.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct GameJoin {
    pub user: Id,
    pub session: String,
    pub app: Id,
    pub name: String,
    /// The invite's channel and message.
    pub invite: Option<(Id, Id)>,
}

impl GameJoin {
    pub(super) fn new(user: Id, game: &Activity, invite: Option<(Id, Id)>) -> Option<Self> {
        let session = game.session_id.clone().filter(|s| s.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_:".contains(&b)))?;
        Some(Self { user, session, app: game.application_id?, name: game.name.clone(), invite })
    }

    fn path(&self) -> String {
        let from = self.invite.map(|(channel, message)| format!("?channel_id={channel}&message_id={message}")).unwrap_or_default();
        format!("/users/{}/sessions/{}/activities/{}/1{from}", self.user, self.session, self.app)
    }
}

/// A game with a party that others can ask to join, and that has room.
pub(super) fn open_party(a: &Activity) -> bool {
    let party = a.party.as_ref();
    let full = party.and_then(|p| p.size.as_deref()).is_some_and(|s| matches!(s, [now, most, ..] if *most > 0 && now >= most));
    a.kind == 0 && a.flags & (JOIN | EMBEDDED) == JOIN && !full && party.and_then(|p| p.id.as_deref()).is_some_and(|id| !id.is_empty())
}

impl RustCord {
    /// The game `user` is in that you could join, and whether they let you in without asking.
    pub(super) fn joinable_game(&self, user: Id) -> Option<(&Activity, bool)> {
        if self.store.me_id() == Some(user) {
            return None;
        }
        let game = self.store.presences.get(&user)?.activities.iter().find(|a| open_party(a) && !self.my_activity_in(a))?;
        let friend = self.store.relationships.get(&user).is_some_and(|r| r.kind == 1);
        let open = game.session_id.is_some() && (game.flags & FRIENDS != 0 && friend || game.flags & VOICE_CHANNEL != 0 && self.shares_small_call(user));
        Some((game, open))
    }

    /// Whether `user` is in your call, and it's a DM's or a small private server's.
    fn shares_small_call(&self, user: Id) -> bool {
        let Some(call) = self.voice.as_ref().filter(|v| self.store.voice.get(&v.channel).is_some_and(|people| people.contains(&user))) else { return false };
        let Some(guild) = call.guild else { return true };
        self.store.guilds.get(&guild).is_some_and(|g| {
            let community = g.guild.features.as_deref().unwrap_or_default().iter().any(|f| f == "COMMUNITY");
            !community && g.guild.member_count.is_some_and(|n| n < SMALL_SERVER)
        })
    }

    /// The menus' "Join" or "Ask to Join".
    pub(super) fn join_or_ask(&mut self, user: Id) {
        let Some((game, open)) = self.joinable_game(user).map(|(a, open)| (a.clone(), open)) else {
            return self.toast(tr("This activity has ended"), true);
        };
        if let Some(join) = GameJoin::new(user, &game, None).filter(|_| open) {
            return self.join_game(join);
        }
        self.open_dm_with(user, String::new());
        self.pending_dm_ask = Some((user, Box::new(game), Instant::now()));
    }

    /// The request goes out once the DM's messages are there: sent sooner, it wouldn't show.
    fn ask_tick(&mut self) {
        let Some((user, _, since)) = &self.pending_dm_ask else { return };
        let dm = self.store.channels.values().find(|c| c.kind == channel_kind::DM && c.recipients.first().is_some_and(|u| u.id == *user)).map(|c| c.id);
        let loaded = dm.filter(|id| self.store.messages.get(id).is_some_and(|cm| !cm.loading));
        if loaded.is_none() && since.elapsed() < ASK_WAITS {
            return;
        }
        let Some((_, game, _)) = self.pending_dm_ask.take() else { return };
        match loaded {
            Some(channel) => self.send_activity_invite(channel, message_activity::JOIN_REQUEST, &game),
            None => self.toast(tr("Your request to join wasn't sent: the DM didn't open"), true),
        }
    }

    pub(super) fn join_game(&mut self, join: GameJoin) {
        if self.game_join.is_some() {
            return;
        }
        if !crate::rpc::takes_joins(&join.app.to_string()) {
            return self.toast(trf("Start {game} first, then join: RustCord passes the invite on to the running game.", &[("game", &join.name)]), true);
        }
        self.api(TAG, reqwest::Method::GET, join.path(), None);
        self.game_join = Some(join);
    }

    /// The secret came: the game gets it.
    pub(crate) fn game_join_tick(&mut self) {
        self.ask_tick();
        if self.game_join.is_none() {
            return;
        }
        let Some(answer) = self.api_take(TAG) else { return };
        let Some(join) = self.game_join.take() else { return };
        match answer {
            Ok(v) => match v["secret"].as_str() {
                Some(secret) if crate::rpc::join(&join.app.to_string(), secret) => self.toast_success(trf("Joining {game}", &[("game", &join.name)])),
                Some(_) => self.toast(trf("{game} didn't take the invite", &[("game", &join.name)]), true),
                None => self.toast(tr("This activity has ended"), true),
            },
            Err(e) => self.toast(trf("Couldn't join {game}: {e}", &[("game", &join.name), ("e", &e)]), true),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game(flags: u32, party: serde_json::Value) -> Activity {
        serde_json::from_value(serde_json::json!({ "type": 0, "name": "Crab Rave Racing", "application_id": "14", "session_id": "abc", "flags": flags, "party": party })).unwrap()
    }

    #[test]
    fn only_a_game_with_an_open_party_and_room_can_be_joined() {
        let room = serde_json::json!({ "id": "p", "size": [2, 4] });
        assert!(open_party(&game(JOIN, room.clone())) && open_party(&game(JOIN | FRIENDS, serde_json::json!({ "id": "p" }))));
        assert!(!open_party(&game(1, room.clone())), "it gives no way in");
        assert!(!open_party(&game(JOIN | EMBEDDED, room.clone())), "an Activity is joined in its call");
        assert!(!open_party(&game(JOIN, serde_json::json!({ "id": "p", "size": [4, 4] }))), "full");
        assert!(!open_party(&game(JOIN, serde_json::json!({ "size": [1, 4] }))), "no party");
        let song = Activity { kind: 2, ..game(JOIN, room) };
        assert!(!open_party(&song));
    }

    #[test]
    fn the_secret_is_asked_for_as_discord_asks() {
        let a = game(JOIN, serde_json::json!({ "id": "p" }));
        let join = GameJoin::new(Id(7), &a, None).unwrap();
        assert_eq!(join.path(), "/users/7/sessions/abc/activities/14/1");
        assert_eq!(GameJoin { invite: Some((Id(3), Id(4))), ..join }.path(), "/users/7/sessions/abc/activities/14/1?channel_id=3&message_id=4");
        assert_eq!(GameJoin::new(Id(7), &Activity { session_id: Some("x/../../@me?".into()), ..a.clone() }, None), None, "it goes into an address");
        assert_eq!(GameJoin::new(Id(7), &Activity { session_id: None, ..a }, None), None);
    }
}
