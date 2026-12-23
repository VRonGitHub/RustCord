//! Port of Skamt's BetterDiscord SpotifyEnhance (v1.1.20): a better
//! Spotify-in-Discord experience. RustCord has no web/React to patch, so the
//! parts that rest on Discord's web bundle (the channel-attach "+" menu, the
//! own-activity controls on a profile card, the compact player, banner
//! backgrounds — and Listen Along for free accounts, which faked
//! `socket.isPremium`) don't carry over; RustCord already has the rest
//! natively: the [`super::spotify_controls::SpotifyControls`] player above
//! the account panel (all the Play/Pause/Next/Previous/Shuffle/Repeat/Volume
//! controls), Listen Along on profile cards and activity invites, Spotify
//! link cards with their banner colours, and embed players for Spotify
//! links. What this plugin adds, at the points Rencord exposes:
//!
//! * a green Spotify icon beside the name of a message whose author is
//!   listening to Spotify (`activityIndicator`);
//! * "Play on Spotify" / "Add to Spotify queue" on a message containing a
//!   Spotify link, to the user's own Spotify through Discord's Spotify
//!   connection, like the player panel does;
//! * "Copy clean Spotify link" — the share link with its tracking query
//!   (`?si=…`) removed, which is also what the original shares.
//!
//! Settings mirror the original's (its `spotifyEmbed` choice isn't offered:
//! RustCord always draws Spotify links as Spotify's player).

use crate::{ActionOutcome, Category, Cx, MessageAction, Plugin, PluginMeta, SettingDef};
use discord::model::Message;
use url::Url;

pub const ID: &str = "SpotifyEnhance";

pub struct SpotifyEnhance;

impl Plugin for SpotifyEnhance {
    fn meta(&self) -> PluginMeta {
        PluginMeta {
            id: ID,
            name: "SpotifyEnhance",
            description: "A better Spotify-in-Discord experience (port of Skamt's BetterDiscord plugin): a Spotify \
                          icon beside the name of anyone listening to Spotify, and Play / Add to queue / Copy clean \
                          link on messages with Spotify links. Playing still happens in Spotify and needs Spotify \
                          connected to your Discord account and Spotify Premium; the full player is the separate \
                          SpotifyControls plugin.",
            authors: &["RustCord", "Skamt", "xtra15"],
            vencord_equivalent: Some("SpotifyEnhance"),
            default_enabled: false,
            category: Category::Media,
        }
    }

    fn settings(&self) -> Vec<SettingDef> {
        vec![
            SettingDef::bool(
                "activityIndicator",
                "Spotify activity indicator",
                "Show a Spotify icon beside the name of a message's author while they are listening to Spotify.",
                true,
            ),
            SettingDef::bool(
                "playLink",
                "Play on Spotify",
                "Menu entry on a message with a Spotify link: play it on your Spotify.",
                true,
            ),
            SettingDef::bool(
                "queueLink",
                "Add to Spotify queue",
                "Menu entry on a message with a Spotify link: add it to your Spotify queue.",
                true,
            ),
            SettingDef::bool(
                "copyLink",
                "Copy clean Spotify link",
                "Menu entry on a message with a Spotify link: copy the link without its tracking query (?si=…).",
                true,
            ),
        ]
    }

    fn message_actions(&self, cx: &Cx, msg: &Message) -> Vec<MessageAction> {
        let mut actions = Vec::new();
        if let Some((kind, id)) = first_spotify(msg) {
            for (on, allowed) in [
                (("playLink", "Play on Spotify"), playable(&kind)),
                (("queueLink", "Add to Spotify queue"), queuable(&kind)),
            ] {
                if allowed && cx.settings.bool(on.0) {
                    actions.push(MessageAction {
                        id: on.0,
                        label: format!("{}: {kind} {id}", on.1),
                        danger: false,
                        hover_bar: None,
                    });
                }
            }
            if cx.settings.bool("copyLink") {
                actions.push(MessageAction {
                    id: "copyLink",
                    label: "Copy clean Spotify link".into(),
                    danger: false,
                    hover_bar: None,
                });
            }
        }
        actions
    }

