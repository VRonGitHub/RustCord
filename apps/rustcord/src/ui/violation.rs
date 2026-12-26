//! A violation from Account Standing, as Discord's: what broke the rules,
//! what it means for you, and the request for a review
//! (`PUT /safety-hub/request-review/{id}` with a reason and a note).

use super::button::{Button, Look};
use super::standing::{marked_text, TOS, GUIDELINES};
use crate::ui::chat::UiAction;
use crate::app::RustCord;
use crate::i18n::{tr, trf};
use crate::style::{bold_font, icon, icon_font, medium, overlay, Theme};
use discord::model::{Id, Message};
use eframe::egui::{self, pos2, vec2, Color32, CursorIcon, FontId, Sense, TextFormat, Ui};
use reqwest::Method;
use serde_json::{json, Value};

/// (The violation's id follows: an answer is that one's, whatever is open by then.)
pub(crate) const REVIEW_TAG: &str = "us:standing-review:";
const APPEALS: &str = "https://support.discord.com/hc/requests/new?ticket_form_id=360000029731";
const DEVELOPER_APPEAL: &str = "https://dis.gd/app-appeal";
const ENFORCEMENT: &str = "https://support.discord.com/hc/articles/18210965981847";
/// Discord's `DSA_APPEAL_REQUEST_DEFLECTION`.
const DEFLECTED: u64 = 522_001;
/// Days after which a violation can no longer be reviewed.
const REVIEW_DAYS: i64 = 182;
const NOTE_LIMIT: usize = 1024;
/// Discord's reasons; their place is the `signal` sent.
const REASONS: [&str; 4] = ["I didn't violate the policy", "The policy is too strict or unfair", "I don't agree with the penalty", "Something else"];
const SOMETHING_ELSE: usize = 3;

/// What Discord said about one violation.
#[derive(Debug, Default, PartialEq)]
struct Detail {
    id: u64,
    description: String,
    /// The server's name, and whether you own it.
    guild: Option<(String, bool)>,
    /// Until when it counts: none for a ban or an indefinite suspension.
    until: Option<chrono::DateTime<chrono::Utc>>,
    actions: Vec<String>,
    /// The message that broke the rules: its id, text and pictures or videos.
    flagged: Option<(u64, String, Vec<(String, String)>)>,
    explainer: String,
    appealed: bool,
    coppa: bool,
    developer: bool,
    /// May be appealed in the app (no `appeal_ingestion_type`, or 2).
    in_app: bool,
    dsa: bool,
    appeal_eligible: bool,
    age_eligible: bool,
    age_global: bool,
}

fn is_image(name: &str) -> bool {
    let ext = name.rsplit('.').next().unwrap_or_default().to_ascii_lowercase();
    matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "gif" | "webp" | "avif")
}

fn is_video(name: &str) -> bool {
    let ext = name.rsplit('.').next().unwrap_or_default().to_ascii_lowercase();
    matches!(ext.as_str(), "mp4" | "mov" | "webm")
}

fn number(v: &Value) -> Option<u64> {
    v.as_str().and_then(|s| s.parse().ok()).or_else(|| v.as_u64())
}

