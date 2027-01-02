//! Writing one: only on the maintainer's PC, which has the secret half of [`KEY`], sealed to
//! their Windows account (`rustcord-sign keygen message`). RustCord signs the message and hands
//! it to GitHub's own program, `gh`, which is logged in there: it starts the Website workflow,
//! which checks the message and puts it on rustcord.app. RustCord sees no GitHub login, and
//! there is no address that takes messages in.

use super::{now, signed_bar, signed_invitation, signed_invite, signed_text, BarColor, Mailbox, TeamMessage, KEY};
use ed25519_dalek::{Signer, SigningKey};
use eframe::egui;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{atomic::Ordering::Relaxed, Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// How long a message can stay up, as the page offers it; any other time can be typed.
pub const TIMES: [&str; 6] = ["15 minutes", "30 minutes", "1 hour", "3 hours", "8 hours", "24 hours"];
/// How long `gh` gets, and then the website, before the page says something went wrong.
const GH: Duration = Duration::from_secs(60);
const SITE: Duration = Duration::from_secs(8 * 60);

#[derive(Clone, Default, PartialEq)]
pub enum Progress {
    #[default]
    Idle,
    /// On its way to the website.
    Sending,
    /// On the website (true: a message; false: the last one was taken back).
    Up(bool),
    Failed(String),
}

/// How long a message stays up, in seconds, from what was picked or typed. None for what isn't
/// a time, or one too short or too long.
pub fn stay(typed: &str) -> Option<u64> {
    crate::time_query::seconds(typed).filter(|s| (super::SHORTEST..=super::LONGEST).contains(s))
}

/// The server a message's "Join Server" button leads to.
#[derive(Clone, Default, PartialEq)]
pub enum Invite {
    /// No button.
    #[default]
    None,
    /// RustCord's own.
    Community,
    /// The link that is typed.
    Typed,
}

/// Settings → Team Messages.
#[derive(Default)]
pub struct Desk {
    pub draft: String,
    /// It's asked in a window with Yes and No, not shown in the bar.
    pub question: bool,
    /// The bar also shows to people who are in the server its button leads to. (Chosen anew for
    /// every message.)
    pub members_too: bool,
    /// How long it stays up is typed, not one of [`TIMES`].
    pub custom: bool,
    pub invite: Invite,
    pub invite_link: String,
    /// The last change of that link: it's looked up once the typing stops.
    pub typed: Option<Instant>,
    /// "Send this to everyone?" is up.
    pub confirm: bool,
    progress: Arc<Mutex<Progress>>,
}

impl Desk {
    pub fn progress(&self) -> Progress {
        self.progress.lock().map(|p| p.clone()).unwrap_or_default()
    }

    /// Send `message` to everyone, to stay up for `stay` seconds; one without a text takes the
    /// last message back.
    pub fn send(&self, mut message: TeamMessage, stay: u64, mailbox: &Mailbox, ctx: &egui::Context) {
        let last = mailbox.newest();
        // (Later than the last one, whatever the clock says, or nobody would take it in.)
        message.sent = now().max(mailbox.seen.load(Relaxed) + 1);
        // (A message taken back stays taken back until it would have ended.)
        message.until = if message.text.is_empty() { last.map_or(message.sent, |m| m.until) } else { message.sent + stay };
        let (mailbox, progress, ctx) = (mailbox.clone(), self.progress.clone(), ctx.clone());
        let set = move |to| {
            if let Ok(mut p) = progress.lock() {
                *p = to;
            }
            ctx.request_repaint();
        };
        set(Progress::Sending);
        let done = set.clone();
        let spawned = std::thread::Builder::new().name("team-message".into()).spawn(move || {
            done(match deliver(&message, &mailbox) {
                Ok(()) => Progress::Up(!message.text.is_empty()),
                Err(e) => Progress::Failed(e),
            })
        });
        if let Err(e) = spawned {
            set(Progress::Failed(e.to_string()));
        }
    }
}

/// Whether this PC has the key. (Looked up once.)
pub fn able() -> bool {
    static ABLE: OnceLock<bool> = OnceLock::new();
    *ABLE.get_or_init(|| key().is_some())
}

/// The secret key, read from its file each time it's needed. None for one that isn't [`KEY`]'s.
fn key() -> Option<SigningKey> {
    if !cfg!(windows) {
        return None;
    }
    let file = PathBuf::from(std::env::var_os("USERPROFILE")?).join(".rustcord-release").join("message-key");
    let secret: [u8; 32] = crate::cache::unseal_bare(&std::fs::read(file).ok()?)?.try_into().ok()?;
    Some(SigningKey::from_bytes(&secret)).filter(|key| key.verifying_key().to_bytes() == KEY)
}

fn deliver(message: &TeamMessage, mailbox: &Mailbox) -> Result<(), String> {
    let key = key().ok_or("The key isn't on this PC")?;
    let signature = |what: String| -> String { key.sign(what.as_bytes()).to_bytes().iter().map(|b| format!("{b:02x}")).collect() };
    let (sent, until, text, color) = (message.sent, message.until, &message.text, message.color.name());
    let (invite, question) = (message.invite.as_deref(), message.question);
    let (place, entry) = match message.server.filter(|_| message.outside) {
        Some(server) => {
            let signature = signature(signed_invitation(sent, until, server, invite.unwrap_or_default(), question, color, text));
            ("invitation", serde_json::json!({ "sent": sent, "until": until, "text": text, "server": server.to_string(), "invite": invite, "question": question, "color": color, "signature": signature }))
        }
        None => {
            let mut entry = serde_json::json!({ "sent": sent, "until": until, "text": text, "signature": signature(signed_text(sent, until, text)) });
            if let Some(code) = invite {
                entry["invite"] = serde_json::json!({ "code": code, "signature": signature(signed_invite(sent, until, code, text)) });
            }
            if message.color != BarColor::default() || message.server.is_some() {
                let server = message.server.map(|server| server.to_string()).unwrap_or_default();
                let signature = signature(signed_bar(sent, until, color, &server, text));
                entry["bar"] = serde_json::json!({ "color": color, "server": server, "signature": signature });
            }
            ("message", entry)
        }
    };
    drop(key);
    // (What nobody would accept isn't sent.)
    super::read(&serde_json::json!({ place: &entry }), &KEY, now()).filter(|read| read == message).ok_or("RustCord wouldn't accept this message itself")?;
    publish(&serde_json::json!({ "message": entry.to_string() }).to_string())?;
    log::info!("team message: handed to GitHub");
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| e.to_string())?;
    let client = discord::trust::client().user_agent("RustCord").build().map_err(|e| e.to_string())?;
    let start = Instant::now();
    while start.elapsed() < SITE {
        if let Some(file) = runtime.block_on(crate::updater::newest_file(&client)) {
            mailbox.receive(&file);
            if mailbox.newest().is_some_and(|newest| *newest == *message) {
                return Ok(());
            }
        }
        std::thread::sleep(Duration::from_secs(10));
    }
    Err("It isn't on rustcord.app after 8 minutes. The Website workflow on GitHub (Actions) says why".into())
}

