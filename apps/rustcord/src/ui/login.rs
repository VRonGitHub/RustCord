//! Login screen: Discord's own login page (`login_view`) fills the window
//! under the title bar, with a notice bar above it when there is something to
//! say. While the browser is asked for its account (`browser_login`), Discord's
//! "Detecting Account" is there instead.

use super::button::{Button, Size};
use crate::app::RustCord;
use crate::backend::Command;
use crate::browser_login::{Attempt, Ended, Step};
use eframe::egui::{self, vec2, Align2, CentralPanel, Color32, Frame, Rect, RichText, Sense, Stroke, UiBuilder};
use std::time::Instant;

/// Discord's notice bar: 36 px, 14 px medium text, centred.
const NOTICE: f32 = 36.0;

/// What the bar above the login page is about, the most pressing first.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Bar {
    /// Something went wrong (`LoginState::notice`).
    Problem,
    /// The login page takes its time.
    Slow,
    /// An account is being added to the ones already here.
    Adding,
    /// The browser may be signed in already.
    Browser,
}

/// Which bar shows, if any.
fn bar(problem: bool, slow: bool, adding: bool, offer_closed: bool) -> Option<Bar> {
    match () {
        _ if problem => Some(Bar::Problem),
        _ if slow => Some(Bar::Slow),
        _ if adding => Some(Bar::Adding),
        _ if !offer_closed => Some(Bar::Browser),
        _ => None,
    }
}

/// What the login page's bar says when the browser gave no account.
fn why_not(why: &Ended) -> Option<String> {
    match why {
        Ended::Cancelled => None,
        Ended::SignedOut => Some(crate::i18n::tr("Nobody is signed in to Discord in your browser. Log in here instead.").to_string()),
        Ended::TooLong => Some(crate::i18n::tr("Your browser didn't answer. Log in here instead.").to_string()),
        Ended::Failed(e) => Some(crate::i18n::trf("Couldn't log in with your browser's account: {error}", &[("error", e)])),
    }
}

