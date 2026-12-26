//! Discord's age check: the ways Discord offers to confirm your age group.
//! The check itself is another company's page, which opens in the browser.

use eframe::egui::{self, Label, RichText, Sense, Ui};
use reqwest::Method;
use serde_json::{json, Value};

use super::button::{Button, Size};
use super::guild_menu::dialog_over;
use crate::app::RustCord;
use crate::i18n::tr;
use crate::style::Theme;

const METHODS: &str = "age:methods";
const START: &str = "age:start";
const HELP: &str = "https://support.discord.com/hc/articles/30326565624343";

/// Your age group, from `age_verification_status`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Group {
    Unconfirmed,
    Teen,
    Adult,
}

impl Group {
    pub(super) fn of(account: &Value) -> Self {
        match account["age_verification_status"].as_u64() {
            Some(2 | 5) => Self::Teen,
            Some(3 | 4) => Self::Adult,
            _ => Self::Unconfirmed,
        }
    }

    /// What Settings says about the group.
    pub(super) fn explanation(self) -> &'static str {
        match self {
            Self::Unconfirmed => "Your age group hasn’t been confirmed yet, so some content and settings meant for adults aren’t available until you confirm you’re an adult.",
            Self::Teen => "You’re in the teen age group (13-17), so you have additional protections and content and settings meant for adults aren’t available. If your age group isn’t correct, you can confirm you’re an adult.",
            Self::Adult => "You’re in the adult age group (18+) and have access to age-restricted content, spaces, and settings.",
        }
    }

    /// The button that opens the age check, where there is one.
    pub(super) fn button(self) -> Option<&'static str> {
        match self {
            Self::Unconfirmed => Some("Confirm Age"),
            Self::Teen => Some("Update Age"),
            Self::Adult => None,
        }
    }
}

#[derive(Default)]
pub struct AgeUi {
    open: bool,
    /// When it was opened (ms): an answer to an earlier window doesn't count.
    opened: u64,
    /// The method being started, by its place in the list.
    starting: Option<usize>,
    error: Option<String>,
    /// The check's page is open in the browser.
    started: bool,
}

/// The check's page from Discord's answer: only ever a web address.
fn check_page(answer: &Value) -> Option<&str> {
    answer["verification_webview_url"].as_str().filter(|u| u.starts_with("https://"))
}

impl AgeUi {
    pub(super) fn is_open(&self) -> bool {
        self.open
    }
}

impl RustCord {
    pub(crate) fn open_age_check(&mut self) {
        self.age = AgeUi { open: true, opened: crate::app::now_ms(), ..Default::default() };
        self.api(METHODS, Method::GET, "/age-verification/methods/v2", None);
    }

