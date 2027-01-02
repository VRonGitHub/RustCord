//! In which order channels are offered for what is typed of a name: after "#"
//! in the message box, in the quick switcher, for `in:` in the search and
//! where a message is forwarded to. A channel comes before the threads and
//! posts that are called like it.

use super::search::plain;
use discord::model::channel_kind;

/// A name as it's compared: in lower case, without accents, and the dashes a
/// channel has for spaces are spaces.
pub(super) fn flat(name: &str) -> String {
    plain(name).replace(['-', '_'], " ")
}

/// How a name fits what is typed of it. 0: it starts with it, whatever emoji
/// and marks are in front ("💡・ideas"). 1: it has it somewhere.
pub(super) fn fits(name: &str, typed: &str) -> Option<u8> {
    let (name, typed) = (flat(name), flat(typed));
    let bare = name.trim_start_matches(|c: char| !c.is_alphanumeric());
    if name.starts_with(&typed) || bare.starts_with(&typed) {
        return Some(0);
    }
    name.contains(&typed).then_some(1)
}

/// Where a channel of this kind stands that fits so well: the channels first,
/// then the threads and posts.
pub(super) fn place(kind: u8, fit: u8) -> u8 {
    fit + if channel_kind::is_thread(kind) { 2 } else { 0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_fits_however_its_words_are_joined() {
        for name in ["feature-submissions", "💡・feature-submissions", "『📢』Feature_Submissions", "Feature submissions: read this"] {
            assert_eq!(fits(name, "feature submissions"), Some(0), "{name}");
            assert_eq!(fits(name, "feature-sub"), Some(0), "{name}");
        }
        assert_eq!(fits("old-feature-submissions", "feature"), Some(1));
        assert_eq!(fits("général", "gene"), Some(0));
        assert_eq!(fits("💡・ideas", "💡"), Some(0));
        assert_eq!(fits("memes", "feature"), None);
    }

    #[test]
    fn channels_come_before_what_is_in_them() {
        let (text, post) = (channel_kind::GUILD_TEXT, channel_kind::PUBLIC_THREAD);
        let mut found = [(post, "Feature submissions"), (text, "💡・feature-submissions"), (post, "My feature"), (text, "old-features")];
        found.sort_by_key(|(kind, name)| fits(name, "feature").map(|fit| place(*kind, fit)));
        assert_eq!(found.map(|f| f.1), ["💡・feature-submissions", "old-features", "Feature submissions", "My feature"]);
    }
}
