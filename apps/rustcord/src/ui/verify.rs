//! Discord's "Multi-Factor Authentication" window. Any request Discord wants
//! a second factor for waits in `discord::http` while this asks for it, and
//! goes on by itself: no screen has to know about it.

use super::button::{Button, Size};
use super::guild_menu::dialog_over;
use crate::app::RustCord;
use crate::i18n::{tr, trf};
use crate::style::Theme;
use discord::http::MfaPrompt;
use eframe::egui::{self, vec2, Align2, CursorIcon, Id, Key, Label, Modifiers, Rect, RichText, Sense, Stroke, Ui};
use serde_json::{json, Value};
use tokio::sync::mpsc::error::TryRecvError;

const WIDTH: f32 = 392.0;
/// How long the warning before a backup code holds its button back.
const SECOND_THOUGHTS: f64 = 10.0;
/// The answer to "text me a code".
const SMS: &str = "mfa:sms";

#[derive(Clone, Copy, PartialEq, Debug)]
enum Slide {
    /// Which way to verify.
    Select,
    Totp,
    Sms,
    /// "Slow down! Are you sure?", then the code.
    BackupWarning,
    Backup,
    Password,
    /// Only a passkey or security key will do.
    Key,
}

impl Slide {
    fn of(method: &str) -> Option<Self> {
        Some(match method {
            "totp" => Self::Totp,
            "sms" => Self::Sms,
            "backup" => Self::BackupWarning,
            "password" => Self::Password,
            "webauthn" => Self::Key,
            _ => return None,
        })
    }

    fn label(self) -> &'static str {
        match self {
            Self::Totp => "Use your authenticator app",
            Self::Sms => "Use a code sent to your phone",
            Self::BackupWarning | Self::Backup => "Use a backup code",
            Self::Password => "Use your password",
            Self::Key | Self::Select => "Use a passkey or security key",
        }
    }

    /// What Discord calls it in the answer.
    fn kind(self) -> &'static str {
        match self {
            Self::Totp => "totp",
            Self::Sms => "sms",
            Self::BackupWarning | Self::Backup => "backup",
            Self::Password | Self::Select => "password",
            Self::Key => "webauthn",
        }
    }

    /// Whether what was typed can be sent.
    fn takes(self, typed: &str) -> bool {
        let typed = answer(self, typed);
        match self {
            Self::Totp | Self::Sms => typed.len() == 6,
            Self::Backup => typed.len() >= 8,
            Self::Password => !typed.is_empty(),
            Self::Select | Self::BackupWarning | Self::Key => false,
        }
    }
}

/// What is sent for what was typed: codes without the spaces and dashes they
/// are shown with, a password as it is.
fn answer(slide: Slide, typed: &str) -> String {
    match slide {
        Slide::Password => typed.to_string(),
        _ => typed.chars().filter(|c| !c.is_whitespace() && *c != '-').collect(),
    }
}

pub struct Verify {
    prompt: MfaPrompt,
    /// The ways RustCord can take, in Discord's order.
    ways: Vec<Slide>,
    slide: Slide,
    typed: String,
    error: Option<String>,
    /// An answer is on its way.
    busy: bool,
    warned_at: f64,
    focus: bool,
}

impl Verify {
    pub fn new(prompt: MfaPrompt) -> Self {
        let mut ways: Vec<Slide> = prompt.methods.iter().filter_map(|m| Slide::of(m)).collect();
        // (A key can't be asked for here yet: said only when nothing else will do.)
        if ways.iter().any(|w| *w != Slide::Key) {
            ways.retain(|w| *w != Slide::Key);
        }
        let slide = ways.first().copied().unwrap_or(Slide::Key);
        Self { prompt, ways, slide, typed: String::new(), error: None, busy: false, warned_at: f64::MAX, focus: true }
    }

    fn show(&mut self, slide: Slide, now: f64) {
        (self.slide, self.error, self.focus, self.warned_at) = (slide, None, true, now);
        self.typed.clear();
    }

    /// What Discord said to the last answer; false once the request is
    /// through (or gone), and the window with it.
    fn hear(&mut self) -> bool {
        loop {
            match self.prompt.refusals.try_recv() {
                Ok(why) => (self.busy, self.error, self.focus) = (false, Some(why), true),
                Err(TryRecvError::Empty) => return true,
                Err(TryRecvError::Disconnected) => return false,
            }
        }
    }

