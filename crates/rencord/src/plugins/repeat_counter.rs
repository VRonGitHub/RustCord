//! RepeatCounter: how many times somebody has said the same thing. The client
//! draws the number (apps/rustcord/src/ui/chat.rs); what counts as the same
//! thing is decided here.

use crate::{Category, Plugin, PluginMeta, SettingDef};
use discord::model::Message;

pub const ID: &str = "RepeatCounter";
/// The setting: from how many times on the number shows.
pub const FROM: &str = "from";
/// The setting: which messages count ("all", or "row": nobody and nothing in between).
pub const COUNTS: &str = "counts";

pub struct RepeatCounter;

impl Plugin for RepeatCounter {
    fn meta(&self) -> PluginMeta {
        PluginMeta {
            id: ID,
            name: ID,
            description: "Shows how many times somebody has said the same thing, such as ×3 beside their third message with the same words.",
            authors: &["RustCord", "kelupii"],
            vencord_equivalent: None,
            default_enabled: false,
            category: Category::Chat,
        }
    }

    fn settings(&self) -> Vec<SettingDef> {
        vec![
            SettingDef::number(FROM, "Show it from", "How many times somebody has to say the same thing before the number shows.", 2.0, 2.0, 50.0),
            SettingDef::select(
                COUNTS,
                "Which messages count",
                "Only messages that are loaded in the chat count.",
                "all",
                &[("all", "All of theirs in the chat"), ("row", "Only those in a row")],
            ),
        ]
    }
}

/// How many times `m`'s author has said it by then, this message counted.
/// `before`: the chat's messages before it, newest first.
pub fn times<'a>(m: &Message, before: impl Iterator<Item = &'a Message>, in_a_row: bool) -> usize {
    let said = m.content.trim();
    // (Bots and webhooks repeat themselves for a living.)
    if said.is_empty() || m.author.bot || m.webhook_id.is_some() {
        return 1;
    }
    let mut times = 1;
    for old in before {
        if old.author.id == m.author.id && same(old.content.trim(), said) {
            times += 1;
        } else if in_a_row {
            break;
        }
    }
    times
}

/// The same words, in whichever case.
fn same(a: &str, b: &str) -> bool {
    a == b || a.chars().flat_map(char::to_lowercase).eq(b.chars().flat_map(char::to_lowercase))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn said(id: u64, author: u64, text: &str) -> Message {
        serde_json::from_value(json!({
            "id": id.to_string(), "channel_id": "1", "content": text, "timestamp": "2027-01-02T08:00:00+00:00",
            "author": { "id": author.to_string(), "username": "someone" },
        }))
        .unwrap()
    }

    #[test]
    fn the_same_words_by_the_same_person_count() {
        let chat = [said(1, 7, "gm"), said(2, 8, "GM"), said(3, 7, " Gm "), said(4, 7, "gm!"), said(5, 7, "gm")];
        let times = |at: usize, row| times(&chat[at], chat[..at].iter().rev(), row);
        assert_eq!(times(0, false), 1);
        // Somebody else's doesn't count, nor do other words; the case and the space around them don't matter.
        assert_eq!(times(1, false), 1);
        assert_eq!(times(2, false), 2);
        assert_eq!(times(3, false), 1);
        assert_eq!(times(4, false), 3);
        // In a row: something else in between starts over.
        assert_eq!(times(4, true), 1);
        assert_eq!(times(2, true), 1);
    }

    #[test]
    fn empty_messages_and_bots_are_left_out() {
        let (a, b) = (said(1, 7, ""), said(2, 7, "  "));
        assert_eq!(times(&b, [&a].into_iter(), false), 1);
        let (mut c, mut d) = (said(3, 9, "Welcome!"), said(4, 9, "Welcome!"));
        (c.author.bot, d.author.bot) = (true, true);
        assert_eq!(times(&d, [&c].into_iter(), false), 1);
    }
}
