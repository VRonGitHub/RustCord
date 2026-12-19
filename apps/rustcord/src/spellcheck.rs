//! Spell checking for the message box, like Discord's: misspelled words get a
//! red wavy underline, and right-clicking one offers corrections and "Add to
//! Dictionary". On Windows the words come from Windows' own spell checker
//! (the `ISpellChecker` COM API, the same dictionaries Chrome and Discord use
//! on Windows); on Linux from the system's Hunspell dictionaries (the
//! `spellbook` crate). Either way a worker thread checks and the UI only
//! reads a cache.

use eframe::egui;
use std::collections::HashMap;
use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::Sender;
use std::sync::{Mutex, OnceLock};

enum Job {
    Check(String),
    Suggest(String),
    Add(String),
}

#[derive(Default)]
struct Cache {
    /// word → misspelled? (`None`: asked, no answer yet).
    words: HashMap<String, Option<bool>>,
    suggestions: HashMap<String, Vec<String>>,
}

struct Shared {
    cache: Mutex<Cache>,
    jobs: Mutex<Option<Sender<Job>>>,
}

static SHARED: OnceLock<Shared> = OnceLock::new();
/// The user's "Spellcheck" switch (Settings → Text & Images, and the message
/// box's right-click menu).
pub static ENABLED: AtomicBool = AtomicBool::new(true);

fn shared() -> &'static Shared {
    SHARED.get_or_init(|| Shared { cache: Default::default(), jobs: Mutex::new(None) })
}

/// Start the worker (Windows and Linux; elsewhere nothing is ever flagged).
pub fn install(ctx: &egui::Context) {
    #[cfg(any(windows, target_os = "linux"))]
    {
        let (tx, rx) = std::sync::mpsc::channel::<Job>();
        *shared().jobs.lock().unwrap() = Some(tx);
        let ctx = ctx.clone();
        let _ = std::thread::Builder::new().name("spellcheck".into()).spawn(move || {
            #[cfg(windows)]
            win::run(rx, ctx);
            #[cfg(target_os = "linux")]
            linux::run(rx, ctx);
        });
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    let _ = ctx;
}

fn send(job: Job) {
    if let Some(tx) = shared().jobs.lock().unwrap().as_ref() {
        let _ = tx.send(job);
    }
}

/// Byte ranges of the words in `text` worth checking: letters (with inner
/// apostrophes), skipping what Discord doesn't check either — links, mentions
/// and custom emoji (`<…>`), `:shortcodes:`, `code`, slash commands, and
/// anything with digits or underscores in it.
pub fn words(text: &str) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut in_code = false;
    let mut pos = 0;
    for token in text.split_inclusive(char::is_whitespace) {
        let start = pos;
        pos += token.len();
        let tok = token.trim_end();
        let ticks = tok.matches('`').count();
        let was_code = in_code;
        if ticks % 2 == 1 {
            in_code = !in_code;
        }
        if was_code || ticks > 0 || tok.is_empty() {
            continue;
        }
        let skip = tok.contains("://")
            || tok.starts_with("www.")
            || tok.starts_with('<')
            || tok.starts_with('@')
            || tok.starts_with('#')
            || tok.starts_with('/')
            || (tok.starts_with(':') && tok.ends_with(':') && tok.len() > 2)
            || tok.chars().any(|c| c.is_ascii_digit() || c == '_' || c == '@');
        if skip {
            continue;
        }
        // Words inside the token ("well,", "(maybe)", "half-done").
        let mut word_start: Option<usize> = None;
        let chars: Vec<(usize, char)> = tok.char_indices().collect();
        for (k, &(i, c)) in chars.iter().enumerate() {
            let apostrophe = matches!(c, '\'' | '’')
                && word_start.is_some()
                && chars.get(k + 1).is_some_and(|&(_, n)| n.is_alphabetic());
            if c.is_alphabetic() || apostrophe {
                word_start.get_or_insert(i);
            } else if let Some(s) = word_start.take() {
                out.push(start + s..start + i);
            }
        }
        if let Some(s) = word_start {
            out.push(start + s..start + tok.len());
        }
    }
    out
}

