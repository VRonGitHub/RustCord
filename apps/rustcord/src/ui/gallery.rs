//! Channel media uses the search panel's single page of hits. A wheel
//! gesture at the bottom can advance one page, never a chain of requests.

use super::chat::UiAction;
use super::search::SearchSent;
use crate::app::RustCord;
use crate::i18n::{tr, trf};
use crate::style::{icon, icon_font};
use discord::http::{SearchQuery, SEARCH_PAGE};
use discord::model::{Attachment, Id, Message};
use eframe::egui::{self, vec2, Align2, Color32, Sense, Ui};

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Tab { Images, Videos, Files, Links }

impl Tab {
    fn has(self) -> &'static str {
        match self { Self::Images => "image", Self::Videos => "video", Self::Files => "file", Self::Links => "link" }
    }

    fn matches(self, a: &Attachment) -> bool {
        match self {
            Self::Images => a.is_image(),
            Self::Videos => crate::video_player::is_video(&a.filename, a.content_type.as_deref()),
            Self::Files => true,
            Self::Links => false,
        }
    }

    fn query(self, guild: Option<Id>, channel: Id, offset: u32) -> SearchQuery {
        SearchQuery {
            has: vec![self.has().into()],
            // A DM search is already scoped by its endpoint.
            channel_id: guild.map(|_| channel).into_iter().collect(),
            offset,
            ..Default::default()
        }
    }
}

impl RustCord {
    pub(super) fn open_gallery(&mut self, channel: Id, tab: Tab, offset: u32) {
        let Some(c) = self.store.channels.get(&channel) else { return };
        let guild = c.guild_id;
        let filters = tab.query(guild, channel, offset);
        let query = format!("has:{}", tab.has());
        self.search_filters = None;
        self.send_search(SearchSent { guild, channel, dms: false, filters, total: None, gallery: Some(tab) }, query);
    }

    pub(super) fn close_gallery(&mut self) {
        self.stop_search_players();
        self.search = None;
        self.search_sent = None;
    }