    fn send(&mut self) {
        self.error = None;
        self.busy = self.prompt.answers.send((self.slide.kind().to_string(), answer(self.slide, &self.typed))).is_ok();
    }
}

/// Whether the window is up: the dialogs under it leave clicks and keys to it.
pub(super) fn is_open(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<bool>(Id::new("verify_open"))).unwrap_or(false)
}

impl RustCord {
    /// Before the frame's screens: a window that has its answer goes, and Esc
    /// closes this one, not the dialog under it.
    pub(crate) fn verify_before_ui(&mut self, ctx: &egui::Context) {
        if self.verify.is_empty() {
            return;
        }
        self.verify.retain_mut(Verify::hear);
        if !self.verify.is_empty() && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            self.verify.remove(0);
        }
        ctx.data_mut(|d| d.insert_temp(Id::new("verify_open"), !self.verify.is_empty()));
    }

    pub(crate) fn verify_ui(&mut self, ctx: &egui::Context) {
        let t = self.theme.clone();
        let sms = self.api_results.get(SMS).cloned();
        let texting = self.api_busy(SMS);
        let Some(v) = self.verify.first_mut() else { return };
        ctx.data_mut(|d| d.insert_temp(Id::new("verify_open"), true));
        let now = ctx.input(|i| i.time);
        let (mut next, mut text_me) = (None, false);
        let subtitle = match v.slide {
            Slide::Select => Some(tr("This extra step shows it's really you.").to_string()),
            Slide::BackupWarning => Some(tr("Slow down! Are you sure?").to_string()),
            Slide::Sms => Some(match sms.as_ref().and_then(|r| r.as_ref().ok()).and_then(|r| r["phone"].as_str()) {
                Some(phone) => trf("We've sent a message to {phoneNumber}. Please enter the code you received.", &[("phoneNumber", &phone)]),
                None => tr("Sending...").to_string(),
            }),
            _ => None,
        };
        let close = dialog_over(ctx, &t, "verify", tr("Multi-Factor Authentication"), subtitle.as_deref(), WIDTH, |ui| {
            match v.slide {
                Slide::Select => {
                    for way in v.ways.clone() {
                        if way_row(ui, &t, way.label()) {
                            next = Some(way);
                        }
                        ui.add_space(8.0);
                    }
                }
                Slide::BackupWarning => {
                    body(ui, &t, tr("Backup codes can only be used one time each and are for emergency access to your account!"));
                    ui.add_space(8.0);
                    body(ui, &t, tr("If you have access to any of your other methods, select “Verify with something else” to go back."));
                    ui.add_space(8.0);
                    let left = (v.warned_at + SECOND_THOUGHTS - now).ceil().clamp(0.0, SECOND_THOUGHTS) as u32;
                    if left > 0 {
                        body(ui, &t, &trf("If you do not have access to any other methods, the button below will activate in {countdown} seconds.", &[("countdown", &left)]));
                        ui.ctx().request_repaint_after(std::time::Duration::from_millis(250));
                    } else {
                        body(ui, &t, tr("If you do not have access to any other methods, use the other button below to proceed."));
                    }
                    ui.add_space(24.0);
                    match buttons(ui, &t, v.ways.len() > 1, "I'm sure, use a backup code", left == 0, false) {
                        Some(true) => next = Some(Slide::Backup),
                        Some(false) => next = Some(Slide::Select),
                        None => {}
                    }
                }
                Slide::Key => {
                    body(ui, &t, tr("Discord wants your passkey or security key for this, and RustCord can't use one yet. Make this change on discord.com."));
                }
                Slide::Totp | Slide::Sms | Slide::Backup | Slide::Password => {
                    let (label, hint) = match v.slide {
                        Slide::Backup => ("Enter Discord Backup Code", "8-digit backup code"),
                        Slide::Password => ("Password", ""),
                        _ => ("Enter Discord Auth Code", "6-digit authentication code"),
                    };
                    ui.label(RichText::new(tr(label)).font(crate::style::medium(16.0)).color(t.header_primary));
                    ui.add_space(8.0);
                    let typed = ui.add_enabled_ui(!v.busy, |ui| super::moderation::secret_box(ui, &t, Id::new("verify_code"), &mut v.typed, hint, v.slide == Slide::Password)).inner;
                    if std::mem::take(&mut v.focus) {
                        typed.request_focus();
                    }
                    if v.slide == Slide::Sms {
                        ui.add_space(8.0);
                        if texting {
                            ui.add(egui::Spinner::new().size(16.0));
                        } else if super::button::text_button(ui, "Resend SMS?", 14.0, t.text_link).clicked() {
                            text_me = true;
                        }
                    }
                    let refused = v.error.clone().or_else(|| (v.slide == Slide::Sms).then(|| sms.as_ref().and_then(|r| r.as_ref().err()).cloned()).flatten());
                    if let Some(why) = refused {
                        ui.add_space(8.0);
                        ui.add(Label::new(RichText::new(why).size(14.0).color(t.danger)).wrap());
                    }
                    ui.add_space(24.0);
                    let ready = !v.busy && v.slide.takes(&v.typed);
                    let enter = typed.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                    match buttons(ui, &t, v.ways.len() > 1, "Confirm", ready, v.busy) {
                        Some(false) => next = Some(Slide::Select),
                        Some(true) => v.send(),
                        None if enter && ready => v.send(),
                        None => {}
                    }
                    if enter {
                        v.focus = true;
                    }
                }
            }
        });
        if let Some(slide) = next {
            v.show(slide, now);
            text_me |= slide == Slide::Sms;
        } else if v.slide == Slide::Sms && sms.is_none() && !texting {
            text_me = true;
        } else if v.slide == Slide::BackupWarning && v.warned_at == f64::MAX {
            v.warned_at = now;
        }
        let ticket = v.prompt.ticket.clone();
        if close {
            // (The request ends with it: "Multi-factor authentication cancelled".)
            self.verify.remove(0);
            self.api_results.remove(SMS);
        } else if text_me {
            self.api(SMS, reqwest::Method::POST, "/auth/mfa/sms/send", Some(json!({ "ticket": ticket })));
        }
    }

    /// A request needs a second factor.
    pub(crate) fn verify_wanted(&mut self, prompt: MfaPrompt) {
        log::info!("verify: Discord wants a second factor ({})", prompt.methods.join(", "));
        self.api_results.remove(SMS);
        self.verify.push(Verify::new(prompt));
    }
}

