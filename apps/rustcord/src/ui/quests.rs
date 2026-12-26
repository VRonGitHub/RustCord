//! Quests beyond watching: claiming a reward, the claimed list, and the
//! progress Discord counts while a detected game runs.

use super::button::{Button, Size};
use super::guild_menu::{dialog, footer};
use super::solvable::ApiCall;
use crate::app::{ConnState, RustCord};
use discord::commerce::{Quest, QuestList, QuestReward, QuestUserStatus};
use discord::model::Id;
use eframe::egui::{self, RichText};
use reqwest::Method;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::time::{Duration, Instant};

// (The quest's id follows: an answer belongs to its own quest's window.)
const CLAIM_TAG: &str = "quests:claim:";
const CODE_TAG: &str = "quests:code:";
pub(super) const CLAIMED_TAG: &str = "quests:claimed";
const BEAT_TAG: &str = "quests:beat:";

const REWARD_CODE: u8 = 1;
const COLLECTIBLE: u8 = 3;
const ORBS: u8 = 4;

#[derive(Default)]
pub struct State {
    claim: Option<Claim>,
    /// "Claimed Quests", once Discord has sent it.
    pub claimed: Option<Result<Vec<Quest>, String>>,
    beats: HashMap<Id, Instant>,
    /// Quests whose last heartbeat Discord refused.
    pub beat_failed: HashMap<Id, String>,
    /// The quests were asked for because a game is running.
    asked: bool,
}

struct Claim {
    quest: Id,
    reward: QuestReward,
    platform: u8,
    stage: Stage,
}

enum Stage {
    Claiming(ApiCall),
    FetchingCode,
    Code(String),
    Claimed,
    Failed(String),
}

/// The platform Discord's claim names: a code and Orbs are cross-platform
/// (0), everything else the quest's first platform.
fn claim_platform(kind: u8, platforms: &[u8]) -> u8 {
    match kind {
        REWARD_CODE | ORBS => 0,
        _ => platforms.first().copied().unwrap_or(0),
    }
}

/// `POST /quests/{id}/claim-reward`, from Quest Home (11) or, for a code, the
/// reward window (25).
fn claim_body(kind: u8, platform: u8, traffic_sealed: Option<&str>) -> Value {
    json!({
        "platform": platform,
        "location": if kind == REWARD_CODE { 25 } else { 11 },
        "is_targeted": false,
        "metadata_sealed": null,
        "traffic_metadata_sealed": traffic_sealed,
    })
}

/// Why Discord didn't hand the reward over, from a claim's `errors`.
fn claim_refusal(answer: &Value) -> Option<String> {
    let errors = answer["errors"].as_array().filter(|e| !e.is_empty())?;
    let said: Vec<&str> = errors.iter().filter_map(|e| e["message"].as_str().or_else(|| e.as_str())).collect();
    Some(if said.is_empty() { crate::i18n::tr("Oops, something went wrong...").to_string() } else { said.join("\n") })
}

/// The quests a heartbeat counts for while `game` (Discord's application id)
/// runs: accepted, unfinished, current "play on desktop" quests naming it.
fn counting(quests: &[Quest], game: Option<&str>, now: chrono::DateTime<chrono::Utc>) -> Vec<Id> {
    let Some(game) = game else { return Vec::new() };
    let over = |s: &str| chrono::DateTime::parse_from_rfc3339(s).is_ok_and(|e| e <= now);
    quests
        .iter()
        .filter(|q| q.enrolled() && !q.completed() && !over(&q.config.expires_at))
        .filter(|q| {
            q.config.task_config_v2.as_ref().and_then(|t| t.tasks.get("PLAY_ON_DESKTOP")).is_some_and(|t| t.applications.iter().any(|a| a.id.to_string() == game))
        })
        .map(|q| q.id)
        .collect()
}

/// A minute to the next heartbeat, or just past the end when that is nearer.
fn beat_after(quest: &Quest) -> Duration {
    let left = quest.task().map_or(0.0, |t| (t.target as f64 - quest.progress_seconds()).max(0.0));
    if left <= 60.0 {
        Duration::from_secs_f64(left + 1.0)
    } else {
        Duration::from_secs(60)
    }
}

