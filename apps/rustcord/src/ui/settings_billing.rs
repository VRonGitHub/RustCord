//! What the Boosts, Subscriptions, Gift Inventory and Billing pages can do:
//! move or cancel Boosts, cancel or resume a subscription, make and revoke
//! gift links, and manage payment methods. Entering a card is Discord's page.

use super::button::{Alert, Button, Size};
use crate::app::RustCord;
use crate::checkout_view::Page;
use crate::style::{overlay, Theme};
use discord::Id;
use eframe::egui::{self, Frame, Margin, RichText, Stroke, Ui};
use reqwest::Method;
use serde_json::{json, Value};

const EDIT_TAG: &str = "bill:edit";
const BOOSTS_TAG: &str = "us:boost-slots";
const BOOSTS_PATH: &str = "/users/@me/guilds/premium/subscription-slots";
const GIFTS_TAG: &str = "us:gifts";
const GIFTS_PATH: &str = "/users/@me/entitlements/gifts";
const SOURCES_TAG: &str = "us:sources";
const SOURCES_PATH: &str = "/users/@me/billing/payment-sources";
/// Payment source type of Discord's gift card balance.
const WALLET: u64 = 19;

#[derive(Default)]
pub struct State {
    ask: Option<Ask>,
    /// What to send once the request under way succeeds (a Boost's new server).
    then: Option<Request>,
    /// The gift groups whose links are shown.
    open_gifts: Vec<Group>,
}

#[derive(Clone, Debug, PartialEq)]
struct Request {
    method: Method,
    path: String,
    body: Option<Value>,
}

impl Request {
    fn new(method: Method, path: impl Into<String>, body: Option<Value>) -> Self {
        Self { method, path: path.into(), body }
    }
}

/// A change waiting for your yes.
struct Ask {
    title: &'static str,
    text: String,
    button: &'static str,
    danger: bool,
    request: Request,
    then: Option<Request>,
}

/// Gifts of one thing: what a link is made for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Group {
    sku: Id,
    plan: Option<Id>,
}

impl Group {
    fn tag(self) -> String {
        format!("bill:codes:{}:{}", self.sku, self.plan.map_or(0, |p| p.0))
    }

    fn query(self) -> String {
        let plan = self.plan.map(|p| format!("&subscription_plan_id={p}")).unwrap_or_default();
        format!("/users/@me/entitlements/gift-codes?sku_id={}{plan}", self.sku)
    }

    fn body(self) -> Value {
        let mut body = json!({ "sku_id": self.sku.to_string() });
        if let Some(plan) = self.plan {
            body["subscription_plan_id"] = json!(plan.to_string());
        }
        body
    }
}

/// Your unused gifts, counted by what they are, in Discord's order.
fn groups(gifts: &[Value]) -> Vec<(Group, String, usize)> {
    let mut out: Vec<(Group, String, usize)> = Vec::new();
    for gift in gifts.iter().filter(|g| g["consumed"].as_bool() != Some(true)) {
        let Some(sku) = Id::from_value(&gift["sku_id"]) else { continue };
        let group = Group { sku, plan: Id::from_value(&gift["subscription_plan_id"]) };
        match out.iter_mut().find(|g| g.0 == group) {
            Some(g) => g.2 += 1,
            None => {
                let name = gift["subscription_plan"]["name"].as_str().or(gift["sku"]["name"].as_str()).unwrap_or_default();
                out.push((group, name.to_string(), 1));
            }
        }
    }
    out
}

/// The update that makes `source` your default, with the address and expiry it
/// has now; `None` if Discord sent no address to send back.
fn make_default(source: &Value) -> Option<Value> {
    let address = source.get("billing_address").filter(|a| a.is_object())?;
    let mut body = json!({ "billing_address": address, "default": true });
    for key in ["expires_month", "expires_year"] {
        if let Some(v) = source.get(key).filter(|v| !v.is_null()) {
            body[key] = v.clone();
        }
    }
    Some(body)
}

