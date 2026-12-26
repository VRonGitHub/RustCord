//! The window Discord's payment pages are shown in (see `checkout_view`).

use super::button::{icon_button, Button, Size};
use crate::app::RustCord;
use crate::checkout_view::{CheckoutView, Event, Page};
use crate::i18n::{tr, trf};
use crate::style::{bold_font, icon, icon_font, Theme};
use eframe::egui::{self, pos2, vec2, Align, Align2, FontId, Id, Layout, Order, Rect, Sense, Stroke, Ui, UiBuilder};
use serde_json::{json, Value};

pub struct Checkout {
    page: Page,
    /// Discord's sign-in for the page: its key, and the tag it comes under.
    handover: (String, String),
    stage: Stage,
    /// Another one, for the browser.
    browser: Option<(String, String)>,
}

enum Stage {
    SigningIn,
    Open(CheckoutView),
    Failed(String),
}

impl Checkout {
    /// Whether a web page is running for it.
    pub fn live(&self) -> bool {
        matches!(self.stage, Stage::Open(_))
    }
}

/// Every sign-in has a tag of its own, so that a late one for a window closed
/// since isn't taken for the open one's.
const TAG: &str = "checkout:";
const BAR_H: f32 = 56.0;
/// Around the page: its corners are square, the window's aren't.
const EDGE: f32 = 12.0;

/// The sign-in in Discord's answer.
fn token(answer: Result<Value, String>) -> Result<String, String> {
    match answer?["handoff_token"].as_str() {
        Some(token) if !token.is_empty() => Ok(token.to_owned()),
        _ => Err(tr("Discord's answer had no sign-in in it.").to_owned()),
    }
}

enum Act {
    Close,
    Retry,
    Browser,
}

impl RustCord {
    /// Opens one of Discord's payment pages in RustCord, signed in as you.
    pub(crate) fn open_checkout(&mut self, page: Page) {
        log::info!("checkout: {}", page.title());
        self.close_checkout();
        self.checkout = Some(Checkout { page, handover: self.ask_handover(), stage: Stage::SigningIn, browser: None });
    }

    fn ask_handover(&mut self) -> (String, String) {
        let key = crate::browser_login::new_key();
        let tag = format!("{TAG}{:08x}", rand::random::<u32>());
        self.api(&tag, reqwest::Method::POST, "/auth/handoff", Some(json!({ "key": key })));
        (key, tag)
    }

    pub(crate) fn close_checkout(&mut self) {
        let live = self.checkout.take().is_some_and(|c| c.live());
        // (A sign-in nobody waits for any more isn't kept.)
        self.api_results.retain(|tag, _| !tag.starts_with(TAG));
        if live {
            crate::diagnostics::release_unused_memory();
        }
    }

    pub(crate) fn checkout_ui(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        let Some(mut c) = self.checkout.take() else { return };
        let t = self.theme.clone();
        let mut act = None;
        if let Some(answer) = c.browser.as_ref().and_then(|(_, tag)| self.api_take(tag)) {
            let key = c.browser.take().map(|(key, _)| key).unwrap_or_default();
            match token(answer) {
                Ok(token) => {
                    ctx.open_url(egui::OpenUrl::new_tab(c.page.signed_in(&key, &token)));
                    act = Some(Act::Close);
                }
                Err(e) => c.stage = Stage::Failed(e),
            }
        }
        let area = window(ctx, &t, &c, &mut act);
        let ppp = ctx.pixels_per_point();
        if let Some(answer) = self.api_take(&c.handover.1) {
            let address = match crate::diagnostics::dev_var("RUSTCORD_DEV_VIEW").as_deref() {
                Ok("checkout") if self.demo => Ok(c.page.signed_out()),
                _ => token(answer).map(|token| c.page.signed_in(&c.handover.0, &token)),
            };
            c.stage = match address.and_then(|address| CheckoutView::open(frame, ctx, &address, area, ppp, t.bg_primary)) {
                Ok(view) => Stage::Open(view),
                Err(e) => {
                    log::warn!("checkout: {e}");
                    Stage::Failed(e)
                }
            };
            ctx.request_repaint();
        }
        if let Stage::Open(view) = &c.stage {
            view.set_bounds(area, ppp);
            // (A web page lies over all RustCord draws, a two-factor question included.)
            view.set_visible(view.loaded() && self.verify.is_empty());
            for event in view.events() {
                match event {
                    Event::Open(url) => ctx.open_url(egui::OpenUrl::new_tab(url)),
                    Event::Done => act = Some(Act::Close),
                }
            }
        }
        match act {
            Some(Act::Close) => {
                let live = c.live();
                self.checkout = Some(c);
                self.close_checkout();
                // (Only Discord knows whether something was bought before it closed.)
                if live {
                    self.refresh_billing();
                }
            }
            Some(Act::Retry) => {
                c.handover = self.ask_handover();
                c.stage = Stage::SigningIn;
                self.checkout = Some(c);
            }
            Some(Act::Browser) => {
                c.browser = Some(self.ask_handover());
                self.checkout = Some(c);
            }
            None => self.checkout = Some(c),
        }
    }
}

