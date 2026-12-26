//! My Account's windows for the phone number (add, verify, change, remove) and
//! for disabling or deleting the account, as Discord's.

use eframe::egui::{self, vec2, Id, Label, RichText, TextEdit};
use reqwest::Method;
use serde_json::{json, Value};

use super::button::Button;
use super::countries::COUNTRIES;
use super::settings::ButtonKind;
use super::guild_menu::dialog_over;
use super::security::{answer_row, field};
use crate::app::RustCord;
use crate::i18n::{tr, trf};
use crate::style::Theme;

const PHONE_SEND: &str = "sec:phone-send";
const PHONE_CODE: &str = "sec:phone-code";
const PHONE_SAVE: &str = "sec:phone-save";
const PHONE_REMOVE: &str = "sec:phone-remove";
const REMOVE_ACCOUNT: &str = "sec:remove-account";
/// Developer teams you own stand in the way of removing the account.
const TEAMS: &str = "acct:teams";
const MFA_SMS: u64 = 16;

/// What the number is being added for, which Discord is told.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum PhoneFor {
    Settings,
    /// SMS two-factor is turned on once the number is saved.
    Sms,
    /// A server's verification level.
    Server,
    /// Discord asked for it before anything else.
    Required,
    /// The same, for a number already verified.
    Reverify,
}

impl PhoneFor {
    fn reason(self) -> &'static str {
        match self {
            Self::Settings | Self::Sms => "user_settings_update",
            Self::Server => "guild_phone_required",
            Self::Required | Self::Reverify => "user_action_required",
        }
    }

    fn path(self) -> &'static str {
        match self {
            Self::Reverify => "/users/@me/phone/reverify",
            _ => "/users/@me/phone",
        }
    }

    /// The request that sends the code.
    fn send_body(self, phone: &str) -> Value {
        json!({ "phone": phone, "change_phone_reason": self.reason() })
    }
}

pub(super) enum AccountWindow {
    /// Your number, with Remove and Edit.
    Phone,
    /// `country` is a row of [`COUNTRIES`]; `search` is set while the list of them is open.
    PhoneEnter { country: usize, search: Option<String>, number: String, why: PhoneFor },
    PhoneCode { phone: String, code: String, why: PhoneFor },
    PhonePassword { token: String, phone: String, password: String, why: PhoneFor },
    PhoneRemove { password: String },
    Remove { delete: bool, password: String },
}

impl AccountWindow {
    fn enter(why: PhoneFor) -> Self {
        let country = COUNTRIES.iter().position(|(name, _)| *name == "United States").unwrap_or(0);
        Self::PhoneEnter { country, search: None, number: String::new(), why }
    }
}

/// The countries whose name or dialling code holds what was typed.
fn matching(search: &str) -> impl Iterator<Item = (usize, &'static (&'static str, &'static str))> {
    let wanted = search.trim().trim_start_matches('+').to_lowercase();
    COUNTRIES.iter().enumerate().filter(move |(_, (name, code))| name.to_lowercase().contains(&wanted) || code.starts_with(&wanted))
}

/// "1" and "(555) 555-0123" as the number Discord takes.
fn full_number(country: &str, number: &str) -> String {
    let digits = |s: &str| s.chars().filter(char::is_ascii_digit).collect::<String>();
    format!("+{}{}", digits(country), digits(number))
}

/// The servers you own, which have to change hands before the account goes.
fn owns_servers(app: &RustCord) -> bool {
    let me = app.store.me.as_ref().map(|u| u.id);
    me.is_some() && app.store.guilds.values().any(|g| g.guild.owner_id == me)
}

fn owns_teams(teams: Option<&Result<Value, String>>, me: &str) -> bool {
    matches!(teams, Some(Ok(Value::Array(list))) if list.iter().any(|t| t["owner_user_id"].as_str() == Some(me)))
}

impl RustCord {
    fn open_window(&mut self, window: AccountWindow) {
        (self.security.account, self.security.error) = (Some(window), None);
    }

    /// The Phone Number row: add one, or see the one there is.
    pub(super) fn open_phone(&mut self, has_phone: bool) {
        self.open_window(if has_phone { AccountWindow::Phone } else { AccountWindow::enter(PhoneFor::Settings) });
    }

    /// The phone window for something other than Settings.
    pub(super) fn open_phone_for(&mut self, why: PhoneFor) {
        self.open_window(AccountWindow::enter(why));
    }

    /// SMS two-factor needs a number: add one, then turn SMS on.
    pub(super) fn add_phone_then_sms(&mut self) {
        self.open_window(AccountWindow::enter(PhoneFor::Sms));
    }

