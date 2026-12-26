//! What Discord requires before you go on (READY's `required_action` and
//! USER_REQUIRED_ACTION_UPDATE), as Discord web shows it: the "Verification
//! Required" screen with its e-mail, phone and captcha steps, and the window
//! for updated terms.

use std::time::{Duration, Instant};

use eframe::egui::{self, Label, RichText, Ui};
use reqwest::Method;
use serde_json::{json, Value};

use super::account_windows::PhoneFor;
use super::button::{Alert, Button};
use super::guild_menu::{dialog_over, footer};
use super::security::field;
use super::solvable::ApiCall;
use crate::app::{CaptchaPrompt, RustCord};
use crate::captcha_view::{Challenge, Service};
use crate::i18n::{tr, trf};
use crate::style::bold_font;

const RESEND: &str = "req:resend";
const EMAIL: &str = "req:email";
const AGREE: &str = "req:agree";
pub(crate) const CAPTCHA: &str = "req:captcha";
/// Discord's reCAPTCHA site key for this screen.
const RECAPTCHA_KEY: &str = "6Lef5iQTAAAAAKeIvIY-DeexoO3gj7ryl9rLMEnn";
const FAQ: &str = "https://support.discord.com/hc/articles/6181726888215";
const SUPPORT: &str = "https://support.discord.com/hc/requests/new";
const POLICIES: [(&str, &str); 4] = [
    ("Terms of Service", "https://discord.com/terms"),
    ("Paid Services Terms", "https://discord.com/terms/paid-services-terms"),
    ("Privacy Policy", "https://discord.com/privacy"),
    ("Community Guidelines", "https://discord.com/guidelines"),
];

#[derive(Default)]
pub struct RequiredUi {
    /// You were told of the safety step it wants.
    told: bool,
    action: Option<String>,
    email: Option<EmailStep>,
    error: Option<String>,
    /// "Are you sure you want to logout?"
    leaving: bool,
    /// "Phone verified!", before the e-mail step that follows it.
    phone_done: bool,
}

/// The "Verify by Email" window.
#[derive(Default)]
struct EmailStep {
    /// "Change Email" was pressed (or there is no address yet).
    typing: bool,
    email: String,
    password: String,
    resent: Option<Instant>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Step {
    Email,
    Phone,
    ReverifyEmail,
    ReverifyPhone,
    Captcha,
}

impl Step {
    fn label(self) -> &'static str {
        match self {
            Self::Email => "Verify by Email",
            Self::Phone => "Verify by Phone",
            Self::ReverifyEmail => "Re-verify by Email",
            Self::ReverifyPhone => "Re-verify by Phone",
            Self::Captcha => "Start Verification",
        }
    }
}

/// The ways Discord offers to answer each required action.
fn steps(action: &str) -> &'static [Step] {
    use Step::*;
    match action {
        "REQUIRE_VERIFIED_EMAIL" => &[Email],
        "REQUIRE_VERIFIED_PHONE" => &[Phone],
        "REQUIRE_REVERIFIED_EMAIL" => &[ReverifyEmail],
        "REQUIRE_REVERIFIED_PHONE" => &[ReverifyPhone],
        "REQUIRE_VERIFIED_EMAIL_OR_VERIFIED_PHONE" => &[Email, Phone],
        "REQUIRE_REVERIFIED_EMAIL_OR_VERIFIED_PHONE" => &[Phone, ReverifyEmail],
        "REQUIRE_VERIFIED_EMAIL_OR_REVERIFIED_PHONE" => &[Email, ReverifyPhone],
        "REQUIRE_REVERIFIED_EMAIL_OR_REVERIFIED_PHONE" => &[ReverifyEmail, ReverifyPhone],
        "REQUIRE_CAPTCHA" => &[Captcha],
        _ => &[],
    }
}

impl RequiredUi {
    /// The screen that stands in place of everything else is wanted.
    pub(crate) fn blocks(&self) -> bool {
        self.action.as_deref().is_some_and(|a| !steps(a).is_empty())
    }

    /// Discord's new word on what it wants (`None`: nothing any more).
    pub(crate) fn set(&mut self, action: Option<&str>) {
        if action == self.action.as_deref() {
            return;
        }
        let was = self.action.as_deref().map(steps).unwrap_or_default();
        let now = action.map(steps).unwrap_or_default();
        *self = Self { action: action.map(String::from), phone_done: was.first() == Some(&Step::Phone) && now == [Step::Email], ..Self::default() };
    }

