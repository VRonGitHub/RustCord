//! Port of Vencord's BetterSearch: channel message search filters that
//! Discord's search box doesn't offer: NSFW channels, replies, role mentions,
//! @everyone, embed type and provider, commands and the content word gap.
//!
//! Vencord adds these through Discord's search tokenizer: each becomes a
//! filter key (`includeNsfw:`, ...) with an answer pattern and its query
//! string name (`include_nsfw`, ...). RustCord's search box reads the same
//! keys when this plugin is on (`ui::search`), suggests their values, and
//! sends what it parsed in [`discord::http::SearchQuery`]. This module keeps
//! the keys, accepted values and completions in one place.

use crate::{Category, Plugin, PluginMeta};
use discord::model::Id;

pub const ID: &str = "BetterSearch";

/// One of BetterSearch's filters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    IncludeNsfw,
    RepliedToMessageId,
    RepliedToUserId,
    MentionsRoleId,
    MentionEveryone,
    EmbedType,
    EmbedProvider,
    CommandId,
    CommandName,
    Slop,
}

/// A parsed filter value, in the shape its [`Kind`] expects.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Value {
    Bool(bool),
    Snowflake(Id),
    Text(String),
    Slop(u8),
}

pub const EMBED_TYPES: [&str; 5] = ["image", "video", "gif", "sound", "article"];

impl Kind {
    pub const ALL: [Kind; 10] = [
        Kind::IncludeNsfw,
        Kind::RepliedToMessageId,
        Kind::RepliedToUserId,
        Kind::MentionsRoleId,
        Kind::MentionEveryone,
        Kind::EmbedType,
        Kind::EmbedProvider,
        Kind::CommandId,
        Kind::CommandName,
        Kind::Slop,
    ];

    /// The filter as typed, with its colon.
    pub fn key(self) -> &'static str {
        match self {
            Kind::IncludeNsfw => "includeNsfw:",
            Kind::RepliedToMessageId => "repliedToMessageId:",
            Kind::RepliedToUserId => "repliedToUserId:",
            Kind::MentionsRoleId => "mentionsRoleId:",
            Kind::MentionEveryone => "mentionEveryone:",
            Kind::EmbedType => "embedType:",
            Kind::EmbedProvider => "embedProvider:",
            Kind::CommandId => "commandId:",
            Kind::CommandName => "commandName:",
            Kind::Slop => "slop:",
        }
    }

    /// The name Discord's search API takes for it.
    pub const fn query_key(self) -> &'static str {
        match self {
            Kind::IncludeNsfw => "include_nsfw",
            Kind::RepliedToMessageId => "replied_to_message_id",
            Kind::RepliedToUserId => "replied_to_user_id",
            Kind::MentionsRoleId => "mentions_role_id",
            Kind::MentionEveryone => "mention_everyone",
            Kind::EmbedType => "embed_type",
            Kind::EmbedProvider => "embed_provider",
            Kind::CommandId => "command_id",
            Kind::CommandName => "command_name",
            Kind::Slop => "slop",
        }
    }

    /// The row title in the search box's suggestion list.
    pub const fn title(self) -> &'static str {
        match self {
            Kind::IncludeNsfw => "Include messages from NSFW channels",
            Kind::RepliedToMessageId => "Reply to a specific message",
            Kind::RepliedToUserId => "Reply to a specific user",
            Kind::MentionsRoleId => "Mention a specific role",
            Kind::MentionEveryone => "Mention @everyone",
            Kind::EmbedType => "Include a specific embed type",
            Kind::EmbedProvider => "Include a specific embed provider",
            Kind::CommandId => "Sent by a specific command ID",
            Kind::CommandName => "Sent by a specific command name",
            Kind::Slop => "Words allowed between search words",
        }
    }

    /// The hint after the key in the suggestion list.
    pub const fn hint(self) -> &'static str {
        match self {
            Kind::IncludeNsfw | Kind::MentionEveryone => "true or false",
            Kind::RepliedToMessageId
            | Kind::RepliedToUserId
            | Kind::MentionsRoleId
            | Kind::CommandId => "message ID",
            Kind::EmbedType => "image, video, gif, sound or article",
            Kind::EmbedProvider => "provider name",
            Kind::CommandName => "command name",
            Kind::Slop => "0 to 100",
        }
    }

    /// Parses the value after `key:`. Values that don't fit are refused
    /// rather than sent as something Discord would ignore.
    pub fn parse(self, value: &str) -> Result<Value, String> {
        match self {
            Kind::IncludeNsfw | Kind::MentionEveryone => parse_bool(self, value).map(Value::Bool),
            Kind::RepliedToMessageId
            | Kind::RepliedToUserId
            | Kind::MentionsRoleId
            | Kind::CommandId => parse_snowflake(self, value).map(Value::Snowflake),
            Kind::EmbedType => parse_embed_type(value).map(Value::Text),
            Kind::EmbedProvider | Kind::CommandName => parse_word(self, value).map(Value::Text),
            Kind::Slop => parse_slop(value).map(Value::Slop),
        }
    }

    /// Values to offer under the search box while the answer is typed.
    pub fn completions(self, query: &str, max: usize) -> Vec<&'static str> {
        let query = query.to_lowercase();
        let pick = |values: &[&'static str]| -> Vec<&'static str> {
            values
                .iter()
                .copied()
                .filter(|v| v.starts_with(&query))
                .take(max)
                .collect()
        };
        match self {
            Kind::IncludeNsfw | Kind::MentionEveryone => pick(&["true", "false"]),
            Kind::EmbedType => pick(&EMBED_TYPES),
            _ => Vec::new(),
        }
    }
}

