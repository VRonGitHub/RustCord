//! Plugins are called like Vencord's, "BetterGifPicker"; people read "Better GIF Picker".

/// Written in capitals.
const CAPITALS: [&str; 6] = ["Gif", "Nsfw", "Irc", "Vc", "Mcp", "Ai"];
/// Written small, but for a name's first word.
const SMALL: [&str; 9] = ["And", "At", "For", "In", "Of", "On", "Per", "The", "To"];

/// A plugin's name as words.
pub fn title(name: &str) -> String {
    let mut out = String::with_capacity(name.len() + 8);
    for (i, word) in words(name).into_iter().enumerate() {
        if i > 0 {
            out.push(' ');
        }
        if CAPITALS.contains(&word) {
            out.push_str(&word.to_uppercase());
        } else if i > 0 && SMALL.contains(&word) {
            out.push_str(&word.to_lowercase());
        } else {
            out.push_str(word);
        }
    }
    out
}

/// "AutoDNDWhilePlaying" in its parts: a word starts at a capital after a small letter, and at
/// the last of several capitals. "URLs" and "DMs" are one word each.
fn words(name: &str) -> Vec<&str> {
    let chars: Vec<(usize, char)> = name.char_indices().collect();
    let upper = |i: usize| chars.get(i).is_some_and(|(_, c)| c.is_uppercase());
    let plural = |i: usize| chars.get(i).is_some_and(|(_, c)| *c == 's') && (i + 1 == chars.len() || upper(i + 1));
    let (mut words, mut from) = (Vec::new(), 0);
    for i in 1..chars.len() {
        let starts = upper(i) && (!upper(i - 1) || (i + 1 < chars.len() && !upper(i + 1) && !plural(i + 1)));
        if starts {
            words.push(&name[from..chars[i].0]);
            from = chars[i].0;
        }
    }
    words.push(&name[from..]);
    words
}

#[cfg(test)]
mod tests {
    use super::title;

    #[test]
    fn names_read_as_words() {
        for (name, read) in [
            ("BetterGifPicker", "Better GIF Picker"),
            ("ClearURLs", "Clear URLs"),
            ("CopyUserURLs", "Copy User URLs"),
            ("PinDMs", "Pin DMs"),
            ("AutoDNDWhilePlaying", "Auto DND While Playing"),
            ("OnePingPerDM", "One Ping per DM"),
            ("StreamerModeOnStream", "Streamer Mode on Stream"),
            ("OpenInApp", "Open in App"),
            ("CustomRPC", "Custom RPC"),
            ("BlurNSFW", "Blur NSFW"),
            ("USRBG", "USRBG"),
            ("VcNarrator", "VC Narrator"),
            ("IrcColors", "IRC Colors"),
            ("Translate", "Translate"),
            ("", ""),
        ] {
            assert_eq!(title(name), read);
        }
    }

    /// No two plugins read the same, and none has a gap too many.
    #[test]
    fn every_plugin_has_a_title_of_its_own() {
        let titles: Vec<String> = crate::plugins::builtin().iter().map(|p| title(p.meta().name)).collect();
        let all: std::collections::HashSet<_> = titles.iter().collect();
        assert_eq!(all.len(), titles.len());
        assert!(titles.iter().all(|t| !t.contains("  ") && t.split(' ').all(|w| w.len() > 1)), "{titles:?}");
    }
}
