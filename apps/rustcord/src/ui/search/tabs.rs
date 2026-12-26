//! The search results' tabs: Messages, Media (a grid), Links and Files (rows)
//! and Pins.

use super::super::chat::{fit, UiAction};
use crate::app::RustCord;
use crate::style::{bold, bold_font, icon, icon_font, medium, Theme};
use discord::http::SearchTab;
use discord::model::{Attachment, Id, Message};
use eframe::egui::{self, pos2, vec2, Align2, Color32, CursorIcon, Rect, RichText, Sense, Stroke, Ui};

/// The row of tabs under the results' count. Returns the tab clicked.
pub(in crate::ui) fn tab_bar(ui: &mut Ui, t: &Theme, now: SearchTab) -> Option<SearchTab> {
    let mut picked = None;
    egui::Frame::none().inner_margin(egui::Margin::symmetric(16.0, 0.0)).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 16.0;
            for tab in SearchTab::ALL {
                let label = crate::i18n::tr(match tab {
                    SearchTab::Messages => "Messages",
                    SearchTab::Media => "Media",
                    SearchTab::Links => "Links",
                    SearchTab::Files => "Files",
                    SearchTab::Pins => "Pins",
                });
                let galley = ui.painter().layout_no_wrap(label.to_string(), medium(14.0), Color32::PLACEHOLDER);
                let (r, resp) = ui.allocate_exact_size(vec2(galley.size().x, 30.0), Sense::click());
                let chosen = tab == now;
                let color = if chosen { t.header_primary } else if resp.hovered() { t.interactive_hover } else { t.interactive_normal };
                ui.painter().galley(pos2(r.left(), r.center().y - galley.size().y / 2.0 - 2.0), galley, color);
                if chosen {
                    ui.painter().hline(r.x_range(), r.bottom() - 1.0, Stroke::new(2.0_f32, t.accent));
                }
                if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() && !chosen {
                    picked = Some(tab);
                }
            }
        });
    });
    picked
}

/// One picture or video of the Media grid.
struct Tile<'a> {
    message: &'a Message,
    attachment: Option<&'a Attachment>,
    /// A still to show, from Discord's media proxy.
    still: String,
    video: bool,
    /// What a click on an embed's picture opens.
    link: String,
}

fn tiles(m: &Message) -> Vec<Tile<'_>> {
    let mut out: Vec<Tile> = m
        .attachments
        .iter()
        .filter_map(|a| {
            let video = crate::video_player::is_video(&a.filename, a.content_type.as_deref());
            if !(a.is_image() || video) {
                return None;
            }
            let base = if a.proxy_url.is_empty() { &a.url } else { &a.proxy_url };
            Some(Tile { message: m, attachment: Some(a), still: base.clone(), video, link: a.url.clone() })
        })
        .collect();
    out.extend(m.embeds.iter().filter_map(|e| {
        let picture = e.image.as_ref().or(e.thumbnail.as_ref().filter(|_| matches!(e.kind.as_deref(), Some("image" | "gifv" | "video"))))?;
        // (Only Discord's own copy: a result never fetches from a stranger's site.)
        let still = picture.proxy_url.clone().unwrap_or_default();
        Some(Tile { message: m, attachment: None, still, video: e.video.is_some(), link: e.url.clone().unwrap_or_else(|| picture.url.clone()) })
    }));
    out
}

/// The web addresses written in a message, each once.
fn written_links(text: &str) -> Vec<&str> {
    let mut out: Vec<&str> = Vec::new();
    for (at, _) in text.match_indices("http") {
        let rest = &text[at..];
        if !(rest.starts_with("https://") || rest.starts_with("http://")) {
            continue;
        }
        let end = rest.find(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '|')).unwrap_or(rest.len());
        let mut url = &rest[..end];
        while let Some(last) = url.chars().last() {
            // (A bracket that closes one inside the address is part of it.)
            let closes_nothing = |open, close| last == close && url.matches(close).count() > url.matches(open).count();
            if !(".,;:!?\"'*_~`".contains(last) || closes_nothing('(', ')') || closes_nothing('[', ']')) {
                break;
            }
            url = &url[..url.len() - last.len_utf8()];
        }
        if !out.contains(&url) {
            out.push(url);
        }
    }
    out
}

