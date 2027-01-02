//! Port of Vencord's ReplaceGoogleSearch: the message menu's "Search with
//! Google" uses the search engine you pick. The menu entry is the client's;
//! this plugin only chooses where it goes.

use crate::{Category, Plugin, PluginMeta, SettingDef};

pub const ID: &str = "ReplaceGoogleSearch";
/// The setting: the engine's key.
pub const ENGINE: &str = "engine";

pub struct ReplaceGoogleSearch;

pub struct Engine {
    key: &'static str,
    pub name: &'static str,
    /// The search address the text is appended to.
    address: &'static str,
}

/// What Discord searches with, and RustCord without this plugin.
pub const GOOGLE: Engine = Engine { key: "google", name: "Google", address: "https://www.google.com/search?q=" };

const OTHERS: &[Engine] = &[
    Engine { key: "duckduckgo", name: "DuckDuckGo", address: "https://duckduckgo.com/?q=" },
    Engine { key: "bing", name: "Bing", address: "https://www.bing.com/search?q=" },
    Engine { key: "brave", name: "Brave", address: "https://search.brave.com/search?q=" },
];

impl Plugin for ReplaceGoogleSearch {
    fn meta(&self) -> PluginMeta {
        PluginMeta {
            id: ID,
            name: ID,
            description: "Changes \"Search with Google\" in the menu of selected text to DuckDuckGo, Bing or Brave.",
            authors: &["RustCord", "z27mohammed"],
            vencord_equivalent: Some(ID),
            default_enabled: false,
            category: Category::Chat,
        }
    }

    fn settings(&self) -> Vec<SettingDef> {
        vec![SettingDef::select(
            ENGINE,
            "Search engine",
            "Where the selected text is searched.",
            "duckduckgo",
            &[("duckduckgo", "DuckDuckGo"), ("bing", "Bing"), ("brave", "Brave")],
        )]
    }
}

pub fn engine(key: &str) -> &'static Engine {
    OTHERS.iter().find(|e| e.key == key).unwrap_or(&GOOGLE)
}

impl Engine {
    /// The address that searches `text`. Cut short, since Windows opens no
    /// address longer than about 2,000 characters.
    pub fn search(&self, text: &str) -> String {
        let mut url = self.address.to_owned();
        for c in text.split_whitespace().collect::<Vec<_>>().join(" ").chars() {
            let encoded: String = url::form_urlencoded::byte_serialize(c.encode_utf8(&mut [0; 4]).as_bytes()).collect();
            if url.len() + encoded.len() > 2000 {
                break;
            }
            url.push_str(&encoded);
        }
        url
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_searched_with_the_chosen_engine() {
        assert_eq!(engine("duckduckgo").search("cats & dogs\n50%"), "https://duckduckgo.com/?q=cats+%26+dogs+50%25");
        assert_eq!(engine("unknown").search("été"), "https://www.google.com/search?q=%C3%A9t%C3%A9");
        for def in ReplaceGoogleSearch.settings() {
            let crate::SettingKind::Select { options, .. } = def.kind else { panic!("a choice") };
            for (key, name) in options {
                assert_eq!(engine(key).name, *name);
            }
        }
    }

    #[test]
    fn a_long_text_is_cut_between_characters() {
        let url = GOOGLE.search(&"é".repeat(5000));
        assert!(url.len() <= 2000 && url.ends_with("%C3%A9"));
    }
}