fn body(ui: &mut Ui, t: &Theme, text: &str) {
    ui.add(Label::new(RichText::new(text).size(16.0).color(t.text_normal)).wrap());
}

/// One way to verify: a wide button with an arrow.
fn way_row(ui: &mut Ui, t: &Theme, label: &str) -> bool {
    let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), 48.0), Sense::click());
    super::a11y(&r, egui::WidgetType::Button, tr(label));
    let p = ui.painter();
    p.rect(rect, 8.0, if r.hovered() { t.bg_hover } else { t.bg_secondary }, Stroke::new(1.0_f32, t.border_subtle));
    p.text(rect.left_center() + vec2(16.0, 0.0), Align2::LEFT_CENTER, tr(label), crate::style::bold_font(16.0), t.header_primary);
    let at = Rect::from_center_size(rect.right_center() - vec2(20.0, 0.0), vec2(16.0, 16.0));
    p.text(at.center(), Align2::CENTER_CENTER, crate::style::icon::CHEVRON, crate::style::icon_font(14.0), t.interactive_normal);
    r.on_hover_cursor(CursorIcon::PointingHand).clicked()
}

/// "Verify with something else" (where there is something) and the action,
/// sharing the width: which was pressed (`true` the action).
fn buttons(ui: &mut Ui, t: &Theme, others: bool, action: &str, ready: bool, busy: bool) -> Option<bool> {
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), if others { 88.0 } else { 40.0 }), Sense::hover());
    let mut pressed = None;
    let at = Rect::from_min_size(row.min, vec2(row.width(), 40.0));
    if Button::primary(action).size(Size::Md).enabled(ready).loading(busy).show_at(ui, t, at, Id::new("verify_go")).clicked() {
        pressed = Some(true);
    }
    if others && Button::secondary("Verify with something else").size(Size::Md).show_at(ui, t, at.translate(vec2(0.0, 48.0)), Id::new("verify_else")).clicked() {
        pressed = Some(false);
    }
    pressed
}