impl Detail {
    fn parse(hub: &Value, id: u64) -> Option<Detail> {
        let v = ["classifications", "guild_classifications"].iter().filter_map(|k| hub[k].as_array()).flatten().find(|c| number(&c["id"]) == Some(id))?;
        let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
        let list = |v: &Value| v.as_array().cloned().unwrap_or_default();
        let actions = list(&v["actions"]);
        let banned = actions.iter().any(|a| a["action_type"].as_u64() == Some(0));
        let until = v["max_expiration_time"].as_str().filter(|_| !banned && v["has_indefinite_suspension"].as_bool() != Some(true)).and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok()).map(|t| t.with_timezone(&chrono::Utc));
        // (Discord shows the first flagged item, only a message, only its media.)
        let flagged = v["flagged_content"].get(0).filter(|f| f["type"].as_str() == Some("message")).and_then(|f| {
            let media: Vec<(String, String)> = list(&f["attachments"]).iter().map(|a| (text(&a["filename"]), text(&a["url"]))).filter(|(name, _)| is_image(name) || is_video(name)).collect();
            let content = text(&f["content"]);
            (!content.is_empty() || !media.is_empty()).then(|| (number(&f["id"]).unwrap_or_default(), content, media))
        });
        let eligibility: Vec<u64> = list(&hub["appeal_eligibility"]).iter().filter_map(Value::as_u64).collect();
        let coppa = v["is_coppa"].as_bool() == Some(true);
        Some(Detail {
            id,
            description: text(&v["description"]),
            guild: v["guild_metadata"].as_object().map(|g| (g.get("name").and_then(Value::as_str).unwrap_or_default().to_string(), g.get("member_type").and_then(Value::as_u64) == Some(1))),
            until,
            actions: actions.iter().flat_map(|a| list(&a["descriptions"])).map(|d| text(&d)).collect(),
            flagged,
            explainer: text(&v["explainer_link"]),
            appealed: !v["appeal_status"].is_null(),
            coppa,
            developer: v["is_developer_classification"].as_bool() == Some(true),
            in_app: v["appeal_ingestion_type"].as_u64().is_none_or(|t| t == 2),
            dsa: hub["is_dsa_eligible"].as_bool() == Some(true),
            appeal_eligible: hub["is_appeal_eligible"].as_bool() == Some(true),
            age_eligible: coppa && eligibility.contains(&3),
            age_global: coppa && eligibility.contains(&4),
        })
    }

    fn title(&self) -> String {
        let d = &self.description;
        match &self.guild {
            Some((name, true)) => trf("Your server {guildName} broke Discord's rules for {classification_type}", &[("guildName", name), ("classification_type", d)]),
            Some((name, false)) => trf("A server you joined, {guildName}, broke Discord's rules for {classification_type}", &[("guildName", name), ("classification_type", d)]),
            None => trf("You broke Discord's rules for {classification_type}", &[("classification_type", d)]),
        }
    }

    fn too_late(&self, now: chrono::DateTime<chrono::Utc>) -> bool {
        let made = ((self.id >> 22) + 1_420_070_400_000) as i64;
        now.timestamp_millis() - made > REVIEW_DAYS * 86_400_000 && !self.age_eligible
    }

    /// Whether "Let us know" opens the request here (else Discord's web form).
    fn reviewable_here(&self) -> bool {
        (self.appeal_eligible && !self.appealed) || self.age_eligible
    }
}

/// The slides of Discord's request for a review.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Step {
    Policy,
    Reason,
    Confirm,
    Sent,
}

#[derive(Debug)]
struct Appeal {
    step: Step,
    signal: usize,
    note: String,
    /// "Add details" on the summary.
    editing: bool,
    sending: bool,
    error: Option<&'static str>,
}

impl Appeal {
    fn new() -> Appeal {
        Appeal { step: Step::Policy, signal: 0, note: String::new(), editing: false, sending: false, error: None }
    }

    fn body(&self) -> Value {
        json!({ "signal": self.signal, "user_input": self.note })
    }

    /// Discord's answer to the request (`{"status", "body"}`).
    fn answered(&mut self, result: &Result<Value, String>) -> bool {
        self.sending = false;
        let ok = accepted(result);
        if ok {
            self.step = Step::Sent;
        } else {
            let code = result.as_ref().ok().and_then(|v| v["body"]["code"].as_u64());
            self.error = Some(if code == Some(DEFLECTED) { "Review request is not eligible for this violation currently" } else { "Error requesting review" });
        }
        ok
    }
}

/// The open violation.
pub struct View {
    detail: Detail,
    appeal: Option<Appeal>,
    /// Pictures of the flagged message shown (they start hidden as spoilers).
    revealed: Vec<usize>,
}