    pub(super) fn gallery_panel(&mut self, ui: &mut Ui, sent: SearchSent, tab: Tab) {
        use Tab::*;
        let ch = sent.channel;
        if self.current_channel != Some(ch) {
            self.close_gallery();
            return;
        }
        let t = &self.theme;
        let mut switch = None;
        let mut close = false;
        let mut jump = None;
        let mut actions = Vec::new();
        let offset = sent.filters.offset;
        let key = egui::Id::new(("gallery", ch, tab, offset));
        let mut detail = ui.data(|d| d.get_temp::<Id>(key.with("detail")));
        let result = self.search.as_ref().and_then(|(_, result)| result.as_ref());
        let mut next = false;
        let mut previous = false;
        egui::Frame::none().inner_margin(12.0).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                for (kind, label) in [(Images, "Images"), (Videos, "Videos"), (Files, "Files"), (Links, "Links")] {
                    if ui.selectable_label(tab == kind, tr(label)).clicked() && tab != kind {
                        switch = Some(kind);
                    }
                }
                close = ui.button(egui::RichText::new(icon::CLOSE).font(icon_font(15.0))).on_hover_text(tr("Close")).clicked();
            });
            ui.separator();
            let (total, hits) = match result {
                None => { ui.spinner(); return; }
                Some(Err(err)) => { ui.colored_label(t.danger, err); return; }
                Some(Ok(page)) => page,
            };
            if let Some(m) = detail.and_then(|id| hits.iter().find(|m| m.id == id)) {
                ui.horizontal(|ui| {
                    if ui.button(tr("Back")).clicked() { detail = None; }
                    if ui.link(tr("Jump")).clicked() { jump = Some(m.id); }
                });
                super::scroll::vertical().id_salt(key.with("one")).show(ui, |ui| {
                    self.message_card(ui, m, &mut actions);
                });
                return;
            }
            let more = u64::from(offset + SEARCH_PAGE) < (*total).min(10_000);
            ui.horizontal_wrapped(|ui| {
                previous = ui.add_enabled(offset > 0, egui::Button::new(tr("Previous"))).clicked();
                ui.label(trf("Page {page}", &[("page", &(offset / SEARCH_PAGE + 1))]));
                next = ui.add_enabled(more, egui::Button::new(tr("Next"))).clicked();
                ui.weak(trf("{total} Results", &[("total", total)]));
            });
            if hits.is_empty() {
                ui.weak(tr("No results. Try a different search."));
                return;
            }
            let page = super::scroll::vertical().id_salt(key).auto_shrink([false, false]).show(ui, |ui| {
                let width = ((ui.available_width() - 16.0) / 2.0).max(64.0);
                egui::Grid::new(key.with("tiles")).num_columns(2).spacing(vec2(8.0, 12.0)).show(ui, |ui| {
                    let mut count = 0;
                    for m in hits.iter().filter(|m| m.channel_id == ch) {
                        let mut tile = |ui: &mut Ui, a: Option<&Attachment>| {
                            ui.vertical(|ui| {
                                ui.set_width(width);
                                let (r, response) = ui.allocate_exact_size(vec2(width, 114.0), Sense::click());
                                if ui.is_rect_visible(r) {
                                    ui.painter().rect_filled(r, 8.0, t.bg_secondary);
                                    let click = response.on_hover_cursor(egui::CursorIcon::PointingHand).clicked();
                                    let mask = self.sensitive_mask(m);
                                    let embed = m.embeds.iter().enumerate().find(|(_, e)| match tab {
                                        Images => e.image.is_some() || e.kind.as_deref() == Some("image"),
                                        Videos => e.video.is_some(),
                                        _ => false,
                                    }).filter(|_| a.is_none());
                                    let blocked = embed.is_some_and(|(i, e)| self.embed_cover(m, i, e, mask).hides() || super::embeds::spoilered(m, e))
                                        || a.is_some_and(|a| self.attachment_cover(a, mask).hides()
                                        || (a.filename.starts_with("SPOILER_") && !self.spoiler_shown((a.id, 0))));
                                    if let Some(a) = a.filter(|a| !blocked && (a.is_image() || Videos.matches(a))) {
                                        let video = Videos.matches(a);
                                        let thumb = if video {
                                            let base = if a.proxy_url.is_empty() { &a.url } else { &a.proxy_url };
                                            format!("{base}{}format=webp&width=320", if base.contains('?') { '&' } else { '?' })
                                        } else {
                                            super::chat::picture_url(a, 320.0, 240.0)
                                        };
                                        super::paint_cover(ui, r, &super::chat_anim(ui, r, &thumb), 8.0.into());
                                        if video {
                                            ui.painter().circle_filled(r.center(), 21.0, Color32::from_black_alpha(155));
                                            super::embeds::play_triangle(ui.painter(), r.center(), 20.0, Color32::WHITE);
                                        }
                                        if click {
                                            if video {
                                                actions.push(UiAction::VideoToggle(a.url.clone()));
                                                actions.push(UiAction::VideoFullscreen);
                                            } else {
                                                actions.push(UiAction::View(super::chat::attachment_view(a)));
                                            }
                                        }
                                    } else if let Some(pic) = embed.filter(|_| !blocked).and_then(|(_, e)| e.image.as_ref().or(e.thumbnail.as_ref())) {
                                        let thumb = super::embeds::media_sized(ui, pic, 320.0, 240.0);
                                        super::paint_cover(ui, r, &super::chat_anim(ui, r, &thumb), 8.0.into());
                                        if click && tab == Images {
                                            actions.push(UiAction::View(crate::features::MediaView {
                                                image: super::embeds::media_sized(ui, pic, 1600.0, 1000.0), link: pic.url.clone(),
                                                video: None, size: None, file: None,
                                            }));
                                        } else if click { detail = Some(m.id); }
                                    } else {
                                        let caption = if blocked || (a.is_none() && m.content.contains("||")) { tr("Spoiler") } else {
                                            a.map_or_else(|| m.embeds.iter().find_map(|e| e.title.as_deref()).unwrap_or(&m.content), |a| a.filename.as_str())
                                        };
                                        let mut text = egui::text::LayoutJob::simple(caption.to_owned(), egui::FontId::proportional(14.0), t.text_normal, width - 18.0);
                                        text.wrap.max_rows = 4;
                                        let galley = ui.fonts(|f| f.layout_job(text));
                                        ui.painter().galley(r.min + vec2(9.0, 12.0), galley, t.text_normal);
                                        if click { detail = Some(m.id); }
                                    }
                                }
                                ui.horizontal(|ui| {
                                    if ui.link(tr("Jump")).clicked() { jump = Some(m.id); }
                                    ui.add(egui::Label::new(egui::RichText::new(m.display_name()).small().color(t.text_muted)).truncate());
                                });
                            });
                            count += 1;
                            if count % 2 == 0 { ui.end_row(); }
                        };
                        let mut files = m.attachments.iter().filter(|a| tab.matches(a)).peekable();
                        if files.peek().is_none() { tile(ui, None); }
                        for a in files { tile(ui, Some(a)); }
                    }
                });
            });
            // Raw wheel input, not smooth momentum or a layout change.
            let bottom = page.state.offset.y + page.inner_rect.height() >= page.content_size.y - 1.0;
            let wheel = ui.input(|i| i.raw_scroll_delta.y);
            let wheel_id = egui::Id::new("gallery_wheel");
            let now = ui.input(|i| i.time);
            let last = ui.data(|d| d.get_temp::<f64>(wheel_id)).unwrap_or(-1.0);
            if wheel != 0.0 {
                ui.data_mut(|d| d.insert_temp(wheel_id, now));
                next |= more && bottom && wheel < 0.0 && now - last > 0.2 && ui.rect_contains_pointer(page.inner_rect);
            }
        });
        if close || previous || next || switch.is_some() { detail = None; }
        ui.data_mut(|d| if let Some(id) = detail { d.insert_temp(key.with("detail"), id) } else { d.remove::<Id>(key.with("detail")); });
        for action in actions { self.apply_action(action); }
        if close { self.close_gallery(); }
        else if let Some(tab) = switch { self.open_gallery(ch, tab, 0); }
        else if previous { self.open_gallery(ch, tab, offset.saturating_sub(SEARCH_PAGE)); }
        else if next { self.open_gallery(ch, tab, offset + SEARCH_PAGE); }
        if let Some(id) = jump { self.jump_to(ch, id); }
    }
}

#[test]
fn gallery_search_is_scoped_to_one_conversation() {
    let q = Tab::Images.query(Some(Id(2)), Id(7), SEARCH_PAGE);
    assert_eq!(q.channel_id, [Id(7)]);
    assert_eq!(q.has, ["image"]);
    assert_eq!(q.offset, 25);
    assert!(Tab::Links.query(None, Id(7), 0).channel_id.is_empty());
}