/// "Visa ending in 4242", a PayPal address, or what kind it is.
fn source_name(source: &Value) -> String {
    match (source["last_4"].as_str(), source["email"].as_str()) {
        (Some(last), _) => {
            let brand = source["brand"].as_str().unwrap_or("Card");
            let brand: String = brand.chars().enumerate().map(|(i, c)| if i == 0 { c.to_ascii_uppercase() } else { c }).collect();
            format!("{brand} •••• {last}")
        }
        (None, Some(email)) => format!("PayPal {email}"),
        _ => crate::i18n::tr("Payment method").to_string(),
    }
}

fn card(ui: &mut Ui, t: &Theme, body: impl FnOnce(&mut Ui)) {
    Frame::none().fill(overlay(0.04)).stroke(Stroke::new(1.0_f32, t.border_subtle)).rounding(8.0).inner_margin(Margin::symmetric(16.0, 12.0)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        body(ui);
    });
    ui.add_space(8.0);
}

fn button(ui: &mut Ui, t: &Theme, label: &str) -> bool {
    Button::secondary(label).size(Size::Sm).show(ui, t).clicked()
}

impl RustCord {
    fn billing_send(&mut self, r: Request) {
        self.api(EDIT_TAG, r.method, r.path, r.body);
    }

    /// The change's answer, and the question in front of one; every frame.
    pub(super) fn billing_ui(&mut self, ctx: &egui::Context) {
        if let Some(answer) = self.api_take(EDIT_TAG) {
            match answer {
                Err(e) => {
                    self.commerce.billing.then = None;
                    self.toast(e, true);
                }
                Ok(made) => {
                    if let Some(next) = self.commerce.billing.then.take() {
                        self.billing_send(next);
                    } else {
                        // A new gift link: its group's list is read again.
                        if let Some(sku) = Id::from_value(&made["sku_id"]) {
                            for g in self.commerce.billing.open_gifts.clone().into_iter().filter(|g| g.sku == sku) {
                                self.api_refresh(&g.tag(), g.query());
                            }
                        }
                    }
                }
            }
            if !self.api_busy(EDIT_TAG) {
                self.billing_reload();
            }
        }
        let Some(ask) = self.commerce.billing.ask.take() else { return };
        let t = self.theme.clone();
        let action = if ask.danger { Button::critical(ask.button) } else { Button::primary(ask.button) };
        let answer = Alert::new("billing_ask", crate::i18n::tr(ask.title), action).subtitle(&ask.text).show(ctx, &t, |_| {});
        if answer.confirm {
            self.commerce.billing.then = ask.then;
            self.billing_send(ask.request);
        } else if !answer.cancel {
            self.commerce.billing.ask = Some(ask);
        }
    }

    /// Reads again whatever of these pages has been read before.
    fn billing_reload(&mut self) {
        for (tag, path) in [(BOOSTS_TAG, BOOSTS_PATH), (GIFTS_TAG, GIFTS_PATH), (SOURCES_TAG, SOURCES_PATH), (super::nitro::SUBSCRIPTIONS, super::nitro::SUBSCRIPTIONS_AGAIN)] {
            if self.api_result(tag).is_some() {
                self.api_refresh(tag, path);
            }
        }
        for g in self.commerce.billing.open_gifts.clone() {
            if self.api_result(&g.tag()).is_some() {
                self.api_refresh(&g.tag(), g.query());
            }
        }
    }

