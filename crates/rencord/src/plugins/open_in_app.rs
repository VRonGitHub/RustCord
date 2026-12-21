//! Port of Vencord's OpenInApp: Spotify, Steam, TIDAL, Epic Games and Apple
//! Music / iTunes links open in their apps instead of the browser. Only
//! validated page identifiers reach custom schemes.

use crate::{Category, Plugin, PluginMeta, PluginSettings, SettingDef};
use url::Url;

pub const ID: &str = "OpenInApp";

pub struct OpenInApp;

impl Plugin for OpenInApp {
    fn meta(&self) -> PluginMeta {
        PluginMeta {
            id: ID,
            name: "OpenInApp",
            description: "Open links in their apps",
            authors: &["RustCord", "EpicSkydex"],
            vencord_equivalent: Some("OpenInApp"),
            default_enabled: false,
            category: Category::Utility,
        }
    }

    fn settings(&self) -> Vec<SettingDef> {
        vec![
            SettingDef::bool("spotify", "Spotify", "", true),
            SettingDef::bool("steam", "Steam", "", true),
            SettingDef::bool("tidal", "TIDAL", "", true),
            SettingDef::bool("epic", "Epic Games", "Open store.epicgames.com links in the Epic Games Launcher.", true),
            SettingDef::bool("itunes", "Apple Music / iTunes", "Open music.apple.com / itunes.apple.com links in the desktop app.", true),
        ]
    }
}

/// The address that opens the web page `link` in its app, if it has one that
/// is switched on. Links come from other people, so only what is known to be
/// a plain page of theirs is passed on.
pub fn app_uri(link: &str, settings: &PluginSettings) -> Option<String> {
    // Check before URL normalisation can erase controls, credentials,
    // Unicode lookalikes, backslashes or dot segments.
    if link.len() > 4096
        || !link.bytes().all(|b| b.is_ascii_graphic())
        || link.contains(['\\', '@', '%', '"'])
    {
        return None;
    }
    let (_, rest) = link.split_once("://")?;
    if rest.starts_with('/')
        || rest
            .split(['?', '#'])
            .next()?
            .split('/')
            .any(|p| matches!(p, "." | ".."))
    {
        return None;
    }
    let url = Url::parse(link).ok()?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
    {
        return None;
    }
    match url.host_str()? {
        host @ ("store.steampowered.com" | "steamcommunity.com") if settings.bool("steam") => {
            let mut parts = url
                .path()
                .strip_prefix('/')?
                .trim_end_matches('/')
                .split('/');
            let kind = parts.next()?;
            let id = parts.next()?;
            match (host, kind, parts.next()) {
                ("store.steampowered.com", "app", slug)
                    if slug.is_none_or(valid_id) && parts.next().is_none() && decimal(id) => {}
                ("steamcommunity.com", "profiles", None) if decimal(id) => {}
                ("steamcommunity.com", "id", None) if valid_id(id) => {}
                _ => return None,
            }
            Some(format!("steam://openurl/https://{host}/{kind}/{id}"))
        }
        "open.spotify.com" | "play.spotify.com" if settings.bool("spotify") => {
            let (kind, id) = media(
                &url,
                &[
                    "track",
                    "album",
                    "artist",
                    "playlist",
                    "episode",
                    "show",
                    "user",
                    "audiobook",
                ],
            )?;
            Some(format!("spotify:{kind}:{id}"))
        }
        "tidal.com" | "listen.tidal.com" if settings.bool("tidal") => {
            let (kind, id) = media(
                &url,
                &["track", "album", "artist", "playlist", "video", "mix"],
            )?;
            Some(format!("tidal://{kind}/{id}"))
        }
        "store.epicgames.com" if settings.bool("epic") => {
            let mut parts: Vec<&str> = url.path_segments()?.filter(|p| !p.is_empty()).collect();
            if parts.first().is_some_and(|p| valid_locale(p)) {
                parts.remove(0);
            }
            match parts.as_slice() {
                ["free-games"] => Some("com.epicgames.launcher://store/free-games".into()),
                [kind @ ("p" | "bundles" | "product" | "addons"), slug] if valid_id(slug) => {
                    Some(format!("com.epicgames.launcher://store/{kind}/{slug}"))
                }
                [kind @ ("p" | "bundles" | "product" | "addons"), slug, sub]
                    if valid_id(slug) && valid_id(sub) =>
                {
                    Some(format!("com.epicgames.launcher://store/{kind}/{slug}/{sub}"))
                }
                _ => None,
            }
        }
        host @ ("music.apple.com" | "itunes.apple.com") if settings.bool("itunes") => {
            let mut parts: Vec<&str> = url.path_segments()?.filter(|p| !p.is_empty()).collect();
            let store = if parts.first().is_some_and(|p| p.len() == 2 && p.bytes().all(|b| b.is_ascii_lowercase())) {
                Some(parts.remove(0))
            } else {
                None
            };
            let kinds = ["album", "artist", "playlist", "song", "music-video", "station", "podcast", "audiobook"];
            let (kind, slug, id) = match parts.as_slice() {
                [k, id] if kinds.contains(k) && valid_apple_id(id) => (*k, None, *id),
                [k, slug, id] if kinds.contains(k) && valid_id(slug) && valid_apple_id(id) => (*k, Some(*slug), *id),
                _ => return None,
            };
            let scheme = if host == "music.apple.com" { "music" } else { "itmss" };
            let prefix = store.map_or_else(String::new, |s| format!("{s}/"));
            let mid = slug.map_or_else(String::new, |s| format!("{s}/"));
            Some(format!("{scheme}://{host}/{prefix}{kind}/{mid}{id}"))
        }
        _ => None,
    }
}

