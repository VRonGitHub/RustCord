//! What Discord wants done before it takes a request, whatever the request is
//! (see `discord::checks`): a captcha (`captcha.rs`) or a sign that it's you
//! (`verify.rs`). The request waits while its window is up, above everything
//! else, as in Discord's own client. And the window that says an account or a
//! server is limited.

use super::button::{Alert, Button};
use super::captcha::CaptchaPrompt;
use super::lock_window::Risky;
use super::verify::VerifyPrompt;
use crate::app::RustCord;
use crate::i18n::{tr, trf};
use discord::checks::{Check, Limit, News, Proof, Request, Wanted};
use eframe::egui::{Context, Id, Key, LayerId, Modifiers, Order};
use reqwest::Method;
use serde_json::json;
use std::time::Duration;

#[derive(Default)]
pub struct Checks {
    /// The requests that wait, each with its window. One shows at a time.
    open: Vec<(Check, Window)>,
    /// Discord refused something because of this: its window is up.
    limited: Option<Limit>,
    /// Escape was pressed in this frame, for the window that is up.
    escape: bool,
    /// Dev aid: what `pretend_check`'s windows were answered.
    pretended: Option<(u64, Answers)>,
}

type Answers = tokio::sync::mpsc::UnboundedReceiver<(Proof, Option<Request>)>;

enum Window {
    Captcha(CaptchaPrompt),
    Verify(VerifyPrompt),
}

/// What came of a window in a frame.
pub(super) enum Turn {
    Stays,
    /// The person closed it: the request isn't sent again.
    Closed,
    Proved(Proof),
    /// Discord is to send a code to the person's phone.
    TextMe,
}

fn up_id() -> Id {
    Id::new("checks_up")
}

/// One of these windows is up: what is open behind it leaves clicks and the
/// keyboard to it.
pub(super) fn in_front(ctx: &Context) -> bool {
    ctx.data(|d| d.get_temp(up_id())).unwrap_or(false)
}

/// Keep the dialog `id` above the others on its level, those that lift
/// themselves included.
pub(super) fn lift(ctx: &Context, id: &str) {
    ctx.move_to_top(LayerId::new(Order::Tooltip, Id::new((id, "dim"))));
}

impl Checks {
    pub fn is_up(&self) -> bool {
        !self.open.is_empty() || self.limited.is_some()
    }

    /// A captcha's web page is open.
    pub fn page_open(&self) -> bool {
        self.open
            .iter()
            .any(|(_, window)| matches!(window, Window::Captcha(prompt) if prompt.page_open()))
    }

    /// The one that shows. Captchas go first: a verification can want one
    /// itself, for the code it has sent to your phone.
    fn front(&self) -> Option<usize> {
        let captcha = self
            .open
            .iter()
            .position(|(_, window)| matches!(window, Window::Captcha(_)));
        captcha.or((!self.open.is_empty()).then_some(0))
    }
}

/// What Discord has ended logins right after, if `request` is such a thing.
fn risky(request: &Request) -> Option<Risky> {
    let path = request.path.split('?').next().unwrap_or_default();
    if path.starts_with("/users/@me/relationships") && request.method != Method::DELETE {
        let blocks = request.body.as_ref().is_some_and(|body| body["type"] == 2);
        return Some(if blocks {
            Risky::Block
        } else {
            Risky::FriendRequest
        });
    }
    let joins = path.starts_with("/invites/") && request.method == Method::POST
        || path.ends_with("/members/@me") && request.method == Method::PUT;
    joins.then_some(Risky::Join)
}

fn text_tag(check: &Check) -> String {
    format!("verify:sms:{}", check.id)
}

impl RustCord {
    pub(crate) fn check_news(&mut self, news: News) {
        match news {
            News::Asked(check) => {
                let window = match &check.wanted {
                    Wanted::Captcha(wanted) => Window::Captcha(CaptchaPrompt::new(wanted, &check)),
                    Wanted::Verify { ways, .. } => Window::Verify(VerifyPrompt::new(ways)),
                };
                self.checks.open.push((check, window));
            }
            News::Refused { id, why } => {
                if let Some((_, Window::Verify(prompt))) = self
                    .checks
                    .open
                    .iter_mut()
                    .find(|(check, _)| check.id == id)
                {
                    prompt.refused(why);
                }
            }
            News::Limited(limit) => self.checks.limited = Some(limit),
        }
    }