fn parse_bool(kind: Kind, value: &str) -> Result<bool, String> {
    match value.trim().to_ascii_lowercase().as_str() {
        "true" => Ok(true),
        "false" => Ok(false),
        _ => Err(format!("{} is true or false.", kind.key())),
    }
}

fn parse_snowflake(kind: Kind, value: &str) -> Result<Id, String> {
    let v = value.trim();
    let digits = v.len() >= 17 && v.len() <= 20 && v.bytes().all(|b| b.is_ascii_digit());
    if !digits {
        return Err(format!("{} needs an ID of 17 to 20 digits.", kind.key()));
    }
    v.parse::<u64>()
        .map(Id)
        .map_err(|_| format!("{} needs an ID of 17 to 20 digits.", kind.key()))
}

fn parse_embed_type(value: &str) -> Result<String, String> {
    let v = value.trim().to_ascii_lowercase();
    EMBED_TYPES
        .iter()
        .find(|t| **t == v)
        .map(|t| (*t).to_string())
        .ok_or_else(|| "embedType: is image, video, gif, sound or article.".to_string())
}

fn parse_word(kind: Kind, value: &str) -> Result<String, String> {
    let v = value.trim();
    if v.is_empty() {
        return Err(format!("{} needs a value.", kind.key()));
    }
    Ok(v.to_string())
}

fn parse_slop(value: &str) -> Result<u8, String> {
    let v = value.trim();
    let shaped =
        v == "0" || (!v.starts_with('0') && v.len() <= 3 && v.bytes().all(|b| b.is_ascii_digit()));
    if !shaped {
        return Err("slop: is a number from 0 to 100.".to_string());
    }
    v.parse::<u8>()
        .ok()
        .filter(|n| *n <= 100)
        .ok_or_else(|| "slop: is a number from 0 to 100.".to_string())
}

pub struct BetterSearch;

impl Plugin for BetterSearch {
    fn meta(&self) -> PluginMeta {
        PluginMeta {
            id: ID,
            name: "BetterSearch",
            description:
                "Allows you to use channel message search options that aren't normally available",
            authors: &["RustCord", "MattiaPARRINELLO"],
            vencord_equivalent: Some("BetterSearch"),
            default_enabled: false,
            category: Category::Chat,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metadata_matches_spec() {
        let meta = BetterSearch.meta();
        assert_eq!(meta.id, "BetterSearch");
        assert_eq!(meta.name, "BetterSearch");
        assert_eq!(meta.vencord_equivalent, Some("BetterSearch"));
        assert_eq!(meta.authors, ["RustCord", "MattiaPARRINELLO"]);
        assert!(!meta.default_enabled);
        assert_eq!(
            meta.description,
            "Allows you to use channel message search options that aren't normally available"
        );
    }

    #[test]
    fn keys_become_discords_query_names() {
        assert_eq!(Kind::IncludeNsfw.key(), "includeNsfw:");
        assert_eq!(Kind::IncludeNsfw.query_key(), "include_nsfw");
        assert_eq!(
            Kind::RepliedToMessageId.query_key(),
            "replied_to_message_id"
        );
        assert_eq!(Kind::MentionsRoleId.query_key(), "mentions_role_id");
        assert_eq!(Kind::MentionEveryone.query_key(), "mention_everyone");
        assert_eq!(Kind::EmbedType.query_key(), "embed_type");
        assert_eq!(Kind::EmbedProvider.query_key(), "embed_provider");
        assert_eq!(Kind::CommandId.query_key(), "command_id");
        assert_eq!(Kind::CommandName.query_key(), "command_name");
        assert_eq!(Kind::Slop.query_key(), "slop");
    }

    #[test]
    fn values_are_parsed_and_bad_ones_refused() {
        assert_eq!(Kind::IncludeNsfw.parse("true"), Ok(Value::Bool(true)));
        assert_eq!(Kind::MentionEveryone.parse("FALSE"), Ok(Value::Bool(false)));
        assert!(Kind::IncludeNsfw.parse("yes").is_err());

        let id = "123456789012345678";
        assert_eq!(
            Kind::RepliedToMessageId.parse(id),
            Ok(Value::Snowflake(Id(123456789012345678)))
        );
        assert!(Kind::RepliedToUserId.parse("12345").is_err());
        assert!(Kind::MentionsRoleId.parse("12345678901234567a").is_err());
        assert!(Kind::CommandId.parse("").is_err());

        assert_eq!(Kind::EmbedType.parse("GIF"), Ok(Value::Text("gif".into())));
        assert!(Kind::EmbedType.parse("sticker").is_err());
        assert_eq!(
            Kind::EmbedProvider.parse("Tenor"),
            Ok(Value::Text("Tenor".into()))
        );
        assert!(Kind::EmbedProvider.parse("   ").is_err());
        assert_eq!(
            Kind::CommandName.parse("ping"),
            Ok(Value::Text("ping".into()))
        );

        assert_eq!(Kind::Slop.parse("0"), Ok(Value::Slop(0)));
        assert_eq!(Kind::Slop.parse("100"), Ok(Value::Slop(100)));
        assert!(Kind::Slop.parse("101").is_err());
        assert!(Kind::Slop.parse("01").is_err());
        assert!(Kind::Slop.parse("-1").is_err());
    }

    #[test]
    fn completions_offer_matching_values() {
        assert_eq!(Kind::IncludeNsfw.completions("", 10), ["true", "false"]);
        assert_eq!(Kind::MentionEveryone.completions("t", 10), ["true"]);
        assert_eq!(Kind::EmbedType.completions("", 10), EMBED_TYPES);
        assert_eq!(Kind::EmbedType.completions("vi", 10), ["video"]);
        assert_eq!(Kind::EmbedType.completions("", 2), ["image", "video"]);
        assert!(Kind::RepliedToMessageId.completions("", 10).is_empty());
    }
}
