//! The App Launcher (the button beside the message box), as Discord web lays it
//! out: search, recent apps, this server's apps, suggested apps, and an app's
//! own page with its commands. It reads the same command indexes as "/".

use super::{command_entries_of, option_defs, search_commands, CommandEntry, SearchTerms};
use crate::app::RustCord;
use crate::style::{bold, icon, Theme};
use crate::ui::app_directory::{app_icon, app_row, collections_path, directory_locale};
use crate::ui::button::{Button, Size};
use eframe::egui::{self, pos2, vec2, Align, Align2, FontId, Key, Layout, Order, Rect, RichText, Sense, Stroke, Ui};
use discord::model::Id;
use serde_json::Value;
use std::time::{Duration, Instant};

/// How long typing pauses before the App Directory is searched.
const PAUSE: Duration = Duration::from_millis(300);
const COLLECTIONS: &str = "launcher:collections";
// Discord's surface for the launcher's suggestions beside the message box.
const SURFACE_IN_TEXT: u8 = 2;
/// An entry-point command that opens an Activity (rather than asking the app).
const LAUNCHES_ACTIVITY: u64 = 2;

#[derive(Clone, Default)]
pub struct Launcher {
    channel: Id,
    query: String,
    /// The app whose page is open.
    app: Option<Value>,
    /// "View More" of this server's apps.
    all_apps: bool,
    alphabetical: bool,
    focused: bool,
    /// The command lists read, until one of them changes.
    index: std::rc::Rc<Index>,
    /// When the search was last typed in, and the one the directory was asked for.
    typed: Option<Instant>,
    asked: String,
}

/// Everything that can be run here, from the command lists in `of`.
#[derive(Default)]
struct Index {
    of: Vec<Option<(usize, usize)>>,
    entries: Vec<CommandEntry>,
    terms: Vec<SearchTerms>,
    apps: Vec<Value>,
    /// This server's own apps.
    here: Vec<Value>,
}

impl Index {
    /// Which answers these are: each list's place in memory and length.
    fn names(lists: &[Option<&Value>]) -> Vec<Option<(usize, usize)>> {
        lists.iter().map(|v| v.map(|v| v["application_commands"].as_array().map_or((0, 0), |a| (a.as_ptr() as usize, a.len())))).collect()
    }

    /// `server`: the first list is the server's own.
    fn read(lists: &[Option<&Value>], server: bool) -> Index {
        let (mut entries, mut apps) = (Vec::<CommandEntry>::new(), Vec::<Value>::new());
        let mut known = std::collections::HashSet::new();
        for index in lists.iter().copied().flatten() {
            entries.extend(command_entries_of(index, &[1, 4]).into_iter().filter(|e| known.insert((e.cmd["id"].to_string(), e.path.clone()))));
            for a in apps_with_commands(index) {
                if !apps.iter().any(|o| o["id"] == a["id"]) {
                    apps.push(a);
                }
            }
        }
        let here = lists.first().copied().flatten().filter(|_| server).map(apps_with_commands).unwrap_or_default();
        Index { of: Self::names(lists), terms: entries.iter().map(SearchTerms::new).collect(), entries, apps, here }
    }
}

/// The launcher's search of the App Directory, with web's own options: apps
/// you can add for yourself that have commands.
fn directory_search(query: &str, guild: Option<Id>, locale: &str) -> String {
    let guild = guild.map(|g| format!("&guild_id={g}")).unwrap_or_default();
    format!(
        "/application-directory-static/search?query={}{guild}&page=1&locale={locale}&integration_type=1&min_user_install_command_count=1&exclude_apps_with_custom_install_url=true&exclude_non_embedded_apps=false&exclude_embedded_apps_without_primary_entry_point_app_command=true&source=1",
        discord::http::url_encode(query)
    )
}

fn search_tag(query: &str) -> String {
    format!("launcher:search:{query}")
}

/// What a click in the launcher asks for.
enum Pick {
    App(Value),
    Command(usize),
    /// A command with nothing to fill in, sent straight away.
    Send(usize),
    /// Its entry point opens an Activity.
    Activity(usize),
    Add(Id),
    Back,
    AllApps,
    Sort(bool),
}