    /// One Boost slot's buttons: apply, move, cancel, uncancel.
    pub(super) fn boost_slot_actions(&mut self, ui: &mut Ui, t: &Theme, slot: &Value) {
        let Some(id) = Id::from_value(&slot["id"]) else { return };
        let applied = &slot["premium_guild_subscription"];
        let at = Id::from_value(&applied["guild_id"]).zip(Id::from_value(&applied["id"]));
        let cooling = slot["cooldown_ends_at"].as_str().and_then(|c| chrono::DateTime::parse_from_rfc3339(c).ok()).is_some_and(|c| c > chrono::Utc::now());
        let cancelled = slot["canceled"].as_bool() == Some(true);
        let idle = !self.api_busy(EDIT_TAG);
        let mut servers: Vec<(Id, String)> = self.store.guilds.values().map(|g| (g.guild.id, g.guild.name.clone())).filter(|g| Some(g.0) != at.map(|a| a.0)).collect();
        servers.sort_by_cached_key(|g| g.1.to_lowercase());
        let mut to = None;
        ui.horizontal(|ui| {
            ui.add_enabled_ui(idle, |ui| {
                if !cooling {
                    let popup = ui.id().with(("boost_servers", id));
                    let r = Button::secondary(if at.is_some() { "Transfer Boost" } else { "Boost This Server" }).size(Size::Sm).show(ui, t);
                    if r.clicked() {
                        ui.memory_mut(|m| m.toggle_popup(popup));
                    }
                    egui::popup::popup_below_widget(ui, popup, &r, egui::PopupCloseBehavior::CloseOnClick, |ui| {
                        crate::ui::scroll::vertical().max_height(240.0).show(ui, |ui| {
                            ui.set_width(240.0);
                            for (guild, name) in &servers {
                                if super::select::option(ui, false, name.as_str()).clicked() {
                                    to = Some(*guild);
                                }
                            }
                        });
                    });
                }
                if cancelled {
                    if button(ui, t, "Uncancel Boost") {
                        self.commerce.billing.ask = Some(Ask { title: "Uncancel Boost", text: crate::i18n::tr("Would you like to uncancel this Server Boost?").to_string(), button: "Uncancel", danger: false, request: Request::new(Method::POST, format!("{BOOSTS_PATH}/{id}/uncancel"), None), then: None });
                    }
                } else if button(ui, t, "Cancel Boost") {
                    self.commerce.billing.ask = Some(Ask { title: "Cancel Boost", text: crate::i18n::tr("Are you sure you want to cancel this Server Boost?").to_string(), button: "Cancel Boost", danger: true, request: Request::new(Method::POST, format!("{BOOSTS_PATH}/{id}/cancel"), None), then: None });
                }
            });
        });
        let Some(guild) = to else { return };
        let apply = Request::new(Method::PUT, format!("/guilds/{guild}/premium/subscriptions"), Some(json!({ "user_premium_guild_subscription_slot_ids": [id.to_string()], "disable_powerup_auto_apply": false })));
        let ask = match at {
            None => Ask { title: "Boost This Server", text: self.store.guilds.get(&guild).map(|g| g.guild.name.clone()).unwrap_or_default(), button: "Boost This Server", danger: false, request: apply, then: None },
            Some((from, boost)) => Ask {
                title: "Transfer Server Boost?",
                text: crate::i18n::tr("Are you sure you want to transfer this Server Boost? The current server will lose progress if you continue.").to_string(),
                button: "Transfer Boost",
                danger: true,
                request: Request::new(Method::DELETE, format!("/guilds/{from}/premium/subscriptions/{boost}"), None),
                then: Some(apply),
            },
        };
        self.commerce.billing.ask = Some(ask);
    }