/// The demo's: Discord's question, which takes the code 123456 (or the
/// password "demo") and nothing else. True once it has been answered.
pub(crate) async fn demo_prompt(ask: impl FnOnce(MfaPrompt)) -> bool {
    let (answers, mut answered) = tokio::sync::mpsc::unbounded_channel::<(String, String)>();
    let (refusals, refused) = tokio::sync::mpsc::unbounded_channel();
    ask(MfaPrompt { ticket: "demo".into(), methods: ["totp", "sms", "backup"].map(String::from).to_vec(), answers, refusals: refused });
    while let Some((kind, data)) = answered.recv().await {
        tokio::time::sleep(std::time::Duration::from_millis(400)).await;
        if data == "123456" || (kind == "backup" && data == "12345678") {
            return true;
        }
        let _ = refusals.send("Invalid two-factor code".into());
    }
    false
}

/// What the demo answers to "text me a code".
pub(crate) fn demo_sms() -> Value {
    json!({ "phone": "+*******1234" })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};

    fn window(methods: &[&str]) -> (Verify, UnboundedReceiver<(String, String)>, UnboundedSender<String>) {
        let ((answers, answered), (refusals, refused)) = (unbounded_channel(), unbounded_channel());
        let prompt = MfaPrompt { ticket: "t".into(), methods: methods.iter().map(|m| m.to_string()).collect(), answers, refusals: refused };
        (Verify::new(prompt), answered, refusals)
    }

    #[test]
    fn it_opens_on_discords_first_way_that_works_here() {
        assert_eq!(window(&["webauthn", "totp", "backup"]).0.slide, Slide::Totp);
        assert_eq!(window(&["webauthn", "totp", "backup"]).0.ways, [Slide::Totp, Slide::BackupWarning]);
        assert_eq!(window(&["password"]).0.slide, Slide::Password);
        // Nothing but a key, or something new: it says so instead of asking.
        assert_eq!(window(&["webauthn"]).0.slide, Slide::Key);
        assert_eq!(window(&["retina"]).0.slide, Slide::Key);
    }

    #[test]
    fn codes_lose_their_grouping_and_passwords_dont() {
        assert_eq!(answer(Slide::Totp, " 123 456 "), "123456");
        assert_eq!(answer(Slide::Backup, "abcd-1234"), "abcd1234");
        assert_eq!(answer(Slide::Password, " pass-word "), " pass-word ");
        assert!(Slide::Totp.takes("123 456") && !Slide::Totp.takes("12345") && !Slide::Totp.takes("1234567"));
        assert!(Slide::Backup.takes("abcd-1234") && !Slide::Backup.takes("abcd-123"));
        assert!(Slide::Password.takes(" ") && !Slide::Password.takes(""));
    }

    #[test]
    fn a_refused_code_can_be_typed_again_and_a_taken_one_closes_it() {
        let (mut v, mut answered, refusals) = window(&["totp"]);
        v.typed = "123 456".into();
        v.send();
        assert!(v.busy && v.hear());
        assert_eq!(answered.try_recv().unwrap(), ("totp".to_string(), "123456".to_string()));
        refusals.send("Invalid two-factor code".into()).unwrap();
        assert!(v.hear());
        assert_eq!((v.busy, v.error.as_deref()), (false, Some("Invalid two-factor code")));
        drop(refusals);
        assert!(!v.hear(), "the request is through");
    }

    #[test]
    fn closing_it_gives_the_request_up() {
        let (v, mut answered, _refusals) = window(&["totp"]);
        drop(v);
        assert_eq!(answered.try_recv(), Err(TryRecvError::Disconnected));
    }

    #[test]
    fn another_way_starts_empty_on_the_same_request() {
        let (mut v, mut answered, _refusals) = window(&["totp", "password"]);
        (v.typed, v.error) = ("111111".into(), Some("no".into()));
        v.show(Slide::Password, 5.0);
        assert_eq!((v.slide, v.typed.as_str(), v.error.as_deref()), (Slide::Password, "", None));
        v.typed = "pw".into();
        v.send();
        assert_eq!(answered.try_recv().unwrap(), ("password".to_string(), "pw".to_string()));
    }
}
