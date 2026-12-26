//! The demo's made-up answers for reporting and moderation.

use reqwest::Method;
use serde_json::{json, Value};

use crate::backend::{Command, Emitter, Event};
use discord::gateway::GatewayEvent;

/// Answer `cmd` if it is one of these; false leaves it to the rest of the demo.
pub fn answer(cmd: &Command, em: &Emitter) -> bool {
    let (tag, result) = match cmd {
        Command::Api { tag, method, path, .. } if *method == Method::GET && path.starts_with("/reporting/menu/") => (tag, report_menu()),
        Command::Api { tag, path, .. } if path.starts_with("/reporting/") => (tag, json!({})),
        Command::Api { tag, path, .. } if path == "/guilds/10/members-search" => (tag, members()),
        Command::Api { tag, method, path, .. } if *method == Method::GET && path == "/guilds/10/invites" => (tag, json!([{ "code": "crabrave" }, { "code": "ferris" }])),
        Command::ApiWith { tag, path, body: Some(body), .. } if path == "/guilds/10/bulk-ban/v2" => {
            // The outcome follows over the gateway, as Discord's does.
            em.emit(Event::Api { tag: tag.clone(), result: Ok(Value::Null) });
            let data = json!({ "guild_id": "10", "bulk_ban": { "banned_users": body["user_ids"], "failed_users": [] } });
            em.emit(Event::Gateway(GatewayEvent::Dispatch { name: "GUILD_BULK_BAN_UPDATE".into(), data }));
            return true;
        }
        Command::Api { tag, method, path, .. } if *method == Method::GET && path == "/safety-hub/@me" => {
            let state = std::env::var("RUSTCORD_DEV_STANDING").ok().and_then(|v| v.parse().ok()).unwrap_or(100);
            (tag, standing(state))
        }
        Command::ApiRaw { tag, path, .. } if path.starts_with("/safety-hub/request-review/") => (tag, json!({ "status": 200, "body": {} })),
        Command::ApiRaw { tag, path, .. } if path.starts_with("/reporting/") => (tag, json!({ "status": 200, "body": { "report_id": "1" } })),
        _ => return false,
    };
    em.emit(Event::Api { tag: tag.clone(), result: Ok(result) });
    true
}

/// Members for the Members page, some with signals to look at.
fn members() -> Value {
    let now = chrono::Utc::now();
    let at = |hours: i64| (now + chrono::Duration::hours(hours)).to_rfc3339();
    let row = |id: u64, name: &str, joined: i64, extra: Value, invite: Option<&str>| {
        let mut member = json!({ "user": { "id": id.to_string(), "username": name, "discriminator": "0" }, "roles": [], "joined_at": at(-joined) });
        if let (Some(m), Some(extra)) = (member.as_object_mut(), extra.as_object()) {
            m.extend(extra.clone());
        }
        json!({ "member": member, "source_invite_code": invite, "join_source_type": if invite.is_some() { 5 } else { 3 } })
    };
    json!({ "total_result_count": 3, "members": [
        row(1101, "free_nitro_4u", 2, json!({ "unusual_dm_activity_until": at(-1), "flags": 128 }), Some("crabrave")),
        row(1102, "loud_larry", 400, json!({ "communication_disabled_until": at(5) }), Some("ferris")),
        row(1103, "quiet_quinn", 9000, json!({}), None),
    ] })
}

fn element(kind: &str, data: Value) -> Value {
    json!({ "type": kind, "name": kind, "data": data, "should_submit_data": kind == "checkbox" })
}

fn report_menu() -> Value {
    let previews = ["message_preview", "user_preview", "guild_preview", "guild_scheduled_event_preview"].map(|k| element(k, Value::Null));
    let done = ["success", "breadcrumbs", "ignore_users", "block_users", "delete_message", "leave_guild"].map(|k| element(k, Value::Null));
    json!({
        "name": "demo", "version": "1.0", "variant": "1", "language": "en-GB", "root_node_id": 1, "success_node_id": 9, "fail_node_id": 10,
        "nodes": {
            "1": { "id": 1, "header": "What's wrong with this?", "subheader": "Pick the option that fits best.", "elements": previews,
                   "children": [["Spam", 2], ["Harassment or bullying", 3], ["Something else", 3]] },
            "2": { "id": 2, "header": "What kind of spam?", "subheader": "Choose all that apply.", "button": { "type": "next", "target": 3 },
                   "elements": [element("checkbox", json!([["ads", "Advertising", "Unwanted promotion"], ["scam", "Scam or phishing", "Links that steal accounts or money"]]))] },
            "3": { "id": 3, "header": "Submit your report", "subheader": "Check the details before sending them to [Trust & Safety](https://discord.com/safety).",
                   "elements": [element("breadcrumbs", Value::Null)], "button": { "type": "submit" } },
            "9": { "id": 9, "header": "Thanks for your report", "subheader": "Thanks for helping make Discord safer.", "elements": done, "button": { "type": "done" } }
        }
    })
}

/// The demo's standing: all good, or with `RUSTCORD_DEV_STANDING=<state>`
/// (200 … 500) that standing with some violations to look at.
pub fn standing(state: u64) -> Value {
    if state < 200 {
        return json!({ "account_standing": { "state": 100 }, "classifications": [], "guild_classifications": [] });
    }
    // Snowflakes of a few hours, a few weeks and a year ago.
    let now = chrono::Utc::now();
    let flake = |ago: chrono::Duration| ((((now - ago).timestamp_millis() - 1_420_070_400_000) as u64) << 22).to_string();
    let until = |d: chrono::Duration| (now + d).to_rfc3339();
    json!({
        "account_standing": { "state": state }, "is_appeal_eligible": true, "is_dsa_eligible": true, "appeal_eligibility": [2],
        "classifications": [
            { "id": flake(chrono::Duration::hours(3)), "description": "Spam", "max_expiration_time": until(chrono::Duration::days(90)),
              "explainer_link": "https://discord.com/safety",
              "actions": [{ "id": "1", "action_type": 4, "descriptions": ["You received a warning."] }],
              "flagged_content": [{ "type": "message", "id": flake(chrono::Duration::hours(4)), "content": "**Free Nitro** for everyone, click here!", "attachments": [] }] },
            { "id": flake(chrono::Duration::days(20)), "description": "Harassment", "max_expiration_time": until(chrono::Duration::days(70)) },
            { "id": flake(chrono::Duration::days(400)), "description": "Spam", "max_expiration_time": until(-chrono::Duration::days(300)) },
        ],
        "guild_classifications": [
            { "id": flake(chrono::Duration::days(40)), "description": "Violent Extremism", "max_expiration_time": until(chrono::Duration::days(50)), "guild_metadata": { "name": "Rustacean Station", "member_type": 1 } },
            { "id": flake(chrono::Duration::days(60)), "description": "Spam", "max_expiration_time": until(chrono::Duration::days(30)), "guild_metadata": { "name": "Ferris Fan Club", "member_type": 2 } },
        ],
    })
}