/// Byte ranges of the misspelled words in `text`. Words not seen before are
/// sent to the checker and show up a frame or two later. `caret` (a byte
/// offset) is where the user is typing: the word there isn't flagged until
/// they move on, like in a browser.
pub fn misspelled(text: &str, caret: Option<usize>) -> Vec<Range<usize>> {
    if !ENABLED.load(Relaxed) || text.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut ask = Vec::new();
    {
        let mut cache = shared().cache.lock().unwrap();
        for range in words(text) {
            if caret.is_some_and(|c| c >= range.start && c <= range.end) {
                continue;
            }
            let word = &text[range.clone()];
            // Single letters and non-Latin scripts the dictionary can't judge.
            if word.chars().count() < 2 {
                continue;
            }
            match cache.words.get(word) {
                Some(Some(true)) => out.push(range),
                Some(_) => {}
                None => {
                    cache.words.insert(word.to_string(), None);
                    ask.push(word.to_string());
                }
            }
        }
        // (Drafts don't grow this much, but don't keep words forever.)
        if cache.words.len() > 20_000 {
            cache.words.clear();
            cache.suggestions.clear();
        }
    }
    for word in ask {
        send(Job::Check(word));
    }
    out
}

/// Corrections for a misspelled word: `None` until the checker has answered.
pub fn suggestions(word: &str) -> Option<Vec<String>> {
    let cache = shared().cache.lock().unwrap();
    cache.suggestions.get(word).cloned()
}

/// Ask for a word's corrections (the answer lands in [`suggestions`]).
pub fn request_suggestions(word: &str) {
    if shared().cache.lock().unwrap().suggestions.contains_key(word) {
        return;
    }
    send(Job::Suggest(word.to_string()));
}

/// "Add to Dictionary": the word goes into the user's dictionary (Windows'
/// own on Windows, shared with every app that uses its spell checker; on
/// Linux RustCord's personal list in its config folder).
pub fn add_to_dictionary(word: &str) {
    shared().cache.lock().unwrap().words.insert(word.to_string(), Some(false));
    send(Job::Add(word.to_string()));
}

#[cfg(windows)]
mod win {
    use super::{shared, Job};
    use eframe::egui;
    use std::sync::mpsc::Receiver;
    use windows::core::{HSTRING, PWSTR};
    use windows::Win32::Globalization::{GetUserDefaultLocaleName, ISpellChecker, ISpellCheckerFactory, SpellCheckerFactory};
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED};

    /// The checkers for the user's languages: their Windows display language
    /// first, then English (most Discord chat is at least partly English).
    fn checkers() -> Vec<ISpellChecker> {
        let mut out = Vec::new();
        // SAFETY: plain COM calls on this thread's own apartment.
        unsafe {
            let Ok(factory) = CoCreateInstance::<_, ISpellCheckerFactory>(&SpellCheckerFactory, None, CLSCTX_INPROC_SERVER) else {
                log::warn!("spellcheck: Windows' spell checker isn't available");
                return out;
            };
            let mut buf = [0u16; 85];
            let n = GetUserDefaultLocaleName(&mut buf);
            let locale = String::from_utf16_lossy(&buf[..(n.max(1) - 1) as usize]);
            let mut tags = vec![locale];
            for tag in ["en-US", "en-GB"] {
                if !tags.iter().any(|t| t.eq_ignore_ascii_case(tag)) {
                    tags.push(tag.to_string());
                }
            }
            for tag in tags {
                let tag_h = HSTRING::from(tag.as_str());
                if !factory.IsSupported(&tag_h).map(|b| b.as_bool()).unwrap_or(false) {
                    continue;
                }
                if let Ok(checker) = factory.CreateSpellChecker(&tag_h) {
                    log::info!("spellcheck: using Windows' {tag} dictionary");
                    out.push(checker);
                    // One extra English dictionary at most.
                    if out.len() == 2 {
                        break;
                    }
                }
            }
        }
        out
    }

    /// Misspelled in the first (main) language and not a word in any other.
    fn is_misspelled(checkers: &[ISpellChecker], word: &str) -> bool {
        let w = HSTRING::from(word);
        // SAFETY: COM calls with a valid, NUL-terminated string.
        let bad = |c: &ISpellChecker| unsafe {
            let Ok(errors) = c.Check(&w) else { return false };
            // S_OK with an error; S_FALSE and nothing when the word is fine.
            let mut error = None;
            let _ = errors.Next(&mut error);
            error.is_some_and(|e| e.Length().unwrap_or(0) > 0)
        };
        !checkers.is_empty() && checkers.iter().all(bad)
    }

    fn suggest(checkers: &[ISpellChecker], word: &str) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        let w = HSTRING::from(word);
        for c in checkers {
            // SAFETY: COM calls; each returned string is freed with CoTaskMemFree.
            unsafe {
                let Ok(list) = c.Suggest(&w) else { continue };
                loop {
                    let mut item = [PWSTR::null()];
                    let mut fetched = 0u32;
                    let _ = list.Next(&mut item, Some(&mut fetched));
                    if fetched == 0 || item[0].is_null() {
                        break;
                    }
                    if let Ok(s) = item[0].to_string() {
                        if !out.contains(&s) && out.len() < 5 {
                            out.push(s);
                        }
                    }
                    CoTaskMemFree(Some(item[0].0 as *const _));
                }
            }
            if out.len() >= 5 {
                break;
            }
        }
        out
    }

    pub fn run(rx: Receiver<Job>, ctx: egui::Context) {
        // SAFETY: initialises COM for this worker thread only.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        let checkers = checkers();
        while let Ok(job) = rx.recv() {
            match job {
                Job::Check(word) => {
                    let bad = is_misspelled(&checkers, &word);
                    shared().cache.lock().unwrap().words.insert(word, Some(bad));
                }
                Job::Suggest(word) => {
                    let list = suggest(&checkers, &word);
                    shared().cache.lock().unwrap().suggestions.insert(word, list);
                }
                Job::Add(word) => {
                    if let Some(c) = checkers.first() {
                        // SAFETY: COM call with a valid string.
                        if let Err(e) = unsafe { c.Add(&HSTRING::from(word.as_str())) } {
                            log::warn!("spellcheck: couldn't add a word to the dictionary: {e}");
                        }
                    }
                }
            }
            ctx.request_repaint();
        }
    }
}