/// Mark `id` as reviewed in what Discord said, so reopening it says so.
fn accepted(result: &Result<Value, String>) -> bool {
    matches!(result, Ok(v) if v["status"].as_u64().is_some_and(|s| (200..300).contains(&s)))
}

fn set_appealed(hub: &mut Value, id: u64) {
    for key in ["classifications", "guild_classifications"] {
        for c in hub[key].as_array_mut().into_iter().flatten() {
            if number(&c["id"]) == Some(id) {
                c["appeal_status"] = json!({ "status": 1 });
            }
        }
    }
}

fn small(ui: &mut Ui, text: &str, color: Color32) {
    ui.add(egui::Label::new(egui::RichText::new(text).font(FontId::proportional(14.0)).color(color)).wrap());
}

fn heading(ui: &mut Ui, t: &Theme, text: &str) {
    ui.add(egui::Label::new(egui::RichText::new(tr(text)).font(medium(14.0)).color(t.text_muted)).wrap());
    ui.add_space(4.0);
}

/// A bordered row that opens `url`.
fn link_row(ui: &mut Ui, t: &Theme, label: &str, url: &str) {
    let width = ui.available_width();
    let galley = ui.fonts(|f| f.layout(label.to_string(), FontId::proportional(15.0), t.text_normal, (width - 48.0).max(80.0)));
    let (r, resp) = ui.allocate_exact_size(vec2(width, galley.size().y + 22.0), Sense::click());
    ui.painter().rect_filled(r, 8.0, overlay(if resp.hovered() { 0.16 } else { 0.08 }));
    ui.painter().galley(pos2(r.left() + 12.0, r.center().y - galley.size().y / 2.0), galley, t.text_normal);
    ui.painter().text(pos2(r.right() - 18.0, r.center().y), egui::Align2::CENTER_CENTER, icon::CHEVRON_SMALL_RIGHT, icon_font(20.0), t.interactive_normal);
    if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() && !url.is_empty() {
        ui.ctx().open_url(egui::OpenUrl::new_tab(url));
    }
    ui.add_space(8.0);
}

/// A sentence with `[text](name)` links; true when the `appeal` one is clicked.
fn linked(ui: &mut Ui, t: &Theme, id: &str, text: &str, urls: &[(&str, &str)]) -> bool {
    let plain = TextFormat { font_id: FontId::proportional(14.0), color: t.text_muted, line_height: Some(18.0), ..Default::default() };
    let at = ui.cursor().min;
    let width = ui.available_width();
    let (height, _, clicked) = marked_text(ui, ui.id().with(id), at, tr(text), width, plain.clone(), plain, t.text_link, urls);
    ui.allocate_exact_size(vec2(width, height), Sense::hover());
    clicked.is_some_and(|c| c == "appeal")
}

const RULES: [(&str, &str); 2] = [("termsOfService", TOS), ("communityGuidelines", GUIDELINES)];
const KEEP_GOOD: &str = "To keep your account in good standing, get familiar with our [Terms of Service](termsOfService) and [Community Guidelines](communityGuidelines).";

impl RustCord {
    /// Open the violation `id` from what Discord already said.
    pub(super) fn open_violation(&mut self, id: u64) {
        let hub = self.api_results.get(super::standing::TAG).and_then(|r| r.as_ref().ok());
        self.violation = hub.and_then(|v| Detail::parse(v, id)).map(|detail| View { detail, appeal: None, revealed: Vec::new() });
    }

    /// Discord's answer to a review request, its window still open or not.
    pub(crate) fn review_answered(&mut self, tag: &str, result: &Result<Value, String>) {
        let Some(id) = tag.strip_prefix(REVIEW_TAG).and_then(|id| id.parse::<u64>().ok()) else { return };
        let taken = accepted(result);
        if taken {
            if let Some(Ok(hub)) = self.api_results.get_mut(super::standing::TAG) {
                set_appealed(hub, id);
            }
        }
        let Some(view) = self.violation.as_mut().filter(|v| v.detail.id == id) else {
            if !taken {
                self.toast(tr("Error requesting review"), true);
            }
            return;
        };
        view.detail.appealed |= taken;
        if let Some(appeal) = view.appeal.as_mut() {
            appeal.answered(result);
        }
    }

