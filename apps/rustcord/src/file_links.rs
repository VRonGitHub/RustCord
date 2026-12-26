//! Links to files sent on Discord carry their own end (`ex`, in hex): a day
//! or so after Discord signed them, the file's address answers nothing. As
//! Discord's client does (web module 679164), a link that has run out is
//! signed anew before it opens, and a chat whose files have run out is
//! loaded again when you come back to it.

use crate::app::RustCord;
use crate::ui::gif_star::is_attachment;
use discord::model::Message;
use eframe::egui;
use reqwest::Method;
use serde_json::{json, Value};
use url::Url;

/// Discord counts a link as over an hour before its end.
const MARGIN: i64 = 3600;

/// Whether `url` is a file's address on Discord that has run out by `now`
/// (Unix seconds). One without an end was never signed: it's over too.
pub fn expired(url: &str, now: i64) -> bool {
    let Ok(u) = Url::parse(url) else { return false };
    let end = || u.query_pairs().find(|(k, _)| k == "ex").and_then(|(_, v)| i64::from_str_radix(&v, 16).ok());
    is_attachment(&u) && end().is_none_or(|e| e <= now + MARGIN)
}

/// Whether a file or an embed's picture in `m` has run out.
pub fn message_expired(m: &Message, now: i64) -> bool {
    let embeds = || m.embeds.iter().flat_map(|e| [&e.image, &e.video]).flatten();
    m.attachments.iter().any(|a| expired(&a.url, now)) || embeds().any(|x| expired(&x.url, now))
}

/// The address Discord signed anew, in its answer to `/attachments/refresh-urls`.
fn refreshed(answer: &Value) -> Option<&str> {
    answer["refreshed_urls"][0]["refreshed"].as_str().filter(|u| !u.is_empty())
}

fn tag(url: &str) -> String {
    format!("file-link:{url}")
}

impl RustCord {
    /// `url` has run out: Discord is asked for a new address, which opens
    /// once it's here (`open_fresh_links`). False when it can open as it is.
    pub(crate) fn freshen_link(&mut self, url: &str) -> bool {
        if !expired(url, chrono::Utc::now().timestamp()) {
            return false;
        }
        if !self.fresh_links.iter().any(|u| u == url) {
            self.fresh_links.push(url.to_owned());
            self.api(&tag(url), Method::POST, "/attachments/refresh-urls", Some(json!({ "attachment_urls": [url] })));
        }
        true
    }

    /// Opens the links whose new address has come.
    pub(crate) fn open_fresh_links(&mut self, ctx: &egui::Context) {
        for url in std::mem::take(&mut self.fresh_links) {
            match self.api_take(&tag(&url)) {
                None => self.fresh_links.push(url),
                // (Web: the old address when Discord has no newer one.)
                Some(Ok(v)) => self.open_web_link(ctx, refreshed(&v).filter(|u| crate::embed_view::is_web(u)).unwrap_or(&url), false),
                Some(Err(e)) => self.toast(crate::i18n::trf("Couldn't open the file: {e}", &[("e", &e)]), true),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use discord::model::{Attachment, Embed, EmbedMedia};

    const NOW: i64 = 0x6789_abcd;

    fn link(end: i64) -> String {
        format!("https://cdn.discordapp.com/attachments/1/2/a.zip?ex={end:x}&is=1&hm=ab&")
    }

    #[test]
    fn a_files_link_ends_an_hour_early() {
        assert!(!expired(&link(NOW + MARGIN + 1), NOW));
        assert!(expired(&link(NOW + MARGIN), NOW));
        assert!(expired("https://media.discordapp.net/ephemeral-attachments/1/2/a.png", NOW), "never signed");
        assert!(expired("https://cdn.discordapp.com/attachments/1/2/a.png?ex=zz", NOW));
        // Only files on Discord have an end.
        assert!(!expired("https://cdn.discordapp.com/emojis/1.png", NOW));
        assert!(!expired("https://example.com/attachments/1/2/a.png?ex=1", NOW));
        assert!(!expired("bytes://a.png", NOW));
    }

    #[test]
    fn messages_with_files_or_pictures_that_ran_out() {
        let file = |url: String| Message { attachments: vec![Attachment { url, ..Default::default() }], ..Default::default() };
        assert!(message_expired(&file(link(NOW)), NOW));
        assert!(!message_expired(&file(link(NOW + 86_400)), NOW));
        let picture = Embed { image: Some(EmbedMedia { url: link(NOW), ..Default::default() }), ..Default::default() };
        assert!(message_expired(&Message { embeds: vec![picture], ..Default::default() }, NOW));
        assert!(!message_expired(&Message::default(), NOW));
    }

    #[test]
    fn the_new_address_is_the_answers_first() {
        let v = json!({ "refreshed_urls": [{ "original": "a", "refreshed": "https://b" }] });
        assert_eq!(refreshed(&v), Some("https://b"));
        assert_eq!(refreshed(&json!({ "refreshed_urls": [] })), None);
    }
}
