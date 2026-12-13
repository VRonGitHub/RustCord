//! The login screen: Discord's real login page in an embedded webview
//! (WebView2 on Windows). Adapted from Serein's `LoginView`
//! (crates/platform/src/lib.rs), MIT OR Apache-2.0.
//!
//! The page is incognito (nothing persists), navigation is locked to
//! discord.com and hCaptcha, links that lead elsewhere open in the browser,
//! downloads are refused, and the token only comes back over IPC messages
//! carrying a random per-session prefix.
//!
//! The page's requests to Discord's API are RustCord's: the page passes each
//! one on over IPC, RustCord makes it on its own connection to discord.com
//! (`discord::http::page_request`) and the answer goes back to the page with
//! [`LoginView::deliver_answers`]. So Discord hands the login to the client
//! that then uses it, not to the page's browser engine (#153). An answer that
//! carries the login is read here and never reaches the page.

use eframe::egui;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{channel, sync_channel, Receiver, SyncSender};
use std::sync::Arc;
use wry::dpi::{PhysicalPosition, PhysicalSize};
use wry::raw_window_handle::HasWindowHandle;
use wry::{WebView, WebViewBuilder};

/// The biggest request the page may pass on (a captcha's answer and a login
/// form are a few KB; `login-handoff.js` keeps to the same limit).
const MAX_PAGE_REQUEST: usize = 256 * 1024;
/// The page's requests under way at once (it makes a handful).
const MAX_IN_FLIGHT: usize = 24;
/// Answers handed to the page per frame (the rest in the next one).
const ANSWERS_PER_FRAME: usize = 16;

/// A request the page passes on, and the name its answer goes back under
/// (the page load's random tag and a number).
#[derive(serde::Deserialize)]
struct PageCall {
    id: String,
    #[serde(flatten)]
    request: discord::http::PageRequest,
}

/// What goes back to the page for one of its requests.
enum Reply {
    Answer(discord::http::PageAnswer),
    /// It failed, as a browser's request does when it can't reach the site.
    Failed,
    /// It signed in: the login is RustCord's, and the page gets no answer.
    Held,
}

/// Where a request's answer goes, and what it may do there.
#[derive(Clone)]
struct Answers {
    send: std::sync::mpsc::Sender<(String, Reply)>,
    tokens: SyncSender<String>,
    /// The page may still ask Discord for things: not once the login is
    /// RustCord's, nor once the page is retired.
    live: Arc<AtomicBool>,
    in_flight: Arc<AtomicUsize>,
    ctx: egui::Context,
}

impl Answers {
    fn reply(&self, id: String, reply: Reply) {
        let _ = self.send.send((id, reply));
        self.ctx.request_repaint();
    }

    /// Discord answered the page's request to `url`.
    fn answered(&self, id: String, url: &str, answer: Result<discord::http::PageAnswer, String>) {
        self.in_flight.fetch_sub(1, Ordering::Relaxed);
        if !self.live.load(Ordering::Relaxed) {
            return;
        }
        let reply = match answer {
            Ok(a) => match a.login(url) {
                Some(login) => {
                    self.live.store(false, Ordering::Relaxed);
                    if let Some(locale) = &login.locale {
                        // (Before the login itself goes: its requests carry it.)
                        discord::http::set_account_locale(locale);
                    }
                    if !login.required_actions.is_empty() {
                        log::info!("login page: Discord's login answer lists required actions: {}", login.required_actions.join(", "));
                    }
                    log::info!("login page: signed in (login answer)");
                    let _ = self.tokens.try_send(login.token);
                    Reply::Held
                }
                None => Reply::Answer(a),
            },
            Err(e) => {
                log::info!("login page: a request failed: {e}");
                Reply::Failed
            }
        };
        self.reply(id, reply);
    }
}

pub struct LoginView {
    view: WebView,
    tokens: Receiver<String>,
    /// Problems the page reports that need the person's attention.
    notes: Receiver<String>,
    /// Links on the page that lead away from Discord: for the browser.
    links: Receiver<String>,
    /// Answers to the page's requests, on their way back to it.
    answers: Receiver<(String, Reply)>,
    /// The page's function that takes them (a random name, per page).
    answer_fn: String,
    /// See [`Answers::live`].
    live: Arc<AtomicBool>,
    ctx: egui::Context,
}