    pub(super) fn open_remove_account(&mut self, delete: bool) {
        self.api(TEAMS, Method::GET, "/teams?include_payout_account_status=true", None);
        self.open_window(AccountWindow::Remove { delete, password: String::new() });
    }

    pub(super) fn account_window_answer(&mut self, tag: &str, v: &Value) {
        match (tag, self.security.account.take()) {
            (PHONE_SEND, Some(AccountWindow::PhoneEnter { country, number, why, .. })) => {
                self.security.account = Some(AccountWindow::PhoneCode { phone: full_number(COUNTRIES[country].1, &number), code: String::new(), why });
            }
            // (Asking again for the code.)
            (PHONE_SEND, window) => self.security.account = window,
            (PHONE_CODE, Some(AccountWindow::PhoneCode { phone, why, code })) => match v["token"].as_str() {
                Some(token) => self.security.account = Some(AccountWindow::PhonePassword { token: token.into(), phone, password: String::new(), why }),
                None => {
                    self.security.error = Some(tr("Uh oh, something went wrong. Please try again later.").into());
                    self.security.account = Some(AccountWindow::PhoneCode { phone, why, code });
                }
            },
            (PHONE_SAVE, Some(AccountWindow::PhonePassword { phone, why, .. })) => {
                self.patch_own_account(|me| me["phone"] = json!(phone));
                if why == PhoneFor::Sms {
                    self.enable_sms();
                }
            }
            (PHONE_REMOVE, _) => self.patch_own_account(|me| {
                me["phone"] = Value::Null;
                me["flags"] = json!(me["flags"].as_u64().unwrap_or(0) & !MFA_SMS);
            }),
            (REMOVE_ACCOUNT, _) => {
                // Discord has logged the account out; nothing is left to end.
                if self.demo {
                    self.logout();
                } else {
                    self.account_gone();
                }
            }
            (_, window) => self.security.account = window,
        }
    }