    pub(super) fn violation_ui(&mut self, ctx: &egui::Context) {
        let Some(mut view) = self.violation.take() else { return };
        // (It goes with the settings window it was opened from.)
        if !self.settings_open {
            return;
        }
        if self.violation_dialog(ctx, &mut view) {
            self.violation = Some(view);
        }
    }

    /// Draw the open dialog; false once it's closed.
    fn violation_dialog(&mut self, ctx: &egui::Context, view: &mut View) -> bool {
        let t = self.theme.clone();
        let height = (ctx.screen_rect().height() - 240.0).max(160.0);
        let mut actions = Vec::new();
        let keep = match view.appeal.take() {
            None => {
                let mut appeal = false;
                let title = view.detail.title();
                let closed = super::guild_menu::dialog_over(ctx, &t, "violation", &title, None, 440.0, |ui| {
                    super::scroll::vertical().id_salt("violation").max_height(height).min_scrolled_height(height).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        appeal = self.violation_detail(ui, &t, view, &mut actions);
                    });
                });
                if appeal {
                    view.appeal = Some(Appeal::new());
                }
                !closed
            }
            Some(mut appeal) => {
                let (title, about) = match appeal.step {
                    Step::Policy => ("Request a review", "Did we make a mistake? Let us know."),
                    Step::Reason => ("Request a review", "Please select a reason for your request."),
                    Step::Confirm => ("Request a review", "Here's a summary of your request."),
                    Step::Sent => ("Request sent", "Thank you for your submission. We will let you know the outcome of this review."),
                };
                let mut back_out = false;
                let mut send = false;
                let closed = super::guild_menu::dialog_over(ctx, &t, "violation_review", title, Some(about), 440.0, |ui| match appeal.step {
                    Step::Policy => back_out = self.review_policy(ui, &t, view, &mut appeal, height, &mut actions),
                    Step::Reason => review_reason(ui, &t, &view.detail, &mut appeal),
                    Step::Confirm => send = review_summary(ui, &t, &view.detail, &mut appeal),
                    Step::Sent => back_out = review_sent(ui, &t),
                });
                if send {
                    appeal.sending = true;
                    appeal.error = None;
                    self.api_raw(&format!("{REVIEW_TAG}{}", view.detail.id), Method::PUT, format!("/safety-hub/request-review/{}", view.detail.id), Some(appeal.body()));
                }
                // (Closing goes back to the violation, as Discord's stacked dialogs do.)
                if !closed && !back_out {
                    view.appeal = Some(appeal);
                }
                true
            }
        };
        for action in actions {
            self.apply_action(action);
        }
        keep
    }

    /// "Your recent activity": the message, under your name.
    fn violation_content(&self, ui: &mut Ui, t: &Theme, view: &mut View, actions: &mut Vec<UiAction>) {
        let Some((id, content, media)) = &view.detail.flagged else { return };
        heading(ui, t, "YOUR RECENT ACTIVITY");
        egui::Frame::none().fill(overlay(0.08)).rounding(8.0).inner_margin(12.0).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                if let Some(me) = self.store.me.as_ref() {
                    let (r, _) = ui.allocate_exact_size(vec2(32.0, 32.0), Sense::hover());
                    super::paint_avatar(ui, r, Some(me.avatar_or_default(64)), me.display_name());
                    ui.label(egui::RichText::new(me.display_name()).font(medium(15.0)).color(t.header_primary));
                }
                let sent = ((*id >> 22) + 1_420_070_400_000) as i64 / 1000;
                ui.label(egui::RichText::new(&*crate::dates::cached(sent, crate::dates::Shown::Format(crate::dates::Format::DateTime))).size(12.0).color(t.text_muted));
            });
            if !content.is_empty() {
                let message = Message { id: Id(*id), ..Default::default() };
                self.render_markdown_sized(ui, &message, content, 15.0, t.text_normal, actions);
            }
            for (i, (name, url)) in media.iter().enumerate() {
                ui.add_space(6.0);
                if !view.revealed.contains(&i) {
                    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width().min(372.0), 80.0), Sense::click());
                    ui.painter().rect_filled(r, 8.0, overlay(0.3));
                    ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, tr("SPOILER"), bold_font(14.0), t.text_normal);
                    if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                        view.revealed.push(i);
                    }
                } else if is_image(name) {
                    ui.add(egui::Image::new(url.as_str()).max_size(vec2(372.0, 279.0)).rounding(8.0));
                } else {
                    ui.hyperlink_to(name, url);
                }
            }
        });
        ui.add_space(16.0);
    }

    /// The violation itself; true when a review is asked for.
    fn violation_detail(&mut self, ui: &mut Ui, t: &Theme, view: &mut View, actions: &mut Vec<UiAction>) -> bool {
        self.violation_content(ui, t, view, actions);
        let d = &view.detail;
        if !d.actions.is_empty() || d.until.is_some() {
            heading(ui, t, "What this means for you");
            let until = d.until.map(|u| {
                let date = crate::dates::format(&u.with_timezone(&chrono::Local), crate::dates::Format::ShortMonthDate);
                trf("This violation affects your account status until {expirationDate}", &[("expirationDate", &date)])
            });
            for line in d.actions.iter().chain(&until) {
                small(ui, &format!("•  {line}"), t.text_normal);
            }
            ui.add_space(16.0);
        }
        let mut appeal = false;
        if d.age_global {
            heading(ui, t, "Did we make a mistake?");
            link_row(ui, t, tr("Confirm you meet the minimum age requirement in your region"), APPEALS);
            linked(ui, t, "violation-rules", KEEP_GOOD, &RULES);
            return false;
        }
        heading(ui, t, "What you can do");
        linked(ui, t, "violation-rules", KEEP_GOOD, &RULES);
        ui.add_space(8.0);
        link_row(ui, t, &trf("Learn about our {classificationDescription} policy.", &[("classificationDescription", &d.description)]), &d.explainer);
        ui.add_space(8.0);
        if d.appealed {
            small(ui, tr("You requested a review of this violation."), t.text_muted);
        } else if d.too_late(chrono::Utc::now()) {
            ui.label(egui::RichText::new(tr("It’s too late to request a review")).font(medium(15.0)).color(t.text_normal));
            small(ui, tr("This violation is no longer eligible for review because too much time has passed."), t.text_muted);
        } else {
            // (Where it can't be asked for here, the same words lead to Discord's form.)
            let target = if d.reviewable_here() { "" } else { APPEALS };
            appeal = linked(ui, t, "violation-appeal", "Did we make a mistake? [Let us know](appeal)", &[("appeal", target)]) && d.reviewable_here();
        }
        appeal
    }

    /// "Our policy" before the reasons; true to leave.
    fn review_policy(&mut self, ui: &mut Ui, t: &Theme, view: &mut View, appeal: &mut Appeal, height: f32, actions: &mut Vec<UiAction>) -> bool {
        let next = !view.detail.coppa && !view.detail.developer && view.detail.in_app;
        super::scroll::vertical().id_salt("violation_policy").max_height(height).min_scrolled_height(height).show(ui, |ui| {
            ui.set_width(ui.available_width());
            self.violation_content(ui, t, view, actions);
            let d = &view.detail;
            heading(ui, t, "OUR POLICY");
            let mut policy = d.description.chars();
            let policy: String = policy.next().into_iter().flat_map(char::to_uppercase).chain(policy).collect();
            ui.add(egui::Label::new(egui::RichText::new(policy).font(bold_font(16.0)).color(t.text_normal)).wrap());
            ui.add_space(12.0);
            if d.coppa {
                link_row(ui, t, tr("Submit age verification"), APPEALS);
            }
            if d.developer {
                link_row(ui, t, tr("Submit a developer appeal"), DEVELOPER_APPEAL);
            }
            if !d.coppa {
                link_row(ui, t, tr("Learn more about this policy"), &d.explainer);
            }
            if next && d.dsa {
                small(ui, tr("Learn more about your other options under the Digital Services Act."), t.text_muted);
            }
        });
        if next {
            ui.add_space(16.0);
            super::guild_menu::footer(ui, |ui| {
                if Button::primary("Next").show(ui, t).clicked() {
                    appeal.step = Step::Reason;
                }
            });
        }
        false
    }
}