/// A game's program as the desktop app names it in a heartbeat: the last two
/// parts of its path, in lower case.
#[cfg(any(target_os = "linux", target_os = "macos", test))]
fn executable_path(path: &str) -> String {
    let path = path.to_lowercase().replace('\\', "/");
    let mut parts: Vec<&str> = path.trim_end_matches('/').rsplit('/').take(2).collect();
    parts.reverse();
    parts.join("/")
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn program_path(pid: u32) -> Option<String> {
    crate::games::program_of(pid).map(|(_, path)| executable_path(&path))
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn program_path(_: u32) -> Option<String> {
    None
}

impl RustCord {
    fn quest(&self, id: Id) -> Option<&Quest> {
        let current = self.quests.as_ref().and_then(|r| r.as_ref().ok()).and_then(|l: &QuestList| l.quests.iter().find(|q| q.id == id));
        current.or_else(|| self.commerce.quests.claimed.as_ref()?.as_ref().ok()?.iter().find(|q| q.id == id))
    }

    /// "Claim Reward" (or a claimed code quest's button, which shows the code
    /// again).
    pub(super) fn claim_quest(&mut self, id: Id) {
        let Some(q) = self.quest(id) else { return };
        let Some(reward) = q.reward().cloned() else { return };
        let platform = claim_platform(reward.kind, &q.config.rewards_config.platforms);
        let (claimed, sealed) = (q.claimed(), q.traffic_metadata_sealed.clone());
        let stage = if !claimed {
            let call = ApiCall::post(format!("{CLAIM_TAG}{id}"), format!("/quests/{id}/claim-reward"), claim_body(reward.kind, platform, sealed.as_deref()));
            self.call(&call);
            Stage::Claiming(call)
        } else if reward.kind == REWARD_CODE {
            self.api(&format!("{CODE_TAG}{id}"), Method::GET, format!("/quests/{id}/reward-code"), None);
            Stage::FetchingCode
        } else {
            return;
        };
        self.commerce.quests.claim = Some(Claim { quest: id, reward, platform, stage });
    }

    /// The claim went through: the quest says so, and Orbs are counted again.
    fn quest_claimed(&mut self, id: Id, at: &str, orbs: bool) {
        let at = if at.is_empty() { chrono::Utc::now().to_rfc3339() } else { at.to_string() };
        if let Some(Ok(list)) = &mut self.quests {
            if let Some(q) = list.quests.iter_mut().find(|q| q.id == id) {
                q.user_status.get_or_insert_with(QuestUserStatus::default).claimed_at = Some(at);
            }
        }
        // (Asked again when the tab is next looked at.)
        self.commerce.quests.claimed = None;
        self.api_results.remove(CLAIMED_TAG);
        if orbs {
            self.refresh_orbs();
        }
    }

    pub(super) fn quest_claim_ui(&mut self, ctx: &egui::Context) {
        let Some(mut claim) = self.commerce.quests.claim.take() else { return };
        match &mut claim.stage {
            Stage::Claiming(call) => {
                if let Some(result) = self.call_answer(call) {
                    claim.stage = match result {
                        Ok(v) => match claim_refusal(&v) {
                            Some(why) => Stage::Failed(why),
                            None => {
                                self.quest_claimed(claim.quest, v["claimed_at"].as_str().unwrap_or(""), claim.reward.kind == ORBS);
                                if claim.reward.kind == REWARD_CODE {
                                    self.api(&format!("{CODE_TAG}{}", claim.quest), Method::GET, format!("/quests/{}/reward-code", claim.quest), None);
                                    Stage::FetchingCode
                                } else {
                                    Stage::Claimed
                                }
                            }
                        },
                        Err(e) => Stage::Failed(e),
                    };
                }
            }
            Stage::FetchingCode => {
                if let Some(result) = self.api_take(&format!("{CODE_TAG}{}", claim.quest)) {
                    claim.stage = match result.map(|v| v["code"].as_str().map(str::to_string)) {
                        Ok(Some(code)) => Stage::Code(code),
                        Ok(None) => Stage::Failed(crate::i18n::tr("Oops, something went wrong...").to_string()),
                        Err(e) => Stage::Failed(e),
                    };
                }
            }
            _ => {}
        }
        // (Its captcha has the screen to itself.)
        if self.captcha.is_some() || self.claim_window(ctx, &claim) {
            self.commerce.quests.claim = Some(claim);
        }
    }

    /// Draw the reward window; false closes it.
    fn claim_window(&mut self, ctx: &egui::Context, claim: &Claim) -> bool {
        let t = self.theme.clone();
        let reward = &claim.reward;
        let title = match &claim.stage {
            Stage::Claiming(_) | Stage::FetchingCode => "Claim Reward",
            Stage::Code(_) => "Your Reward Code!",
            Stage::Claimed => "Congratulations!",
            Stage::Failed(_) => "Oops, something went wrong...",
        };
        let orbs = self.quest(claim.quest).and_then(|q| q.user_status.as_ref()?.orb_quantity_claimed).or(reward.orb_quantity);
        let mut keep = true;
        let mut redeem = None;
        let mut copy = None;
        let closed = dialog(ctx, &t, crate::i18n::tr(title), None, 440.0, |ui| {
            match &claim.stage {
                Stage::Claiming(_) | Stage::FetchingCode => {
                    ui.vertical_centered(|ui| ui.add(egui::Spinner::new().size(32.0)));
                }
                Stage::Code(code) => {
                    ui.label(RichText::new(&reward.messages.name).size(14.0).color(t.text_muted));
                    ui.add_space(12.0);
                    egui::Frame::none().fill(t.bg_tertiary).rounding(8.0).inner_margin(12.0).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(RichText::new(code).monospace().size(18.0).color(t.header_primary));
                    });
                    let how = reward.messages.redemption_instructions_by_platform.get(&claim.platform.to_string()).filter(|s| !s.is_empty());
                    if let Some(how) = how {
                        ui.add_space(12.0);
                        ui.label(RichText::new(crate::i18n::tr("Code Claim Instructions")).font(crate::style::bold_font(13.0)).color(t.header_primary));
                        ui.label(RichText::new(how).size(13.0).color(t.text_normal));
                    }
                }
                Stage::Claimed => {
                    let line = match reward.kind {
                        ORBS => crate::i18n::trf("You claimed {orbCount} Orbs!", &[("orbCount", &orbs.unwrap_or(0))]),
                        COLLECTIBLE => reward.messages.name.clone(),
                        _ => crate::i18n::trf("{rewardName} is all yours. Check it out in-game!", &[("rewardName", &reward.messages.name)]),
                    };
                    ui.label(RichText::new(line).size(15.0).color(t.text_normal));
                }
                Stage::Failed(why) => {
                    ui.label(RichText::new(why).size(14.0).color(t.danger));
                }
            }
            ui.add_space(20.0);
            footer(ui, |ui| {
                if let Stage::Code(code) = &claim.stage {
                    if Button::primary("Copy").size(Size::Md).show(ui, &t).clicked() {
                        copy = Some(code.clone());
                    }
                    if let Some(link) = reward.redemption_link.as_ref().filter(|l| l.starts_with("https://")) {
                        if Button::secondary("Redeem").size(Size::Md).show(ui, &t).clicked() {
                            redeem = Some(link.clone());
                        }
                    }
                }
                if Button::secondary("Close").size(Size::Md).show(ui, &t).clicked() {
                    keep = false;
                }
            });
        });
        if let Some(code) = copy {
            ctx.copy_text(code);
            self.toast(crate::i18n::tr("Copied"), false);
        }
        if let Some(link) = redeem {
            ctx.open_url(egui::OpenUrl::new_tab(link));
        }
        keep && !closed
    }

    /// `GET /quests/@me/claimed`, asked for when its tab is first shown.
    pub(super) fn want_claimed_quests(&mut self) {
        if self.commerce.quests.claimed.is_none() {
            self.api_get_once(CLAIMED_TAG, "/quests/@me/claimed");
        }
    }

    pub(super) fn quests_claimed_answers(&mut self) {
        let Some(result) = self.api_take(CLAIMED_TAG) else { return };
        self.commerce.quests.claimed = Some(result.and_then(|v| serde_json::from_value::<QuestList>(v).map(|l| l.quests).map_err(|e| e.to_string())));
    }

    /// Once a frame: while the detected game counts for an accepted quest,
    /// Discord is told each minute, as its desktop app does; and once more
    /// when the game stops.
    pub(super) fn quest_heartbeat_tick(&mut self) {
        self.quest_heartbeat_answers();
        let playing = self.games.playing.as_ref().filter(|_| !self.demo && self.conn == ConnState::Online);
        let game = playing.and_then(|p| p.application_id.clone());
        let pid = playing.map(|p| p.pid);
        if game.is_none() && self.commerce.quests.beats.is_empty() {
            return;
        }
        // The desktop app knows your quests from the start; here they're asked
        // for once a game it lists is running.
        if game.is_some() && self.quests.is_none() && !self.commerce.quests.asked {
            self.commerce.quests.asked = true;
            self.backend.send(crate::backend::Command::FetchQuests);
        }
        let wanted = match &self.quests {
            Some(Ok(list)) => counting(&list.quests, game.as_deref(), chrono::Utc::now()),
            _ => Vec::new(),
        };
        let stopped: Vec<Id> = self.commerce.quests.beats.keys().copied().filter(|id| !wanted.contains(id)).collect();
        for id in stopped {
            self.commerce.quests.beats.remove(&id);
            if self.quest(id).is_some_and(|q| q.enrolled() && !q.completed()) {
                self.api(&format!("{BEAT_TAG}{id}"), Method::POST, format!("/quests/{id}/heartbeat"), Some(json!({ "terminal": true })));
            }
        }
        let now = Instant::now();
        for id in wanted {
            if self.commerce.quests.beats.get(&id).is_some_and(|due| *due > now) {
                continue;
            }
            let Some(wait) = self.quest(id).map(beat_after) else { continue };
            let mut body = json!({ "application_id": game, "terminal": false });
            if let Some(path) = pid.and_then(program_path) {
                body["executable_path"] = path.into();
            }
            self.api(&format!("{BEAT_TAG}{id}"), Method::POST, format!("/quests/{id}/heartbeat"), Some(body));
            self.commerce.quests.beats.insert(id, now + wait);
        }
        if let Some(next) = self.commerce.quests.beats.values().min() {
            self.ctx.request_repaint_after(next.saturating_duration_since(now));
        }
    }

    fn quest_heartbeat_answers(&mut self) {
        if self.commerce.quests.beats.is_empty() && self.api_results.is_empty() {
            return;
        }
        let done: Vec<String> = self.api_results.keys().filter(|t| t.starts_with(BEAT_TAG)).cloned().collect();
        for tag in done {
            let Some(result) = self.api_take(&tag) else { continue };
            let Some(id) = tag[BEAT_TAG.len()..].parse().ok().map(Id) else { continue };
            match result {
                Ok(status) => {
                    self.commerce.quests.beat_failed.remove(&id);
                    self.quest_user_status(&status);
                }
                Err(e) => {
                    log::warn!("quests: heartbeat for {id}: {e}");
                    self.commerce.quests.beat_failed.insert(id, e);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn playing(id: &str, enrolled: bool, completed: bool, done: f64) -> Quest {
        serde_json::from_value(json!({
            "id": id,
            "config": { "expires_at": "2030-01-01T00:00:00Z", "task_config_v2": { "tasks": { "PLAY_ON_DESKTOP": { "type": "PLAY_ON_DESKTOP", "target": 900, "applications": [{ "id": "77" }] } } } },
            "user_status": { "enrolled_at": enrolled.then_some("x"), "completed_at": completed.then_some("x"), "progress": { "PLAY_ON_DESKTOP": { "value": done } } },
        }))
        .unwrap()
    }

    #[test]
    fn heartbeats_count_only_for_accepted_unfinished_quests_of_the_running_game() {
        let quests = [playing("1", true, false, 0.0), playing("2", false, false, 0.0), playing("3", true, true, 900.0)];
        let now = chrono::Utc::now();
        assert_eq!(counting(&quests, Some("77"), now), vec![Id(1)]);
        assert!(counting(&quests, Some("78"), now).is_empty());
        assert!(counting(&quests, None, now).is_empty());
        assert!(counting(&quests, Some("77"), chrono::DateTime::parse_from_rfc3339("2031-01-01T00:00:00Z").unwrap().to_utc()).is_empty());
    }

    #[test]
    fn the_next_heartbeat_is_a_minute_on_or_just_past_the_end() {
        assert_eq!(beat_after(&playing("1", true, false, 0.0)), Duration::from_secs(60));
        assert_eq!(beat_after(&playing("1", true, false, 870.0)), Duration::from_secs(31));
        assert_eq!(executable_path("/Games/Deep Game/Bin/Game.exe"), "bin/game.exe");
        assert_eq!(executable_path("C:\\x\\Solo.exe"), "x/solo.exe");
    }

    #[test]
    fn a_claim_names_the_platform_and_shows_discords_refusal() {
        assert_eq!(claim_platform(REWARD_CODE, &[1, 2]), 0);
        assert_eq!(claim_platform(COLLECTIBLE, &[4]), 4);
        assert_eq!(claim_platform(2, &[]), 0);
        assert_eq!(claim_body(REWARD_CODE, 0, Some("s")), json!({ "platform": 0, "location": 25, "is_targeted": false, "metadata_sealed": null, "traffic_metadata_sealed": "s" }));
        assert_eq!(claim_body(COLLECTIBLE, 4, None)["location"], 11);
        assert_eq!(claim_refusal(&json!({ "errors": [] })), None);
        assert_eq!(claim_refusal(&json!({ "errors": [{ "message": "Already claimed" }] })).as_deref(), Some("Already claimed"));
    }
}