impl RustCord {
    pub fn login_ui(&mut self, ctx: &egui::Context) {
        let t = self.theme.clone();
        CentralPanel::default().frame(Frame::none().fill(t.bg_tertiary)).show(ctx, |ui| {
            let mut area = ui.max_rect();
            if self.login.browser.is_some() {
                self.login.webview_rect = None;
                self.detecting_account(ui, area);
                return;
            }
            if let Some(bar_kind) = bar(self.login.notice.is_some(), self.login.slow_notice, self.adding_account, self.login.browser_offer_closed) {
                let text = match bar_kind {
                    Bar::Problem => self.login.notice.clone().unwrap_or_default(),
                    Bar::Slow => crate::i18n::tr("Discord's login page is taking a long time to load. If it stays empty, check that discord.com opens in your browser.").to_string(),
                    Bar::Adding => crate::i18n::tr("Log in to add an account").to_string(),
                    Bar::Browser => crate::i18n::tr("Already signed in to Discord in your browser?").to_string(),
                };
                let button = match bar_kind {
                    Bar::Slow => Some("Try Again"),
                    Bar::Problem => self.login.browser_failed.then_some("Try Again"),
                    Bar::Adding | Bar::Browser => Some("Continue in Browser"),
                };
                // (The button comes after the text.)
                let again = button.map_or(0.0, |label| 12.0 + super::button::notice_button_width(ui, label));
                // (A long notice wraps, and the bar grows to fit it.)
                let galley = ui.painter().layout(text, crate::style::medium(14.0), Color32::WHITE, (area.width() - 2.0 * NOTICE - again).max(100.0));
                let bar = Rect::from_min_size(area.min, vec2(area.width(), NOTICE.max(galley.size().y + 18.0)));
                area.min.y = bar.bottom();
                ui.painter().rect_filled(bar, 0.0, if matches!(bar_kind, Bar::Adding | Bar::Browser) { t.accent } else { t.danger });
                let text_rect = Align2::CENTER_CENTER.anchor_size(bar.center() - vec2(again / 2.0, 0.0), galley.size());
                ui.painter().galley(text_rect.min, galley, Color32::WHITE);
                if let Some(label) = button {
                    let rect = Rect::from_min_size(egui::pos2(text_rect.right() + 12.0, bar.center().y - 12.0), vec2(again, 24.0));
                    let button = ui.allocate_new_ui(UiBuilder::new().max_rect(rect), |ui| super::button::notice_button(ui, label, Color32::WHITE, crate::style::rgba(255, 255, 255, 40)));
                    if button.inner.clicked() {
                        match bar_kind {
                            Bar::Slow => self.retire_login_view(),
                            _ => self.start_browser_login(false),
                        }
                    }
                }
                let close = Rect::from_center_size(egui::pos2(bar.right() - NOTICE / 2.0, bar.center().y), vec2(24.0, 24.0));
                let b = ui.interact(close, egui::Id::new("login_notice_close"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
                let c = if b.hovered() { Color32::WHITE } else { crate::style::rgba(255, 255, 255, 200) };
                let (m, h) = (ui.painter().round_pos_to_pixels(close.center()), 4.5);
                ui.painter().line_segment([m + vec2(-h, -h), m + vec2(h, h)], Stroke::new(1.5_f32, c));
                ui.painter().line_segment([m + vec2(-h, h), m + vec2(h, -h)], Stroke::new(1.5_f32, c));
                if b.clicked() {
                    match bar_kind {
                        Bar::Slow => self.login.slow_notice = false,
                        Bar::Browser => self.login.browser_offer_closed = true,
                        // (The × goes back to the running account.)
                        Bar::Problem | Bar::Adding if self.adding_account => self.cancel_add_account(),
                        Bar::Problem | Bar::Adding => self.login.notice = None,
                    }
                }
            }
            match self.login.open_error.clone() {
                // WebView2 couldn't start: say so, and offer another go (and,
                // where it isn't installed, Microsoft's installer first).
                Some(err) => {
                    self.login.webview_rect = None;
                    let no_runtime = self.login.no_runtime;
                    let rect = Rect::from_center_size(area.center(), vec2(area.width().min(440.0), if no_runtime { 220.0 } else { 160.0 }));
                    ui.allocate_new_ui(UiBuilder::new().max_rect(rect), |ui| {
                        ui.vertical_centered(|ui| {
                            ui.label(crate::style::bold(crate::i18n::tr("Couldn't open the login page")).size(20.0).color(t.header_primary));
                            ui.add_space(8.0);
                            let detail = if no_runtime {
                                crate::i18n::tr("Discord's login page needs Microsoft's WebView2 Runtime, which isn't on this PC. Install it, then choose Try Again.").to_string()
                            } else {
                                err
                            };
                            ui.label(RichText::new(detail).size(14.0).color(t.header_secondary));
                            ui.add_space(16.0);
                            if no_runtime {
                                if super::button::Button::primary("Get WebView2").show(ui, &t).clicked() {
                                    ui.ctx().open_url(egui::OpenUrl::new_tab(crate::login_view::RUNTIME_DOWNLOAD));
                                }
                                ui.add_space(8.0);
                            }
                            let again = if no_runtime { super::button::Button::secondary("Try Again") } else { super::button::Button::primary("Try Again") };
                            if again.show(ui, &t).clicked() {
                                self.login.open_error = None;
                                self.login.no_runtime = false;
                            }
                        });
                    });
                }
                None => self.login.webview_rect = Some(area),
            }
        });
    }

    /// Discord's "Detecting Account", while the browser is asked: its spinner,
    /// title and text, with a way out for when nothing comes.
    fn detecting_account(&mut self, ui: &mut egui::Ui, area: Rect) {
        let t = self.theme.clone();
        let Some(attempt) = &self.login.browser else { return };
        let page = attempt.page.clone();
        let rect = Rect::from_center_size(area.center(), vec2(area.width().min(480.0) - 32.0, 260.0));
        ui.allocate_new_ui(UiBuilder::new().max_rect(rect), |ui| {
            ui.vertical_centered(|ui| {
                ui.add(egui::Spinner::new().size(40.0).color(t.accent));
                ui.add_space(20.0);
                ui.label(crate::style::bold(crate::i18n::tr("Detecting Account")).size(24.0).color(t.header_primary));
                ui.add_space(8.0);
                ui.label(RichText::new(crate::i18n::tr("Trying to detect a Discord account from your default browser. Gimme just one second...")).size(16.0).color(t.header_secondary));
                ui.add_space(24.0);
                if Button::primary("Open Browser").size(Size::Md).enabled(page.is_some()).show(ui, &t).clicked() {
                    if let Some(page) = &page {
                        ui.ctx().open_url(egui::OpenUrl::new_tab(page));
                    }
                }
                ui.add_space(8.0);
                if super::button::text_button(ui, "Log In Another Way", 14.0, t.text_link).clicked() {
                    self.stop_browser_login();
                }
            });
        });
    }

    /// Ask the browser for the account it is signed in to; `by_itself` when
    /// RustCord does so without being told to.
    pub(crate) fn start_browser_login(&mut self, by_itself: bool) {
        self.stop_browser_login();
        self.login.notice = None;
        self.login.browser_failed = false;
        self.login.browser_tries += 1;
        let (id, stop) = (self.login.browser_tries, tokio_util::sync::CancellationToken::new());
        let patience = if by_itself { crate::browser_login::PATIENCE_AUTO } else { crate::browser_login::PATIENCE };
        self.backend.send(Command::BrowserLogin { id, patience, stop: stop.clone() });
        self.login.browser = Some(Attempt { id, stop, by_itself, page: None });
    }

    pub(crate) fn stop_browser_login(&mut self) {
        if let Some(attempt) = self.login.browser.take() {
            attempt.stop.cancel();
        }
    }

    pub(crate) fn browser_login_step(&mut self, id: u64, step: Step) {
        let ours = self.login.browser.as_ref().is_some_and(|a| a.id == id);
        match step {
            Step::Open(page) if ours => {
                self.ctx.open_url(egui::OpenUrl::new_tab(&page));
                if let Some(attempt) = &mut self.login.browser {
                    attempt.page = Some(page);
                }
            }
            Step::Open(_) => {}
            Step::Ended(Ok(login)) if ours => {
                self.login.browser = None;
                if let Some(locale) = &login.locale {
                    discord::http::set_account_locale(locale);
                }
                if !login.required_actions.is_empty() {
                    log::info!("login: Discord's login answer lists required actions: {}", login.required_actions.join(", "));
                }
                self.login_handed_at = Some(Instant::now());
                let ctx = self.ctx.clone();
                self.show_window(&ctx);
                self.login_with_token(login.token);
            }
            // One given up as it came through: nobody uses it, so it doesn't
            // stay open on the account.
            Step::Ended(Ok(login)) => self.backend.send(Command::EndSession { token: login.token, done: None }),
            Step::Ended(Err(why)) if ours => {
                let by_itself = self.login.browser.take().is_some_and(|a| a.by_itself);
                if !by_itself {
                    self.login.notice = why_not(&why);
                    self.login.browser_failed = self.login.notice.is_some();
                }
            }
            Step::Ended(Err(_)) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_problem_comes_before_the_offer_of_the_browser() {
        assert_eq!(bar(true, true, true, false), Some(Bar::Problem));
        assert_eq!(bar(false, true, true, false), Some(Bar::Slow));
        assert_eq!(bar(false, false, true, true), Some(Bar::Adding));
        assert_eq!(bar(false, false, false, false), Some(Bar::Browser));
        assert_eq!(bar(false, false, false, true), None);
    }

    #[test]
    fn giving_up_is_no_problem_to_report() {
        assert_eq!(why_not(&Ended::Cancelled), None);
        for why in [Ended::SignedOut, Ended::TooLong, Ended::Failed("Invalid handoff token".into())] {
            assert!(why_not(&why).is_some_and(|t| t.contains("browser")), "{why:?}");
        }
        assert!(why_not(&Ended::Failed("Invalid handoff token".into())).unwrap().contains("Invalid handoff token"));
    }
}