/// The note sent with "Something else" (where the law asks for it).
fn note_box(ui: &mut Ui, t: &Theme, note: &mut String) {
    ui.add(egui::TextEdit::multiline(note).desired_width(f32::INFINITY).desired_rows(4).char_limit(NOTE_LIMIT).hint_text(tr("What would you like us to know?")));
    small(ui, tr("Your note will be shared with Discord. Please be advised that abusive language may count as another violation."), t.text_muted);
}

fn review_reason(ui: &mut Ui, t: &Theme, d: &Detail, appeal: &mut Appeal) {
    for (i, reason) in REASONS.iter().enumerate() {
        if super::guild_menu::radio_row(ui, t, reason, appeal.signal == i) {
            appeal.signal = i;
            if i != SOMETHING_ELSE {
                appeal.note.clear();
            }
        }
    }
    if d.dsa && appeal.signal == SOMETHING_ELSE {
        ui.add_space(8.0);
        note_box(ui, t, &mut appeal.note);
    }
    ui.add_space(8.0);
    small(ui, tr("This request is sent to Discord. Creating false reports and/or spamming the report button may result in suspension of reporting abilities. Learn more from the Discord Community Guidelines."), t.text_muted);
    ui.add_space(16.0);
    super::guild_menu::footer(ui, |ui| {
        if Button::primary("Next").show(ui, t).clicked() {
            appeal.step = Step::Confirm;
        }
        if Button::secondary("Back").show(ui, t).clicked() {
            appeal.step = Step::Policy;
        }
    });
}

