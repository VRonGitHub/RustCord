//! Your profile's Board, edited where it's shown: the games you like, play
//! and want to play, with what you say about them. Kept here until Save
//! Changes, which sends the whole Board (`PUT /users/@me/widgets`), so what
//! RustCord can't show itself goes back as it came.

use super::button::{icon_button, text_button, Button, Look, Size};
use super::profile::board_title;
use super::{a11y, game_mentions};
use crate::app::RustCord;
use crate::i18n::{tr, trf};
use crate::style::{icon, icon_font, medium, overlay, Theme};
use discord::model::{Id, ProfileGame, ProfileWidget, ProfileWidgetData, UserProfile};
use eframe::egui::{self, pos2, vec2, Align, Align2, Color32, CursorIcon, FontId, Frame, Layout, Margin, Rect, RichText, Sense, Stroke, TextEdit, Ui, WidgetType};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use std::time::{Duration, Instant};

const SAVE: &str = "board:save";
const SUGGESTED: &str = "board:suggested";
/// Widgets on a Board, tags on a game and characters in a comment, at most.
const MOST_WIDGETS: usize = 10;
const MOST_TAGS: usize = 20;
const COMMENT: usize = 200;

/// The widgets made of games, in the order Discord offers them, and how many
/// games each takes.
const KINDS: [(&str, usize); 4] = [("favorite_games", 1), ("played_games", 20), ("current_games", 5), ("want_to_play_games", 20)];

struct TagGroup {
    title: &'static str,
    /// Only one of them at a time.
    single: bool,
    tags: &'static [(&'static str, &'static str)],
}

const TAGS: [TagGroup; 3] = [
    TagGroup { title: "Skill level", single: true, tags: &[("casual", "Casual"), ("intermediate", "Intermediate"), ("expert", "Expert"), ("better_than_you", "Better than you")] },
    TagGroup {
        title: "Rating",
        single: false,
        tags: &[("obsessed", "Obsessed"), ("love_it", "Love it"), ("kind_of_love_it", "Kind of love it"), ("kind_of_hate_it", "Kind of hate it"), ("rage_quitting", "Rage quitting")],
    },
    TagGroup {
        title: "Looking for",
        single: false,
        tags: &[("looking_for_group", "Looking for group"), ("open_to_play", "Open to play"), ("looking_for_tips", "Looking for tips"), ("open_to_teach", "Open to teach"), ("looking_to_discuss", "Looking to discuss")],
    },
];

/// A tag in the app's language; none for one Discord doesn't show either.
pub(super) fn tag_name(tag: &str) -> Option<&'static str> {
    TAGS.iter().flat_map(|g| g.tags).find(|(id, _)| *id == tag).map(|(_, name)| tr(name))
}

fn most_games(kind: &str) -> Option<usize> {
    KINDS.iter().find(|(k, _)| *k == kind).map(|(_, n)| *n)
}

fn takes_tags(kind: &str) -> bool {
    matches!(kind, "favorite_games" | "current_games")
}

#[derive(Default)]
pub(crate) struct BoardEditor {
    /// The Board as Discord has it, which Reset goes back to.
    was: Vec<ProfileWidget>,
    now: Vec<ProfileWidget>,
    /// The kind of widget a game is being looked for, and the words typed.
    adding: Option<String>,
    query: String,
    /// The game whose tags are being chosen, and its widget's kind.
    tagging: Option<(String, Id)>,
    /// How asking for the Board went, since your profile was opened.
    copy: Option<Result<(), String>>,
}