fn https_host(value: &str) -> Option<String> {
    let url = url::Url::parse(value).ok()?;
    (url.scheme() == "https" && url.username().is_empty() && url.password().is_none())
        .then(|| url.host_str().map(str::to_ascii_lowercase))
        .flatten()
}

fn discord_origin(value: &str) -> bool {
    https_host(value).as_deref() == Some("discord.com")
}

fn allowed_navigation(value: &str) -> bool {
    match https_host(value) {
        Some(h) => h == "discord.com" || h == "hcaptcha.com" || h.ends_with(".hcaptcha.com"),
        None => value == "about:blank",
    }
}

/// Scheme + host + path, without query strings or fragments (which can carry
/// secrets): the only form of a page's address that goes to the log or the screen.
pub fn short(url: &str) -> String {
    match url::Url::parse(url) {
        Ok(u) => format!("{}://{}{}", u.scheme(), u.host_str().unwrap_or(""), u.path()).chars().take(120).collect(),
        Err(_) => url.split(['?', '#']).next().unwrap_or("").chars().take(60).collect(),
    }
}

fn bounds(rect: egui::Rect, pixels_per_point: f32) -> wry::Rect {
    wry::Rect {
        position: PhysicalPosition::new((rect.left() * pixels_per_point) as i32, (rect.top() * pixels_per_point) as i32).into(),
        size: PhysicalSize::new((rect.width() * pixels_per_point) as u32, (rect.height() * pixels_per_point) as u32).into(),
    }
}

