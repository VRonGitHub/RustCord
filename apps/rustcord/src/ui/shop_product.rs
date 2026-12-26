//! The Shop's product window, with the item tried on your own profile, and
//! buying it with Orbs: a draft order, Discord's confirmation and its
//! signature. Money purchases stay on Discord's page.

use super::button::{Button, Size};
use super::guild_menu::{dialog, footer};
use super::paint_avatar;
use super::solvable::ApiCall;
use crate::app::RustCord;
use crate::style::{bold_font, Theme};
use discord::commerce::{Money, ShopProduct};
use discord::Id;
use eframe::egui::{self, pos2, vec2, Align2, Color32, Rect, RichText, Sense, Ui};
use reqwest::Method;
use serde_json::{json, Value};
use std::time::{Duration, Instant};

const OWNED_TAG: &str = "shop:owned";
const ORDER_TAG: &str = "shop:order:";
const SIGN_TAG: &str = "shop:sign:";
const ENTITLEMENTS_TAG: &str = "shop:entitlements:";
const DISCARD_TAG: &str = "shop:discard";
/// Discord's waits between looks for what a signed order gave.
const WAITS_MS: [u64; 6] = [250, 500, 1000, 1500, 2500, 4250];

#[derive(Default)]
pub struct State {
    window: Option<Window>,
    /// Draft orders still on their way when their windows closed, to be discarded.
    closed_orders: Vec<ApiCall>,
}

struct Window {
    product: ShopProduct,
    stage: Stage,
}

enum Stage {
    Product,
    /// The confirmation is up and the draft order is being made.
    Ordering(ApiCall),
    Confirm { order: Id },
    Signing { order: Id, call: ApiCall },
    /// Signed: `tries` looks for the item so far, the next one at `at`.
    Fetching { order: Id, tries: usize, at: Instant, sent: bool },
    Done,
    /// Signed, but the item isn't there yet.
    Pending,
    Failed(String),
}

/// Each order has a tag of its own: an earlier window's answer must never
/// become the order another item's window signs.
fn order_tag() -> String {
    format!("{ORDER_TAG}{:016x}", rand::random::<u64>())
}

/// What the product costs in Orbs, the member price first with Nitro.
fn orbs_cost(p: &ShopProduct, nitro: bool) -> Option<u64> {
    let orbs = |key: &str| p.prices.get(key).into_iter().flat_map(|x| &x.country_prices.prices).find(|m| m.currency == "discord_orb").map(|m| m.amount);
    nitro.then(|| orbs("4")).flatten().or_else(|| orbs("0")).or_else(|| p.prices.keys().find_map(|k| orbs(k)))
}

/// What it costs in money, if money buys it.
fn money_price(p: &ShopProduct, nitro: bool) -> Option<&Money> {
    let price = if nitro { p.nitro_price().or(p.regular_price()) } else { p.regular_price() };
    price.filter(|m| m.currency != "discord_orb")
}

/// Whether your purchases (bundles and colour variants included) hold the
/// product or everything in it.
fn owns(purchases: &Value, p: &ShopProduct) -> bool {
    fn walk(v: &Value, out: &mut Vec<Id>) {
        out.extend(Id::from_value(&v["sku_id"]));
        for key in ["variants", "items"] {
            v[key].as_array().into_iter().flatten().for_each(|x| walk(x, out));
        }
    }
    let mut have = Vec::new();
    purchases.as_array().into_iter().flatten().for_each(|v| walk(v, &mut have));
    have.contains(&p.sku_id) || (!p.items.is_empty() && p.items.iter().all(|i| have.contains(&i.sku_id)))
}

/// The draft order Discord's Orbs checkout makes: one item, paid from the
/// virtual currency gateway (8).
fn order_body(sku: Id) -> Value {
    json!({ "order_line_items": [{ "sku_id": sku.to_string(), "quantity": 1, "purchase_type": 1 }], "billing_facet": { "payment_gateway": 8 } })
}

