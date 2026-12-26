//! The demo account's quests, shop and everything bought or given: made up,
//! and answered here as Discord would.

use crate::backend::Command;
use reqwest::Method;
use serde_json::{json, Value};

/// The answer to one of these requests, with its tag; `None` for any other.
pub fn answer(cmd: &Command) -> Option<(String, Result<Value, String>)> {
    let (tag, method, path, body) = match cmd {
        Command::Api { tag, method, path, body } => (tag, method, path, body.clone()),
        Command::ApiWith { tag, method, path, body, .. } => (tag, method, path, body.clone()),
        _ => return None,
    };
    let path = path.split('?').next().unwrap_or(path);
    let parts: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    let result = reply(method, &parts, body.as_ref().unwrap_or(&Value::Null))?;
    Some((tag.clone(), Ok(result)))
}

fn reply(method: &Method, path: &[&str], _body: &Value) -> Option<Value> {
    let get = *method == Method::GET;
    Some(match path {
        ["quests", "@me", "claimed"] => json!({ "quests": [quest("904", "Neon Drift", "Turbo Racer", 3, true, true)] }),
        ["quests", _, "claim-reward"] => json!({ "claimed_at": "2026-12-25T12:00:00Z", "entitlements": [], "errors": [] }),
        ["quests", _, "reward-code"] => json!({ "code": "DEMO-CODE-ONLY-0000" }),
        ["users", "@me", "virtual-currency", "balance"] if get => json!({ "balance": 1450 }),
        ["users", "@me", "collectibles-purchases"] if get => json!([coral_frame()]),
        ["collectibles-products", "2003"] if get => coral_frame(),
        ["guilds", "templates", _] if get => json!({ "name": "Reading Club" }),
        ["wishlists", _] | ["users", "@me", "wishlist", "items"] | ["users", "@me", "wishlists", _, "items", _] => json!({ "id": "3000", "wishlist_items": [
            { "sku_id": "2001", "sku": { "name": "Crab Claws" } },
            { "sku_id": "2002", "sku": { "name": "Deep Sea Plate" } },
        ] }),
        ["users", "@me", "entitlements", "gift-codes"] if get => json!([{ "code": "DEMOGIFTCODE0000", "uses": 0, "max_uses": 1 }]),
        ["users", "@me", "entitlements", "gift-codes", ..] => json!({}),
        ["users", "@me", "billing", "subscriptions", _] | ["users", "@me", "billing", "payment-sources", _] => json!({}),
        ["users", "@me", "guilds", "premium", "subscription-slots", _, _] | ["guilds", _, "premium", "subscriptions", ..] => json!({}),
        ["users", "@me", "guilds", "premium", "subscription-slots"] if get => json!([
            { "id": "4001", "premium_guild_subscription": { "id": "4101", "guild_id": "900" }, "canceled": false },
            { "id": "4002", "premium_guild_subscription": null, "canceled": false },
        ]),
        ["users", "@me", "entitlements", "gifts"] if get => json!([{ "id": "5001", "sku_id": "521846918637420545", "subscription_plan_id": "511651880837840896", "subscription_plan": { "name": "Nitro Monthly" }, "consumed": false }]),
        ["users", "@me", "billing", "payment-sources"] if get && crate::diagnostics::dev_var("RUSTCORD_DEV_NITRO").is_err() => json!([
            { "id": "6001", "type": 1, "brand": "visa", "last_4": "4242", "default": true, "expires_month": 4, "expires_year": 2030, "billing_address": { "country": "GB" } },
            { "id": "6002", "type": 2, "email": "ferris@example.com", "default": false, "billing_address": { "country": "GB" } },
            { "id": "6003", "type": 19 },
        ]),
        ["users", "@me", "billing", "wallet", _, "information"] => json!({ "balance": 1250, "currency": "gbp" }),
        ["users", "@me", "billing", "history"] if get => json!({ "receipts": [] }),
        ["billing", "orders"] => json!({ "id": "555", "status": 1 }),
        ["billing", "orders", _, "sign"] => json!({ "id": "555", "status": 2 }),
        ["billing", "orders", _, "entitlements"] => json!([{ "id": "556", "sku_id": "2001" }]),
        ["billing", "orders", _, "discard"] => json!({}),
        _ => return None,
    })
}

/// The demo account's one profile frame.
fn coral_frame() -> Value {
    json!({ "sku_id": "2003", "name": "Coral Frame", "type": 3, "items": [{ "type": 3, "sku_id": "2003", "layers": [{ "id": "1", "type": "staple", "order": "front", "anchor": "top" }] }] })
}

pub fn shop() -> discord::commerce::Shop {
    let price = |money: u64, orbs: u64| {
        let mut prices = vec![json!({ "amount": orbs, "currency": "discord_orb" })];
        if money > 0 {
            prices.insert(0, json!({ "amount": money, "currency": "gbp", "exponent": 2 }));
        }
        json!({ "0": { "country_prices": { "prices": prices } } })
    };
    serde_json::from_value(json!({ "categories": [{ "sku_id": "2000", "name": "Ferris Reef", "summary": "Made up for the demo.", "products": [
        { "sku_id": "2001", "name": "Crab Claws", "summary": "A decoration that pinches back.", "type": 0, "items": [{ "type": 0, "sku_id": "2001" }], "prices": price(499, 1200) },
        { "sku_id": "2002", "name": "Deep Sea Plate", "summary": "A nameplate from the depths.", "type": 2, "items": [{ "type": 2, "sku_id": "2002" }], "prices": price(0, 4000) },
    ] }] }))
    .expect("demo shop")
}

fn quest(id: &str, name: &str, game: &str, kind: u8, enrolled: bool, done: bool) -> Value {
    let claimed = id == "904";
    let reward = match kind {
        1 => json!({ "type": 1, "messages": { "name": "Golden Skin Code", "name_with_article": "a Golden Skin Code", "redemption_instructions_by_platform": { "0": "Enter the code in the game's Store under Redeem." } }, "redemption_link": "https://example.com/redeem" }),
        4 => json!({ "type": 4, "orb_quantity": 700, "messages": { "name": "700 Orbs", "name_with_article": "700 Orbs" } }),
        _ => json!({ "type": 3, "messages": { "name": "Drift Decoration", "name_with_article": "a Drift Decoration" } }),
    };
    let progress = if done { 900 } else { 360 };
    json!({
        "id": id,
        "config": {
            "starts_at": "2026-01-01T00:00:00Z", "expires_at": "2027-06-01T00:00:00Z",
            "application": { "id": "77", "name": game },
            "messages": { "quest_name": name, "game_title": game, "game_publisher": "Ferris Studio" },
            "task_config_v2": { "tasks": { "PLAY_ON_DESKTOP": { "type": "PLAY_ON_DESKTOP", "target": 900, "applications": [{ "id": "77" }] } }, "join_operator": "or" },
            "rewards_config": { "rewards": [reward], "platforms": [0] },
        },
        "user_status": enrolled.then(|| json!({ "enrolled_at": "2026-12-20T00:00:00Z", "completed_at": done.then_some("2026-12-21T00:00:00Z"), "claimed_at": claimed.then_some("2026-12-22T00:00:00Z"), "progress": { "PLAY_ON_DESKTOP": { "value": progress } } })),
    })
}

pub fn quests() -> discord::commerce::QuestList {
    let list = json!({ "quests": [
        quest("901", "Crab Run", "Crab Kart", 1, true, true),
        quest("902", "Orb Hunt", "Star Miner", 4, true, false),
        quest("903", "Moon Base", "Lunar Craft", 3, false, false),
    ] });
    serde_json::from_value(list).expect("demo quests")
}