/// Something pressed on the Board.
enum Act {
    AddWidget(&'static str),
    RemoveWidget(usize),
    MoveWidget(usize, usize),
    Add(usize, Id),
    Remove(usize, usize),
    Move(usize, usize, usize),
    Tag(usize, usize, &'static str),
    /// Open or close the search of this widget, the tags of this game.
    Search(String),
    Tags(String, Id),
}

/// A game widget without games isn't saved: Discord leaves it out too.
fn kept(widgets: &[ProfileWidget]) -> impl Iterator<Item = &ProfileWidget> {
    widgets.iter().filter(|w| most_games(&w.data.kind).is_none() || !w.data.games.is_empty())
}

/// The widget as it's sent.
fn submission(w: &ProfileWidget) -> Value {
    let mut data = Map::new();
    data.insert("type".into(), json!(w.data.kind));
    if most_games(&w.data.kind).is_some() {
        let games = w.data.games.iter().map(|g| {
            let mut game = Map::new();
            game.insert("game_id".into(), json!(g.game_id.to_string()));
            if let Some(comment) = &g.comment {
                game.insert("comment".into(), json!(comment));
            }
            if !g.tags.is_empty() {
                game.insert("tags".into(), json!(g.tags));
            }
            Value::Object(game)
        });
        data.insert("games".into(), games.collect());
    } else if let ("clips_gallery", Some(clips)) = (w.data.kind.as_str(), w.data.more.get("clips").and_then(Value::as_array)) {
        // A saved clip's own fields, without the addresses Discord made for it.
        let clips = clips.iter().filter(|c| !c["id"].is_null() && !c["file_id"].is_null()).map(|c| {
            let fields = ["game_id", "title", "clip_events_timeline", "id", "file_id", "local_clip_id"];
            Value::Object(fields.iter().filter_map(|f| Some((f.to_string(), c.get(*f).filter(|v| !v.is_null())?.clone()))).collect())
        });
        data.insert("clips".into(), clips.collect());
    } else {
        data.extend(w.data.more.clone());
    }
    let mut out = Map::new();
    if let Some(id) = &w.id {
        out.insert("id".into(), id.clone());
    }
    out.insert("data".into(), Value::Object(data));
    Value::Object(out)
}

impl BoardEditor {
    /// The full profile's answer. (A small card's may leave the Board out.)
    pub(crate) fn loaded(&mut self, board: Result<&[ProfileWidget], &str>) {
        if let Ok(board) = board {
            self.follow(board);
        }
        self.copy = Some(board.map(drop).map_err(str::to_owned));
    }

    /// Follow the Board Discord has, unless something was changed here.
    fn follow(&mut self, board: &[ProfileWidget]) {
        if !self.unsaved() && (self.was.len() != board.len() || self.was.iter().zip(board).any(|(a, b)| submission(a) != submission(b))) {
            self.start(board);
        }
    }

    fn start(&mut self, board: &[ProfileWidget]) {
        self.was = board.to_vec();
        for w in &mut self.was {
            let mut seen = std::collections::HashSet::new();
            w.data.games.retain(|g| seen.insert(g.game_id));
        }
        self.now = self.was.clone();
    }

    fn unsaved(&self) -> bool {
        !kept(&self.now).map(submission).eq(self.was.iter().map(submission))
    }

    /// No widget holds more games than it may.
    fn valid(&self) -> bool {
        self.now.iter().all(|w| most_games(&w.data.kind).is_none_or(|most| w.data.games.len() <= most))
    }

    fn body(&self) -> Value {
        json!({ "widgets": kept(&self.now).map(submission).collect::<Vec<_>>() })
    }

    fn act(&mut self, act: Act) {
        match act {
            Act::AddWidget(kind) => {
                if self.now.len() < MOST_WIDGETS && !self.now.iter().any(|w| w.data.kind == kind) {
                    self.now.insert(0, ProfileWidget { id: None, data: ProfileWidgetData { kind: kind.into(), ..Default::default() } });
                    self.adding = Some(kind.into());
                    self.query.clear();
                }
            }
            Act::RemoveWidget(i) => {
                self.now.remove(i);
            }
            Act::MoveWidget(from, to) => {
                let w = self.now.remove(from);
                self.now.insert(to, w);
            }
            Act::Add(i, game) => {
                let data = &mut self.now[i].data;
                if most_games(&data.kind).is_some_and(|most| data.games.len() < most) && !data.games.iter().any(|g| g.game_id == game) {
                    data.games.insert(0, ProfileGame { game_id: game, ..Default::default() });
                }
                if most_games(&data.kind).is_some_and(|most| data.games.len() >= most) {
                    self.adding = None;
                }
                self.query.clear();
            }
            Act::Remove(i, g) => {
                self.now[i].data.games.remove(g);
            }
            Act::Move(i, from, to) => {
                let games = &mut self.now[i].data.games;
                let g = games.remove(from);
                games.insert(to, g);
            }
            Act::Tag(i, g, tag) => {
                let tags = &mut self.now[i].data.games[g].tags;
                let Some(group) = TAGS.iter().find(|group| group.tags.iter().any(|(id, _)| *id == tag)) else { return };
                let had = tags.iter().any(|t| t == tag);
                tags.retain(|t| t != tag && !(group.single && group.tags.iter().any(|(id, _)| id == t)));
                if !had && tags.len() < MOST_TAGS {
                    tags.push(tag.into());
                }
            }
            Act::Search(kind) => {
                self.adding = (self.adding.as_ref() != Some(&kind)).then_some(kind);
                self.query.clear();
            }
            Act::Tags(kind, game) => {
                let which = (kind, game);
                self.tagging = (self.tagging.as_ref() != Some(&which)).then_some(which);
            }
        }
    }
}

/// A small pill: a tag, or a choice of one.
fn chip(ui: &mut Ui, t: &Theme, text: &str, on: bool, says: &str) -> egui::Response {
    let g = ui.painter().layout_no_wrap(text.to_owned(), medium(12.0), if on { t.header_primary } else { t.interactive_normal });
    let (r, resp) = ui.allocate_exact_size(g.size() + vec2(16.0, 8.0), Sense::click());
    a11y(&resp, WidgetType::Button, says);
    ui.painter().rect_filled(r, 6.0, overlay(if on { 0.32 } else if resp.hovered() { 0.24 } else { 0.12 }));
    if on {
        ui.painter().rect_stroke(r, 6.0, Stroke::new(1.0_f32, t.accent));
    }
    ui.painter().galley(r.min + vec2(8.0, 4.0), g, t.interactive_normal);
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// The buttons over a cover while the pointer is on it: earlier, later, away.
/// Which one was pressed.
fn cover_buttons(ui: &mut Ui, cover: Rect, id: egui::Id, at: usize, of: usize) -> Option<i8> {
    let shown = ui.rect_contains_pointer(cover) || (0..3).any(|n| ui.memory(|m| m.has_focus(id.with(n))));
    let mut pressed = None;
    let row = Rect::from_min_size(cover.min + vec2(0.0, 6.0), vec2(cover.width(), 22.0));
    for (n, (glyph, says, step, there)) in [
        (icon::CHEVRON_SMALL_LEFT, "Move earlier", -1, at > 0),
        (icon::CHEVRON_SMALL_RIGHT, "Move later", 1, at + 1 < of),
        (icon::X_SMALL_BOLD, "Remove Game", 0, true),
    ]
    .into_iter()
    .enumerate()
    {
        if !there {
            continue;
        }
        let x = if n == 2 { row.right() - 6.0 - 11.0 } else { row.left() + 6.0 + 11.0 + n as f32 * 24.0 };
        let r = Rect::from_center_size(pos2(x, row.center().y), vec2(22.0, 22.0));
        let resp = ui.interact(r, id.with(n), Sense::click());
        a11y(&resp, WidgetType::Button, tr(says));
        if shown {
            ui.painter().rect_filled(r, 11.0, Color32::from_black_alpha(if resp.hovered() || resp.has_focus() { 230 } else { 170 }));
            ui.painter().text(r.center(), Align2::CENTER_CENTER, glyph, icon_font(12.0), Color32::WHITE);
        }
        if resp.on_hover_text(tr(says)).on_hover_cursor(CursorIcon::PointingHand).clicked() {
            pressed = Some(step);
        }
    }
    pressed
}

impl RustCord {
    /// The Board tab of your own profile.
    pub(super) fn board_editor_ui(&mut self, ui: &mut Ui, t: &Theme, p: &UserProfile) {
        match &self.board.copy {
            Some(Ok(())) => {}
            None => {
                ui.vertical_centered(|ui| ui.add(egui::Spinner::new().size(28.0).color(t.text_muted)));
                return;
            }
            Some(Err(e)) => {
                ui.add(egui::Label::new(egui::RichText::new(trf("Couldn't load your Board: {e}", &[("e", e)])).size(14.0).color(t.danger)).wrap());
                ui.add_space(8.0);
                if super::button::Button::secondary("Retry").size(super::button::Size::Sm).show(ui, t).clicked() {
                    self.load_board(p.user.id, self.full_profile.as_ref().and_then(|f| f.guild));
                }
                return;
            }
        }
        let mut board = std::mem::take(&mut self.board);
        ui.spacing_mut().item_spacing.y = 0.0;
        let saving = self.api_busy(SAVE);
        let mut acts = Vec::new();
        ui.add_enabled_ui(!saving, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for i in 0..board.now.len() {
                self.board_widget(ui, t, &mut board, i, &mut acts);
                ui.add_space(12.0);
            }
            self.board_offers(ui, t, &board, &mut acts);
        });
        for act in acts {
            board.act(act);
        }
        if board.unsaved() {
            ui.add_space(88.0);
            let (save, reset) = super::server_settings::page_save_bar(ui, t, saving);
            if reset && !saving {
                board.now = board.was.clone();
                (board.adding, board.tagging) = (None, None);
            } else if save && !saving {
                if board.valid() {
                    self.api(SAVE, reqwest::Method::PUT, "/users/@me/widgets", Some(board.body()));
                } else {
                    super::server_settings::nag_save_bar(ui.ctx());
                }
            }
        }
        self.board = board;
    }

    /// Your Board is saved whole: from what Discord has now, not from a copy that
    /// another device's changes are missing from.
    pub(super) fn load_board(&mut self, me: Id, guild: Option<Id>) {
        self.board.copy = None;
        self.profile_requested.insert((me, guild));
        self.backend.send(crate::backend::Command::FetchProfile { user: me, guild, view: discord::http::ProfileView::Full, of: discord::http::ProfileOf::You });
    }

    /// Discord's answer to Save Changes: the Board as it is now.
    pub(crate) fn board_saved(&mut self) {
        match self.api_take(SAVE) {
            None => {}
            Some(Err(e)) => self.toast(trf("Couldn't save your Board: {e}", &[("e", &e)]), true),
            Some(Ok(v)) => {
                let Some(me) = self.store.me_id() else { return };
                match Vec::<ProfileWidget>::deserialize(&v["widgets"]) {
                    Ok(widgets) => {
                        for ((user, _), profile) in &mut self.profiles {
                            if let (true, Ok(p)) = (*user == me, profile) {
                                p.widgets.clone_from(&widgets);
                            }
                        }
                        self.board.start(&widgets);
                    }
                    // Saved, but the answer can't be read: ask for the profile again.
                    Err(e) => {
                        log::warn!("board: the saved widgets can't be read: {e}");
                        self.board = Default::default();
                        self.profiles.retain(|(user, _), _| *user != me);
                        self.profile_requested.retain(|(user, _)| *user != me);
                        self.load_board(me, self.full_profile.as_ref().and_then(|f| f.guild));
                    }
                }
            }
        }
    }

    /// One widget: its title and buttons, its games, and the way to add one.
    fn board_widget(&mut self, ui: &mut Ui, t: &Theme, board: &mut BoardEditor, i: usize, acts: &mut Vec<Act>) {
        let count = board.now.len();
        let kind = board.now[i].data.kind.clone();
        let most = most_games(&kind);
        let app = board.now[i].data.more.get("application_id").and_then(Id::from_value);
        let title = match app {
            Some(app) => match self.apps.get(&app) {
                Some(a) => a.name.clone(),
                None => {
                    self.apps_wanted.borrow_mut().insert(app);
                    String::new()
                }
            },
            None => board_title(&kind),
        };
        Frame::none()
            .fill(overlay(0.16))
            .stroke(Stroke::new(1.0_f32, crate::style::rgba(151, 151, 159, 10)))
            .rounding(16.0)
            .inner_margin(Margin { left: 16.0, right: 16.0, top: 12.0, bottom: 16.0 })
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.allocate_ui_with_layout(vec2(ui.available_width(), 24.0), Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    if icon_button(ui, t, icon::DELETE, Size::Xs, "Remove Widget").on_hover_text(tr("Remove Widget")).clicked() {
                        acts.push(Act::RemoveWidget(i));
                    }
                    if count > 1 {
                        for (glyph, says, to) in [(icon::CHEVRON_DOWN, "Move down", i + 1), (super::voice_menu::CHEVRON_UP, "Move up", i.wrapping_sub(1))] {
                            ui.add_enabled_ui(to < count, |ui| {
                                if icon_button(ui, t, glyph, Size::Xs, says).on_hover_text(tr(says)).clicked() {
                                    acts.push(Act::MoveWidget(i, to));
                                }
                            });
                        }
                    }
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.add(egui::Label::new(RichText::new(title).font(medium(14.0)).color(t.text_normal)).truncate());
                    });
                });
                ui.add_space(8.0);
                let Some(most) = most else {
                    ui.label(RichText::new(tr("RustCord can't show this widget, but it stays on your Board.")).size(12.0).color(t.text_muted));
                    return;
                };
                let games = board.now[i].data.games.len();
                if games == 0 {
                    let text = if most == 1 {
                        tr("Add one game. This Widget won't show up on your profile until you add a game.").to_string()
                    } else {
                        trf("Add up to {maxGames} games. This Widget won't show up on your profile until you add at least 1 game.", &[("maxGames", &most)])
                    };
                    ui.label(RichText::new(text).size(12.0).color(t.text_muted));
                } else if takes_tags(&kind) {
                    for g in 0..games {
                        if g > 0 {
                            ui.add_space(12.0);
                        }
                        self.board_game(ui, t, board, i, g, acts);
                    }
                } else {
                    self.board_grid(ui, t, board, i, acts);
                }
                if games > most {
                    ui.add_space(8.0);
                    ui.label(RichText::new(trf("You can only add up to {maxGames} games. Remove one to save.", &[("maxGames", &most)])).size(12.0).color(t.danger));
                }
                if board.adding.as_deref() == Some(&kind) && games < most {
                    ui.add_space(12.0);
                    self.board_search(ui, t, board, i, acts);
                } else if games < most {
                    ui.add_space(12.0);
                    if Button::secondary(tr("Add Game")).size(Size::Sm).show(ui, t).clicked() {
                        acts.push(Act::Search(kind));
                    }
                }
            });
    }

    fn game_name(&self, game: Id) -> String {
        self.apps.get(&game).map(|a| a.name.clone()).unwrap_or_default()
    }

    /// A game with what you say about it beside its cover.
    fn board_game(&mut self, ui: &mut Ui, t: &Theme, board: &mut BoardEditor, i: usize, g: usize, acts: &mut Vec<Act>) {
        let (kind, of) = (board.now[i].data.kind.clone(), board.now[i].data.games.len());
        let tagging = board.tagging.as_ref().is_some_and(|(k, id)| *k == kind && *id == board.now[i].data.games[g].game_id);
        let game = &mut board.now[i].data.games[g];
        let cw = ((ui.available_width() - 48.0) / 4.0).max(40.0);
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 16.0;
            let cover = self.board_cover(ui, t, game.game_id, vec2(cw, cw * 4.0 / 3.0)).rect;
            if let Some(step) = cover_buttons(ui, cover, egui::Id::new(("board_game", &kind, game.game_id)), g, of) {
                acts.push(if step == 0 { Act::Remove(i, g) } else { Act::Move(i, g, g.wrapping_add_signed(step as isize)) });
            }
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 8.0;
                ui.add(egui::Label::new(RichText::new(self.game_name(game.game_id)).font(medium(14.0)).color(t.text_normal)).truncate());
                if kind == "favorite_games" {
                    let mut comment = game.comment.clone().unwrap_or_default();
                    Frame::none().fill(Color32::from_black_alpha(31)).stroke(Stroke::new(1.0_f32, overlay(0.2))).rounding(8.0).inner_margin(Margin::symmetric(10.0, 7.0)).show(ui, |ui| {
                        let edit = TextEdit::multiline(&mut comment)
                            .id(egui::Id::new(("board_comment", game.game_id)))
                            .frame(false)
                            .desired_rows(1)
                            .char_limit(COMMENT)
                            .desired_width(ui.available_width())
                            .hint_text(tr("Let everyone know why this is your favorite"))
                            .font(FontId::proportional(14.0))
                            .text_color(t.text_normal);
                        let resp = ui.add(edit);
                        a11y(&resp, WidgetType::TextEdit, tr("Your comment"));
                        if resp.changed() {
                            game.comment = Some(comment);
                        }
                    });
                }
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                    for tag in &game.tags {
                        let Some(((id, _), name)) = TAGS.iter().flat_map(|g| g.tags).find(|(id, _)| id == tag).zip(tag_name(tag)) else { continue };
                        if chip(ui, t, &format!("{name}  ×"), false, &trf("Remove Tag: {tag}", &[("tag", &name)])).clicked() {
                            acts.push(Act::Tag(i, g, id));
                        }
                    }
                    if chip(ui, t, tr("+ Tags"), tagging, tr("Add tags")).clicked() {
                        acts.push(Act::Tags(kind.clone(), game.game_id));
                    }
                });
                if tagging {
                    for group in &TAGS {
                        ui.label(RichText::new(tr(group.title)).font(medium(12.0)).color(t.text_muted));
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                            for (id, name) in group.tags {
                                if chip(ui, t, tr(name), game.tags.iter().any(|g| g == id), tr(name)).clicked() {
                                    acts.push(Act::Tag(i, g, id));
                                }
                            }
                        });
                    }
                }
            });
        });
    }

    fn board_grid(&mut self, ui: &mut Ui, t: &Theme, board: &BoardEditor, i: usize, acts: &mut Vec<Act>) {
        let data = &board.now[i].data;
        let cw = ((ui.available_width() - 48.0) / 4.0).max(40.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(16.0, 16.0);
            for (g, game) in data.games.iter().enumerate() {
                let name = self.game_name(game.game_id);
                let cover = self.board_cover(ui, t, game.game_id, vec2(cw - 0.01, cw * 4.0 / 3.0));
                let rect = cover.rect;
                if !name.is_empty() {
                    cover.on_hover_text(name);
                }
                if let Some(step) = cover_buttons(ui, rect, egui::Id::new(("board_game", &data.kind, game.game_id)), g, data.games.len()) {
                    acts.push(if step == 0 { Act::Remove(i, g) } else { Act::Move(i, g, g.wrapping_add_signed(step as isize)) });
                }
            }
        });
    }

    /// The search for a game to add; before a word is typed, the games
    /// Discord suggests.
    fn board_search(&mut self, ui: &mut Ui, t: &Theme, board: &mut BoardEditor, i: usize, acts: &mut Vec<Act>) {
        let kind = board.now[i].data.kind.clone();
        Frame::none().fill(Color32::from_black_alpha(31)).stroke(Stroke::new(1.0_f32, overlay(0.2))).rounding(8.0).inner_margin(Margin::symmetric(10.0, 6.0)).show(ui, |ui| {
            ui.allocate_ui_with_layout(vec2(ui.available_width(), 24.0), Layout::right_to_left(Align::Center), |ui| {
                if icon_button(ui, t, icon::X_SMALL_BOLD, Size::Xs, "Close").clicked() {
                    acts.push(Act::Search(kind.clone()));
                }
                let id = egui::Id::new(("board_search", &kind));
                let new = ui.ctx().read_response(id).is_none();
                let edit = ui.add(TextEdit::singleline(&mut board.query).id(id).frame(false).char_limit(100).desired_width(ui.available_width()).hint_text(tr("Search for a game...")).font(FontId::proportional(14.0)).text_color(t.text_normal));
                if new {
                    edit.request_focus();
                    edit.scroll_to_me(Some(Align::Center));
                }
            });
        });
        ui.add_space(6.0);
        let there = |id: &Id| board.now[i].data.games.iter().any(|g| g.game_id == *id);
        let (ask, waiting) = self.compose.games.tick(&board.query, Instant::now());
        if let Some(words) = ask {
            self.api(&format!("{}{words}", game_mentions::TAG), reqwest::Method::GET, game_mentions::path(&words), None);
        }
        if waiting {
            ui.ctx().request_repaint_after(Duration::from_millis(50));
        }
        let mut rows: Vec<(Id, String, Option<String>)> = Vec::new();
        if game_mentions::normalise(&board.query).is_some() {
            rows.extend(self.compose.games.shown(&board.query).into_iter().filter(|h| !there(&h.id)).map(|h| (h.id, h.name.clone(), h.icon_url())));
            if rows.is_empty() {
                let asking = waiting || self.api_pending.iter().any(|tag| tag.starts_with(game_mentions::TAG));
                ui.label(RichText::new(if asking { tr("Searching…") } else { tr("No games found") }).size(14.0).color(t.text_muted));
            }
        } else {
            self.api_get_once(SUGGESTED, "/users/@me/widgets/suggested-games");
            let field = if kind == "want_to_play_games" { "suggested_wishlist_games" } else { "suggested_games" };
            let ids: Vec<Id> = match self.api_result(SUGGESTED) {
                Some(Ok(v)) => v[field].as_array().into_iter().flatten().filter_map(Id::from_value).filter(|id| !there(id)).collect(),
                Some(Err(e)) => {
                    ui.label(RichText::new(trf("Couldn't load suggestions: {e}", &[("e", e)])).size(12.0).color(t.text_muted));
                    Vec::new()
                }
                None => Vec::new(),
            };
            for id in ids {
                match self.apps.get(&id) {
                    Some(a) => rows.push((id, a.name.clone(), a.icon_url())),
                    None => {
                        self.apps_wanted.borrow_mut().insert(id);
                    }
                }
            }
            if !rows.is_empty() {
                ui.label(RichText::new(tr("Suggested for you")).font(medium(12.0)).color(t.text_muted));
                ui.add_space(4.0);
            }
        }
        for (id, name, image) in rows.into_iter().take(7) {
            let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 36.0), Sense::click());
            a11y(&resp, WidgetType::Button, &trf("Add {game}", &[("game", &name)]));
            if resp.hovered() || resp.has_focus() {
                ui.painter().rect_filled(r, 6.0, overlay(0.16));
            }
            let ir = Rect::from_center_size(r.left_center() + vec2(18.0, 0.0), vec2(24.0, 24.0));
            match image {
                Some(u) => egui::Image::new(u).rounding(6.0).paint_at(ui, ir),
                None => {
                    ui.painter().text(ir.center(), Align2::CENTER_CENTER, icon::GAME_CONTROLLER, icon_font(14.0), t.interactive_normal);
                }
            }
            ui.painter_at(r.shrink2(vec2(8.0, 0.0))).text(pos2(ir.right() + 10.0, r.center().y), Align2::LEFT_CENTER, name, medium(14.0), t.text_normal);
            if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                acts.push(Act::Add(i, id));
            }
        }
    }

    /// The widgets that aren't on the Board yet.
    fn board_offers(&mut self, ui: &mut Ui, t: &Theme, board: &BoardEditor, acts: &mut Vec<Act>) {
        let left: Vec<_> = KINDS.iter().filter(|(kind, _)| !board.now.iter().any(|w| w.data.kind == *kind)).collect();
        if left.is_empty() || board.now.len() >= MOST_WIDGETS {
            return;
        }
        if board.now.is_empty() {
            ui.label(RichText::new(tr("Customize your full profile by adding Widgets to your Board")).size(14.0).color(t.text_normal));
            ui.add_space(12.0);
        }
        ui.label(RichText::new(tr("Add Widget")).font(medium(14.0)).color(t.text_normal));
        ui.add_space(8.0);
        for (kind, most) in left {
            Frame::none().stroke(Stroke::new(1.0_f32, overlay(0.2))).rounding(12.0).inner_margin(Margin::symmetric(16.0, 10.0)).show(ui, |ui| {
                ui.allocate_ui_with_layout(vec2(ui.available_width(), 32.0), Layout::right_to_left(Align::Center), |ui| {
                    if Button::new(Look::Secondary, tr("Add Widget")).size(Size::Sm).show(ui, t).clicked() {
                        acts.push(Act::AddWidget(kind));
                    }
                    ui.with_layout(Layout::top_down(Align::Min), |ui| {
                        ui.label(RichText::new(board_title(kind)).font(medium(14.0)).color(t.text_normal));
                        let hint = if *most == 1 { tr("Choose 1 game").to_string() } else { trf("Add up to {n} games", &[("n", most)]) };
                        ui.label(RichText::new(hint).size(12.0).color(t.text_muted));
                    });
                });
            });
            ui.add_space(8.0);
        }
    }

    /// Settings → Profiles: the way to the Board.
    pub(super) fn board_link(&mut self, ui: &mut Ui, t: &Theme) {
        if text_button(ui, "Add Widgets", 14.0, t.text_link).clicked() {
            if let Some(me) = self.store.me.clone() {
                // (The profile's window opens under Settings.)
                self.close_settings(ui.ctx());
                self.open_full_profile_on(me, None, super::profile::TAB_BOARD);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn board() -> Vec<ProfileWidget> {
        serde_json::from_value(json!([
            { "id": "1", "data": { "type": "favorite_games", "games": [{ "game_id": "10", "comment": "crabs", "tags": ["love_it"] }] } },
            { "id": "2", "data": { "type": "application", "application_id": "77" } },
            { "id": "3", "data": { "type": "clips_gallery", "clips": [{ "id": "5", "file_id": "6", "game_id": "10", "title": null, "clip_events_timeline": [], "video_url": "https://cdn.discordapp.com/x" }, { "id": null, "file_id": null }] } },
            { "id": "4", "data": { "type": "played_games", "games": [{ "game_id": "11", "comment": null, "tags": null }, { "game_id": "12" }, { "game_id": "11" }] } },
        ]))
        .unwrap()
    }

    fn editor() -> BoardEditor {
        let mut b = BoardEditor::default();
        b.start(&board());
        b
    }

    /// A Board that didn't load must not be saved over the one Discord has.
    #[test]
    fn a_board_that_didnt_load_isnt_there_to_edit() {
        let mut b = BoardEditor::default();
        assert_eq!(b.copy, None);
        b.loaded(Err("offline"));
        assert!(b.copy == Some(Err("offline".into())) && b.now.is_empty());
        b.loaded(Ok(&board()));
        assert!(b.copy == Some(Ok(())) && b.now.len() == 4);
        // What you changed stays when it is loaded again.
        b.act(Act::RemoveWidget(0));
        b.loaded(Ok(&board()));
        assert!(b.unsaved() && b.now.len() == 3);
    }

    #[test]
    fn an_unchanged_board_has_nothing_to_save() {
        let b = editor();
        assert!(!b.unsaved());
        assert_eq!(b.now[3].data.games.len(), 2, "a game counts once");
    }

    #[test]
    fn widgets_rustcord_cant_show_go_back_as_they_came() {
        let mut b = editor();
        b.act(Act::Remove(3, 1));
        assert!(b.unsaved());
        let body = b.body();
        assert_eq!(body["widgets"][0], json!({ "id": "1", "data": { "type": "favorite_games", "games": [{ "game_id": "10", "comment": "crabs", "tags": ["love_it"] }] } }));
        assert_eq!(body["widgets"][1], json!({ "id": "2", "data": { "type": "application", "application_id": "77" } }));
        assert_eq!(body["widgets"][2]["data"]["clips"], json!([{ "id": "5", "file_id": "6", "game_id": "10", "clip_events_timeline": [] }]));
        assert_eq!(body["widgets"][3]["data"]["games"], json!([{ "game_id": "11" }]));
    }

    #[test]
    fn a_widget_without_games_is_left_out() {
        let mut b = editor();
        b.act(Act::AddWidget("current_games"));
        assert!(!b.unsaved(), "nothing to save until it has a game");
        b.act(Act::Add(0, Id(20)));
        b.act(Act::Add(0, Id(20)));
        assert_eq!(b.body()["widgets"][0], json!({ "data": { "type": "current_games", "games": [{ "game_id": "20" }] } }));
        b.act(Act::AddWidget("current_games"));
        assert_eq!(b.now.len(), 5, "one of each kind");
    }

    #[test]
    fn a_widget_takes_no_more_games_than_discord_allows() {
        let mut b = editor();
        b.act(Act::Add(0, Id(30)));
        assert_eq!(b.now[0].data.games.len(), 1);
        b.now[0].data.games.push(ProfileGame { game_id: Id(30), ..Default::default() });
        assert!(!b.valid());
    }

    #[test]
    fn one_skill_level_but_any_ratings() {
        let mut b = editor();
        for tag in ["casual", "expert", "obsessed"] {
            b.act(Act::Tag(0, 0, tag));
        }
        assert_eq!(b.now[0].data.games[0].tags, ["love_it", "expert", "obsessed"]);
        b.act(Act::Tag(0, 0, "expert"));
        assert_eq!(b.now[0].data.games[0].tags, ["love_it", "obsessed"]);
    }

    #[test]
    fn the_order_counts_as_a_change_and_newer_boards_dont_undo_one() {
        let mut b = editor();
        b.act(Act::MoveWidget(3, 0));
        assert!(b.unsaved());
        b.follow(&board()[..1]);
        assert_eq!(b.now.len(), 4);
        b.act(Act::MoveWidget(0, 3));
        assert!(!b.unsaved());
        b.follow(&board()[..1]);
        assert_eq!(b.now.len(), 1);
    }
}