fn decimal(id: &str) -> bool {
    id.bytes().all(|b| b.is_ascii_digit()) && id.parse::<u64>().is_ok_and(|n| n > 0)
}

fn valid_id(id: &str) -> bool {
    (1..=128).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

fn valid_locale(s: &str) -> bool {
    match s.split_once('-') {
        Some((lang, region)) => {
            lang.len() == 2
                && lang.bytes().all(|b| b.is_ascii_lowercase())
                && region.len() == 2
                && region.bytes().all(|b| b.is_ascii_alphabetic())
        }
        None => s.len() == 2 && s.bytes().all(|b| b.is_ascii_lowercase()),
    }
}

fn valid_apple_id(id: &str) -> bool {
    if let Some(rest) = id.strip_prefix("id") {
        decimal(rest)
    } else if let Some(rest) = id.strip_prefix("pl.") {
        valid_id(rest)
    } else {
        decimal(id)
    }
}

/// The kind and id in a `/track/123` path, also behind a language
/// (`/intl-de/`), `/embed/` or `/browse/`.
fn media<'a>(url: &'a Url, kinds: &[&str]) -> Option<(&'a str, &'a str)> {
    let mut parts = url.path_segments()?.filter(|p| !p.is_empty());
    let mut kind = parts.next()?;
    if kind.starts_with("intl-") || kind == "embed" || kind == "browse" {
        kind = parts.next()?;
    }
    let id = parts.next()?;
    let known = kinds.contains(&kind) && parts.next().is_none() && valid_id(id);
    known.then_some((kind, id))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings() -> PluginSettings {
        PluginSettings::new(OpenInApp.settings(), Default::default())
    }

    #[test]
    fn pages_with_an_app_get_its_address() {
        assert!(!OpenInApp.meta().default_enabled);
        for (link, uri) in [
            (
                "https://open.spotify.com/track/ABC?si=x",
                "spotify:track:ABC",
            ),
            (
                "https://open.spotify.com/intl-de/album/ABC",
                "spotify:album:ABC",
            ),
            ("https://tidal.com/browse/track/123", "tidal://track/123"),
            (
                "https://steamcommunity.com/id/name_1?x=1",
                "steam://openurl/https://steamcommunity.com/id/name_1",
            ),
            (
                "https://steamcommunity.com/profiles/123/",
                "steam://openurl/https://steamcommunity.com/profiles/123",
            ),
            (
                "https://store.steampowered.com/app/123/Name/?redirect=evil#foo",
                "steam://openurl/https://store.steampowered.com/app/123",
            ),
            (
                "https://store.epicgames.com/en-US/p/fortnite?lang=en-US",
                "com.epicgames.launcher://store/p/fortnite",
            ),
            (
                "https://store.epicgames.com/p/alan-wake-2/deluxe",
                "com.epicgames.launcher://store/p/alan-wake-2/deluxe",
            ),
            (
                "https://store.epicgames.com/free-games",
                "com.epicgames.launcher://store/free-games",
            ),
            (
                "https://music.apple.com/us/album/example-album/123456789?i=1",
                "music://music.apple.com/us/album/example-album/123456789",
            ),
            (
                "https://music.apple.com/playlist/my-list/pl.u-12345",
                "music://music.apple.com/playlist/my-list/pl.u-12345",
            ),
            (
                "https://itunes.apple.com/gb/podcast/show/id987654",
                "itmss://itunes.apple.com/gb/podcast/show/id987654",
            ),
        ] {
            assert_eq!(app_uri(link, &settings()).as_deref(), Some(uri));
        }
    }

    #[test]
    fn anything_else_stays_a_web_link() {
        for link in [
            "https://example.com/track/1",
            "https://open.spotify.com.example.com/track/1",
            "https://user@tidal.com/track/1",
            "https://tidal.com:8443/track/1",
            "https://tidal.com/track/a%22b",
            "https://open.spotify.com/track/1/more",
            "https://open.spotify.com/",
            "https://s.team/%0A",
            "https://store.steampowered.com/%22",
            "https://store.steampowered.com/app/1%2f2",
            "https://store.steampowered.com/app/1%00",
            "https://store.steampowered.com/app/1\\evil",
            "https://store.steampowered.com/app/1\n",
            "https://@steamcommunity.com/id/a",
            "https://ｓteamcommunity.com/id/a",
            "https://steamcommunity.com/id/../profiles/1",
            "https://steamcommunity.com/id/a/more",
            "https://steamcommunity.com/profiles/name",
            "https://store.steampowered.com/app/abc",
            "https://store.steampowered.com/login",
            "https://store.epicgames.com/account",
            "https://store.epicgames.com/en-US/p/game/a/b",
            "https://store.epicgames.com.evil.com/p/game",
            "https://music.apple.com/us/login/123",
            "https://music.apple.com/us/album/bad/notanid",
            "https://itunes.apple.com/us/album/name/123/extra",
            "steam://run/1",
            "file:///track/1",
        ] {
            assert_eq!(app_uri(link, &settings()), None, "{link}");
        }
    }

    #[test]
    fn an_app_can_be_switched_off() {
        let off = PluginSettings::new(
            OpenInApp.settings(),
            [("spotify".to_string(), crate::SettingValue::Bool(false))]
                .into_iter()
                .collect(),
        );
        assert_eq!(app_uri("https://open.spotify.com/track/1", &off), None);
        assert!(app_uri("https://tidal.com/track/1", &off).is_some());
        let epic_off = PluginSettings::new(
            OpenInApp.settings(),
            [("epic".to_string(), crate::SettingValue::Bool(false)), ("itunes".to_string(), crate::SettingValue::Bool(false))]
                .into_iter()
                .collect(),
        );
        assert_eq!(app_uri("https://store.epicgames.com/p/fortnite", &epic_off), None);
        assert_eq!(app_uri("https://music.apple.com/us/album/a/123", &epic_off), None);
    }
}