/// The apps in a command index that have something to run, without repeats.
fn apps_with_commands(index: &Value) -> Vec<Value> {
    let has = |id: &Value| index["application_commands"].as_array().into_iter().flatten().any(|c| c["application_id"] == *id && matches!(c["type"].as_u64().unwrap_or(1), 1 | 4));
    index["applications"].as_array().into_iter().flatten().filter(|a| has(&a["id"])).cloned().collect()
}

/// The apps of the commands you use, most used first ("Recents", 8 at most).
fn recent_apps(entries: &[CommandEntry], terms: &[SearchTerms], frequent: &[String], apps: &[Value]) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::new();
    for key in frequent {
        let Some(i) = terms.iter().position(|t| t.key.as_ref() == Some(key)) else { continue };
        let id = &entries[i].cmd["application_id"];
        if let Some(app) = apps.iter().find(|a| a["id"] == *id) {
            if !out.contains(app) && out.len() < 8 {
                out.push(app.clone());
            }
        }
    }
    out
}

/// An app's commands as its page lists them: by Discord's popularity rank
/// (unranked last) or by name.
fn app_commands(entries: &[CommandEntry], app: &Value, alphabetical: bool) -> Vec<usize> {
    let mut out: Vec<usize> = (0..entries.len()).filter(|&i| entries[i].cmd["application_id"] == app["id"]).collect();
    out.sort_by_cached_key(|&i| {
        let rank = if alphabetical { None } else { entries[i].cmd["global_popularity_rank"].as_u64() };
        (rank.unwrap_or(u64::MAX), entries[i].label())
    });
    out
}

fn heading(ui: &mut Ui, t: &Theme, text: &str) {
    ui.add_space(12.0);
    ui.label(bold(crate::i18n::tr(text)).size(14.0).color(t.header_primary));
    ui.add_space(6.0);
}

fn note(ui: &mut Ui, color: egui::Color32, text: String) {
    ui.add_space(12.0);
    ui.label(RichText::new(text).size(14.0).color(color));
}

/// One command: its name and description, with "Launch" for an entry point,
/// "Send" when there is nothing to fill in, or a chevron.
fn command_row(ui: &mut Ui, t: &Theme, i: usize, e: &CommandEntry, app_name: bool) -> Option<Pick> {
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 52.0), Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(r, 8.0, t.bg_hover);
    }
    let entry_point = e.cmd["type"].as_u64() == Some(4);
    let label = if entry_point { e.label()[1..].to_string() } else { e.label() };
    let clip = ui.painter().with_clip_rect(r.with_max_x(r.right() - 96.0));
    clip.text(pos2(r.left() + 8.0, r.top() + 17.0), Align2::LEFT_CENTER, label, crate::style::medium(14.0), t.header_primary);
    let under = if app_name { format!("{} · {}", e.app, e.description) } else { e.description.clone() };
    clip.text(pos2(r.left() + 8.0, r.top() + 36.0), Align2::LEFT_CENTER, under, FontId::proportional(12.0), t.text_muted);
    let button = Rect::from_min_max(pos2(r.right() - 90.0, r.top() + 10.0), pos2(r.right() - 8.0, r.bottom() - 10.0));
    let mut side = ui.new_child(egui::UiBuilder::new().max_rect(button).layout(Layout::right_to_left(Align::Center)));
    if entry_point && e.cmd["handler"].as_u64() == Some(LAUNCHES_ACTIVITY) {
        return Button::secondary("Launch").size(Size::Sm).show(&mut side, t).clicked().then_some(Pick::Activity(i));
    }
    if option_defs(&e.cmd, &e.path).is_empty() {
        let text = if entry_point { "Launch" } else { "Send" };
        if Button::secondary(text).size(Size::Sm).show(&mut side, t).clicked() {
            return Some(Pick::Send(i));
        }
    } else {
        ui.painter().text(pos2(r.right() - 20.0, r.center().y), Align2::CENTER_CENTER, "›", FontId::proportional(22.0), t.interactive_normal);
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked().then_some(Pick::Command(i))
}