/// Start the Website workflow with `inputs` (JSON), through `gh`.
fn publish(inputs: &str) -> Result<(), String> {
    // Dev aid: write them to this file instead.
    if let Ok(file) = crate::diagnostics::dev_var("RUSTCORD_DEV_PUBLISH") {
        return std::fs::write(file, inputs).map_err(|e| e.to_string());
    }
    // (By its full path, not whatever PATH finds.)
    let programs = std::env::var_os("ProgramFiles").unwrap_or_default();
    let mut gh = Command::new(Path::new(&programs).join("GitHub CLI").join("gh.exe"));
    gh.args(["workflow", "run", "website.yml", "--repo", "github.com/VRonGitHub/RustCord", "--ref", "main", "--json"]);
    gh.env("GH_PROMPT_DISABLED", "1").stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        gh.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let mut child = gh.spawn().map_err(|e| format!("Couldn't start GitHub's program, gh ({e})"))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(inputs.as_bytes()).map_err(|e| e.to_string())?;
    }
    let start = Instant::now();
    let status = loop {
        match child.try_wait().map_err(|e| e.to_string())? {
            Some(status) => break status,
            None if start.elapsed() > GH => {
                let _ = child.kill();
                return Err("GitHub didn't answer".into());
            }
            None => std::thread::sleep(Duration::from_millis(100)),
        }
    };
    if status.success() {
        return Ok(());
    }
    let mut why = String::new();
    if let Some(stderr) = child.stderr.take() {
        let _ = stderr.take(2000).read_to_string(&mut why);
    }
    Err(format!("GitHub said no: {}", why.lines().next().unwrap_or("no reason given")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_stays_up_from_ten_minutes_to_a_week() {
        // Everything the page offers is one it can send.
        for time in TIMES {
            assert!(stay(time).is_some(), "{time}");
        }
        assert_eq!(stay("10 minutes"), Some(600));
        assert_eq!(stay("7 days"), Some(super::super::LONGEST));
        for no in ["9 minutes", "8 days", "1 month", "0 hours", "", "later"] {
            assert_eq!(stay(no), None, "{no:?}");
        }
    }
}
