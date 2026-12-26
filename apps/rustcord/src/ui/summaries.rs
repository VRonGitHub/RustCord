//! Summaries: what a busy channel's conversations were about, as Discord
//! writes them for servers that have them on. A pill over the chat names the
//! last one and lists them all; one clicked jumps to where it began.
//! (Reworked from Project Phoenix's `summaries.rs`: see THIRD_PARTY_NOTICES.md.)

use crate::app::RustCord;
use crate::dates::{Format, Shown};
use crate::i18n::tr;
use crate::store::Store;
use crate::style::{bold_font, icon, icon_font};
use discord::model::{channel_kind, Channel, Id};
use eframe::egui::{self, pos2, vec2, Align2, CursorIcon, FontId, Frame, Label, Margin, Order, Rect, RichText, Rounding, Sense, Stroke, Ui};
use serde_json::Value;
use std::collections::HashMap;

/// The most Discord web keeps of a channel.
const KEPT: usize = 75;
/// Faces beside a summary.
const FACES: usize = 3;

#[derive(Clone, Debug, PartialEq)]
struct Summary {
    id: Id,
    topic: String,
    text: String,
    people: Vec<Id>,
    start: Id,
    end: Id,
    count: u64,
}

#[derive(Default)]
pub struct Summaries {
    /// By channel, the newest first.
    channels: HashMap<Id, Vec<Summary>>,
    /// The channels asked about. (Discord also sends new ones unasked.)
    asked: std::collections::HashSet<Id>,
    /// The channel whose list is open.
    open: Option<Id>,
}

fn summary(v: &Value) -> Option<Summary> {
    let id = |k: &str| Id::from_value(&v[k]);
    let text = |k: &str| v[k].as_str().unwrap_or_default().trim().to_string();
    let mut people: Vec<Id> = Vec::new();
    for p in v["people"].as_array().into_iter().flatten().filter_map(Id::from_value) {
        if !people.contains(&p) {
            people.push(p);
        }
    }
    Some(Summary { id: id("id")?, topic: text("topic"), text: text("summ_short"), people, start: id("start_id")?, end: id("end_id")?, count: v["count"].as_u64().unwrap_or(0) })
}

impl Summaries {
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// Discord wrote or changed some (`list` replaces those it names again).
    pub fn update(&mut self, channel: Id, list: &Value) {
        let known = self.channels.entry(channel).or_default();
        let new: Vec<Summary> = list.as_array().into_iter().flatten().filter_map(summary).collect();
        known.retain(|k| !new.iter().any(|n| n.id == k.id));
        known.extend(new);
        known.sort_by_key(|s| std::cmp::Reverse(s.start));
        known.truncate(KEPT);
    }

    fn of(&self, channel: Id) -> &[Summary] {
        self.channels.get(&channel).map_or(&[], Vec::as_slice)
    }
}

/// Whether a channel has summaries, as Discord web tells.
fn summarised(store: &Store, c: &Channel) -> bool {
    let Some(guild) = c.guild_id.and_then(|g| store.guilds.get(&g)).map(|g| &g.guild) else { return false };
    let has = |feature: &str| guild.features.as_ref().is_some_and(|f| f.iter().any(|f| f == feature));
    matches!(c.kind, channel_kind::GUILD_TEXT | channel_kind::GUILD_ANNOUNCEMENT)
        && c.flags & Channel::FLAG_NO_SUMMARIES == 0
        && !c.nsfw
        && !guild.age_restricted()
        && guild.rules_channel_id != Some(c.id)
        && has("SUMMARIES_ENABLED_GA")
        && has("SUMMARIES_ENABLED_BY_USER")
}

fn when(id: Id) -> std::rc::Rc<str> {
    let unix = (id.timestamp_ms() / 1000) as i64;
    let today = chrono::DateTime::from_timestamp(unix, 0).is_some_and(|d| d.with_timezone(&chrono::Local).date_naive() == chrono::Local::now().date_naive());
    crate::dates::cached(unix, Shown::Format(if today { Format::ClockTime } else { Format::DateTime }))
}