    /// Your e-mail got verified: its window has done its work.
    pub(crate) fn user_updated(&mut self, user: &Value) {
        if user["verified"].as_bool() == Some(true) {
            self.email = None;
        }
    }
}

impl RustCord {
    /// The "Verification Required" screen, which covers the whole app.
    pub(crate) fn required_screen(&mut self, ctx: &egui::Context) {
        let t = self.theme.clone();
        let Some(action) = self.required.action.clone() else { return };
        let mut pressed = None;
        let (mut learn, mut support, mut leave) = (false, false, false);
        egui::CentralPanel::default().frame(egui::Frame::none().fill(t.bg_primary)).show(ctx, |ui| {
            ui.vertical_centered(|ui| {
                ui.set_max_width(440.0);
                ui.add_space((ui.available_height() / 2.0 - 180.0).max(24.0));
                ui.label(RichText::new(tr("Verification Required")).font(bold_font(24.0)).color(t.header_primary));
                ui.add_space(8.0);
                ui.add(Label::new(RichText::new(tr("We need to confirm your identity to ensure your account stays secure. Please verify your account to continue using Discord.")).size(16.0).color(t.text_normal)).wrap());
                learn = super::button::text_button(ui, "Learn more.", 16.0, t.text_link).clicked();
                ui.add_space(24.0);
                for step in steps(&action) {
                    if Button::primary(step.label()).width(240.0).show(ui, &t).clicked() {
                        pressed = Some(*step);
                    }
                    ui.add_space(8.0);
                }
                if let Some(e) = self.required.error.as_ref().filter(|_| self.required.email.is_none()) {
                    ui.add(Label::new(RichText::new(e).size(14.0).color(t.danger)).wrap());
                }
                ui.add_space(32.0);
                ui.label(RichText::new(tr("Think you're seeing this by mistake?")).size(14.0).color(t.text_muted));
                support = super::button::text_button(ui, "Support", 14.0, t.text_link).clicked();
                leave = super::button::text_button(ui, "Log Out", 14.0, t.text_link).clicked();
            });
        });
        for (wanted, url) in [(learn, FAQ), (support, SUPPORT)] {
            if wanted {
                ctx.open_url(egui::OpenUrl::new_tab(url));
            }
        }
        self.required.leaving |= leave;
        match pressed {
            Some(Step::Email | Step::ReverifyEmail) => (self.required.email, self.required.error) = (Some(EmailStep::default()), None),
            Some(Step::Phone) => self.open_phone_for(PhoneFor::Required),
            Some(Step::ReverifyPhone) => {
                // (A number that was never verified is added as a new one.)
                let has = self.own_account()["phone"].as_str().is_some_and(|p| !p.is_empty());
                self.open_phone_for(if has { PhoneFor::Reverify } else { PhoneFor::Required });
            }
            Some(Step::Captcha) => {
                self.required.error = None;
                self.required_captcha();
            }
            None => {}
        }
    }

    fn required_captcha(&mut self) {
        let challenge = Challenge { service: Service::Recaptcha, sitekey: RECAPTCHA_KEY.into(), rqdata: None, rqtoken: None, session_id: None };
        let call = ApiCall::post(CAPTCHA, "/users/@me/captcha/verify", Value::Null);
        self.captcha = Some(CaptchaPrompt { msg: Default::default(), friend: None, friend_stranger: false, friend_name: None, server: None, profile_save: false, gift: None, api: Some(Box::new(call)), challenge, view: None, rect: None, error: None });
    }

    /// The screen's captcha is solved: its answer is the whole request.
    pub(crate) fn required_captcha_solved(&mut self, key: String) {
        self.api(CAPTCHA, Method::POST, "/users/@me/captcha/verify", Some(json!({ "captcha_key": key })));
    }

