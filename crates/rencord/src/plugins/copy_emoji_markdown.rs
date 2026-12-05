//! Port of Vencord's CopyEmojiMarkdown: right-click an emoji in the picker to
//! copy it as Discord markdown (`<:name:id>` or `<a:name:id>`).
//!
//! The picker is UI state, so the client draws the menu and calls these
//! helpers; the plugin carries the settings.

use crate::{Plugin, PluginMeta, SettingDef};
use discord::model::Id;

pub struct CopyEmojiMarkdown;

pub const ID: &str = "CopyEmojiMarkdown";

impl Plugin for CopyEmojiMarkdown {
    fn meta(&self) -> PluginMeta {
        PluginMeta {
            id: ID,
            name: "CopyEmojiMarkdown",
            description:
                "Right-click an emoji in the picker to copy it as formatted markdown (<:name:id>).",
            authors: &["RustCord"],
            vencord_equivalent: Some("CopyEmojiMarkdown"),
            default_enabled: false,
        }
    }

    fn settings(&self) -> Vec<SettingDef> {
        vec![SettingDef::bool(
            "copyUnicode",
            "Copy unicode",
            "Copy the raw unicode character instead of :name: for standard emoji.",
            true,
        )]
    }
}

/// A custom emoji: `<:name:id>`, or `<a:name:id>` when animated.
pub fn custom(name: &str, id: Id, animated: bool) -> String {
    let prefix = if animated { "a" } else { "" };
    format!("<{prefix}:{}:{id}>", clean_name(name))
}

/// A standard emoji: the character itself, or `:name:` when `copy_unicode`
/// is off.
pub fn unicode(name: &str, character: &str, copy_unicode: bool) -> String {
    if copy_unicode {
        character.to_string()
    } else {
        format!(":{}:", clean_name(name))
    }
}

/// Discord appends `~<digits>` to make duplicate names unique; the markdown
/// doesn't keep it.
fn clean_name(name: &str) -> &str {
    match name.rfind('~') {
        Some(i) if i + 1 < name.len() && name[i + 1..].chars().all(|c| c.is_ascii_digit()) => {
            &name[..i]
        }
        _ => name,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metadata_matches_spec() {
        let meta = CopyEmojiMarkdown.meta();
        assert_eq!(meta.id, ID);
        assert_eq!(meta.name, "CopyEmojiMarkdown");
        assert_eq!(meta.vencord_equivalent, Some("CopyEmojiMarkdown"));
        assert!(!meta.default_enabled);
    }

    #[test]
    fn custom_emoji_markdown() {
        assert_eq!(
            custom("blobcat", Id(1026533070955872337), false),
            "<:blobcat:1026533070955872337>"
        );
        assert_eq!(custom("partyparrot", Id(42), true), "<a:partyparrot:42>");
    }

    #[test]
    fn duplicate_suffix_is_stripped() {
        assert_eq!(custom("cat~2", Id(7), false), "<:cat:7>");
        // A tilde that isn't a duplicate suffix stays.
        assert_eq!(custom("a~b", Id(7), false), "<:a~b:7>");
        // A bare trailing tilde stays too.
        assert_eq!(custom("cat~", Id(7), false), "<:cat~:7>");
    }

    #[test]
    fn unicode_emoji_markdown() {
        assert_eq!(unicode("grinning", "😀", true), "😀");
        assert_eq!(unicode("grinning", "😀", false), ":grinning:");
    }
}