/// The summary; true to submit.
fn review_summary(ui: &mut Ui, t: &Theme, d: &Detail, appeal: &mut Appeal) -> bool {
    small(ui, &format!("•  {}", tr(REASONS[appeal.signal])), t.text_normal);
    if !appeal.note.is_empty() {
        small(ui, &format!("•  {}", appeal.note), t.text_normal);
    }
    if d.dsa {
        let label = tr(if appeal.note.is_empty() { "Add details" } else { "Edit details" });
        if super::button::text_button(ui, label, 14.0, t.text_link).clicked() {
            appeal.editing = !appeal.editing;
        }
        if appeal.editing {
            note_box(ui, t, &mut appeal.note);
        }
    }
    ui.add_space(12.0);
    let mut policy = d.description.chars();
    let policy: String = policy.next().into_iter().flat_map(char::to_uppercase).chain(policy).collect();
    ui.add(egui::Label::new(egui::RichText::new(policy).font(bold_font(15.0)).color(t.text_normal)).wrap());
    small(ui, tr("Your request will be sent to our team. Violations will stay on your account until they expire or are removed after review."), t.text_normal);
    if let Some(error) = appeal.error {
        ui.add_space(8.0);
        small(ui, tr(error), t.danger);
    }
    ui.add_space(16.0);
    let mut send = false;
    super::guild_menu::footer(ui, |ui| {
        send = Button::new(Look::Critical, "Submit").loading(appeal.sending).enabled(!appeal.sending).show(ui, t).clicked();
        if Button::secondary("Back").enabled(!appeal.sending).show(ui, t).clicked() {
            appeal.step = Step::Reason;
        }
    });
    send
}