    pub(crate) fn account_windows_ui(&mut self, ctx: &egui::Context) {
        let Some(mut window) = self.security.account.take() else { return };
        let t = self.theme.clone();
        let error = self.security.error.clone();
        let me = self.own_account();
        let pending = &self.api_pending;
        let busy = |tag: &str| pending.contains(tag);
        let mut send: Option<(&str, Method, &str, Value)> = None;
        let mut next: Option<Option<AccountWindow>> = None;
        let close = match &mut window {
            AccountWindow::Phone => dialog_over(ctx, &t, "acct-phone", tr("Edit your phone number"), None, 440.0, |ui| {
                body(ui, &t, &trf("Your current phone number is {phone}", &[("phone", &me["phone"].as_str().unwrap_or_default())]));
                ui.add_space(24.0);
                super::guild_menu::footer(ui, |ui| {
                    if Button::primary("Edit").show(ui, &t).clicked() {
                        next = Some(Some(AccountWindow::enter(PhoneFor::Settings)));
                    }
                    // (Without an email the number is the only way back in.)
                    if me["email"].as_str().is_some_and(|e| !e.is_empty()) && Button::new(ButtonKind::CriticalSecondary, "Remove").show(ui, &t).clicked() {
                        next = Some(Some(AccountWindow::PhoneRemove { password: String::new() }));
                    }
                });
            }),
            AccountWindow::PhoneEnter { country, search, number, why } => dialog_over(ctx, &t, "acct-phone-add", tr("Enter a phone number"), Some(tr("You will receive a text message with a verification code.")), 480.0, |ui| {
                let label = |ui: &mut egui::Ui, text: &str| ui.label(RichText::new(tr(text)).font(crate::style::medium(16.0)).color(t.header_primary));
                if let Some(typed) = search {
                    label(ui, "Country Code");
                    ui.add_space(8.0);
                    let r = ui.add(TextEdit::singleline(typed).id(Id::new("acct-phone-country")).hint_text(tr("Search")).desired_width(f32::INFINITY).margin(vec2(8.0, 10.0)));
                    r.request_focus();
                    ui.add_space(8.0);
                    let mut picked = None;
                    super::scroll::vertical().id_salt("acct-phone-countries").max_height(240.0).show(ui, |ui| {
                        for (i, (name, code)) in matching(typed) {
                            if ui.selectable_label(i == *country, format!("{name}  +{code}")).clicked() {
                                picked = Some(i);
                            }
                        }
                    });
                    if let Some(i) = picked {
                        (*country, *search) = (i, None);
                    }
                    return;
                }
                label(ui, "Phone Number");
                ui.add_space(8.0);
                let mut enter = false;
                ui.horizontal(|ui| {
                    let code = format!("+{}", COUNTRIES[*country].1);
                    if Button::secondary(&code).show(ui, &t).on_hover_text(tr("Country Code")).clicked() {
                        *search = Some(String::new());
                    }
                    let typed = ui.add(TextEdit::singleline(number).id(Id::new("acct-phone-number")).desired_width(f32::INFINITY).char_limit(20).margin(vec2(8.0, 10.0)));
                    enter = typed.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    if ui.memory(|m| m.focused().is_none()) {
                        typed.request_focus();
                    }
                });
                line(ui, &t, &error);
                ui.add_space(8.0);
                ui.add(Label::new(RichText::new(tr("Your phone number can be used to verify one Discord account at a time and is only used for verification and login.")).size(14.0).color(t.text_muted)).wrap());
                let ready = number.chars().any(|c| c.is_ascii_digit());
                match answer_row(ui, &t, ButtonKind::Primary, "Send", ready, busy(PHONE_SEND)) {
                    Some(false) => next = Some(None),
                    pressed if (pressed == Some(true) || enter) && ready && !busy(PHONE_SEND) => {
                        send = Some((PHONE_SEND, Method::POST, why.path(), why.send_body(&full_number(COUNTRIES[*country].1, number))));
                    }
                    _ => {}
                }
            }),
            AccountWindow::PhoneCode { phone, code, why } => dialog_over(ctx, &t, "acct-phone-code", tr("Verify your phone number"), Some(tr("Enter the 6 digit code we sent to your phone.")), 440.0, |ui| {
                let enter = field(ui, &t, "acct-phone-code-box", "Verify Your Number", code, false);
                super::security::digits(code, 6);
                line(ui, &t, &error);
                ui.add_space(8.0);
                if super::button::text_button(ui, "Resend Code", 14.0, t.text_link).clicked() && !busy(PHONE_SEND) {
                    send = Some((PHONE_SEND, Method::POST, why.path(), why.send_body(phone)));
                }
                let ready = code.len() == 6;
                match answer_row(ui, &t, ButtonKind::Primary, "Submit", ready, busy(PHONE_CODE)) {
                    Some(false) => next = Some(None),
                    pressed if (pressed == Some(true) || enter) && ready && !busy(PHONE_CODE) => {
                        send = Some((PHONE_CODE, Method::POST, "/phone-verifications/verify", json!({ "phone": phone, "code": code })));
                    }
                    _ => {}
                }
            }),
            AccountWindow::PhonePassword { token, password, why, .. } => dialog_over(ctx, &t, "acct-phone-password", tr("Enter your password to confirm changes"), None, 440.0, |ui| {
                let enter = field(ui, &t, "acct-phone-pw", "Password", password, true);
                line(ui, &t, &error);
                let ready = !password.is_empty();
                match answer_row(ui, &t, ButtonKind::Primary, "Confirm", ready, busy(PHONE_SAVE)) {
                    Some(false) => next = Some(None),
                    pressed if (pressed == Some(true) || enter) && ready && !busy(PHONE_SAVE) => {
                        send = Some((PHONE_SAVE, Method::POST, why.path(), json!({ "phone_token": token, "password": password, "change_phone_reason": why.reason() })));
                    }
                    _ => {}
                }
            }),
            AccountWindow::PhoneRemove { password } => dialog_over(ctx, &t, "acct-phone-remove", tr("Remove phone number"), None, 440.0, |ui| {
                if me["flags"].as_u64().unwrap_or(0) & MFA_SMS != 0 {
                    body(ui, &t, tr("Removing your phone number will disable SMS backup for two-factor authentication."));
                    ui.add_space(16.0);
                }
                let enter = field(ui, &t, "acct-phone-remove-pw", "Password", password, true);
                line(ui, &t, &error);
                let ready = !password.is_empty();
                match answer_row(ui, &t, ButtonKind::Critical, "Remove", ready, busy(PHONE_REMOVE)) {
                    Some(false) => next = Some(None),
                    pressed if (pressed == Some(true) || enter) && ready && !busy(PHONE_REMOVE) => {
                        send = Some((PHONE_REMOVE, Method::DELETE, "/users/@me/phone", json!({ "password": password, "change_phone_reason": PhoneFor::Settings.reason() })));
                    }
                    _ => {}
                }
            }),
            AccountWindow::Remove { delete, password } => {
                let delete = *delete;
                let my_id = self.store.me.as_ref().map(|u| u.id.to_string()).unwrap_or_default();
                // Discord's order: teams, then servers, then the password.
                let blocked = if owns_teams(self.api_results.get(TEAMS), &my_id) {
                    Some(("You own teams!", "In order to delete or disable your account you must first transfer ownership of all developer teams that you own. Manage your teams in the Developer Portal."))
                } else if owns_servers(self) {
                    Some(("You own servers!", "In order to delete or disable your account you must first transfer ownership of all servers that you own."))
                } else {
                    None
                };
                let title = match (&blocked, delete) {
                    (Some((title, _)), _) => title,
                    (None, true) => "Delete account",
                    (None, false) => "Disable account",
                };
                dialog_over(ctx, &t, "acct-remove", tr(title), None, 440.0, |ui| {
                    if let Some((_, why)) = blocked {
                        body(ui, &t, tr(why));
                        ui.add_space(24.0);
                        super::guild_menu::footer(ui, |ui| {
                            if Button::primary("Okay").show(ui, &t).clicked() {
                                next = Some(None);
                            }
                        });
                        return;
                    }
                    if pending.contains(TEAMS) {
                        ui.add(egui::Spinner::new().size(24.0));
                        return;
                    }
                    body(ui, &t, tr(match delete {
                        true => "Are you sure that you want to delete your account? This will immediately log you out of your account and you will not be able to log in again.",
                        false => "Are you sure that you want to disable your account? This will immediately log you out and make your account inaccessible to anyone.",
                    }));
                    ui.add_space(16.0);
                    let enter = field(ui, &t, "acct-remove-pw", "Password", password, true);
                    line(ui, &t, &error);
                    let ready = !password.is_empty();
                    let action = if delete { "Delete Account" } else { "Disable Account" };
                    match answer_row(ui, &t, ButtonKind::Critical, action, ready, busy(REMOVE_ACCOUNT)) {
                        Some(false) => next = Some(None),
                        pressed if (pressed == Some(true) || enter) && ready && !busy(REMOVE_ACCOUNT) => {
                            let path = if delete { "/users/@me/delete" } else { "/users/@me/disable" };
                            send = Some((REMOVE_ACCOUNT, Method::POST, path, json!({ "password": password })));
                        }
                        _ => {}
                    }
                })
            }
        };
        if close {
            next = Some(None);
        }
        if next.is_some() {
            self.security.error = None;
        }
        self.security.account = match next {
            Some(next) => next,
            None => Some(window),
        };
        if let Some((tag, method, path, body)) = send {
            self.security.error = None;
            self.api_account(tag, method, path, Some(body));
        }
    }
}