/// Linux: the system's Hunspell dictionaries, through `spellbook`. Looks for
/// dictionaries for the system language (then one English one) in the usual
/// places (`$DICPATH`, `$XDG_DATA_HOME`, `$XDG_DATA_DIRS`, `/usr/share/hunspell`,
/// `/usr/share/myspell`); "Add to Dictionary" appends to a personal list in
/// RustCord's config folder.
#[cfg(target_os = "linux")]
mod linux {
    use super::{shared, Job};
    use eframe::egui;
    use spellbook::Dictionary;
    use std::io::Write;
    use std::path::{Path, PathBuf};
    use std::sync::mpsc::Receiver;

    struct Checker {
        /// The system language first, then English if there is one.
        dicts: Vec<Dictionary>,
        /// Words the user added, kept in RustCord's config folder.
        personal: Option<PathBuf>,
    }

    /// Where distributions put Hunspell dictionaries (and `DICPATH`, which
    /// Hunspell itself reads).
    fn dictionary_dirs() -> Vec<PathBuf> {
        let mut dirs: Vec<PathBuf> = Vec::new();
        if let Ok(path) = std::env::var("DICPATH") {
            dirs.extend(path.split(':').filter(|d| !d.is_empty()).map(PathBuf::from));
        }
        if let Some(data) = std::env::var("XDG_DATA_HOME").ok().filter(|d| !d.is_empty()) {
            dirs.push(Path::new(&data).join("hunspell"));
            dirs.push(Path::new(&data).join("myspell"));
        }
        if let Some(home) = std::env::var_os("HOME") {
            let home = PathBuf::from(home);
            dirs.push(home.join(".local/share/hunspell"));
            dirs.push(home.join(".local/share/myspell"));
        }
        if let Ok(dirs_env) = std::env::var("XDG_DATA_DIRS") {
            for d in dirs_env.split(':').filter(|d| !d.is_empty()) {
                let d = Path::new(d);
                dirs.push(d.join("hunspell"));
                dirs.push(d.join("myspell"));
                dirs.push(d.join("myspell/dicts"));
            }
        }
        for d in ["/usr/local/share/hunspell", "/usr/local/share/myspell", "/usr/share/hunspell", "/usr/share/myspell", "/usr/share/myspell/dicts"] {
            dirs.push(PathBuf::from(d));
        }
        dirs.sort();
        dirs.dedup();
        dirs
    }

    /// Dictionary names to look for: the system language (`fr_FR`, `fr`),
    /// then English as the extra language, as on Windows.
    fn dictionary_names() -> Vec<String> {
        let mut raw = String::new();
        for key in ["LC_ALL", "LC_MESSAGES", "LANG"] {
            if let Ok(value) = std::env::var(key) {
                if !value.is_empty() {
                    raw = value;
                    break;
                }
            }
        }
        if raw.is_empty() {
            raw = crate::i18n::locale().to_string();
        }
        let stem = raw.split(['.', '@']).next().unwrap_or("").replace('-', "_");
        let lang = stem.split('_').next().unwrap_or("").to_string();
        let mut names = Vec::new();
        for name in [stem, lang, "en_US".to_string(), "en_GB".to_string()] {
            if !name.is_empty() && !names.contains(&name) {
                names.push(name);
            }
        }
        names
    }