impl RustCord {
    /// The message box's Apps button: opens the launcher, or closes it.
    pub(crate) fn toggle_app_launcher(&mut self, channel: Id) {
        if self.compose.launcher.take().is_some() {
            return;
        }
        // (A list that failed to load is asked for again on the next opening.)
        if matches!(self.api_results.get(COLLECTIONS), Some(Err(_))) {
            self.api_results.remove(COLLECTIONS);
        }
        self.api_get_once(COLLECTIONS, collections_path(SURFACE_IN_TEXT, &directory_locale()));
        if self.compose.frecency.is_none() {
            self.want_frecency();
        }
        self.compose.launcher = Some(Launcher { channel, ..Default::default() });
    }

    pub(super) fn launcher_ui(&mut self, ctx: &egui::Context) {
        let Some(mut l) = self.compose.launcher.take() else { return };
        // (Another channel closes it, as in Discord.)
        let Some((ch, composer)) = self.compose.composer_rect.filter(|(ch, _)| *ch == l.channel) else { return };
        if Some(ch) != self.viewport_channel() && Some(ch) != self.split_thread() {
            return;
        }
        let guild = self.store.channels.get(&ch).and_then(|c| c.guild_id);
        let bot_dm = self.store.channels.get(&ch).is_some_and(super::super::context_apps::is_bot_dm);
        let tags = super::super::context_apps::index_tags(guild, ch, bot_dm);
        for (tag, path) in &tags {
            self.api_get_once(tag, path.clone());
        }
        let frequent = self.frequent_commands(guild);
        // (Once typing pauses, the App Directory is searched as well.)
        if let Some(at) = l.typed {
            let left = PAUSE.saturating_sub(at.elapsed());
            if left.is_zero() {
                l.typed = None;
                let query = l.query.trim().trim_start_matches('/').to_string();
                if !query.is_empty() && query != l.asked {
                    self.api_results.remove(&search_tag(&l.asked));
                    self.api_get_once(&search_tag(&query), directory_search(&query, guild, &directory_locale()));
                    l.asked = query;
                }
            } else {
                ctx.request_repaint_after(left);
            }
        }
        let results: Vec<_> = tags.iter().map(|(tag, _)| self.api_result(tag)).collect();
        let loading = results.iter().any(Option::is_none);
        let error = results.iter().find_map(|r| r.and_then(|v| v.as_ref().err())).cloned();
        // The server's own index comes first in `tags`.
        let lists: Vec<Option<&Value>> = results.into_iter().map(|r| r.and_then(|r| r.as_ref().ok())).collect();
        if l.index.of != Index::names(&lists) {
            l.index = std::rc::Rc::new(Index::read(&lists, guild.is_some()));
        }
        let index = l.index.clone();
        let Index { entries, terms, apps, here, .. } = &*index;
        let collections = self.api_result(COLLECTIONS);
        let directory = self.api_result(&search_tag(&l.asked)).filter(|_| !l.asked.is_empty());
        let searching = l.typed.is_some() || self.api_busy(&search_tag(&l.asked));

        let t = self.theme.clone();
        let screen = ctx.screen_rect();
        let bottom = composer.top() - 8.0;
        let height = (bottom - screen.top() - 16.0).clamp(200.0, 680.0);
        let width = 500.0_f32.min(screen.width() - 32.0);
        let rect = Rect::from_min_max(pos2(composer.right() - 9.0 - width, bottom - height), pos2(composer.right() - 9.0, bottom));
        let mine = self.authorize.is_none();
        let mut pick: Option<Pick> = None;
        egui::Area::new(egui::Id::new("app_launcher_panel")).order(Order::Foreground).fixed_pos(rect.min).show(ctx, |ui| {
            ui.expand_to_include_rect(rect);
            ui.painter().add(egui::epaint::Shadow { offset: vec2(0.0, 12.0), blur: 24.0, spread: 0.0, color: egui::Color32::from_black_alpha(61) }.as_shape(rect, 8.0));
            ui.painter().rect_filled(rect, 8.0, t.surface_high);
            ui.painter().rect_stroke(rect, 8.0, Stroke::new(1.0_f32, super::super::modal_border(&t)));
            let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink(16.0)).layout(Layout::top_down(Align::Min)));
            ui.set_clip_rect(rect);
            if let Some(app) = l.app.clone() {
                ui.horizontal(|ui| {
                    if crate::ui::button::icon_button(ui, &t, icon::BACK, Size::Sm, "Back").clicked() {
                        pick = Some(Pick::Back);
                    }
                    ui.label(bold(app["name"].as_str().unwrap_or_default()).size(18.0).color(t.header_primary));
                });
                crate::ui::scroll::vertical().auto_shrink([false, false]).show(&mut ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    ui.add_space(8.0);
                    if let Some(url) = app_icon(&app) {
                        ui.add(egui::Image::new(url).rounding(16.0).fit_to_exact_size(vec2(72.0, 72.0)));
                        ui.add_space(8.0);
                    }
                    ui.add(egui::Label::new(RichText::new(app["description"].as_str().unwrap_or_default()).size(14.0).color(t.text_normal)).wrap());
                    let commands = app_commands(entries, &app, l.alphabetical);
                    // Not installed here or by you: it can be added.
                    if !apps.iter().any(|a| a["id"] == app["id"]) {
                        ui.add_space(12.0);
                        if let Some(id) = app["id"].as_str().and_then(|i| i.parse().ok()) {
                            if Button::primary("Add App").show(ui, &t).clicked() {
                                pick = Some(Pick::Add(Id(id)));
                            }
                        }
                        return;
                    }
                    let used: Vec<usize> = frequent.iter().filter_map(|k| commands.iter().copied().find(|&i| terms[i].key.as_ref() == Some(k))).take(5).collect();
                    if !used.is_empty() {
                        heading(ui, &t, "Recents");
                        for i in used {
                            pick = command_row(ui, &t, i, &entries[i], false).or(pick.take());
                        }
                    }
                    heading(ui, &t, "Use this app");
                    if commands.len() > 1 && commands.iter().any(|&i| entries[i].cmd["global_popularity_rank"].is_u64()) {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(crate::i18n::tr("Sort By")).size(12.0).color(t.text_muted));
                            ui.add_space(8.0);
                            for (text, alphabetical) in [("Popular", false), ("Alphabetical", true)] {
                                if ui.selectable_label(l.alphabetical == alphabetical, crate::i18n::tr(text)).clicked() {
                                    pick = Some(Pick::Sort(alphabetical));
                                }
                            }
                        });
                    }
                    for i in commands {
                        ui.push_id("all", |ui| pick = command_row(ui, &t, i, &entries[i], false).or(pick.take()));
                    }
                });
                return;
            }
            let search = ui.add(
                egui::TextEdit::singleline(&mut l.query)
                    .hint_text(crate::i18n::tr("Search Apps & Commands"))
                    .desired_width(f32::INFINITY)
                    .margin(vec2(10.0, 8.0))
                    .font(FontId::proportional(15.0)),
            );
            if search.changed() {
                l.typed = Some(Instant::now());
            }
            if !std::mem::replace(&mut l.focused, true) {
                search.request_focus();
            }
            let query = l.query.trim().to_lowercase();
            crate::ui::scroll::vertical().auto_shrink([false, false]).show(&mut ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                if let Some(e) = &error {
                    note(ui, t.danger, crate::i18n::trf("Couldn't load commands: {error}", &[("error", e)]));
                } else if loading {
                    note(ui, t.text_muted, crate::i18n::tr("Loading commands…").to_string());
                }
                let suggested: Vec<&Value> = match collections {
                    Some(Ok(v)) => v.as_array().into_iter().flatten().collect(),
                    _ => Vec::new(),
                };
                if !query.is_empty() {
                    let commands = search_commands(entries, terms, &query, &frequent);
                    let listed = suggested.iter().flat_map(|c| c["application_directory_collection_items"].as_array().into_iter().flatten()).map(|i| &i["application"]);
                    let mut found: Vec<&Value> = Vec::new();
                    for a in apps.iter().chain(listed) {
                        if a["name"].as_str().is_some_and(|n| n.to_lowercase().contains(&query)) && !found.iter().any(|f| f["id"] == a["id"]) {
                            found.push(a);
                        }
                    }
                    // What the directory found, after what is here already.
                    let more = directory.and_then(|r| r.as_ref().ok()).and_then(|v| v["results"].as_array());
                    for a in more.into_iter().flatten().filter(|r| r["type"] == 1).map(|r| &r["data"]) {
                        if a["id"].is_string() && !found.iter().any(|f| f["id"] == a["id"]) {
                            found.push(a);
                        }
                    }
                    if !found.is_empty() {
                        heading(ui, &t, "Apps");
                        for a in &found {
                            if app_row(ui, &t, a) {
                                pick = Some(Pick::App((*a).clone()));
                            }
                        }
                    }
                    if !commands.is_empty() {
                        heading(ui, &t, "Commands");
                        for &i in &commands {
                            pick = command_row(ui, &t, i, &entries[i], true).or(pick.take());
                        }
                    }
                    if let Some(Err(e)) = directory {
                        note(ui, t.danger, crate::i18n::trf("Couldn't load the App Directory: {e}", &[("e", e)]));
                    } else if searching {
                        note(ui, t.text_muted, crate::i18n::tr("Searching…").to_string());
                    } else if found.is_empty() && commands.is_empty() && !loading {
                        note(ui, t.text_muted, crate::i18n::tr("No apps or commands match your search").to_string());
                    }
                    return;
                }
                let recents = recent_apps(entries, terms, &frequent, apps);
                if !recents.is_empty() {
                    heading(ui, &t, "Recents");
                    for a in &recents {
                        ui.push_id("recent", |ui| {
                            if app_row(ui, &t, a) {
                                pick = Some(Pick::App(a.clone()));
                            }
                        });
                    }
                }
                if !here.is_empty() {
                    heading(ui, &t, "Apps in this Server");
                    for a in here.iter().take(if l.all_apps { usize::MAX } else { 4 }) {
                        ui.push_id("here", |ui| {
                            if app_row(ui, &t, a) {
                                pick = Some(Pick::App(a.clone()));
                            }
                        });
                    }
                    if here.len() > 4 && !l.all_apps && ui.link(crate::i18n::tr("View More")).clicked() {
                        pick = Some(Pick::AllApps);
                    }
                }
                if let Some(Err(e)) = collections {
                    note(ui, t.danger, crate::i18n::trf("Couldn't load the App Directory: {e}", &[("e", e)]));
                }
                let mut sections = suggested.clone();
                sections.sort_by_key(|c| c["position"].as_i64().unwrap_or(0));
                for c in sections {
                    let listed: Vec<&Value> = c["application_directory_collection_items"].as_array().into_iter().flatten().map(|i| &i["application"]).filter(|a| a["id"].is_string()).collect();
                    if listed.is_empty() {
                        continue;
                    }
                    ui.add_space(12.0);
                    ui.label(bold(c["title"].as_str().unwrap_or_default()).size(14.0).color(t.header_primary));
                    for a in listed {
                        ui.push_id(&c["title"], |ui| {
                            if app_row(ui, &t, a) {
                                pick = Some(Pick::App(a.clone()));
                            }
                        });
                    }
                }
            });
        });

        let escape = mine && ctx.input(|i| i.key_pressed(Key::Escape));
        // (A press on the Apps button itself is its own toggle.)
        let button = Rect::from_min_max(pos2(composer.right() - 56.0, composer.top()), composer.right_bottom());
        let on_button = ctx.input(|i| i.pointer.interact_pos()).is_some_and(|p| button.contains(p));
        if (escape && l.app.is_none()) || (mine && !on_button && super::super::pressed_outside(ctx, rect)) {
            return;
        }
        // Back on the first page, the search field takes the keys again.
        if escape || matches!(pick, Some(Pick::Back)) {
            l.app = None;
            l.focused = false;
        }
        match pick {
            Some(Pick::App(a)) => l.app = Some(a),
            Some(Pick::AllApps) => l.all_apps = true,
            Some(Pick::Sort(a)) => l.alphabetical = a,
            Some(Pick::Add(id)) => self.open_authorize(super::super::authorize::Ask::app(id, guild)),
            Some(Pick::Command(i)) => {
                let e = &entries[i];
                self.drafts.insert(ch, String::new());
                self.put_command(ch, e.cmd.clone(), e.app.clone(), e.path.clone(), e.app_icon.clone());
                return;
            }
            Some(Pick::Send(i)) => {
                let e = &entries[i];
                let draft = e.draft(ch);
                match self.run_command(&draft, &[]) {
                    Ok(()) => self.track_command(&draft.cmd, &draft.path, ch),
                    Err(e) => self.toast(e, true),
                }
                return;
            }
            Some(Pick::Activity(i)) => {
                let e = &entries[i];
                if let Some(app) = e.cmd["application_id"].as_str().and_then(|a| a.parse().ok()) {
                    let draft = e.draft(ch);
                    self.start_activity(Id(app), ch, crate::ui::activity::How::Launch(Box::new(draft)));
                }
                return;
            }
            Some(Pick::Back) | None => {}
        }
        self.compose.launcher = Some(l);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn index() -> Value {
        json!({
            "applications": [{ "id": "1", "name": "Bot" }, { "id": "2", "name": "Game" }, { "id": "3", "name": "Menu only" }],
            "application_commands": [
                { "id": "10", "application_id": "1", "type": 1, "name": "zeta", "global_popularity_rank": 1 },
                { "id": "11", "application_id": "1", "type": 1, "name": "alpha" },
                { "id": "20", "application_id": "2", "type": 4, "name": "launch", "handler": 2 },
                { "id": "30", "application_id": "3", "type": 3, "name": "Quote" },
            ],
        })
    }

    #[test]
    fn the_launcher_lists_apps_with_commands_and_their_entry_points() {
        let names: Vec<_> = apps_with_commands(&index()).iter().map(|a| a["name"].clone()).collect();
        assert_eq!(names, [json!("Bot"), json!("Game")]);
        assert_eq!(command_entries_of(&index(), &[1, 4]).len(), 3);
        assert_eq!(command_entries_of(&index(), &[1]).len(), 2);
    }

    #[test]
    fn the_index_is_read_once_until_a_list_changes() {
        let (server, own) = (index(), index());
        let lists = [Some(&server), Some(&own), None];
        let read = Index::read(&lists, true);
        // (The same commands in both lists count once.)
        assert_eq!((read.entries.len(), read.terms.len(), read.apps.len(), read.here.len()), (3, 3, 2, 2));
        assert!(read.of == Index::names(&lists) && read.of != Index::names(&[Some(&server), Some(&own), Some(&index())]));
        assert!(Index::read(&lists, false).here.is_empty());
    }

    #[test]
    fn the_directory_is_searched_as_web_does() {
        assert_eq!(
            directory_search("a b", Some(Id(5)), "en-US"),
            "/application-directory-static/search?query=a%20b&guild_id=5&page=1&locale=en-US&integration_type=1&min_user_install_command_count=1&exclude_apps_with_custom_install_url=true&exclude_non_embedded_apps=false&exclude_embedded_apps_without_primary_entry_point_app_command=true&source=1"
        );
    }

    #[test]
    fn an_apps_commands_sort_by_popularity_or_name() {
        let entries = command_entries_of(&index(), &[1, 4]);
        let names = |alphabetical| app_commands(&entries, &json!({ "id": "1" }), alphabetical).iter().map(|&i| entries[i].label()).collect::<Vec<_>>();
        assert_eq!(names(false), ["/zeta", "/alpha"]);
        assert_eq!(names(true), ["/alpha", "/zeta"]);
    }

    #[test]
    fn recent_apps_follow_the_commands_you_use() {
        let entries = command_entries_of(&index(), &[1, 4]);
        let terms: Vec<_> = entries.iter().map(SearchTerms::new).collect();
        let used: Vec<String> = [2, 0, 1].iter().filter_map(|&i| terms[i].key.clone()).collect();
        let apps = apps_with_commands(&index());
        let names: Vec<_> = recent_apps(&entries, &terms, &used, &apps).iter().map(|a| a["name"].clone()).collect();
        assert_eq!(names, [json!("Game"), json!("Bot")]);
    }
}
