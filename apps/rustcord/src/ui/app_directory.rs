//! Discord's App Directory, natively (the server menu's "App Directory"):
//! Discord's featured collections, search, an app's page, and adding it to
//! the server through the authorise window (`authorize`).

use crate::app::RustCord;
use crate::style::{bold, icon, Theme};
use discord::model::Id;
use eframe::egui::{self, pos2, vec2, Align, Align2, FontId, Frame, Key, Layout, Margin, Order, Rect, RichText, Sense, Stroke, Ui};
use reqwest::Method;
use serde_json::Value;

/// What the App Directory remembers between frames.
#[derive(Clone, Default)]
struct Dir {
    guild: Option<Id>,
    query: String,
    /// The query the results showing belong to, and when it was typed.
    sent: String,
    typed_at: f64,
    /// The app whose page is open.
    app: Option<Value>,
    /// A link named an app and Discord hasn't answered about it yet.
    fetching: bool,
}

fn state_id() -> egui::Id {
    egui::Id::new("app_directory")
}

const COLLECTIONS: &str = "ad:collections";
const APP: &str = "ad:app";
const SEARCH: &str = "ad:search";

pub(super) fn collections_path(surface: u8, locale: &str) -> String {
    format!("/application-directory-static/collections?surface={surface}&active_state=1&platform=4&locale={locale}&cache=true")
}

fn search_path(query: &str, guild: Option<Id>, locale: &str) -> String {
    let guild = guild.map(|g| format!("&guild_id={g}")).unwrap_or_default();
    format!("/application-directory-static/search?query={}{guild}&page=1&page_size=30&locale={locale}&source=0", discord::http::url_encode(query))
}

pub(super) fn directory_locale() -> String {
    discord::http::account_locale().unwrap_or_else(|| "en-US".to_string())
}

impl RustCord {
    /// Open the App Directory (`guild`: the server it was opened from).
    pub fn open_app_directory(&mut self, guild: Option<Id>) {
        self.open_app_directory_at(guild, None);
    }

    /// The App Directory, at `app`'s page when one is named.
    pub(super) fn open_app_directory_at(&mut self, guild: Option<Id>, app: Option<Id>) {
        self.api_get_once(COLLECTIONS, collections_path(1, &directory_locale()));
        if let Some(app) = app {
            self.api(APP, Method::GET, format!("/application-directory-static/applications/{app}?locale={}", directory_locale()), None);
        }
        self.ctx.data_mut(|d| d.insert_temp(state_id(), Dir { guild, fetching: app.is_some(), ..Default::default() }));
    }

