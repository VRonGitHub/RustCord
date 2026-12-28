//! App Lock: a password in front of RustCord's window, at start and after
//! some minutes without input. The Discord session stays connected.
//!
//! It is a screen lock, not encryption: it keeps someone at your desk out of
//! the window, not a program (or person) that can already read your files or
//! your keyring. Only an Argon2id hash of the password is stored, in the
//! system keyring.

use argon2::{
    password_hash::{phc::PasswordHash, PasswordHasher, PasswordVerifier},
    Argon2,
};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};

const SERVICE: &str = "RustCord";
const ENTRY: &str = "app-lock-password";
const MIN_PASSWORD_CHARS: usize = 8;
/// Wrong passwords in a row before each further try has to wait.
const FREE_TRIES: u32 = 5;
const RETRY_WAIT: Duration = Duration::from_secs(30);

/// For notifications, which are also made away from the UI thread.
static LOCKED: AtomicBool = AtomicBool::new(false);

pub fn is_locked() -> bool {
    LOCKED.load(Ordering::Relaxed)
}

fn credential() -> Result<keyring::Entry, String> {
    keyring::Entry::new(SERVICE, ENTRY).map_err(|e| e.to_string())
}

fn hash(password: &str) -> Result<String, String> {
    if password.chars().count() < MIN_PASSWORD_CHARS {
        return Err("The password needs at least 8 characters.".into());
    }
    // (A random salt is made for each hash.)
    Argon2::default().hash_password(password.as_bytes()).map(|h| h.to_string()).map_err(|e| e.to_string())
}

fn matches(stored: &str, password: &str) -> Result<bool, String> {
    let parsed = PasswordHash::new(stored).map_err(|e| e.to_string())?;
    Ok(Argon2::default().verify_password(password.as_bytes(), &parsed).is_ok())
}

pub fn has_password() -> Result<bool, String> {
    match credential()?.get_password() {
        Ok(_) => Ok(true),
        Err(keyring::Error::NoEntry) => Ok(false),
        Err(e) => Err(e.to_string()),
    }
}

pub fn set_password(password: &str) -> Result<(), String> {
    let hash = hash(password)?;
    credential()?.set_password(&hash).map_err(|e| e.to_string())
}

pub fn verify_password(password: &str) -> Result<bool, String> {
    let stored = credential()?.get_password().map_err(|e| e.to_string())?;
    matches(&stored, password)
}

pub fn remove_password() -> Result<(), String> {
    match credential()?.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(e) => Err(e.to_string()),
    }
}

/// What the running app keeps about the lock.
pub struct LockState {
    locked: bool,
    /// Whether the keyring was asked if there is a password at all.
    pub checked: bool,
    /// Notifications already on screen were taken down for this lock.
    pub sealed: bool,
    last_input: (Instant, SystemTime),
    failures: u32,
    retry_at: Option<Instant>,
    /// The lock screen's password box and what it last said.
    pub entry: String,
    pub error: Option<String>,
    /// Settings → System → Security's boxes and what they last said.
    pub current: String,
    pub new: String,
    pub confirm: String,
    pub message: Option<String>,
}

impl LockState {
    pub fn new(locked: bool) -> Self {
        LOCKED.store(locked, Ordering::Relaxed);
        Self {
            locked,
            checked: false,
            sealed: false,
            last_input: (Instant::now(), SystemTime::now()),
            failures: 0,
            retry_at: None,
            entry: String::new(),
            error: None,
            current: String::new(),
            new: String::new(),
            confirm: String::new(),
            message: None,
        }
    }

    pub fn locked(&self) -> bool {
        self.locked
    }

    pub fn lock(&mut self) {
        self.locked = true;
        self.sealed = false;
        self.clear_boxes();
        LOCKED.store(true, Ordering::Relaxed);
    }

    pub fn unlock(&mut self) {
        self.locked = false;
        self.failures = 0;
        self.retry_at = None;
        self.error = None;
        self.clear_boxes();
        self.touch();
        LOCKED.store(false, Ordering::Relaxed);
    }

    pub fn clear_boxes(&mut self) {
        self.entry.clear();
        self.current.clear();
        self.new.clear();
        self.confirm.clear();
    }

    pub fn touch(&mut self) {
        self.last_input = (Instant::now(), SystemTime::now());
    }

    /// No input for `minutes` (0: never). The clock on the wall counts too:
    /// the other one stops while some computers sleep.
    pub fn idle_for(&self, minutes: u8) -> bool {
        let idle = self.last_input.0.elapsed().max(self.last_input.1.elapsed().unwrap_or_default());
        minutes > 0 && idle >= Duration::from_secs(u64::from(minutes) * 60)
    }

    /// Seconds left before another try.
    pub fn wait(&self) -> Option<u64> {
        let left = self.retry_at?.saturating_duration_since(Instant::now());
        (!left.is_zero()).then(|| left.as_secs() + 1)
    }

    pub fn wrong_password(&mut self) {
        self.failures += 1;
        self.entry.clear();
        self.error = Some("Wrong password.".into());
        if self.failures >= FREE_TRIES {
            self.retry_at = Some(Instant::now() + RETRY_WAIT);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_same_password_matches() {
        let stored = hash("correct horse").unwrap();
        assert!(stored.starts_with("$argon2id$"));
        assert_eq!(matches(&stored, "correct horse"), Ok(true));
        assert_eq!(matches(&stored, "correct Horse"), Ok(false));
        assert_ne!(stored, hash("correct horse").unwrap(), "each hash has its own salt");
        assert!(matches("not a hash", "x").is_err());
    }

    #[test]
    fn short_passwords_are_refused_by_characters_not_bytes() {
        assert!(hash("ñññññññ").is_err());
        assert!(hash("ññññññññ").is_ok());
    }

    #[test]
    fn idle_and_retry_limits() {
        let mut s = LockState::new(false);
        assert!(!s.idle_for(1));
        s.last_input = (Instant::now(), SystemTime::now() - Duration::from_secs(61));
        assert!(s.idle_for(1) && !s.idle_for(2) && !s.idle_for(0));
        for _ in 0..FREE_TRIES - 1 {
            s.wrong_password();
        }
        assert_eq!(s.wait(), None);
        s.wrong_password();
        assert!(s.wait().is_some());
        s.unlock();
        assert_eq!(s.wait(), None);
    }
}