    fn personal_file() -> Option<PathBuf> {
        crate::paths::config_dir().map(|dir| dir.join("dictionary.txt"))
    }

    impl Checker {
        fn load() -> Self {
            let dirs = dictionary_dirs();
            let mut dicts: Vec<Dictionary> = Vec::new();
            let mut languages: Vec<String> = Vec::new();
            for name in dictionary_names() {
                if dicts.len() >= 2 {
                    break;
                }
                let language = name.split('_').next().unwrap_or("").to_lowercase();
                if languages.contains(&language) {
                    continue;
                }
                let pair = dirs.iter().find_map(|dir| {
                    let aff = dir.join(format!("{name}.aff"));
                    let dic = dir.join(format!("{name}.dic"));
                    (aff.is_file() && dic.is_file()).then_some((aff, dic))
                });
                let Some((aff_path, dic_path)) = pair else { continue };
                let (Ok(aff), Ok(dic)) = (std::fs::read_to_string(&aff_path), std::fs::read_to_string(&dic_path)) else {
                    continue;
                };
                match Dictionary::new(&aff, &dic) {
                    Ok(dict) => {
                        log::info!("spellcheck: using Hunspell dictionary {name} ({})", aff_path.display());
                        dicts.push(dict);
                        languages.push(language);
                    }
                    Err(e) => log::warn!("spellcheck: couldn't load {name}: {e}"),
                }
            }
            let personal = personal_file();
            if let Some(first) = dicts.first_mut() {
                if let Some(path) = &personal {
                    for word in std::fs::read_to_string(path).unwrap_or_default().lines() {
                        let word = word.trim();
                        if !word.is_empty() {
                            let _ = first.add(word);
                        }
                    }
                }
            }
            if dicts.is_empty() {
                log::info!("spellcheck: no Hunspell dictionary found (install hunspell-fr, hunspell-en_us…)");
            }
            Self { dicts, personal }
        }

        /// Misspelled in every dictionary (the main language, and English).
        fn is_misspelled(&self, word: &str) -> bool {
            !self.dicts.is_empty() && self.dicts.iter().all(|dict| !dict.check(word))
        }

        fn suggest(&self, word: &str) -> Vec<String> {
            let mut out = Vec::new();
            for dict in &self.dicts {
                let mut found = Vec::new();
                dict.suggest(word, &mut found);
                for suggestion in found {
                    if !out.contains(&suggestion) && out.len() < 5 {
                        out.push(suggestion);
                    }
                }
                if out.len() >= 5 {
                    break;
                }
            }
            out
        }

        fn add(&mut self, word: &str) {
            let Some(first) = self.dicts.first_mut() else { return };
            if let Err(e) = first.add(word) {
                log::warn!("spellcheck: couldn't add \"{word}\": {e}");
                return;
            }
            let Some(path) = &self.personal else { return };
            if let Some(dir) = path.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            match std::fs::OpenOptions::new().create(true).append(true).open(path) {
                Ok(mut file) => {
                    let _ = writeln!(file, "{word}");
                }
                Err(e) => log::warn!("spellcheck: couldn't save a word: {e}"),
            }
        }
    }

    pub fn run(rx: Receiver<Job>, ctx: egui::Context) {
        let mut checker = Checker::load();
        while let Ok(job) = rx.recv() {
            match job {
                Job::Check(word) => {
                    let bad = checker.is_misspelled(&word);
                    shared().cache.lock().unwrap().words.insert(word, Some(bad));
                }
                Job::Suggest(word) => {
                    let list = checker.suggest(&word);
                    shared().cache.lock().unwrap().suggestions.insert(word, list);
                }
                Job::Add(word) => checker.add(&word),
            }
            ctx.request_repaint();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::words;

    fn list(text: &str) -> Vec<&str> {
        words(text).into_iter().map(|r| &text[r]).collect()
    }

    #[test]
    fn splits_words_and_keeps_apostrophes() {
        assert_eq!(list("I've never, (ever) been half-done."), ["I've", "never", "ever", "been", "half", "done"]);
        assert_eq!(list("rock 'n' roll"), ["rock", "n", "roll"]);
    }

    #[test]
    fn skips_links_mentions_emoji_and_code() {
        assert_eq!(list("see https://example.com/teh now"), ["see", "now"]);
        assert_eq!(list("hi <@123> and <:blob:42> :smile: ok"), ["hi", "and", "ok"]);
        assert_eq!(list("run `cargo biuld` then `x y z` done"), ["run", "then", "done"]);
        assert_eq!(list("/giphy teh"), ["teh"]);
        assert_eq!(list("user_name b4 word"), ["word"]);
    }
}