    /// Draws the App Directory while it's open (called every frame).
    pub fn app_directory_ui(&mut self, ctx: &egui::Context) {
        let Some(mut dir) = ctx.data(|d| d.get_temp::<Dir>(state_id())) else { return };
        // Search a moment after typing stops, not on every key.
        let now = ctx.input(|i| i.time);
        let q = dir.query.trim().to_string();
        if q != dir.sent && now - dir.typed_at > 0.4 {
            dir.sent = q.clone();
            if !q.is_empty() {
                self.api(SEARCH, Method::GET, search_path(&q, dir.guild, &directory_locale()), None);
            }
        } else if q != dir.sent {
            ctx.request_repaint_after(std::time::Duration::from_millis(450));
        }

        if dir.fetching {
            if let Some(result) = self.api_take(APP) {
                dir.fetching = false;
                match result {
                    Ok(app) => dir.app = Some(app),
                    Err(e) => self.toast(crate::i18n::trf("Couldn't load the app: {e}", &[("e", &e)]), true),
                }
            }
        }

        let t = self.theme.clone();
        // (While an app is being added, keys and clicks are that window's.)
        let mine = self.authorize.is_none();
        let mut close = mine && ctx.input(|i| i.key_pressed(Key::Escape)) && dir.app.is_none();
        let mut back = mine && ctx.input(|i| i.key_pressed(Key::Escape)) && dir.app.is_some();
        let mut open: Option<Value> = None;
        let mut add = false;
        let screen = ctx.screen_rect();
        crate::style::backdrop(ctx, "app_directory_dim", Order::Foreground, 150);
        let size = vec2((screen.width() - 96.0).clamp(360.0, 860.0), (screen.height() - 96.0).clamp(300.0, 720.0));
        let area = egui::Area::new(state_id()).order(Order::Tooltip).anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0)).show(ctx, |ui| {
            Frame::none()
                .fill(t.surface_high)
                .rounding(12.0)
                .stroke(Stroke::new(1.0_f32, super::modal_border(&t)))
                .inner_margin(Margin::same(24.0))
                .show(ui, |ui| {
                    ui.set_width(size.x);
                    ui.set_height(size.y);
                    ui.horizontal(|ui| {
                        if dir.app.is_some() {
                            back |= super::button::icon_button(ui, &t, icon::BACK, super::button::Size::Sm, "Back").clicked();
                        }
                        ui.label(bold(crate::i18n::tr("App Directory")).size(20.0).color(t.header_primary));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            close |= super::button::icon_button(ui, &t, icon::CLOSE, super::button::Size::Sm, "Close").clicked();
                        });
                    });
                    ui.add_space(14.0);
                    if let Some(app) = &dir.app {
                        add = app_page(ui, &t, app, dir.guild.is_some(), !mine);
                        return;
                    }
                    let search = ui.add(
                        egui::TextEdit::singleline(&mut dir.query)
                            .hint_text(crate::i18n::tr("Search apps"))
                            .desired_width(f32::INFINITY)
                            .margin(vec2(10.0, 8.0))
                            .font(FontId::proportional(15.0)),
                    );
                    if search.changed() {
                        dir.typed_at = now;
                    }
                    ui.add_space(14.0);
                    crate::ui::scroll::vertical().auto_shrink([false, false]).show(ui, |ui| {
                        if dir.sent.is_empty() {
                            match self.api_result(COLLECTIONS) {
                                Some(Ok(v)) => {
                                    let mut sections: Vec<&Value> = v.as_array().into_iter().flatten().collect();
                                    sections.sort_by_key(|c| c["position"].as_i64().unwrap_or(0));
                                    for c in sections {
                                        let apps: Vec<&Value> = c["application_directory_collection_items"].as_array().into_iter().flatten().map(|i| &i["application"]).filter(|a| a["id"].is_string()).collect();
                                        if apps.is_empty() {
                                            continue;
                                        }
                                        ui.label(bold(c["title"].as_str().unwrap_or_default()).size(16.0).color(t.header_primary));
                                        ui.add_space(8.0);
                                        for a in apps {
                                            if app_row(ui, &t, a) {
                                                open = Some(a.clone());
                                            }
                                        }
                                        ui.add_space(16.0);
                                    }
                                }
                                Some(Err(e)) => {
                                    ui.label(RichText::new(crate::i18n::trf("Couldn't load the App Directory: {e}", &[("e", &e)])).color(t.danger));
                                }
                                None => {
                                    super::chat_placeholder::tiles(ui, t.text_normal, vec2(ui.available_width(), 64.0), 8.0, 5, 8.0);
                                }
                            }
                        } else {
                            match self.api_result(SEARCH) {
                                Some(Ok(v)) => {
                                    let results: Vec<&Value> = v["results"].as_array().into_iter().flatten().filter(|r| r["type"] == 1).map(|r| &r["data"]).collect();
                                    if results.is_empty() {
                                        ui.label(RichText::new(crate::i18n::tr("No apps found. Try a different search.")).color(t.text_muted));
                                    }
                                    for a in results {
                                        if app_row(ui, &t, a) {
                                            open = Some(a.clone());
                                        }
                                    }
                                }
                                Some(Err(e)) => {
                                    ui.label(RichText::new(crate::i18n::trf("Couldn't search: {e}", &[("e", &e)])).color(t.danger));
                                }
                                None => {
                                    super::chat_placeholder::tiles(ui, t.text_normal, vec2(ui.available_width(), 64.0), 8.0, 5, 8.0);
                                }
                            }
                        }
                    });
                });
        });
        close |= mine && super::pressed_outside(ctx, area.response.rect);
        if back {
            dir.app = None;
        }
        if let Some(a) = open {
            dir.app = Some(a);
        }
        if add {
            if let Some(id) = dir.app.as_ref().and_then(|a| a["id"].as_str()?.parse().ok()) {
                self.open_authorize(super::authorize::Ask::app(Id(id), dir.guild));
            }
        }
        if close {
            ctx.data_mut(|d| d.remove::<Dir>(state_id()));
        } else {
            ctx.data_mut(|d| d.insert_temp(state_id(), dir));
        }
    }
}