    /// The windows over the screen (or, for updated terms, over the app) and
    /// their answers.
    pub(crate) fn required_windows_ui(&mut self, ctx: &egui::Context) {
        self.required_answers();
        if self.required.action.as_deref() == Some("AGREEMENTS") {
            self.agreements_ui(ctx);
        }
        // Discord's own pages for these (an age check, a parent's consent…)
        // aren't in RustCord: said, not left as an account that doesn't work.
        if self.required.action.as_deref() == Some("REQUIRE_SAFETY_FLOWS") && !self.required.told {
            let t = self.theme.clone();
            let about = tr("Discord has a safety step for your account that RustCord can't show yet. Finish it on discord.com, then come back.");
            let answer = Alert::new("req_safety", tr("Verification Required"), Button::primary("Open discord.com")).subtitle(about).cancel("Not Now").show(ctx, &t, |_| {});
            if answer.confirm {
                ctx.open_url(egui::OpenUrl::new_tab("https://discord.com/app"));
            }
            self.required.told = answer.confirm || answer.cancel;
        }
        if self.required.phone_done {
            let t = self.theme.clone();
            let answer = Alert::new("req_phone_done", tr("Phone verified!"), Button::primary("Continue")).alone().stays().subtitle(tr("Great! Next, we'll verify your email.")).enter_confirms().show(ctx, &t, |_| {});
            if answer.confirm {
                (self.required.phone_done, self.required.email) = (false, Some(EmailStep::default()));
            }
        }
        if self.required.email.is_some() {
            self.email_step_ui(ctx);
        }
        if self.required.leaving {
            let t = self.theme.clone();
            let answer = Alert::new("req_logout", tr("Log Out"), Button::critical("Log Out")).subtitle(tr("Are you sure you want to logout?")).show(ctx, &t, |_| {});
            if answer.confirm || answer.cancel {
                self.required.leaving = false;
            }
            if answer.confirm {
                self.required = RequiredUi::default();
                self.logout();
            }
        }
    }

    fn required_answers(&mut self) {
        for tag in [RESEND, EMAIL, AGREE, CAPTCHA] {
            let Some(result) = self.api_take(tag) else { continue };
            let v = match result {
                Ok(v) => v,
                Err(e) => {
                    self.required.error = Some(e);
                    continue;
                }
            };
            self.required.error = None;
            match tag {
                RESEND => {
                    if let Some(step) = &mut self.required.email {
                        step.resent = Some(Instant::now());
                    }
                }
                EMAIL => {
                    self.required.email = None;
                    if let Some(token) = v["token"].as_str().filter(|t| !t.is_empty()) {
                        self.login_with_token(token.to_string());
                    }
                }
                // (Discord says the same over the gateway; the window needn't wait.)
                AGREE => self.required.set(None),
                _ => {}
            }
        }
    }

    fn agreements_ui(&mut self, ctx: &egui::Context) {
        let t = self.theme.clone();
        let busy = self.api_busy(AGREE);
        let error = self.required.error.clone();
        let mut open = None;
        let answer = Alert::new("req_terms", tr("Terms of Service and Policy Updates"), Button::primary("Agree").loading(busy))
            .alone()
            .stays()
            .subtitle(tr("By clicking Agree, you agree to Discord\u{2019}s Terms of Service and acknowledge that you have read our Privacy Policy."))
            .show(ctx, &t, |ui| {
                ui.add(Label::new(RichText::new(tr("We announced updates to our policies last month, which are now in effect. Check out our article here for a summary of these changes, and read the full policies below.")).size(16.0).color(t.text_normal)).wrap());
                for (name, url) in std::iter::once(("Summary of changes", "https://discord.com/safety/important-policy-updates")).chain(POLICIES) {
                    if super::button::text_button(ui, name, 16.0, t.text_link).clicked() {
                        open = Some(url);
                    }
                }
                if let Some(e) = &error {
                    ui.add(Label::new(RichText::new(e).size(14.0).color(t.danger)).wrap());
                }
            });
        if let Some(url) = open {
            ctx.open_url(egui::OpenUrl::new_tab(url));
        }
        if answer.confirm && !busy {
            self.required.error = None;
            self.api_account(AGREE, Method::PATCH, "/users/@me/agreements", Some(json!({ "terms": true, "privacy": true })));
        }
    }