    /// The start of a frame, before anything takes a key: with one of these
    /// windows up, Escape is for it alone.
    pub(crate) fn checks_first(&mut self, ctx: &Context) {
        self.pretended_answers();
        self.checks.open.retain(|(check, _)| !check.is_over());
        let up = self.checks.is_up();
        if in_front(ctx) != up {
            ctx.data_mut(|d| d.insert_temp(up_id(), up));
        }
        self.checks.escape = up && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
    }

    /// The window that is up, if any.
    pub(crate) fn checks_ui(&mut self, ctx: &Context, frame: &eframe::Frame) {
        let escape = std::mem::take(&mut self.checks.escape);
        let Some(at) = self.checks.front() else {
            return self.limited_ui(ctx, escape);
        };
        // (Neither a captcha's page nor the end of a request wakes egui.)
        ctx.request_repaint_after(Duration::from_millis(200));
        let (check, mut window) = self.checks.open.remove(at);
        let turn = match &mut window {
            Window::Captcha(prompt) => prompt.show(ctx, frame, &self.theme, escape),
            Window::Verify(prompt) => {
                if let Some(answer) = self.api_take(&text_tag(&check)) {
                    prompt.texted(answer);
                }
                prompt.show(ctx, &self.theme, self.main_window(), escape)
            }
        };
        match turn {
            Turn::Stays => self.checks.open.insert(at, (check, window)),
            Turn::Closed => {
                log::info!("checks: the window was closed; the request isn't sent again")
            }
            Turn::TextMe => {
                if let Wanted::Verify { ticket, .. } = &check.wanted {
                    self.api(
                        &text_tag(&check),
                        Method::POST,
                        "/auth/mfa/sms/send",
                        Some(json!({ "ticket": ticket })),
                    );
                }
                self.checks.open.insert(at, (check, window));
            }
            Turn::Proved(proof) => {
                if let Some(what) = risky(&check.request) {
                    self.did_risky(what);
                }
                // (None: it is of no use any more.)
                let Some(request) = self.after_waiting(check.request.clone()) else {
                    return;
                };
                check.prove_for(proof, Some(request));
                // (A captcha is done with; a code can be wrong.)
                if matches!(window, Window::Verify(_)) {
                    self.checks.open.insert(at, (check, window));
                }
            }
        }
    }

    /// "Your account has limited access", or a server's features have been
    /// taken away for a while, as Discord's client says it.
    fn limited_ui(&mut self, ctx: &Context, escape: bool) {
        let Some(limit) = &self.checks.limited else {
            return;
        };
        let (title, text) = match limit {
            Limit::Account => (
                "Your account has limited access",
                tr("Discord has limited your access to some features. Please check for system messages from Discord with more information.").to_string(),
            ),
            Limit::Server(guild) => (
                "This server's features are limited",
                match guild.and_then(|guild| self.store.guilds.get(&guild)) {
                    Some(guild) => trf(
                        "{guildName} has temporarily lost access to some Discord features because it broke Discord's rules for servers. Please see the [Help Center]($link) for more information.",
                        &[("guildName", &guild.guild.name)],
                    ),
                    None => tr("This server has temporarily lost access to some Discord features because it broke Discord's rules for servers. Please see the [Help Center]($link) for more information.").to_string(),
                },
            ),
        };
        let okay = Button::primary("Okay");
        let links = [("$link", super::account_alerts::ABOUT_LIMITS)];
        let alert = Alert::new("limited", tr(title), okay)
            .subtitle(&text)
            .links(&links)
            .order(Order::Tooltip)
            .alone();
        let answer = alert.show(ctx, &self.theme, |_| {});
        lift(ctx, "limited");
        if answer.confirm || answer.cancel || escape {
            self.checks.limited = None;
        }
    }