/// The order's id once signed (status 2); otherwise what to say.
fn signed(order: &Value) -> Result<(), Signed> {
    match order["status"].as_u64() {
        Some(2) => Ok(()),
        Some(4) => Err(Signed::Pending),
        _ => Err(Signed::Refused(order["error"]["message"].as_str().map(str::to_string))),
    }
}

#[derive(Debug, PartialEq)]
enum Signed {
    Pending,
    Refused(Option<String>),
}

fn load_id() -> String {
    let id = (rand::random::<u128>() & !(0xf << 76) & !(0x3 << 62)) | (0x4 << 76) | (0x2 << 62);
    let s = format!("{id:032x}");
    format!("{}-{}-{}-{}-{}", &s[..8], &s[8..12], &s[12..16], &s[16..20], &s[20..])
}

fn refused(why: Option<String>) -> String {
    why.unwrap_or_else(|| crate::i18n::tr("There was an error claiming this item. Please try again later.").to_string())
}

impl RustCord {
    pub(super) fn open_shop_product(&mut self, sku: Id) {
        let product = match &self.shop {
            Some(Ok(shop)) => shop.categories.iter().flat_map(|c| &c.products).find(|p| p.sku_id == sku).cloned(),
            _ => None,
        };
        let Some(product) = product else { return };
        self.want_orbs();
        self.api_get_once(OWNED_TAG, "/users/@me/collectibles-purchases?variants_return_style=2");
        self.commerce.shop.window = Some(Window { product, stage: Stage::Product });
    }

    fn discard_order(&mut self, order: Id) {
        self.api(DISCARD_TAG, Method::POST, format!("/billing/orders/{order}/discard"), None);
    }

    /// Moves the order on as Discord answers; every frame, window or not.
    fn shop_order_answers(&mut self, ctx: &egui::Context) {
        if let Some(Err(e)) = self.api_take(DISCARD_TAG) {
            log::warn!("shop: a draft order wasn't discarded: {e}");
        }
        for mut call in std::mem::take(&mut self.commerce.shop.closed_orders) {
            match self.call_answer(&mut call) {
                Some(Ok(order)) => {
                    if let Some(id) = Id::from_value(&order["id"]) {
                        self.discard_order(id);
                    }
                }
                Some(Err(_)) => {}
                None => self.commerce.shop.closed_orders.push(call),
            }
        }
        let Some(mut w) = self.commerce.shop.window.take() else { return };
        match &mut w.stage {
            Stage::Ordering(call) => match self.call_answer(call) {
                Some(Ok(order)) => {
                    w.stage = match Id::from_value(&order["id"]) {
                        Some(order) => Stage::Confirm { order },
                        None => Stage::Failed(refused(None)),
                    }
                }
                Some(Err(e)) => w.stage = Stage::Failed(e),
                None => {}
            },
            Stage::Signing { order, call } => match self.call_answer(call) {
                Some(Ok(answer)) => {
                    w.stage = match signed(&answer) {
                        Ok(()) => Stage::Fetching { order: *order, tries: 0, at: Instant::now(), sent: false },
                        Err(Signed::Pending) => Stage::Pending,
                        Err(Signed::Refused(why)) => Stage::Failed(refused(why)),
                    }
                }
                Some(Err(e)) => w.stage = Stage::Failed(e),
                None => {}
            },
            Stage::Fetching { order, tries, at, sent } => {
                if !*sent {
                    let wait = at.saturating_duration_since(Instant::now());
                    if wait.is_zero() {
                        *sent = true;
                        self.api(&format!("{ENTITLEMENTS_TAG}{order}"), Method::GET, format!("/billing/orders/{order}/entitlements"), None);
                    } else {
                        ctx.request_repaint_after(wait);
                    }
                } else if let Some(answer) = self.api_take(&format!("{ENTITLEMENTS_TAG}{order}")) {
                    let got = answer.as_ref().is_ok_and(|v| v.as_array().is_some_and(|a| !a.is_empty()));
                    if let Err(e) = &answer {
                        log::warn!("shop: the order's entitlements: {e}");
                    }
                    if got {
                        w.stage = Stage::Done;
                    } else if let Some(ms) = WAITS_MS.get(*tries) {
                        *tries += 1;
                        *at = Instant::now() + Duration::from_millis(*ms);
                        *sent = false;
                        ctx.request_repaint();
                    } else {
                        w.stage = Stage::Pending;
                    }
                    if matches!(w.stage, Stage::Done | Stage::Pending) {
                        self.refresh_orbs();
                        self.api_refresh(OWNED_TAG, "/users/@me/collectibles-purchases?variants_return_style=2");
                        self.profile_editor.forget_owned();
                    }
                }
            }
            _ => {}
        }
        self.commerce.shop.window = Some(w);
    }