    fn run_message_action(&mut self, cx: &Cx, action: &str, msg: &mut Message) -> ActionOutcome {
        let Some((kind, id)) = first_spotify(msg) else {
            return ActionOutcome::Nothing;
        };
        let link = format!("https://open.spotify.com/{kind}/{id}");
        match action {
            // The client turns these into Spotify Web API calls (the same
            // connection the player panel uses); see `app.rs`.
            "playLink" if cx.settings.bool("playLink") && playable(&kind) => {
                ActionOutcome::SpotifyPlay { kind, id }
            }
            "queueLink" if cx.settings.bool("queueLink") && queuable(&kind) => {
                ActionOutcome::SpotifyQueue { kind, id }
            }
            "copyLink" if cx.settings.bool("copyLink") => ActionOutcome::CopyText(link),
            _ => ActionOutcome::Nothing,
        }
    }
}

/// Kinds Spotify's Play endpoint accepts: tracks and episodes as `uris`, the
/// rest as `context_uri`.
fn playable(kind: &str) -> bool {
    matches!(kind, "track" | "episode" | "album" | "playlist" | "artist")
}

/// Kinds Spotify's Queue endpoint accepts (tracks and episodes only).
fn queuable(kind: &str) -> bool {
    matches!(kind, "track" | "episode")
}

/// The first Spotify link in a message: its own embeds first (a link Discord
/// answered with Spotify's embed), then the links in its text, plain, in
/// `<>` or as a masked `[label](url)` link. `(kind, id)` as in
/// `open.spotify.com/track/…`, behind a language (`/intl-de/…`) too.
pub fn first_spotify(msg: &Message) -> Option<(String, String)> {
    for e in &msg.embeds {
        if e.provider.as_ref().is_some_and(|p| p.name == "Spotify") {
            if let Some(url) = e.url.as_deref().filter(|u| is_spotify(u)) {
                if let Some(m) = media(url) {
                    return Some(m);
                }
            }
        }
    }
    for (at, _) in msg.content.match_indices("http") {
        let rest = &msg.content[at..];
        let end = rest
            .find(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '(' | ')' | '[' | ']' | '"' | '\''))
            .unwrap_or(rest.len());
        let link = rest[..end].trim_end_matches(['.', ',', ';', '!', '?']);
        if is_spotify(link) {
            if let Some(m) = media(link) {
                return Some(m);
            }
        }
    }
    None
}

fn is_spotify(link: &str) -> bool {
    Url::parse(link).is_ok_and(|u| {
        matches!(u.scheme(), "http" | "https")
            && u.host_str() == Some("open.spotify.com")
            && u.username().is_empty()
            && u.password().is_none()
    })
}

/// `(kind, id)` of a Spotify page address; the id must be one of Spotify's
/// (base-62), so nothing stranger reaches the Spotify API.
fn media(link: &str) -> Option<(String, String)> {
    const KINDS: &[&str] = &[
        "track",
        "album",
        "artist",
        "playlist",
        "episode",
        "show",
        "user",
        "audiobook",
    ];
    let u = Url::parse(link).ok()?;
    let mut parts = u.path_segments()?.filter(|p| !p.is_empty());
    let mut kind = parts.next()?;
    if kind.starts_with("intl-") || kind == "embed" {
        kind = parts.next()?;
    }
    if kind == "user" {
        // /user/<name>/playlist/<id>: the playlist is the media.
        let _name = parts.next()?;
        if parts.next()? != "playlist" {
            return None;
        }
        kind = "playlist";
    }
    let id = parts.next()?;
    (KINDS.contains(&kind) && valid_id(id) && parts.next().is_none())
        .then(|| (kind.to_string(), id.to_string()))
}