impl RustCord {
    /// The pill over the chat of `channel`, under `header`, and its list.
    pub(super) fn summaries_ui(&mut self, ctx: &egui::Context, channel: &Channel, header: Rect) {
        let id = channel.id;
        if !summarised(&self.store, channel) {
            return;
        }
        let tag = format!("summaries:{id}");
        if self.summaries.asked.insert(id) {
            self.api(&tag, reqwest::Method::GET, format!("/channels/{id}/summaries"), None);
        }
        match self.api_take(&tag) {
            Some(Ok(v)) => self.summaries.update(id, if v["summaries"].is_array() { &v["summaries"] } else { &v }),
            Some(Err(e)) => {
                log::warn!("summaries: couldn't load those of channel {id}: {e}");
                self.summaries.update(id, &Value::Null);
            }
            None => {}
        }
        let Some(last) = self.summaries.of(id).first() else { return };
        let topic = if last.topic.is_empty() { tr("View All Summaries").to_string() } else { last.topic.clone() };
        let t = self.theme.clone();
        let open = self.summaries.open == Some(id);
        // (Under the bar that counts new messages, while that shows.)
        let below = if self.new_since.is_some_and(|n| n.channel == id && n.bar) { 40.0 } else { 6.0 };
        let at = pos2(header.left() + 8.0, header.bottom() + below);
        let mut toggled = false;
        let pill = egui::Area::new(egui::Id::new("summaries_pill")).order(Order::Middle).fixed_pos(at).show(ctx, |ui| {
            let mut job = egui::text::LayoutJob::simple_singleline(topic, crate::style::medium(14.0), t.interactive_normal);
            job.wrap = egui::text::TextWrapping { max_width: 200.0, max_rows: 1, break_anywhere: true, overflow_character: Some('\u{2026}') };
            let text = ui.fonts(|f| f.layout_job(job));
            let (r, resp) = ui.allocate_exact_size(vec2(8.0 + 16.0 + 6.0 + text.size().x + 4.0 + 12.0 + 8.0, 26.0), Sense::click());
            let resp = resp.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(tr("Summaries"));
            let p = ui.painter();
            p.rect(r, 13.0, t.bg_floating, Stroke::new(1.0_f32, t.border_subtle));
            if resp.hovered() || open {
                p.rect_filled(r, 13.0, t.bg_hover);
            }
            p.text(pos2(r.left() + 16.0, r.center().y), Align2::CENTER_CENTER, icon::THREADS, icon_font(14.0), t.interactive_normal);
            let mid = r.center().y - text.size().y / 2.0;
            let end = r.left() + 30.0 + text.size().x;
            p.galley(pos2(r.left() + 30.0, mid), text, t.interactive_normal);
            p.text(pos2(end + 10.0, r.center().y), Align2::CENTER_CENTER, icon::CHEVRON_DOWN, icon_font(10.0), t.interactive_normal);
            toggled = resp.clicked();
        });
        if toggled {
            self.summaries.open = (!open).then_some(id);
            return;
        }
        if !open {
            return;
        }
        let guild = channel.guild_id;
        let read = self.store.read_states.get(&id).and_then(|r| r.last_read);
        let (mut jump, mut close) = (None, ctx.input(|i| i.key_pressed(egui::Key::Escape)));
        let area = egui::Area::new(egui::Id::new("summaries_list")).order(Order::Foreground).fixed_pos(at + vec2(0.0, 32.0)).constrain(true).show(ctx, |ui| {
            Frame::none().fill(t.bg_floating).rounding(8.0).stroke(Stroke::new(1.0_f32, t.border_subtle)).shadow(crate::style::POPOUT_SHADOW).show(ui, |ui| {
                let width = (header.width() - 24.0).clamp(240.0, 440.0);
                ui.set_width(width);
                ui.spacing_mut().item_spacing.y = 0.0;
                Frame::none().inner_margin(Margin::symmetric(16.0, 14.0)).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(icon::THREADS).font(icon_font(16.0)).color(t.interactive_normal));
                        ui.label(RichText::new(tr("Summaries")).font(bold_font(16.0)).color(t.header_primary));
                    });
                });
                ui.painter().hline(ui.max_rect().x_range(), ui.cursor().top(), Stroke::new(1.0_f32, t.border_subtle));
                super::scroll::vertical().max_height(372.0).show(ui, |ui| {
                    Frame::none().inner_margin(Margin::same(8.0)).show(ui, |ui| {
                        for s in self.summaries.of(id) {
                            if self.summary_row(ui, guild, s, read.is_some_and(|r| s.end > r)) {
                                jump = Some(s.start);
                            }
                        }
                    });
                });
            });
        });
        let outside = ctx.input(|i| i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|p| !area.response.rect.contains(p) && !pill.response.rect.contains(p)));
        close |= outside || jump.is_some();
        if close {
            self.summaries.open = None;
        }
        if let Some(msg) = jump {
            self.jump_to_message(id, msg, 0);
        }
    }

    fn summary_row(&self, ui: &mut Ui, guild: Option<Id>, s: &Summary, unread: bool) -> bool {
        let t = &self.theme;
        let bg = ui.painter().add(egui::Shape::Noop);
        let row = Frame::none().inner_margin(Margin::symmetric(12.0, 8.0)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let small = |text: String| RichText::new(text).size(12.0).color(t.text_muted);
                ui.label(small(when(s.start).to_string()));
                ui.label(small("\u{2022}".into()));
                ui.label(RichText::new(icon::CHAT).font(icon_font(11.0)).color(t.text_muted));
                ui.label(small(s.count.to_string()));
                let people: Vec<_> = s.people.iter().filter_map(|id| self.store.users.get(id)).collect();
                if !people.is_empty() {
                    ui.label(small("\u{2022}".into()));
                    ui.spacing_mut().item_spacing.x = 2.0;
                    for u in people.iter().take(FACES) {
                        let (r, resp) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
                        super::paint_avatar(ui, r, Some(super::avatar_uri(u, 16, false)), u.display_name());
                        resp.on_hover_text(self.store.nick_in(guild, None, u.id).unwrap_or_else(|| u.display_name().to_string()));
                    }
                    if people.len() > FACES {
                        ui.label(small(format!("+{}", people.len() - FACES)));
                    }
                }
            });
            ui.add_space(4.0);
            ui.add(Label::new(RichText::new(&s.topic).font(crate::style::medium(14.0)).color(t.header_primary)).wrap());
            if !s.text.is_empty() {
                ui.add_space(2.0);
                ui.add(Label::new(RichText::new(&s.text).font(FontId::proportional(14.0)).color(t.text_normal)).wrap());
            }
        });
        let r = row.response.rect;
        if unread {
            ui.painter().circle_filled(pos2(r.left() + 5.0, r.top() + 16.0), 3.0, t.header_primary);
        }
        let resp = ui.interact(r, ui.id().with(("summary", s.id.0)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        if resp.hovered() {
            ui.painter().set(bg, egui::Shape::rect_filled(r, Rounding::same(8.0), t.bg_hover));
        }
        resp.clicked()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn summaries_come_newest_first_and_change_in_place() {
        let mut s = Summaries::default();
        let one = |id: u64, start: u64, topic: &str| json!({ "id": id.to_string(), "topic": topic, "summ_short": "short", "people": ["1", "2", "1"], "start_id": start.to_string(), "end_id": (start + 5).to_string(), "count": 4 });
        s.update(Id(9), &json!([one(1, 100, "old"), one(2, 200, "new"), { "topic": "no ids" }]));
        assert_eq!(s.of(Id(9)).iter().map(|s| s.topic.as_str()).collect::<Vec<_>>(), ["new", "old"]);
        assert_eq!(s.of(Id(9))[0].people, [Id(1), Id(2)]);
        // Discord goes on with one, and starts another.
        s.update(Id(9), &json!([one(1, 100, "old, longer"), one(3, 300, "newest")]));
        assert_eq!(s.of(Id(9)).iter().map(|s| s.topic.as_str()).collect::<Vec<_>>(), ["newest", "new", "old, longer"]);
        s.update(Id(9), &Value::Null);
        assert_eq!(s.of(Id(9)).len(), 3);
        s.update(Id(9), &Value::Array((0..100).map(|n| one(1000 + n, 1000 + n, "many")).collect()));
        assert_eq!((s.of(Id(9)).len(), s.of(Id(9))[0].id), (KEPT, Id(1099)));
    }

    #[test]
    fn only_channels_of_servers_with_summaries_have_them() {
        let mut store = Store::default();
        let guild = |features: &[&str]| crate::store::GuildState { guild: serde_json::from_value(json!({ "id": "5", "name": "x", "features": features, "rules_channel_id": "11" })).unwrap(), channels: vec![] };
        let both = ["SUMMARIES_ENABLED_GA", "SUMMARIES_ENABLED_BY_USER"];
        store.guilds.insert(Id(5), guild(&both));
        let c = |v: Value| -> Channel { serde_json::from_value(v).unwrap() };
        assert!(summarised(&store, &c(json!({ "id": "10", "type": 0, "guild_id": "5" }))));
        assert!(!summarised(&store, &c(json!({ "id": "11", "type": 0, "guild_id": "5" }))), "the rules");
        assert!(!summarised(&store, &c(json!({ "id": "10", "type": 0, "guild_id": "5", "nsfw": true }))));
        assert!(!summarised(&store, &c(json!({ "id": "10", "type": 0, "guild_id": "5", "flags": 2048 }))), "switched off for it");
        assert!(!summarised(&store, &c(json!({ "id": "10", "type": 2, "guild_id": "5" }))));
        store.guilds.insert(Id(5), guild(&both[..1]));
        assert!(!summarised(&store, &c(json!({ "id": "10", "type": 0, "guild_id": "5" }))));
    }
}