    fn email_step_ui(&mut self, ctx: &egui::Context) {
        let t = self.theme.clone();
        let me = self.own_account();
        let address = me["email"].as_str().unwrap_or_default().to_string();
        let reverify = self.required.action.as_deref().is_some_and(|a| steps(a).contains(&Step::ReverifyEmail));
        let (busy, resending) = (self.api_busy(EMAIL), self.api_busy(RESEND));
        let error = self.required.error.clone();
        let Some(mut step) = self.required.email.take() else { return };
        // (The window closes itself a moment after the message went again.)
        if let Some(at) = step.resent {
            let left = Duration::from_secs(3).checked_sub(at.elapsed());
            let Some(left) = left else { return };
            ctx.request_repaint_after(left);
        }
        let resend_way = !step.typing && !address.is_empty();
        let subtitle = match (step.resent.is_some(), resend_way) {
            (true, _) => trf("We have sent you a new verification email to {email}, please check both your inbox and spam folder.", &[("email", &address)]),
            (false, true) => tr("Please check your email and follow the instructions to verify your account.  If you did not receive an email or if it expired, you can resend one.").to_string(),
            (false, false) => tr("In order to verify your email address, you must first enter an email address.").to_string(),
        };
        let (mut resend, mut change, mut verify) = (false, false, false);
        let close = dialog_over(ctx, &t, "req-email", tr("Verify by Email"), Some(&subtitle), 440.0, |ui: &mut Ui| {
            let line = |ui: &mut Ui| {
                if let Some(e) = &error {
                    ui.add(Label::new(RichText::new(e).size(14.0).color(t.danger)).wrap());
                }
            };
            if resend_way {
                line(ui);
                footer(ui, |ui| {
                    if !reverify {
                        change = Button::primary("Change Email").show(ui, &t).clicked();
                    }
                    resend = Button::secondary("Resend Email").enabled(step.resent.is_none()).loading(resending).show(ui, &t).clicked();
                });
                return;
            }
            let enter = field(ui, &t, "req-email-address", "Email", &mut step.email, false);
            ui.add_space(20.0);
            let enter = field(ui, &t, "req-email-password", "Password", &mut step.password, true) || enter;
            line(ui);
            ui.add_space(24.0);
            let ready = !step.email.is_empty() && !step.password.is_empty();
            footer(ui, |ui| {
                verify = Button::primary("Verify Account").enabled(ready).loading(busy).show(ui, &t).clicked() || (enter && ready);
            });
        });
        if close {
            self.required.error = None;
            return;
        }
        if change {
            (step.typing, step.resent, self.required.error) = (true, None, None);
        }
        if resend && !resending {
            self.required.error = None;
            self.api(RESEND, Method::POST, "/auth/verify/resend", None);
        }
        if verify && !busy {
            self.required.error = None;
            self.api_account(EMAIL, Method::PATCH, "/users/@me", Some(json!({ "email": step.email.trim(), "password": step.password })));
        }
        self.required.email = Some(step);
    }
}

/// What the demo answers to these requests.
pub(crate) fn demo_answer(method: &Method, path: &str) -> Option<Value> {
    Some(match (method.as_str(), path) {
        ("PATCH", "/users/@me/agreements") | ("POST", "/auth/verify/resend" | "/users/@me/captcha/verify") => Value::Null,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_verifications_cover_the_app() {
        let mut ui = RequiredUi::default();
        for (action, blocks) in [("REQUIRE_VERIFIED_EMAIL", true), ("AGREEMENTS", false), ("SOMETHING_NEW", false), ("REQUIRE_CAPTCHA", true)] {
            ui.set(Some(action));
            assert_eq!(ui.blocks(), blocks, "{action}");
        }
        ui.set(None);
        assert!(!ui.blocks());
    }

    #[test]
    fn a_verified_phone_leads_to_the_email() {
        let mut ui = RequiredUi::default();
        ui.set(Some("REQUIRE_VERIFIED_PHONE"));
        ui.set(Some("REQUIRE_VERIFIED_EMAIL"));
        assert!(ui.phone_done);
        ui.set(Some("REQUIRE_VERIFIED_EMAIL"));
        assert!(ui.phone_done, "the same word again changes nothing");
    }

    #[test]
    fn a_verified_address_closes_its_window() {
        let mut ui = RequiredUi { email: Some(EmailStep::default()), ..Default::default() };
        ui.user_updated(&json!({ "verified": false }));
        assert!(ui.email.is_some());
        ui.user_updated(&json!({ "verified": true }));
        assert!(ui.email.is_none());
    }
}