fn valid_id(id: &str) -> bool {
    (1..=64).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::PluginSettings;
    use discord::model::{Embed, EmbedNamed, Message, User};

    fn settings() -> PluginSettings {
        PluginSettings::new(SpotifyEnhance.settings(), Default::default())
    }

    fn msg(content: &str) -> Message {
        Message {
            content: content.into(),
            author: User::default(),
            ..Default::default()
        }
    }

    #[test]
    fn metadata_matches_spec() {
        let meta = SpotifyEnhance.meta();
        assert_eq!(meta.id, ID);
        assert_eq!(meta.vencord_equivalent, Some("SpotifyEnhance"));
        assert!(!meta.default_enabled);
        assert_eq!(meta.authors, &["RustCord", "Skamt", "xtra15"]);
        let s = settings();
        for key in ["activityIndicator", "playLink", "queueLink", "copyLink"] {
            assert!(s.bool(key), "{key} on by default");
        }
    }

    #[test]
    fn finds_spotify_links_in_text_and_embeds() {
        assert_eq!(
            first_spotify(&msg(
                "love this https://open.spotify.com/track/4cOdK2wGLETKBW3PvgPWqT?si=abc now"
            )),
            Some(("track".into(), "4cOdK2wGLETKBW3PvgPWqT".into()))
        );
        assert_eq!(
            first_spotify(&msg(
                "<https://open.spotify.com/intl-de/album/0sNOF9WDwhWunNAHPD3Baj>"
            )),
            Some(("album".into(), "0sNOF9WDwhWunNAHPD3Baj".into()))
        );
        assert_eq!(
            first_spotify(&msg(
                "https://open.spotify.com/user/bob/playlist/37i9dQZF1DXcBWIGoYBM5M"
            )),
            Some(("playlist".into(), "37i9dQZF1DXcBWIGoYBM5M".into()))
        );
        assert_eq!(
            first_spotify(&msg(
                "a [masked link](https://open.spotify.com/track/4cOdK2wGLETKBW3PvgPWqT) here"
            )),
            Some(("track".into(), "4cOdK2wGLETKBW3PvgPWqT".into()))
        );
        assert_eq!(first_spotify(&msg("no music here")), None);
        assert_eq!(
            first_spotify(&msg("https://open.spotify.com.example.com/track/abc")),
            None
        );
        assert_eq!(
            first_spotify(&msg("https://open.spotify.com/track/abc/more")),
            None
        );
        assert_eq!(
            first_spotify(&msg("https://open.spotify.com/track/a%22b")),
            None
        );

        let mut m = msg("check this out");
        m.embeds = vec![Embed {
            url: Some("https://open.spotify.com/track/xyz?si=1".into()),
            provider: Some(EmbedNamed {
                name: "Spotify".into(),
                ..Default::default()
            }),
            ..Default::default()
        }];
        assert_eq!(first_spotify(&m), Some(("track".into(), "xyz".into())));
    }

    #[test]
    fn actions_follow_the_settings() {
        let cx = Cx {
            me: None,
            settings: &settings(),
        };
        let m = msg("https://open.spotify.com/episode/512ojhOuo1ktJprKbVcKyQ");
        let labels: Vec<String> = SpotifyEnhance
            .message_actions(&cx, &m)
            .into_iter()
            .map(|a| a.label)
            .collect();
        assert_eq!(
            labels,
            [
                "Play on Spotify: episode 512ojhOuo1ktJprKbVcKyQ",
                "Add to Spotify queue: episode 512ojhOuo1ktJprKbVcKyQ",
                "Copy clean Spotify link"
            ]
        );
        assert!(SpotifyEnhance.message_actions(&cx, &msg("hi")).is_empty());

        let off = PluginSettings::new(
            SpotifyEnhance.settings(),
            [("playLink".to_string(), crate::SettingValue::Bool(false))]
                .into_iter()
                .collect(),
        );
        let ids: Vec<&str> = SpotifyEnhance
            .message_actions(
                &Cx {
                    me: None,
                    settings: &off,
                },
                &m,
            )
            .into_iter()
            .map(|a| a.id)
            .collect();
        assert_eq!(ids, ["queueLink", "copyLink"]);
    }

    #[test]
    fn running_an_action_names_the_media_or_copies_the_clean_link() {
        let cx = Cx {
            me: None,
            settings: &settings(),
        };
        let mut p = SpotifyEnhance;
        let mut m = msg(
            "https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M?si=x&utm_source=copy-link",
        );
        assert_eq!(
            p.run_message_action(&cx, "playLink", &mut m),
            ActionOutcome::SpotifyPlay {
                kind: "playlist".into(),
                id: "37i9dQZF1DXcBWIGoYBM5M".into()
            }
        );
        // Spotify's Queue endpoint takes tracks and episodes only.
        assert_eq!(
            p.run_message_action(&cx, "queueLink", &mut m),
            ActionOutcome::Nothing
        );
        let mut track = msg("https://open.spotify.com/track/4cOdK2wGLETKBW3PvgPWqT?si=abc");
        assert_eq!(
            p.run_message_action(&cx, "queueLink", &mut track),
            ActionOutcome::SpotifyQueue {
                kind: "track".into(),
                id: "4cOdK2wGLETKBW3PvgPWqT".into()
            }
        );
        assert_eq!(
            p.run_message_action(&cx, "copyLink", &mut m),
            ActionOutcome::CopyText(
                "https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M".into()
            )
        );
        assert_eq!(
            p.run_message_action(&cx, "bogus", &mut m),
            ActionOutcome::Nothing
        );
    }
}