    pub(super) fn shop_product_ui(&mut self, ctx: &egui::Context) {
        self.shop_order_answers(ctx);
        let Some(w) = self.commerce.shop.window.take() else { return };
        let t = self.theme.clone();
        let me = self.store.me.clone().unwrap_or_default();
        let nitro = self.has_nitro();
        let balance = self.orbs_balance();
        let owned = self.api_result(OWNED_TAG).and_then(|r| r.as_ref().ok()).is_some_and(|v| owns(v, &w.product));
        let owned_error = self.api_result(OWNED_TAG).and_then(|r| r.as_ref().err()).cloned();
        let cost = orbs_cost(&w.product, nitro);
        let wished = self.wishlisted(w.product.sku_id);
        let mut wish = None;
        let confirming = !matches!(w.stage, Stage::Product);
        let title = if confirming { crate::i18n::tr("Redeem Orbs").to_string() } else { w.product.name.clone() };
        let (mut order, mut sign, mut money, mut use_now, mut keep) = (false, None, false, false, true);
        let closed = dialog(ctx, &t, &title, None, 440.0, |ui| {
            preview(ui, &t, &w.product, &me);
            ui.add_space(12.0);
            if confirming {
                ui.label(RichText::new(&w.product.name).font(bold_font(16.0)).color(t.header_primary));
            } else if !w.product.summary.trim().is_empty() {
                ui.label(RichText::new(w.product.summary.trim()).size(14.0).color(t.text_normal));
            }
            ui.add_space(8.0);
            if let Some(m) = money_price(&w.product, nitro).filter(|_| !confirming) {
                ui.label(RichText::new(m.display()).font(bold_font(16.0)).color(t.header_primary));
            }
            if let Some(n) = cost {
                ui.label(RichText::new(crate::i18n::trf("Price: {orbAmount} orbs", &[("orbAmount", &n)])).size(14.0).color(t.header_primary));
                if let Some(b) = balance {
                    ui.label(RichText::new(crate::i18n::trf("Orbs balance: {balance} Orbs", &[("balance", &b)])).size(13.0).color(t.text_muted));
                }
            }
            if let Some(e) = &owned_error {
                ui.label(RichText::new(e).size(13.0).color(t.danger));
            }
            match &w.stage {
                Stage::Ordering(_) | Stage::Signing { .. } | Stage::Fetching { .. } => {
                    ui.add_space(8.0);
                    ui.vertical_centered(|ui| ui.add(egui::Spinner::new().size(24.0)));
                }
                Stage::Confirm { .. } => {
                    ui.add_space(12.0);
                    ui.label(RichText::new(crate::i18n::trf("By clicking '{purchaseButtonText}', you agree to the Paid Services Terms. Claiming an item from the Shop means you're claiming a limited license to use this item on Discord, learn more here. Orbs redemptions are non-refundable.", &[("purchaseButtonText", &crate::i18n::tr("Claim with Orbs"))])).size(12.0).color(t.text_muted));
                }
                Stage::Done => {
                    ui.add_space(8.0);
                    ui.label(RichText::new(crate::i18n::trf("{itemName} has been added to your collection.", &[("itemName", &w.product.name)])).size(15.0).color(t.text_normal));
                }
                Stage::Pending => {
                    ui.add_space(8.0);
                    ui.label(RichText::new(crate::i18n::tr("Your purchase is taking longer than expected to process, and will be available shortly.")).size(14.0).color(t.text_normal));
                }
                Stage::Failed(why) => {
                    ui.add_space(8.0);
                    ui.label(RichText::new(why).size(14.0).color(t.danger));
                }
                Stage::Product => {}
            }
            if let (false, Some(on)) = (confirming, wished) {
                // (Kind 1000 is a bundle, which Discord's wishlists refuse.)
                let bundle = w.product.kind == 1000;
                let label = if on { "Remove from Wishlist" } else { "Add to Wishlist" };
                ui.add_space(8.0);
                ui.add_enabled_ui(!bundle, |ui| {
                    let resp = Button::secondary(label).size(Size::Sm).show(ui, &t);
                    if resp.clicked() {
                        wish = Some(!on);
                    }
                    resp.on_disabled_hover_text(crate::i18n::tr("Bundles cannot be added to Wishlists at this time."));
                });
            }
            ui.add_space(20.0);
            footer(ui, |ui| match &w.stage {
                Stage::Product => {
                    if owned {
                        use_now = Button::primary("Use Now").size(Size::Md).show(ui, &t).clicked();
                        ui.label(RichText::new(crate::i18n::tr("Owned")).size(14.0).color(t.text_muted));
                        return;
                    }
                    if let Some(m) = money_price(&w.product, nitro) {
                        let label = crate::i18n::trf("Buy for {price}", &[("price", &m.display())]);
                        money = Button::primary(&label).size(Size::Md).show(ui, &t).clicked();
                    }
                    if let Some(n) = cost {
                        let label = crate::i18n::trf("Redeem for {orbPrice} orbs", &[("orbPrice", &n)]);
                        let short = balance.is_none_or(|b| b < n);
                        ui.add_enabled_ui(!short, |ui| order = Button::secondary(&label).size(Size::Md).show(ui, &t).clicked());
                        if balance.is_some() && short {
                            ui.label(RichText::new(crate::i18n::tr("Not enough Orbs")).size(13.0).color(t.text_muted));
                        }
                    }
                }
                Stage::Confirm { order: id } => {
                    if Button::primary("Claim with Orbs").size(Size::Md).show(ui, &t).clicked() {
                        sign = Some(*id);
                    }
                    if Button::secondary("Cancel").size(Size::Md).show(ui, &t).clicked() {
                        keep = false;
                    }
                }
                _ => {
                    if Button::secondary("Close").size(Size::Md).show(ui, &t).clicked() {
                        keep = false;
                    }
                }
            });
        });
        let mut w = w;
        // While the order is being signed the window stays, to show how it went.
        let busy = matches!(w.stage, Stage::Signing { .. } | Stage::Fetching { .. });
        if (!keep || closed) && !busy {
            match w.stage {
                Stage::Confirm { order } => self.discard_order(order),
                Stage::Ordering(call) => self.commerce.shop.closed_orders.push(call),
                _ => {}
            }
            return;
        }
        match wish {
            Some(true) => self.wishlist_add(w.product.sku_id),
            Some(false) => self.wishlist_remove(w.product.sku_id),
            None => {}
        }
        if money {
            ctx.open_url(egui::OpenUrl::new_tab(format!("https://discord.com/shop#itemSkuId={}", w.product.sku_id)));
        }
        if use_now {
            self.open_profile_editor(None);
            return;
        }
        let context = json!({ "load_id": load_id() });
        if order {
            let mut call = ApiCall::post(order_tag(), "/billing/orders", order_body(w.product.sku_id));
            call.context = Some(context.clone());
            self.call(&call);
            w.stage = Stage::Ordering(call);
        }
        if let Some(id) = sign {
            let mut call = ApiCall::post(format!("{SIGN_TAG}{id}"), format!("/billing/orders/{id}/sign"), json!({}));
            call.context = Some(context);
            self.call(&call);
            w.stage = Stage::Signing { order: id, call };
        }
        self.commerce.shop.window = Some(w);
    }
}