    pub(crate) fn age_ui(&mut self, ctx: &egui::Context) {
        if !self.age.open {
            return;
        }
        let start = format!("{START}:{}", self.age.opened);
        if let Some(result) = self.api_take(&start) {
            self.age.starting = None;
            match result {
                Ok(v) => match check_page(&v) {
                    Some(url) => {
                        // (You just asked for it, and Discord named the page.)
                        self.allowed_link = Some(url.to_owned());
                        ctx.open_url(egui::OpenUrl::new_tab(url));
                        self.age.started = true;
                    }
                    None => self.age.error = Some(tr("We couldn’t start age verification. Please close this window and try again.").into()),
                },
                Err(e) => self.age.error = Some(e),
            }
        }
        let t = self.theme.clone();
        let methods = self.api_result(METHODS).cloned();
        let (mut pick, mut reload, mut help) = (None, false, false);
        let close = dialog_over(ctx, &t, "age-check", tr("Confirm your age group"), Some(tr("If confirmed as an adult (18+), you will have access to age-restricted content and settings.")), 480.0, |ui| {
            match &methods {
                None => {
                    ui.add(egui::Spinner::new().size(24.0));
                }
                Some(Err(e)) => {
                    note(ui, tr("Something went wrong loading verification methods. Please try again."), t.danger);
                    note(ui, e, t.text_muted);
                    reload = Button::secondary("Reload").show(ui, &t).clicked();
                }
                Some(Ok(v)) => {
                    if let Some(warning) = v["outage_banner_message"].as_str() {
                        note(ui, warning, t.danger);
                    }
                    let list = v["methods"].as_array().map(Vec::as_slice).unwrap_or_default();
                    if list.is_empty() {
                        note(ui, tr("No age verification methods available. Please check again shortly."), t.danger);
                        reload = Button::secondary("Reload").show(ui, &t).clicked();
                    }
                    for (i, method) in list.iter().enumerate() {
                        if method_card(ui, &t, method, self.age.starting == Some(i)) && self.age.starting.is_none() {
                            pick = Some((i, json!({ "method": method["method"], "vendor": method["vendor"] })));
                        }
                        ui.add_space(8.0);
                    }
                    if let Some(footer) = v["footer_message"].as_str() {
                        note(ui, footer, t.text_muted);
                    }
                }
            }
            if self.age.started {
                note(ui, tr("The check is open in your browser."), t.text_normal);
            }
            if let Some(e) = &self.age.error {
                note(ui, e, t.danger);
            }
            help = super::button::text_button(ui, "Need help? See how to confirm.", 14.0, t.text_link).clicked();
        });
        if help {
            ctx.open_url(egui::OpenUrl::new_tab(HELP));
        }
        if reload {
            self.api(METHODS, Method::GET, "/age-verification/methods/v2", None);
        }
        if let Some((i, body)) = pick {
            (self.age.starting, self.age.error, self.age.started) = (Some(i), None, false);
            // (Sent once: each start counts against Discord's limit.)
            self.api_account(&start, Method::POST, "/age-verification/verify/v2", Some(body));
        }
        if close {
            self.age = AgeUi::default();
            self.api_results.remove(METHODS);
        }
    }
}

fn note(ui: &mut Ui, text: &str, color: egui::Color32) {
    ui.add(Label::new(RichText::new(text).size(14.0).color(color)).wrap());
    ui.add_space(8.0);
}

/// One way to be checked: its name, what it asks of you and who runs it.
fn method_card(ui: &mut Ui, t: &Theme, method: &Value, starting: bool) -> bool {
    let card = egui::Frame::none().fill(t.input_bg).rounding(8.0).inner_margin(egui::Margin::same(12.0)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.set_width(ui.available_width() - 90.0);
                ui.label(RichText::new(method["title"].as_str().unwrap_or_default()).font(crate::style::medium(16.0)).color(t.header_primary));
                for key in ["description", "provided_by"] {
                    if let Some(text) = method[key].as_str() {
                        ui.add(Label::new(RichText::new(text).size(14.0).color(t.text_muted)).wrap());
                    }
                }
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| Button::primary("Select").size(Size::Sm).loading(starting).show(ui, t).clicked()).inner
        })
        .inner
    });
    card.inner || card.response.interact(Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

/// What the demo answers to these requests.
pub(crate) fn demo_answer(method: &Method, path: &str) -> Option<Value> {
    Some(match (method.as_str(), path) {
        ("GET", "/age-verification/methods/v2") => json!({
            "methods": [
                { "method": 1, "vendor": 3, "title": "Face scan", "description": "Use your camera to estimate your age. The video never leaves your device.", "provided_by": "Provided by k-ID" },
                { "method": 2, "vendor": 3, "title": "ID scan", "description": "Scan a government ID to confirm your age.", "provided_by": "Provided by k-ID" },
            ],
        }),
        ("POST", "/age-verification/verify/v2") => json!({ "verification_webview_url": "https://example.com/age-check" }),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_status_names_the_group() {
        let of = |s: u64| Group::of(&json!({ "age_verification_status": s }));
        assert_eq!([of(1), of(2), of(3), of(4), of(5)], [Group::Unconfirmed, Group::Teen, Group::Adult, Group::Adult, Group::Teen]);
        assert_eq!(Group::of(&Value::Null), Group::Unconfirmed);
        assert_eq!(Group::Adult.button(), None);
    }

    #[test]
    fn only_a_web_page_is_opened() {
        assert_eq!(check_page(&json!({ "verification_webview_url": "https://k-id.example/x" })), Some("https://k-id.example/x"));
        assert_eq!(check_page(&json!({ "verification_webview_url": "file:///etc/passwd" })), None);
        assert_eq!(check_page(&json!({ "incode_parameters": {} })), None);
    }
}
