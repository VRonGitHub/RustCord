//! Spell checking for the message box, like Discord's: misspelled words get a
//! red wavy underline, and right-clicking one offers corrections and "Add to
//! Dictionary". On Windows the words come from Windows' own spell checker
//! (the `ISpellChecker` COM API, the same dictionaries Chrome and Discord use
//! on Windows); on Linux from the system's Hunspell dictionaries (the
//! `spellbook` crate); on macOS from AppKit's `NSSpellChecker`. On Windows and
//! Linux a worker thread checks; macOS answers on the UI thread, where AppKit
//! wants it. Either way the UI only reads a cache.

use eframe::egui;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::Sender;
use std::sync::{Mutex, OnceLock};

#[cfg_attr(not(windows), allow(dead_code))]
enum Job {
    Check(String),
    Suggest(String),
    Add(String),
    #[cfg(target_os = "linux")]
    Remove(String),
}

#[derive(Default)]
struct Cache {
    /// word → misspelled? (`None`: asked, no answer yet).
    words: HashMap<String, Option<bool>>,
    suggestions: HashMap<String, Vec<String>>,
    /// Words whose corrections were asked for (the menu asks each frame).
    asked: HashSet<String>,
    #[cfg(target_os = "linux")]
    personal: HashSet<String>,
    error: Option<String>,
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

/// Start the worker (Windows and Linux; macOS needs none; elsewhere nothing
/// is ever flagged).
pub fn install(ctx: &egui::Context) {
    #[cfg(any(windows, target_os = "linux"))]
    {
        let (tx, rx) = std::sync::mpsc::channel::<Job>();
        *shared().jobs.lock().unwrap() = Some(tx);
        let ctx = ctx.clone();
        if let Err(e) = std::thread::Builder::new().name("spellcheck".into()).spawn(move || {
            #[cfg(windows)]
            win::run(rx, ctx);
            #[cfg(target_os = "linux")]
            linux::run(rx, ctx);
        }) {
            *shared().jobs.lock().unwrap() = None;
            report_error(e);
        }
    }
    #[cfg(target_os = "macos")]
    let _ = mac::CTX.set(ctx.clone());
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    let _ = ctx;
}

fn send(job: Job) {
    #[cfg(target_os = "macos")]
    if mac::CTX.get().is_some() {
        mac::answer(job);
        return;
    }
    let mut jobs = shared().jobs.lock().unwrap();
    if jobs.as_ref().is_some_and(|tx| tx.send(job).is_err()) {
        // (Said once: with no worker left, nothing more is asked of it.)
        *jobs = None;
        drop(jobs);
        report_error("it stopped working");
    }
}

fn report_error(error: impl std::fmt::Display) {
    log::warn!("spellcheck: {error}");
    shared().cache.lock().unwrap().error = Some(error.to_string());
}

/// What went wrong since the last call, for the app to show.
pub fn take_error() -> Option<String> {
    shared().cache.lock().unwrap().error.take()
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
            cache.asked.clear();
        }
    }
    for word in ask {
        send(Job::Check(word));
    }
    out
}

/// The word a right-click at `at` (a byte offset) landed on, asked about if
/// it wasn't yet: also the one under the caret, which [`misspelled`] skips.
pub fn menu_word(text: &str, at: usize) -> Option<Range<usize>> {
    if !ENABLED.load(Relaxed) {
        return None;
    }
    let range = words(text).into_iter().find(|r| at >= r.start && at <= r.end)?;
    let word = &text[range.clone()];
    if word.chars().nth(1).is_none() {
        return None;
    }
    if !shared().cache.lock().unwrap().words.contains_key(word) {
        send(Job::Check(word.to_string()));
    }
    Some(range)
}

/// The checker has answered that `word` is misspelled.
pub fn flagged(word: &str) -> bool {
    shared().cache.lock().unwrap().words.get(word) == Some(&Some(true))
}

/// `word` is one the user added themselves (known on Linux, where RustCord
/// keeps the list; Windows and macOS manage theirs).
pub fn personal(word: &str) -> bool {
    #[cfg(target_os = "linux")]
    return shared().cache.lock().unwrap().personal.contains(word);
    #[cfg(not(target_os = "linux"))]
    {
        let _ = word;
        false
    }
}

/// "Remove from Dictionary", the way back from "Add to Dictionary".
#[cfg(target_os = "linux")]
pub fn remove_from_dictionary(word: &str) {
    send(Job::Remove(word.to_string()));
}

/// Corrections for a misspelled word: `None` until the checker has answered.
pub fn suggestions(word: &str) -> Option<Vec<String>> {
    let cache = shared().cache.lock().unwrap();
    cache.suggestions.get(word).cloned()
}