fn body(ui: &mut egui::Ui, t: &Theme, text: &str) {
    ui.add(Label::new(RichText::new(text).size(16.0).color(t.text_normal)).wrap());
}

fn line(ui: &mut egui::Ui, t: &Theme, error: &Option<String>) {
    if let Some(e) = error {
        ui.add_space(8.0);
        ui.add(Label::new(RichText::new(e).size(14.0).color(t.danger)).wrap());
    }
}

/// What the demo answers to these windows' requests.
pub(crate) fn demo_answer(method: &Method, path: &str) -> Option<Value> {
    Some(match (method.as_str(), path) {
        ("POST", "/phone-verifications/verify") => json!({ "token": "demo" }),
        ("POST" | "DELETE", "/users/@me/phone") | ("POST", "/users/@me/phone/reverify") => Value::Null,
        ("GET", p) if p.starts_with("/teams") => json!([]),
        ("POST", "/users/@me/disable" | "/users/@me/delete") => Value::Null,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_number_is_sent_as_digits_after_the_country_code() {
        assert_eq!(full_number("1", "(555) 555-0123"), "+15555550123");
        assert_eq!(full_number("44", " 7700 900123"), "+447700900123");
    }

    #[test]
    fn countries_are_found_by_name_or_code() {
        let names = |s| matching(s).map(|(_, c)| c.0).collect::<Vec<_>>();
        assert!(names("united k").contains(&"United Kingdom"));
        assert!(names("+44").contains(&"United Kingdom"));
        assert_eq!(COUNTRIES[matching("jordan").next().unwrap().0].1, "962");
    }

    #[test]
    fn a_reverification_goes_to_its_own_address() {
        assert_eq!(PhoneFor::Reverify.path(), "/users/@me/phone/reverify");
        assert_eq!(PhoneFor::Required.send_body("+1"), json!({ "phone": "+1", "change_phone_reason": "user_action_required" }));
        assert_eq!(PhoneFor::Server.reason(), "guild_phone_required");
    }

    #[test]
    fn only_a_team_you_own_stands_in_the_way() {
        let teams = Ok(json!([{ "owner_user_id": "2" }, { "owner_user_id": "3" }]));
        assert!(owns_teams(Some(&teams), "3"));
        assert!(!owns_teams(Some(&teams), "1"));
        assert!(!owns_teams(Some(&Err("Missing Access".into())), "1"));
        assert!(!owns_teams(None, "1"));
    }
}