/// The window around the page; where the page goes.
fn window(ctx: &egui::Context, t: &Theme, c: &Checkout, act: &mut Option<Act>) -> Rect {
    crate::style::backdrop_under(ctx, "checkout_dim", Order::Foreground, 170, "checkout");
    let screen = ctx.screen_rect();
    let card = Rect::from_center_size(screen.center(), vec2(1000.0, 860.0).min(screen.size() - vec2(48.0, 48.0)));
    let area = Rect::from_min_max(card.min + vec2(EDGE, BAR_H), card.max - vec2(EDGE, EDGE));
    egui::Area::new(Id::new("checkout")).order(Order::Foreground).fixed_pos(card.min).show(ctx, |ui| {
        ui.allocate_rect(card, Sense::click());
        ui.painter().rect(card, 12.0, t.surface_high, Stroke::new(1.0_f32, super::modal_border(t)));
        let bar = Rect::from_min_max(card.min + vec2(20.0, 0.0), pos2(card.right() - 8.0, card.top() + BAR_H));
        let title = ui.painter().text(bar.left_center(), Align2::LEFT_CENTER, tr(c.page.title()), bold_font(16.0), t.header_primary);
        // Whose page it is, as a browser says it.
        if let Stage::Open(view) = &c.stage {
            let lock = ui.painter().text(title.right_center() + vec2(16.0, 0.0), Align2::LEFT_CENTER, icon::LOCK, icon_font(12.0), t.text_muted);
            ui.painter().text(lock.right_center() + vec2(6.0, 0.0), Align2::LEFT_CENTER, view.host(), FontId::proportional(14.0), t.text_muted);
        }
        let mut right = ui.new_child(UiBuilder::new().max_rect(bar).layout(Layout::right_to_left(Align::Center)));
        if icon_button(&mut right, t, icon::CLOSE, Size::Sm, tr("Close")).clicked() {
            *act = Some(Act::Close);
        }
        if !matches!(c.stage, Stage::Failed(_)) && Button::secondary("Open in Browser").size(Size::Sm).loading(c.browser.is_some()).show(&mut right, t).clicked() {
            *act = Some(Act::Browser);
        }
        ui.painter().rect_filled(area, 0.0, t.bg_primary);
        match &c.stage {
            Stage::Failed(why) => failed(ui, t, area, why, c.browser.is_some(), act),
            Stage::Open(view) if view.loaded() => {}
            _ => {
                ui.put(Rect::from_center_size(area.center(), vec2(32.0, 32.0)), egui::Spinner::new().size(32.0).color(t.text_muted));
            }
        }
    });
    area
}

fn failed(ui: &mut Ui, t: &Theme, area: Rect, why: &str, browser: bool, act: &mut Option<Act>) {
    let mut ui = ui.new_child(UiBuilder::new().max_rect(Rect::from_center_size(area.center(), vec2(area.width().min(440.0), 160.0))).layout(Layout::top_down(Align::Center)));
    ui.add(egui::Label::new(egui::RichText::new(trf("Couldn't open Discord's page: {e}", &[("e", &why)])).size(16.0).color(t.text_normal)).wrap());
    ui.add_space(20.0);
    let buttons = [Button::primary("Try Again"), Button::secondary("Open in Browser").loading(browser)];
    let width: f32 = buttons.iter().map(|b| b.measure(&ui)).sum::<f32>() + 8.0;
    ui.allocate_ui_with_layout(vec2(width, Size::Md.height()), Layout::left_to_right(Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        for (button, on) in buttons.into_iter().zip([Act::Retry, Act::Browser]) {
            if button.show(ui, t).clicked() {
                *act = Some(on);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_opens_only_with_a_sign_in() {
        assert_eq!(token(Ok(json!({ "handoff_token": "abc" }))), Ok("abc".to_owned()));
        assert!(token(Ok(json!({ "handoff_token": "" }))).is_err());
        assert!(token(Ok(json!({}))).is_err());
        assert_eq!(token(Err("401".into())), Err("401".to_owned()));
    }
}