/// Ask for a word's corrections, once (the answer lands in [`suggestions`]).
pub fn request_suggestions(word: &str) {
    if !shared().cache.lock().unwrap().asked.insert(word.to_string()) {
        return;
    }
    send(Job::Suggest(word.to_string()));
}

/// "Add to Dictionary": the word goes into the user's dictionary (Windows' or
/// the Mac's own, shared with every app that uses its spell checker; on Linux
/// RustCord's personal list in its config folder).
pub fn add_to_dictionary(word: &str) {
    #[cfg(not(target_os = "linux"))]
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

/// macOS: AppKit's `NSSpellChecker`, the checker every Mac app shares: the
/// languages set in System Settings (it picks the one a word is in), and
/// "Learn Spelling" for "Add to Dictionary". Called on the UI thread, as
/// AppKit wants; one word takes microseconds.
#[cfg(target_os = "macos")]
mod mac {
    use super::{shared, Job};
    use eframe::egui;
    use objc2_app_kit::NSSpellChecker;
    use objc2_foundation::{NSRange, NSString};
    use std::sync::OnceLock;

    /// Set by `install`: repaints once an answer is in the cache.
    pub static CTX: OnceLock<egui::Context> = OnceLock::new();

    pub fn answer(job: Job) {
        let checker = NSSpellChecker::sharedSpellChecker();
        match job {
            Job::Check(word) => {
                let bad = checker.checkSpellingOfString_startingAt(&NSString::from_str(&word), 0).length > 0;
                shared().cache.lock().unwrap().words.insert(word, Some(bad));
            }
            Job::Suggest(word) => {
                let text = NSString::from_str(&word);
                let range = NSRange::new(0, text.length());
                let guesses = checker.guessesForWordRange_inString_language_inSpellDocumentWithTag(range, &text, None, 0);
                let list: Vec<String> = guesses.map(|g| g.to_vec().iter().take(5).map(|s| s.to_string()).collect()).unwrap_or_default();
                shared().cache.lock().unwrap().suggestions.insert(word, list);
            }
            Job::Add(word) => checker.learnWord(&NSString::from_str(&word)),
        }
        if let Some(ctx) = CTX.get() {
            ctx.request_repaint();
        }
    }
}

/// The system's Hunspell dictionaries plus RustCord's personal list.
#[cfg(target_os = "linux")]
mod linux {
    use super::{shared, Job};
    use eframe::egui;
    use spellbook::Dictionary;
    use std::io::{self, Read, Write};
    use std::path::{Path, PathBuf};
    use std::sync::mpsc::Receiver;

    struct Checker {
        /// The system language first, then English if there is one.
        dicts: Vec<Dictionary>,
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

    /// The biggest Hunspell files are a few MiB; past this a file is no
    /// dictionary (`DICPATH` can point anywhere).
    const MAX_DICTIONARY: u64 = 64 << 20;
    /// The personal list: words added one at a time, never this many.
    const MAX_PERSONAL: u64 = 1 << 20;

    fn personal_file() -> Option<PathBuf> {
        crate::paths::config_dir().map(|dir| dir.join("dictionary.txt"))
    }

    fn read_capped(path: &Path, max: u64) -> io::Result<String> {
        let mut text = String::new();
        std::fs::File::open(path)?.take(max + 1).read_to_string(&mut text)?;
        if text.len() as u64 > max {
            return Err(io::Error::other("Dictionary too large"));
        }
        Ok(text)
    }

    fn edit_personal(path: &Path, word: &str, add: bool) -> io::Result<()> {
        if !personal_word(word) {
            return Err(io::Error::other("Invalid dictionary word"));
        }
        let mut text = match read_capped(path, MAX_PERSONAL) {
            Err(e) if add && e.kind() == io::ErrorKind::NotFound => String::new(),
            result => result?,
        };
        if add {
            if text.lines().any(|line| line.trim() == word) {
                return Ok(());
            }
            if !text.is_empty() && !text.ends_with('\n') {
                text.push('\n');
            }
            text.push_str(word);
            text.push('\n');
            if text.len() as u64 > MAX_PERSONAL {
                return Err(io::Error::other("Personal dictionary full"));
            }
        } else {
            let kept: String = text.split_inclusive('\n').filter(|line| line.trim() != word).collect();
            if kept.len() == text.len() {
                return Err(io::Error::other("Word missing from personal dictionary"));
            }
            text = kept;
        }
        let dir = path.parent().ok_or_else(|| io::Error::other("Missing dictionary directory"))?;
        std::fs::create_dir_all(dir)?;
        let mut temp = tempfile::NamedTempFile::new_in(dir)?;
        temp.write_all(text.as_bytes())?;
        temp.as_file().sync_all()?;
        temp.persist(path).map_err(|e| e.error)?;
        Ok(())
    }

    /// A word worth keeping in the personal list.
    fn personal_word(word: &str) -> bool {
        !word.is_empty() && word.len() <= 100 && !word.chars().any(char::is_whitespace)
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
                let (aff, dic) = match (read_capped(&aff_path, MAX_DICTIONARY), read_capped(&dic_path, MAX_DICTIONARY)) {
                    (Ok(aff), Ok(dic)) => (aff, dic),
                    (Err(e), _) | (_, Err(e)) => {
                        log::warn!("spellcheck: couldn't read {name}: {e}");
                        continue;
                    }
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
            let mut personal = std::collections::HashSet::new();
            if let Some(path) = personal_file() {
                match read_capped(&path, MAX_PERSONAL) {
                    Ok(text) => {
                        for word in text.lines().map(str::trim).filter(|w| personal_word(w)) {
                            if let Some(first) = dicts.first_mut() {
                                if let Err(e) = first.add(word) {
                                    super::report_error(e);
                                    continue;
                                }
                            }
                            personal.insert(word.to_string());
                        }
                    }
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                    Err(e) => super::report_error(e),
                }
            }
            shared().cache.lock().unwrap().personal = personal;
            if dicts.is_empty() {
                log::info!("spellcheck: no Hunspell dictionary found (install hunspell-fr, hunspell-en_us…)");
            }
            Self { dicts }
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

        fn edit(&mut self, word: &str, add: bool) {
            let result = personal_file().ok_or_else(|| io::Error::other("No configuration directory"))
                .and_then(|path| edit_personal(&path, word, add));
            if let Err(e) = result {
                super::report_error(e);
                return;
            }
            // Reload on the worker so forgetting a word never removes a system dictionary entry.
            *self = Self::load();
            let mut cache = shared().cache.lock().unwrap();
            cache.words.clear();
            cache.suggestions.clear();
            cache.asked.clear();
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn dictionary_edits_preserve_empty_unreadable_and_oversized_files() {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("dictionary.txt");
            assert!(edit_personal(&path, "missing", false).is_err());
            assert!(!path.exists());
            for data in [vec![], vec![0xff], vec![b'x'; MAX_PERSONAL as usize + 1], b"Keep\n".to_vec()] {
                std::fs::write(&path, &data).unwrap();
                assert!(edit_personal(&path, "missing", false).is_err());
                assert!(edit_personal(&path, "", true).is_err());
                assert_eq!(std::fs::read(&path).unwrap(), data);
            }
        }

        #[test]
        fn dictionary_removal_only_forgets_the_chosen_word() {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("dictionary.txt");
            std::fs::write(&path, "RustCord\r\nRust\r\nRustCord\nRustcord").unwrap();
            edit_personal(&path, "RustCord", false).unwrap();
            assert_eq!(std::fs::read_to_string(&path).unwrap(), "Rust\r\nRustcord");
            edit_personal(&path, "l’été", true).unwrap();
            edit_personal(&path, "l’été", true).unwrap();
            assert_eq!(std::fs::read_to_string(&path).unwrap(), "Rust\r\nRustcord\nl’été\n");
            for word in ["Rust", "Rustcord", "l’été"] {
                edit_personal(&path, word, false).unwrap();
            }
            assert!(std::fs::read(&path).unwrap().is_empty());
        }
    }

    pub fn run(rx: Receiver<Job>, ctx: egui::Context) {
        // Loaded at the first word, so a switched-off spell checker costs no
        // memory.
        let mut loaded: Option<Checker> = None;
        while let Ok(job) = rx.recv() {
            let checker = loaded.get_or_insert_with(Checker::load);
            match job {
                Job::Check(word) => {
                    let bad = checker.is_misspelled(&word);
                    shared().cache.lock().unwrap().words.insert(word, Some(bad));
                }
                Job::Suggest(word) => {
                    let list = checker.suggest(&word);
                    shared().cache.lock().unwrap().suggestions.insert(word, list);
                }
                Job::Add(word) => checker.edit(&word, true),
                Job::Remove(word) => checker.edit(&word, false),
            }
            ctx.request_repaint();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{menu_word, words};

    fn list(text: &str) -> Vec<&str> {
        words(text).into_iter().map(|r| &text[r]).collect()
    }

    #[test]
    fn splits_words_and_keeps_apostrophes() {
        assert_eq!(list("I've never, (ever) been half-done."), ["I've", "never", "ever", "been", "half", "done"]);
        assert_eq!(list("rock 'n' roll"), ["rock", "n", "roll"]);
    }

    #[test]
    fn the_menu_takes_the_word_clicked_on() {
        assert_eq!(menu_word("well, RustCord it is", 8), Some(6..14));
        assert_eq!(menu_word("well, RustCord it is", 14), Some(6..14), "its end counts, where the caret sits after typing");
        assert_eq!(menu_word("see https://example.com/teh", 12), None);
        assert_eq!(menu_word("a word", 0), None, "single letters aren't checked");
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