    /// A subscription card's buttons: cancel, resume, or pay what is owed.
    pub(super) fn subscription_actions(&mut self, ui: &mut Ui, t: &Theme, sub: &Value) {
        let Some(id) = Id::from_value(&sub["id"]) else { return };
        let path = format!("/users/@me/billing/subscriptions/{id}");
        let idle = !self.api_busy(EDIT_TAG);
        ui.add_enabled_ui(idle, |ui| {
            ui.horizontal(|ui| match sub["status"].as_u64() {
                Some(1) if button(ui, t, "Cancel Subscription") => {
                    // Cancelling a shared plan takes it from everyone on it.
                    let text = if super::nitro_squad::is_group(sub) {
                        crate::i18n::trf("If canceled, all members will lose perks, and you can join another group plan after the {cooldownMonths}-month cool down ends.", &[("cooldownMonths", &12)])
                    } else {
                        crate::i18n::tr("Are you sure you want to cancel?").to_string()
                    };
                    self.commerce.billing.ask = Some(Ask { title: "Cancel Subscription", text, button: "Cancel Subscription", danger: true, request: Request::new(Method::DELETE, path, None), then: None });
                }
                Some(3) if button(ui, t, "Resubscribe") => {
                    self.commerce.billing.ask = Some(Ask { title: "Resubscribe", text: String::new(), button: "Resubscribe", danger: false, request: Request::new(Method::PATCH, path, Some(json!({ "status": 1 }))), then: None });
                }
                Some(2 | 6) if button(ui, t, "Update Payment Information") => self.open_checkout(Page::PastDue),
                _ => {}
            });
        });
    }