/// The item on your own profile: decoration on your avatar, nameplate behind
/// your name, a profile effect over your card.
fn preview(ui: &mut Ui, t: &Theme, p: &ShopProduct, me: &discord::model::User) {
    let effect = p.items.iter().any(|i| i.kind == 1);
    let height = if effect { 260.0 } else { 150.0 };
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    if !ui.is_rect_visible(rect) {
        return;
    }
    ui.painter().rect_filled(rect, 8.0, t.bg_tertiary);
    let av = Rect::from_min_size(rect.min + vec2(20.0, 20.0), vec2(80.0, 80.0));
    paint_avatar(ui, av, Some(me.avatar_or_default(160)), me.display_name());
    ui.painter().text(pos2(av.right() + 20.0, av.center().y), Align2::LEFT_CENTER, crate::streamer::name(me), bold_font(20.0), t.header_primary);
    for item in &p.items {
        let Some(url) = item.preview() else { continue };
        match item.kind {
            0 => egui::Image::new(url).paint_at(ui, av.expand(8.0)),
            2 => {
                let row = Rect::from_min_max(pos2(rect.left() + 12.0, rect.bottom() - 46.0), pos2(rect.right() - 12.0, rect.bottom() - 8.0));
                egui::Image::new(url).rounding(6.0).paint_at(ui, row);
                let small = Rect::from_center_size(pos2(row.left() + 22.0, row.center().y), vec2(28.0, 28.0));
                paint_avatar(ui, small, Some(me.avatar_or_default(64)), me.display_name());
                ui.painter().text(pos2(small.right() + 8.0, row.center().y), Align2::LEFT_CENTER, crate::streamer::name(me), bold_font(14.0), Color32::WHITE);
            }
            _ => egui::Image::new(url).maintain_aspect_ratio(true).fit_to_exact_size(rect.size()).paint_at(ui, rect),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn product() -> ShopProduct {
        serde_json::from_value(json!({
            "sku_id": "10", "items": [{ "type": 0, "sku_id": "11" }, { "type": 2, "sku_id": "12" }],
            "prices": {
                "0": { "country_prices": { "prices": [{ "amount": 799, "currency": "gbp", "exponent": 2 }, { "amount": 3000, "currency": "discord_orb" }] } },
                "4": { "country_prices": { "prices": [{ "amount": 2500, "currency": "discord_orb" }] } },
            },
        }))
        .unwrap()
    }

    /// With one tag for all, a closed window's late order could have been
    /// signed under the next item's name.
    #[test]
    fn no_two_orders_share_a_tag() {
        assert_ne!(order_tag(), order_tag());
    }

    #[test]
    fn the_member_orb_price_is_only_for_members() {
        assert_eq!(orbs_cost(&product(), false), Some(3000));
        assert_eq!(orbs_cost(&product(), true), Some(2500));
        assert_eq!(money_price(&product(), false).unwrap().display(), "£7.99");
    }

    #[test]
    fn owned_through_the_product_or_all_its_items() {
        let p = product();
        assert!(owns(&json!([{ "sku_id": "10" }]), &p));
        assert!(owns(&json!([{ "sku_id": "5", "items": [{ "sku_id": "11" }, { "sku_id": "12" }] }]), &p));
        assert!(!owns(&json!([{ "sku_id": "5", "items": [{ "sku_id": "11" }] }]), &p));
    }

    #[test]
    fn an_order_is_one_item_from_the_orbs_gateway_and_only_signed_counts() {
        assert_eq!(order_body(Id(10)), json!({ "order_line_items": [{ "sku_id": "10", "quantity": 1, "purchase_type": 1 }], "billing_facet": { "payment_gateway": 8 } }));
        assert_eq!(signed(&json!({ "status": 2 })), Ok(()));
        assert_eq!(signed(&json!({ "status": 4 })), Err(Signed::Pending));
        assert_eq!(signed(&json!({ "status": 5, "error": { "message": "No" } })), Err(Signed::Refused(Some("No".into()))));
        assert_eq!(signed(&json!({})), Err(Signed::Refused(None)));
        let id = load_id();
        assert_eq!((id.len(), &id[14..15]), (36, "4"));
    }
}
