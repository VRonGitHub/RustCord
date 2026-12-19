//! Port of Vencord's OpenInApp: Spotify, Steam and TIDAL links open in their
//! apps instead of the browser. RustCord starts the app (Windows only so
//! far); which links have one, and their address there, is decided here.

use crate::{Plugin, PluginMeta, PluginSettings, SettingDef};
use url::Url;

pub const ID: &str = "OpenInApp";

pub struct OpenInApp;

impl Plugin for OpenInApp {
    fn meta(&self) -> PluginMeta {
        PluginMeta {
            id: ID,
            name: "OpenInApp",
            description: "On Windows, opens Spotify, Steam and TIDAL links in their apps when they are installed, instead of in your browser.",
            authors: &["RustCord", "EpicSkydex"],
            vencord_equivalent: Some("OpenInApp"),
            default_enabled: false,
        }
    }

    fn settings(&self) -> Vec<SettingDef> {
        vec![
            SettingDef::bool("spotify", "Spotify", "Open Spotify links in the Spotify app.", true),
            SettingDef::bool("steam", "Steam", "Open Steam links in the Steam app.", true),
            SettingDef::bool("tidal", "TIDAL", "Open TIDAL links in the TIDAL app.", true),
        ]
    }
}

/// The address that opens the web page `link` in its app, if it has one that
/// is switched on. Links come from other people, so only what is known to be
/// a plain page of theirs is passed on.
pub fn app_uri(link: &str, settings: &PluginSettings) -> Option<String> {
    let url = Url::parse(link).ok()?;
    if !matches!(url.scheme(), "http" | "https") || !url.username().is_empty() || url.password().is_some() || url.port().is_some() {
        return None;
    }
    match url.host_str()? {
        "store.steampowered.com" | "steamcommunity.com" | "help.steampowered.com" | "s.team" if settings.bool("steam") => {
            let escapes = url.as_str().to_ascii_lowercase();
            let plain = !["%00", "%0a", "%0d", "%22"].iter().any(|e| escapes.contains(e)) && !escapes.contains(['"', '\\', '`']);
            plain.then(|| format!("steam://openurl/{url}"))
        }
        "open.spotify.com" | "play.spotify.com" if settings.bool("spotify") => {
            let (kind, id) = media(&url, &["track", "album", "artist", "playlist", "episode", "show", "user", "audiobook"])?;
            Some(format!("spotify:{kind}:{id}"))
        }
        "tidal.com" | "listen.tidal.com" if settings.bool("tidal") => {
            let (kind, id) = media(&url, &["track", "album", "artist", "playlist", "video", "mix"])?;
            Some(format!("tidal://{kind}/{id}"))
        }
        _ => None,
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
    let known = kinds.contains(&kind) && parts.next().is_none() && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'));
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
            ("https://open.spotify.com/track/ABC?si=x", "spotify:track:ABC"),
            ("https://open.spotify.com/intl-de/album/ABC", "spotify:album:ABC"),
            ("https://tidal.com/browse/track/123", "tidal://track/123"),
            ("https://store.steampowered.com/app/123", "steam://openurl/https://store.steampowered.com/app/123"),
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
            "steam://run/1",
            "file:///track/1",
        ] {
            assert_eq!(app_uri(link, &settings()), None, "{link}");
        }
    }

    #[test]
    fn an_app_can_be_switched_off() {
        let off = PluginSettings::new(OpenInApp.settings(), [("spotify".to_string(), crate::SettingValue::Bool(false))].into_iter().collect());
        assert_eq!(app_uri("https://open.spotify.com/track/1", &off), None);
        assert!(app_uri("https://tidal.com/track/1", &off).is_some());
    }
}