    /// Gift Inventory's "Gifts I Purchased": each thing with its links.
    pub(super) fn gift_links(&mut self, ui: &mut Ui, t: &Theme, gifts: &[Value]) {
        let idle = !self.api_busy(EDIT_TAG);
        for (group, name, count) in groups(gifts) {
            let open = self.commerce.billing.open_gifts.contains(&group);
            card(ui, t, |ui| {
                let name = if name.is_empty() { crate::i18n::tr("A gift").to_string() } else { name.clone() };
                let title = if count > 1 { crate::i18n::trf("{n} × {name}", &[("n", &count), ("name", &name)]) } else { name };
                ui.label(RichText::new(title).font(crate::style::medium(16.0)).color(t.header_primary));
                if !open {
                    if button(ui, t, "Show Gift Links") {
                        self.commerce.billing.open_gifts.push(group);
                    }
                    return;
                }
                self.api_get_once(&group.tag(), group.query());
                let codes = match self.api_result(&group.tag()) {
                    None => return super::chat_placeholder::text_rows(ui, 2, t.text_normal, 4),
                    Some(Err(e)) => {
                        ui.label(RichText::new(e).size(14.0).color(t.danger));
                        if button(ui, t, "Try again") {
                            self.api_results.remove(&group.tag());
                        }
                        return;
                    }
                    Some(Ok(v)) => v.as_array().cloned().unwrap_or_default(),
                };
                for code in codes.iter().filter_map(|c| c["code"].as_str()) {
                    let link = format!("https://discord.gift/{code}");
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(&link).monospace().size(13.0).color(t.text_normal));
                        if button(ui, t, "Copy") {
                            ui.ctx().copy_text(link.clone());
                            self.toast(crate::i18n::tr("Copied"), false);
                        }
                        ui.add_enabled_ui(idle, |ui| {
                            if button(ui, t, "Revoke") {
                                let path = format!("/users/@me/entitlements/gift-codes/{code}");
                                self.commerce.billing.ask = Some(Ask { title: "Revoke", text: link.clone(), button: "Revoke", danger: true, request: Request::new(Method::DELETE, path, None), then: None });
                            }
                        });
                    });
                }
                ui.add_enabled_ui(idle, |ui| {
                    if codes.len() < count && button(ui, t, "Generate Link") {
                        self.billing_send(Request::new(Method::POST, "/users/@me/entitlements/gift-codes", Some(group.body())));
                    }
                });
            });
        }
    }

    /// Billing's payment methods, with the gift card balance.
    pub(super) fn payment_methods(&mut self, ui: &mut Ui, t: &Theme, sources: &[Value]) {
        let idle = !self.api_busy(EDIT_TAG);
        if sources.iter().all(|s| s["type"].as_u64() == Some(WALLET)) {
            ui.label(RichText::new(crate::i18n::tr("You have no saved payment methods.")).size(14.0).color(t.text_muted));
            ui.add_space(8.0);
        }
        for source in sources {
            let Some(id) = source["id"].as_str() else { continue };
            if source["type"].as_u64() == Some(WALLET) {
                let tag = format!("bill:wallet:{id}");
                self.api_get_once(&tag, format!("/users/@me/billing/wallet/{id}/information?get_history=false"));
                let balance = self.api_result(&tag).map(|r| r.as_ref().map(|v| super::settings::money(v["balance"].as_i64().unwrap_or(0), v["currency"].as_str().unwrap_or(""))).map_err(Clone::clone));
                card(ui, t, |ui| {
                    ui.label(RichText::new(crate::i18n::tr("Gift Card Balance")).font(crate::style::medium(16.0)).color(t.header_primary));
                    match balance {
                        None => super::chat_placeholder::text_rows(ui, 1, t.text_normal, 3),
                        Some(Ok(amount)) => {
                            ui.label(RichText::new(amount).size(15.0).color(t.text_normal));
                        }
                        Some(Err(e)) => {
                            ui.label(RichText::new(e).size(14.0).color(t.danger));
                        }
                    }
                });
                continue;
            }
            let path = format!("{SOURCES_PATH}/{id}");
            card(ui, t, |ui| {
                ui.label(RichText::new(source_name(source)).font(crate::style::medium(16.0)).color(t.header_primary));
                if source["invalid"].as_bool() == Some(true) {
                    ui.label(RichText::new(crate::i18n::tr("This payment method is invalid.")).size(13.0).color(t.danger));
                }
                let default = source["default"].as_bool() == Some(true);
                if default {
                    ui.label(RichText::new(crate::i18n::tr("Default")).size(13.0).color(t.text_muted));
                }
                ui.add_enabled_ui(idle, |ui| {
                    ui.horizontal(|ui| {
                        if !default && button(ui, t, "Set as default") {
                            match make_default(source) {
                                Some(body) => self.billing_send(Request::new(Method::PATCH, path.clone(), Some(body))),
                                None => self.open_checkout(Page::Manage),
                            }
                        }
                        if button(ui, t, "Remove") {
                            self.commerce.billing.ask = Some(Ask { title: "Remove Payment Method", text: source_name(source), button: "Remove", danger: true, request: Request::new(Method::DELETE, path.clone(), None), then: None });
                        }
                    });
                });
            });
        }
        if button(ui, t, "Add Payment Method") {
            self.open_checkout(Page::PaymentMethod);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unused_gifts_are_counted_by_thing() {
        let gifts = [json!({ "sku_id": "1", "subscription_plan_id": "2", "subscription_plan": { "name": "Nitro Monthly" } }), json!({ "sku_id": "1", "subscription_plan_id": "2" }), json!({ "sku_id": "3", "sku": { "name": "Game" }, "consumed": true })];
        let found = groups(&gifts);
        let group = Group { sku: Id(1), plan: Some(Id(2)) };
        assert_eq!(found, [(group, "Nitro Monthly".to_string(), 2)]);
        assert_eq!(group.body(), json!({ "sku_id": "1", "subscription_plan_id": "2" }));
        assert_eq!(group.query(), "/users/@me/entitlements/gift-codes?sku_id=1&subscription_plan_id=2");
        assert_eq!(Group { sku: Id(1), plan: None }.body(), json!({ "sku_id": "1" }));
    }

    #[test]
    fn a_default_keeps_the_address_and_expiry_or_is_not_sent() {
        let source = json!({ "id": "9", "billing_address": { "line_1": "1 Crab Road", "country": "GB" }, "expires_month": 4, "expires_year": 2030 });
        assert_eq!(make_default(&source), Some(json!({ "billing_address": { "line_1": "1 Crab Road", "country": "GB" }, "default": true, "expires_month": 4, "expires_year": 2030 })));
        assert_eq!(make_default(&json!({ "id": "9" })), None);
    }
}