impl LoginView {
    /// `background` shows until the page draws (no white flash). Anything the
    /// page sends wakes `ctx`, so a login is picked up at once. `proxy` makes
    /// the page's requests to Discord's API (see the module's doc), as long
    /// as the flag it gets stays set.
    pub fn open(
        parent: &impl HasWindowHandle,
        ctx: &egui::Context,
        rect: egui::Rect,
        pixels_per_point: f32,
        background: egui::Color32,
        proxy: impl Fn(discord::http::PageRequest, Arc<AtomicBool>, crate::backend::PageReply) + 'static,
    ) -> Result<Self, String> {
        #[cfg(target_os = "linux")]
        crate::linux::web_pages_available()?;
        let (send, tokens) = sync_channel(1);
        let (send_note, notes) = sync_channel(16);
        let (send_link, links) = sync_channel(8);
        let (send_answer, answers) = channel();
        let random_hex = |bytes: usize| (0..bytes).map(|_| format!("{:02x}", rand::random::<u8>())).collect::<String>();
        let capability = random_hex(32) + ":";
        let answer_fn = format!("__rustcord_{}", random_hex(12));
        let (diag_prefix, note_prefix, env_prefix, api_prefix) = (format!("diag:{capability}"), format!("note:{capability}"), format!("env:{capability}"), format!("api:{capability}"));
        let script = include_str!("login-handoff.js")
            .replace("__RUSTCORD_LOGIN_CAPABILITY__", &capability)
            .replace("__RUSTCORD_ANSWER__", &answer_fn)
            .replace("__RUSTCORD_MAX_REQUEST__", &MAX_PAGE_REQUEST.to_string());
        let live = Arc::new(AtomicBool::new(true));
        let replies = Answers { send: send_answer, tokens: send.clone(), live: live.clone(), in_flight: Default::default(), ctx: ctx.clone() };
        let nav_link = send_link.clone();
        let (nav_ctx, popup_ctx, ipc_ctx) = (ctx.clone(), ctx.clone(), ctx.clone());
        let view = WebViewBuilder::new()
            .with_url("https://discord.com/login")
            .with_user_agent(discord::fingerprint::user_agent())
            .with_incognito(true)
            .with_devtools(false)
            .with_background_color((background.r(), background.g(), background.b(), 255))
            .with_initialization_script(script)
            .with_navigation_handler(move |url| {
                if allowed_navigation(&url) {
                    return true;
                }
                // A link off Discord (help pages, terms): the browser opens it.
                if crate::embed_view::is_web(&url) {
                    log::info!("login page: opening {} in the browser", short(&url));
                    let _ = nav_link.try_send(url);
                    nav_ctx.request_repaint();
                } else {
                    log::warn!("login page: blocked navigation to {}", short(&url));
                }
                false
            })
            .with_new_window_req_handler(move |url, _| {
                if crate::embed_view::is_web(&url) {
                    log::info!("login page: opening {} in the browser", short(&url));
                    let _ = send_link.try_send(url);
                    popup_ctx.request_repaint();
                } else {
                    log::warn!("login page: blocked popup {}", short(&url));
                }
                wry::NewWindowResponse::Deny
            })
            .with_download_started_handler(|_, _| false)
            .with_ipc_handler(move |request| {
                if !discord_origin(&request.uri().to_string()) {
                    return;
                }
                let body = request.body();
                if let Some(call) = body.strip_prefix(&api_prefix) {
                    // (A request RustCord can't read gets no answer: the page
                    // gives up on it after a while, as on a silent server.)
                    let Some(PageCall { id, request }) = (call.len() <= MAX_PAGE_REQUEST).then(|| serde_json::from_str::<PageCall>(call).ok()).flatten() else {
                        log::warn!("login page: a request RustCord couldn't read");
                        return;
                    };
                    if id.is_empty() || id.len() > 40 || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
                        return;
                    }
                    if !replies.live.load(Ordering::Relaxed) {
                        return replies.reply(id, Reply::Held);
                    }
                    if replies.in_flight.fetch_add(1, Ordering::Relaxed) >= MAX_IN_FLIGHT {
                        replies.in_flight.fetch_sub(1, Ordering::Relaxed);
                        log::warn!("login page: too many requests at once");
                        return replies.reply(id, Reply::Failed);
                    }
                    let (answers, url) = (replies.clone(), request.url.clone());
                    proxy(request, replies.live.clone(), Box::new(move |answer| answers.answered(id, &url, answer)));
                    return;
                }
                if body.len() > 2200 {
                    return;
                }
                if let Some(message) = body.strip_prefix(&diag_prefix) {
                    log::info!("login page: {message}");
                } else if let Some(env) = body.strip_prefix(&env_prefix) {
                    // (Taken here, before the token that follows it is.)
                    crate::browser_locale::from_login_page(env);
                } else if let Some(message) = body.strip_prefix(&note_prefix) {
                    log::warn!("login page: {message}");
                    let _ = send_note.try_send(message.to_string());
                    ipc_ctx.request_repaint();
                } else if let Some(token) = body.strip_prefix(&capability) {
                    replies.live.store(false, Ordering::Relaxed);
                    let _ = send.try_send(token.to_string());
                    ipc_ctx.request_repaint();
                }
            })
            .with_bounds(bounds(rect, pixels_per_point))
            .build_as_child(parent)
            .map_err(|e| format!("Couldn't open Discord's login page: {e}"))?;
        Ok(Self { view, tokens, notes, links, answers, answer_fn, live, ctx: ctx.clone() })
    }

    /// Give the page the answers Discord has sent it since the last frame.
    pub fn deliver_answers(&self) {
        let mut given = 0;
        for (id, reply) in self.answers.try_iter() {
            let answer = match reply {
                Reply::Answer(a) => serde_json::to_string(&a).unwrap_or_else(|_| r#"{"error":true}"#.into()),
                Reply::Failed => r#"{"error":true}"#.into(),
                Reply::Held => r#"{"held":true}"#.into(),
            };
            let id = serde_json::to_string(&id).unwrap_or_default();
            let _ = self.view.evaluate_script(&format!("window.{0}&&window.{0}({id},{answer})", self.answer_fn));
            given += 1;
            if given == ANSWERS_PER_FRAME {
                self.ctx.request_repaint();
                break;
            }
        }
    }

    /// Hide the page and empty it, so Discord's app doesn't go on loading
    /// behind RustCord. Dropping the view afterwards ends its WebView2
    /// processes. What it still asks of Discord is dropped.
    pub fn retire(&self) {
        self.live.store(false, Ordering::Relaxed);
        let _ = self.view.set_visible(false);
        let _ = self.view.load_url("about:blank");
    }

    pub fn token(&self) -> Option<String> {
        self.tokens.try_recv().ok()
    }

    /// Latest problem the page reported, if any arrived.
    pub fn note(&self) -> Option<String> {
        self.notes.try_iter().last()
    }

    /// Links clicked on the page that lead away from Discord.
    pub fn links(&self) -> Vec<String> {
        self.links.try_iter().collect()
    }

    pub fn set_bounds(&self, rect: egui::Rect, pixels_per_point: f32) {
        let _ = self.view.set_bounds(bounds(rect, pixels_per_point));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logged_addresses_carry_no_query_or_fragment() {
        assert_eq!(short("https://example.com/cb?code=secret&state=x#token=abc"), "https://example.com/cb");
        assert_eq!(short("not a url?token=abc"), "not a url");
        assert!(short(&format!("https://example.com/{}", "a".repeat(500))).len() <= 120);
    }

    #[test]
    fn only_discord_and_hcaptcha_may_load() {
        assert!(allowed_navigation("https://discord.com/login") && allowed_navigation("https://newassets.hcaptcha.com/x") && allowed_navigation("about:blank"));
        for other in ["http://discord.com/login", "https://discord.com.example.com/", "https://discord.com@example.com/", "https://examplehcaptcha.com/", "file:///C:/x"] {
            assert!(!allowed_navigation(other), "{other}");
        }
        assert!(discord_origin("https://discord.com/api/v9/auth/login") && !discord_origin("https://canary.discord.com.example.com/"));
    }

    fn answer(status: u16, body: &str) -> discord::http::PageAnswer {
        discord::http::PageAnswer { status, status_text: String::new(), headers: vec![("content-type".into(), "application/json".into())], body: body.into(), base64: false }
    }

    /// A sign-in answer: the login goes to RustCord, the page only hears it was
    /// held, and the page's answers that come after it are dropped (#153).
    #[test]
    fn a_sign_in_answer_is_kept_from_the_page() {
        let (send, replies) = channel();
        let (tokens_in, tokens) = sync_channel(1);
        let live = Arc::new(AtomicBool::new(true));
        let answers = Answers { send, tokens: tokens_in, live: live.clone(), in_flight: Arc::new(AtomicUsize::new(4)), ctx: egui::Context::default() };
        let api = "https://discord.com/api/v9";

        answers.answered("p-1".into(), &format!("{api}/experiments"), Ok(answer(200, r#"{"fingerprint":"x","assignments":[]}"#)));
        assert!(matches!(replies.try_recv(), Ok((id, Reply::Answer(a))) if id == "p-1" && a.status == 200));
        assert!(tokens.try_recv().is_err() && live.load(Ordering::Relaxed));

        // Discord asks for a captcha: that answer is the page's to show.
        answers.answered("p-2".into(), &format!("{api}/auth/login"), Ok(answer(400, r#"{"captcha_key":["captcha-required"],"captcha_sitekey":"s"}"#)));
        assert!(matches!(replies.try_recv(), Ok((id, Reply::Answer(a))) if id == "p-2" && a.status == 400));
        assert!(tokens.try_recv().is_err() && live.load(Ordering::Relaxed));

        let token = "a-login-made-up-for-this-test";
        answers.answered("p-3".into(), &format!("{api}/auth/login"), Ok(answer(200, &format!(r#"{{"user_id":"1","token":"{token}"}}"#))));
        assert!(matches!(replies.try_recv(), Ok((id, Reply::Held)) if id == "p-3"));
        assert_eq!(tokens.try_recv().as_deref(), Ok(token));
        assert!(!live.load(Ordering::Relaxed), "the page may ask nothing more once the login is RustCord's");

        // What was still under way when it signed in never reaches the page.
        answers.answered("p-4".into(), &format!("{api}/users/@me"), Ok(answer(200, "{}")));
        assert!(replies.try_recv().is_err());
        assert_eq!(answers.in_flight.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn a_request_that_failed_fails_on_the_page_too() {
        let (send, replies) = channel();
        let (tokens_in, tokens) = sync_channel(1);
        let answers = Answers { send, tokens: tokens_in, live: Arc::new(AtomicBool::new(true)), in_flight: Arc::new(AtomicUsize::new(1)), ctx: egui::Context::default() };
        answers.answered("p-1".into(), "https://discord.com/api/v9/auth/login", Err("timed out".into()));
        assert!(matches!(replies.try_recv(), Ok((id, Reply::Failed)) if id == "p-1"));
        assert!(tokens.try_recv().is_err());
    }
}