/// The demo's made-up App Directory.
pub(crate) fn demo_answer(method: &Method, path: &str) -> Option<Value> {
    let app = serde_json::json!({ "id": "900100200300400500", "name": "Crab Games", "description": "Party games to play with your server.", "is_verified": true });
    let path = path.split('?').next()?;
    match path.strip_prefix("/application-directory-static/")? {
        _ if *method != Method::GET => None,
        "collections" => Some(serde_json::json!([{ "title": "Popular", "position": 0, "application_directory_collection_items": [{ "application": app }] }])),
        "search" => Some(serde_json::json!({ "results": [{ "type": 1, "data": app }], "result_count": 1, "num_pages": 1 })),
        p => p.starts_with("applications/").then_some(app),
    }
}

pub(super) fn app_icon(app: &Value) -> Option<String> {
    Some(format!("https://cdn.discordapp.com/app-icons/{}/{}.png?size=64", app["id"].as_str()?, app["icon"].as_str()?))
}

/// One app in a list: icon, name and a line of its description.
pub(super) fn app_row(ui: &mut Ui, t: &Theme, app: &Value) -> bool {
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 64.0), Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(r, 8.0, t.bg_hover);
    }
    let icon_r = Rect::from_min_size(r.min + vec2(8.0, 10.0), vec2(44.0, 44.0));
    match app_icon(app) {
        Some(url) => egui::Image::new(url).rounding(10.0).paint_at(ui, icon_r),
        None => {
            ui.painter().rect_filled(icon_r, 10.0, t.accent);
        }
    }
    let x = icon_r.right() + 12.0;
    let name = app["name"].as_str().unwrap_or_default();
    ui.painter().text(pos2(x, r.top() + 20.0), Align2::LEFT_CENTER, name, crate::style::medium(15.0), t.header_primary);
    let desc: String = app["description"].as_str().unwrap_or_default().lines().next().unwrap_or_default().chars().take(110).collect();
    let clip = ui.painter().with_clip_rect(r.with_max_x(r.right() - 8.0));
    clip.text(pos2(x, r.top() + 42.0), Align2::LEFT_CENTER, desc, FontId::proportional(13.0), t.text_muted);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

/// An app's page: icon, name, description, links, "Add App". True when
/// "Add App" is clicked.
fn app_page(ui: &mut Ui, t: &Theme, app: &Value, can_add: bool, busy: bool) -> bool {
    let mut add = false;
    ui.horizontal(|ui| {
        let (r, _) = ui.allocate_exact_size(vec2(72.0, 72.0), Sense::hover());
        if let Some(url) = app_icon(app) {
            egui::Image::new(url).rounding(16.0).paint_at(ui, r);
        }
        ui.add_space(12.0);
        ui.vertical(|ui| {
            ui.label(bold(app["name"].as_str().unwrap_or_default()).size(22.0).color(t.header_primary));
            if app["is_verified"].as_bool() == Some(true) {
                ui.label(RichText::new(crate::i18n::tr("Verified app")).size(13.0).color(t.text_muted));
            }
            ui.add_space(6.0);
            if can_add {
                add = super::button::Button::primary(if busy { "Adding…" } else { "Add App" }).enabled(!busy).show(ui, t).clicked();
            }
        });
    });
    ui.add_space(16.0);
    crate::ui::scroll::vertical().auto_shrink([false, false]).show(ui, |ui| {
        ui.add(egui::Label::new(RichText::new(app["description"].as_str().unwrap_or_default()).size(14.0).color(t.text_normal)).wrap());
        ui.add_space(14.0);
        for (key, label) in [("terms_of_service_url", "Terms of Service"), ("privacy_policy_url", "Privacy Policy")] {
            if let Some(url) = app[key].as_str() {
                let r = ui.link(RichText::new(crate::i18n::tr(label)).color(t.text_link));
                if super::leaving::link_clicked(&r, url) {
                    ui.ctx().open_url(egui::OpenUrl::new_tab(url));
                }
            }
        }
    });
    add
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_directory_requests_are_written_as_web_does() {
        assert_eq!(search_path("a b&c", Some(Id(5)), "fr"), "/application-directory-static/search?query=a%20b%26c&guild_id=5&page=1&page_size=30&locale=fr&source=0");
        assert!(collections_path(1, "en-US").ends_with("&locale=en-US&cache=true"));
    }
}