/// A message's links: the address and the title its embed gave it.
fn links(m: &Message) -> Vec<(&str, Option<&str>)> {
    let title = |url: &str| m.embeds.iter().find(|e| e.url.as_deref() == Some(url)).and_then(|e| e.title.as_deref());
    let mut out: Vec<(&str, Option<&str>)> = written_links(&m.content).into_iter().map(|u| (u, title(u))).collect();
    // (A bot's embed may hold the only address.)
    if out.is_empty() {
        out.extend(m.embeds.iter().filter_map(|e| Some((e.url.as_deref()?, e.title.as_deref()))));
    }
    out
}

fn files(m: &Message) -> impl Iterator<Item = &Attachment> {
    m.attachments.iter().filter(|a| !(a.is_image() || crate::video_player::is_video(&a.filename, a.content_type.as_deref())))
}

impl RustCord {
    /// The Media grid or the Links or Files rows of a page of hits. Returns
    /// the message to jump to.
    pub(in crate::ui) fn search_tab_results(&self, ui: &mut Ui, tab: SearchTab, hits: &[&Message], actions: &mut Vec<UiAction>) -> Option<(Id, Id)> {
        let mut goto = None;
        let shown = hits.iter().copied().filter(|m| self.can_preview(m.channel_id));
        if tab == SearchTab::Media {
            // Discord's grid: three squares across, 4 px apart.
            let side = ((ui.available_width() - 8.0) / 3.0).floor().max(40.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
                for tile in shown.flat_map(tiles) {
                    self.media_tile(ui, &tile, side, actions, &mut goto);
                }
            });
        } else {
            for m in shown {
                if tab == SearchTab::Links {
                    for (url, title) in links(m) {
                        let r = self.result_row(ui, m, icon::LINK, title.unwrap_or(url), title.map(|_| url), &mut goto);
                        if r.is_some_and(|r| r.clicked()) {
                            actions.push(UiAction::OpenUrl(url.to_string()));
                        }
                    }
                } else {
                    for a in files(m) {
                        let size = super::super::human_size(a.size);
                        let r = self.result_row(ui, m, icon::FILE, &a.filename, Some(&size), &mut goto);
                        if r.is_some_and(|r| r.clicked()) {
                            actions.push(UiAction::OpenUrl(a.url.clone()));
                        }
                    }
                }
            }
        }
        goto
    }

    fn media_tile(&self, ui: &mut Ui, tile: &Tile, side: f32, actions: &mut Vec<UiAction>, goto: &mut Option<(Id, Id)>) {
        let t = &self.theme;
        let m = tile.message;
        let (rect, resp) = ui.allocate_exact_size(vec2(side, side), Sense::click());
        let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
        ui.painter().rect_filled(rect, 8.0, t.bg_secondary_alt);
        let covered = tile.attachment.is_some_and(|a| self.attachment_cover(a, self.sensitive_mask(m)).hides());
        let spoiler = tile.attachment.filter(|a| a.filename.starts_with("SPOILER_") && !self.spoiler_shown((a.id, 0)));
        if covered {
            ui.painter().text(rect.center(), Align2::CENTER_CENTER, icon::EYE, icon_font(24.0), t.interactive_normal);
        } else if let Some(a) = spoiler {
            ui.painter().text(rect.center(), Align2::CENTER_CENTER, "SPOILER", bold_font(12.0), t.header_primary);
            if resp.clicked() {
                actions.push(UiAction::Reveal(a.id, 0));
            }
        } else if !tile.still.is_empty() {
            // A still that covers the square, cut to it.
            let (w, h) = tile.attachment.and_then(|a| Some((a.width? as f32, a.height? as f32))).unwrap_or((side, side));
            let scale = (side / w.min(h).max(1.0)).min(1.0);
            let (w, h) = fit(w * scale, h * scale, f32::MAX, f32::MAX);
            let url = if !tile.still.contains("discordapp.") {
                tile.still.clone()
            } else {
                let join = if tile.still.contains('?') { '&' } else { '?' };
                format!("{}{join}format=webp&width={}&height={}", tile.still, w.max(1.0) as u32, h.max(1.0) as u32)
            };
            let uv = if w > h { vec2(h / w, 1.0) } else { vec2(1.0, w / h) };
            let uv = Rect::from_center_size(pos2(0.5, 0.5), uv);
            egui::Image::new(url).uv(uv).rounding(8.0).paint_at(ui, rect);
        }
        if tile.video && !covered && spoiler.is_none() {
            ui.painter().circle_filled(rect.center(), 16.0, Color32::from_black_alpha(160));
            ui.painter().text(rect.center(), Align2::CENTER_CENTER, icon::PLAY, icon_font(14.0), Color32::WHITE);
        }
        if resp.secondary_clicked() {
            let at = resp.interact_pointer_pos().unwrap_or(rect.center());
            crate::ui::members::open_result_menu(ui.ctx(), m, at);
        }
        if !resp.clicked() || spoiler.is_some() {
            return;
        }
        match tile.attachment {
            Some(a) if a.is_image() && !covered => actions.push(UiAction::View(crate::ui::chat::attachment_view(a, self.rencord.enabled("FixImagesQuality").is_some()))),
            // (A video plays, and a covered picture is uncovered, at its message.)
            Some(_) => *goto = Some((m.channel_id, m.id)),
            None => actions.push(UiAction::OpenUrl(tile.link.clone())),
        }
    }

    /// A Links or Files row: an icon, the name over its detail and who sent it.
    /// Returns the row's click unless "Jump" took it.
    fn result_row(&self, ui: &mut Ui, m: &Message, glyph: &str, name: &str, detail: Option<&str>, goto: &mut Option<(Id, Id)>) -> Option<egui::Response> {
        let t = &self.theme;
        let who = format!("{} • {}", self.author_name(m), crate::ui::format_timestamp(&m.timestamp));
        let card = egui::Frame::none().fill(t.bg_secondary_alt).rounding(8.0).inner_margin(12.0).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                let (r, _) = ui.allocate_exact_size(vec2(24.0, 32.0), Sense::hover());
                ui.painter().text(r.center(), Align2::CENTER_CENTER, glyph, icon_font(20.0), t.interactive_normal);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.add(egui::Label::new(bold(name).size(14.0).color(t.text_link)).truncate());
                    if let Some(detail) = detail {
                        ui.add(egui::Label::new(RichText::new(detail).size(12.0).color(t.text_muted)).truncate());
                    }
                    ui.add(egui::Label::new(RichText::new(who).size(12.0).color(t.text_muted)).truncate());
                });
            });
        });
        let rect = card.response.rect;
        let resp = ui.interact(rect, ui.id().with(("search_row", m.id.0, name)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        if resp.secondary_clicked() {
            let at = resp.interact_pointer_pos().unwrap_or(rect.center());
            crate::ui::members::open_result_menu(ui.ctx(), m, at);
        }
        let jumped = crate::ui::members::jump_pill(ui, t, rect, ("search_row_jump", m.id.0, name));
        if jumped {
            *goto = Some((m.channel_id, m.id));
        }
        ui.add_space(8.0);
        (!jumped).then_some(resp)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn links_are_read_from_the_words_and_named_by_their_embeds() {
        let text = "see <https://a.example/x>, [docs](https://b.example/y_(z)) and https://a.example/x. httpd is not one";
        assert_eq!(written_links(text), vec!["https://a.example/x", "https://b.example/y_(z)"]);
        let m: Message = serde_json::from_value(json!({ "id": "1", "channel_id": "2", "content": "https://c.example", "author": { "id": "3", "username": "a" }, "timestamp": "2026-12-01T00:00:00Z", "embeds": [{ "url": "https://c.example", "title": "C" }] })).unwrap();
        assert_eq!(links(&m), vec![("https://c.example", Some("C"))]);
    }

    #[test]
    fn the_grid_takes_pictures_and_videos_and_the_files_the_rest() {
        let file = |id: u32, name: &str, kind: &str| json!({ "id": id.to_string(), "filename": name, "url": "u", "proxy_url": "p", "content_type": kind, "size": 1 });
        let m: Message = serde_json::from_value(json!({
            "id": "1", "channel_id": "2", "content": "", "author": { "id": "3", "username": "a" }, "timestamp": "2026-12-01T00:00:00Z",
            "attachments": [file(1, "a.png", "image/png"), file(2, "b.mp4", "video/mp4"), file(3, "c.zip", "application/zip")],
        }))
        .unwrap();
        assert_eq!(tiles(&m).iter().map(|t| t.video).collect::<Vec<_>>(), vec![false, true]);
        assert_eq!(files(&m).map(|a| a.filename.as_str()).collect::<Vec<_>>(), vec!["c.zip"]);
    }
}
