//! "Automatically convert emoticons in your messages to emojis" (Discord's
//! `convert_emoticons`): a ":)" standing by itself is sent as its emoji, not
//! one inside a word, a link or code. The list is Project Phoenix's (see
//! THIRD_PARTY_NOTICES.md).

const EMOTICONS: &[(&[&str], &str)] = &[
    (&[">:(", ">:-(", ">=(", ">=-("], "😠"),
    (&[":\")", ":-\")", "=\")", "=-\")"], "😊"),
    (&["</3", "<\\3"], "💔"),
    (&[":-\\", ":-/", "=-\\", "=-/"], "😕"),
    (&[":'(", ":'-(", ":,(", ":,-(", "='(", "='-(", "=,(", "=,-("], "😢"),
    (&[":(", ":-(", "=(", "=-("], "🙁"),
    (&["<3", "♡"], "❤️"),
    (&["]:(", "]:-(", "]=(", "]=-("], "👿"),
    (&["o:)", "O:)", "o:-)", "O:-)", "0:)", "0:-)", "o=)", "O=)", "o=-)", "O=-)", "0=)", "0=-)"], "😇"),
    (&[":'D", ":'-D", ":,D", ":,-D", "='D", "='-D", "=,D", "=,-D"], "😂"),
    (&[":*", ":-*", "=*", "=-*"], "😗"),
    (&["x-)", "X-)"], "😆"),
    (&[":|", ":-|", "=|", "=-|"], "😐"),
    (&[":o", ":-o", ":O", ":-O", "=o", "=-o", "=O", "=-O"], "😮"),
    (&[":@", ":-@", "=@", "=-@"], "😡"),
    (&[":D", ":-D", "=D", "=-D"], "😄"),
    (&[":')", ":'-)", ":,)", ":,-)", "=')", "='-)", "=,)", "=,-)"], "🥲"),
    (&[":)", ":-)", "=)", "=-)"], "🙂"),
    (&["]:)", "]:-)", "]=)", "]=-)"], "😈"),
    (&[":,'(", ":,'-(", ";(", ";-(", "=,'(", "=,'-("], "😭"),
    (&[":P", ":-P", "=P", "=-P"], "😛"),
    (&["8-)", "B-)"], "😎"),
    (&[",:(", ",:-(", ",=(", ",=-("], "😓"),
    (&[",:)", ",:-)", ",=)", ",=-)"], "😅"),
    (&[":s", ":-S", ":z", ":-Z", ":$", ":-$", "=s", "=-S", "=z", "=-Z", "=$", "=-$"], "😒"),
    (&[";)", ";-)"], "😉"),
];

/// `text` with its emoticons as emoji.
pub fn convert(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut ticks = 0;
    for piece in text.split_inclusive(char::is_whitespace) {
        let word = piece.trim_end_matches(char::is_whitespace);
        let in_code = ticks % 2 == 1 || word.contains('`');
        ticks += word.matches('`').count();
        let emoji = EMOTICONS.iter().find(|(faces, _)| !in_code && faces.contains(&word)).map(|(_, emoji)| *emoji);
        out.push_str(emoji.unwrap_or(word));
        out.push_str(&piece[word.len()..]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::convert;

    #[test]
    fn a_face_by_itself_becomes_its_emoji() {
        assert_eq!(convert("hi :) there"), "hi 🙂 there");
        assert_eq!(convert(":D"), "😄");
        assert_eq!(convert("line\n;)  <3"), "line\n😉  ❤️");
        assert_eq!(convert(""), "");
        assert_eq!(convert("  \n "), "  \n ");
    }

    #[test]
    fn words_links_and_code_stay_as_typed() {
        for text in ["a:)b", "https://example.com/:)", "`:)` and ``` :( ```", "```\n:)\n```", ":smile:", "10:30"] {
            assert_eq!(convert(text), text);
        }
    }
}