/// "Request sent"; true on Done.
fn review_sent(ui: &mut Ui, t: &Theme) -> bool {
    heading(ui, t, "More you can do");
    link_row(ui, t, tr("View our Community Guidelines"), GUIDELINES);
    link_row(ui, t, tr("Learn about how we enforce rules"), ENFORCEMENT);
    ui.add_space(8.0);
    let mut done = false;
    super::guild_menu::footer(ui, |ui| done = Button::primary("Done").show(ui, t).clicked());
    done
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hub() -> Value {
        let now = chrono::Utc::now();
        let flake = |days: i64| ((((now - chrono::Duration::days(days)).timestamp_millis() - 1_420_070_400_000) as u64) << 22).to_string();
        let until = (now + chrono::Duration::days(30)).to_rfc3339();
        json!({
            "is_appeal_eligible": true, "is_dsa_eligible": true, "appeal_eligibility": [2],
            "classifications": [
                { "id": flake(1), "description": "Spam", "max_expiration_time": until, "explainer_link": "https://discord.com/x",
                  "actions": [{ "action_type": 4, "descriptions": ["You were warned."] }],
                  "flagged_content": [{ "type": "message", "id": flake(2), "content": "", "attachments": [{ "filename": "a.PNG", "url": "u" }, { "filename": "b.exe", "url": "v" }] }] },
            ],
            "guild_classifications": [
                { "id": flake(200), "description": "Spam", "max_expiration_time": until, "actions": [{ "action_type": 0, "descriptions": [] }],
                  "flagged_content": [{ "type": "message", "id": "1", "content": "", "attachments": [] }], "guild_metadata": { "name": "Station", "member_type": 1 } },
            ],
        })
    }

    fn id(hub: &Value, list: &str) -> u64 {
        number(&hub[list][0]["id"]).unwrap()
    }

    #[test]
    fn detail_and_who_may_ask_for_a_review() {
        let hub = hub();
        let now = chrono::Utc::now();
        let mine = Detail::parse(&hub, id(&hub, "classifications")).unwrap();
        assert_eq!(mine.actions, ["You were warned."]);
        assert_eq!(mine.flagged.as_ref().unwrap().2, [("a.PNG".to_string(), "u".to_string())]);
        assert!(mine.until.is_some() && mine.reviewable_here() && !mine.too_late(now) && mine.in_app && mine.dsa);
        // A ban has no end date, an empty message isn't shown, and after 182 days it's too late.
        let server = Detail::parse(&hub, id(&hub, "guild_classifications")).unwrap();
        assert_eq!((server.until, server.flagged.clone(), server.too_late(now)), (None, None, true));
        assert_eq!(server.title(), "Your server Station broke Discord's rules for Spam");
        assert!(Detail::parse(&hub, 1).is_none());
    }

    #[test]
    fn request_body_and_answers() {
        let mut appeal = Appeal::new();
        appeal.signal = SOMETHING_ELSE;
        appeal.note = "it was a quote".into();
        assert_eq!(appeal.body(), json!({ "signal": 3, "user_input": "it was a quote" }));
        appeal.sending = true;
        assert!(!appeal.answered(&Ok(json!({ "status": 400, "body": { "code": 522001 } }))));
        assert_eq!(appeal.error, Some("Review request is not eligible for this violation currently"));
        assert!(!appeal.answered(&Err("offline".into())));
        assert_eq!(appeal.error, Some("Error requesting review"));
        assert!(appeal.answered(&Ok(json!({ "status": 204, "body": null }))));
        assert_eq!(appeal.step, Step::Sent);
    }

    #[test]
    fn a_reviewed_violation_is_marked_as_such() {
        let mut hub = hub();
        let id = id(&hub, "classifications");
        set_appealed(&mut hub, id);
        let after = Detail::parse(&hub, id).unwrap();
        assert!(after.appealed && !after.reviewable_here());
    }
}