    /// Dev aid (`RUSTCORD_DEV_VIEW`): one of the windows, for a request nobody
    /// made. Nothing goes to Discord; 123456 is the right code.
    pub(crate) fn pretend_check(&mut self, what: &str) {
        // (The services' public keys for tests: solved without a puzzle.)
        let captcha = |service: &str, sitekey: &str| {
            Wanted::Captcha(
                json!({ "captcha_service": service, "captcha_sitekey": sitekey, "should_serve_invisible": what == "captcha-invisible" }),
            )
        };
        let way = |kind: &str| discord::checks::Way {
            kind: kind.into(),
            challenge: None,
        };
        let (wanted, path) = match what {
            "limited" => return self.check_news(News::Limited(Limit::Account)),
            "limited-server" => {
                return self.check_news(News::Limited(Limit::Server(self.current_guild)))
            }
            "captcha-turnstile" => (
                captcha("turnstile", "1x00000000000000000000AA"),
                "/channels/1/messages",
            ),
            "captcha-recaptcha" => (
                captcha("recaptcha", "6LeIxAcTAAAAAJcZVRqyHh71UMIEGNQ_MXjiZKhI"),
                "/channels/1/messages",
            ),
            "captcha-unknown" => (captcha("another", "1"), "/invites/rustcord"),
            "verify" => (
                Wanted::Verify {
                    ticket: String::new(),
                    ways: ["totp", "sms", "backup", "password"].map(way).into(),
                },
                "/guilds/1/vanity-url",
            ),
            "verify-passkey" => (
                Wanted::Verify {
                    ticket: String::new(),
                    ways: ["webauthn", "totp"].map(way).into(),
                },
                "/guilds/1/vanity-url",
            ),
            "verify-password" => (
                Wanted::Verify {
                    ticket: String::new(),
                    ways: vec![way("password")],
                },
                "/guilds/1/vanity-url",
            ),
            _ => (
                captcha("hcaptcha", "10000000-ffff-ffff-ffff-000000000001"),
                "/users/@me/relationships/1",
            ),
        };
        let (check, answers) = Check::alone(wanted, Method::POST, path);
        self.checks.pretended = Some((check.id, answers));
        self.check_news(News::Asked(check));
    }

    fn pretended_answers(&mut self) {
        let Some((id, answers)) = &mut self.checks.pretended else {
            return;
        };
        let (id, answer) = (*id, answers.try_recv());
        match answer {
            Ok((Proof::Verify { data, .. }, _)) if data != "123456" => {
                self.check_news(News::Refused {
                    id,
                    why: "Invalid two-factor code".into(),
                })
            }
            Ok(_) => {
                self.checks.pretended = None;
                self.toast(tr("Captcha solved (test)."), false);
            }
            Err(_) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_discord_locks_accounts_after_is_told_from_the_request() {
        let request = |method: Method, path: &str, body: serde_json::Value| Request {
            method,
            path: path.into(),
            body: Some(body),
        };
        let of = |method: Method, path: &str, body| risky(&request(method, path, body));
        assert_eq!(
            of(Method::PUT, "/users/@me/relationships/7", json!({})),
            Some(Risky::FriendRequest)
        );
        assert_eq!(
            of(
                Method::POST,
                "/users/@me/relationships",
                json!({ "username": "a" })
            ),
            Some(Risky::FriendRequest)
        );
        assert_eq!(
            of(
                Method::PUT,
                "/users/@me/relationships/7",
                json!({ "type": 2 })
            ),
            Some(Risky::Block)
        );
        assert_eq!(
            of(Method::DELETE, "/users/@me/relationships/7", json!({})),
            None
        );
        assert_eq!(
            of(Method::POST, "/invites/rustcord", json!({})),
            Some(Risky::Join)
        );
        assert_eq!(
            of(Method::PUT, "/guilds/7/members/@me?lurker=false", json!({})),
            Some(Risky::Join)
        );
        assert_eq!(
            of(
                Method::PATCH,
                "/guilds/7/members/@me",
                json!({ "nick": "a" })
            ),
            None
        );
        assert_eq!(of(Method::POST, "/channels/7/messages", json!({})), None);
    }
}
