//! Settings → Rencord Plugins. The page opens on the plugins that are on and
//! a box for each category; a box opens its plugins as cards, three to a row,
//! and a card opens the plugin's settings in a window of their own
//! (`plugin_window.rs`). What's typed in the search box is looked for in every
//! category at once.

use super::button::{Button, Size};
use super::motion::follow;
use super::plugin_search::{self, Filter, Hit, Place, Section};
use super::settings::{heading, note, open_folder, switch_in, SWITCH};
use super::{plugin_icons, plugin_window};
use crate::app::RustCord;
use crate::i18n::{tr, trf};
use crate::style::{bold_font, icon, icon_font, medium, overlay, Theme};
use eframe::egui::{
    self, pos2, text::LayoutJob, vec2, Align, Align2, Color32, CursorIcon, FontId, Galley, Id, Key, Label, Layout, Painter, Rect, RichText, Sense, Stroke, Ui, WidgetInfo, WidgetType,
};
use rencord::{Category, Entry, SettingValue};
use std::sync::Arc;

/// The space between boxes, and between cards.
const GAP: f32 = 12.0;
/// The narrowest a category's box gets before a row holds one fewer, and its height.
const BOX: egui::Vec2 = vec2(200.0, 136.0);
/// The same for a plugin's card.
const CARD: egui::Vec2 = vec2(240.0, 174.0);
/// The space inside a box or card.
const PAD: f32 = 16.0;
/// A plugin that's on, among the others on the front.
const PILL_H: f32 = 32.0;

/// A category's name, what's in it and its icon.
fn about(section: Section) -> (&'static str, &'static str, &'static str) {
    let Section::Category(c) = section else { return ("Your Plugins", "Plugins you added yourself, run in a sandbox.", icon::PLUGIN) };
    let (name, what) = match c {
        Category::Chat => ("Messages", "Writing, sending and reading messages."),
        Category::Appearance => ("Appearance", "Names, tags, indicators and the server list."),
        Category::ServersAndChannels => ("Servers & Channels", "Member counts, server details and hidden channels."),
        Category::FriendsAndProfiles => ("Friends & Profiles", "Friends, friend requests and profiles."),
        Category::VoiceAndVideo => ("Voice & Video", "Calls, voice channels and voice messages."),
        Category::Media => ("Media", "Images, GIFs, uploads and music."),
        Category::PrivacyAndSafety => ("Privacy & Safety", "What you share, and what you'd rather not see."),
        Category::Utility => ("Utility", "Handy shortcuts and tools."),
    };
    (name, what, plugin_icons::category(c))
}

/// "Vencord port", for a plugin that works like one of Vencord's.
pub(super) fn about_port(e: &Entry) -> Option<&'static str> {
    e.meta.vencord_equivalent.map(|_| tr(" Vencord port ").trim())
}

/// What a frame on the page asked for, done once it's drawn.
#[derive(Default)]
pub(super) struct Asked {
    pub(super) rpc: Option<(usize, super::rpc_profiles::Change)>,
    pub(super) mcp: Option<super::mcp_page::Act>,
    /// Plugins switched on or off, by index.
    pub(super) toggles: Vec<(usize, bool)>,
    /// Settings changed: the plugin's index, the setting and its new value.
    pub(super) changes: Vec<(usize, &'static str, SettingValue)>,
    /// A plugin's window to open.
    window: Option<&'static str>,
}

/// What was clicked on the front.
enum Pick {
    Section(Section),
    Plugin(&'static str),
    /// Every plugin that's on.
    Enabled,
}

impl RustCord {
    pub(super) fn plugins_tab(&mut self, ui: &mut Ui, t: &Theme) {
        heading(ui, t, "Rencord Plugins");
        ui.label(RichText::new(tr("RustCord's built-in mod system. Plugins tagged \"Vencord port\" work like the Vencord plugin with the same name.")).color(t.text_muted));
        ui.add_space(12.0);
        if self.rencord.paused() {
            note(ui, t, "Safe Mode is on: no plugin runs until RustCord restarts. Turn off the one that causes trouble here; the others come back with the restart.");
        }
        self.plugin_profiles(ui.ctx(), t);
        self.plugin_use(ui.ctx(), t);
        // (The plugins from files are counted on the front page: look for them.)
        if !self.rencord.external.scanned {
            if let Some(dir) = crate::paths::config_dir() {
                self.rencord.external.reload(&dir.join("plugins"));
            }
        }
        // The search box and filter, then the suggestions under the box.
        let entries = self.rencord.entries();
        let field = self.plugin_search.bar(ui, t, entries);
        // An Escape the box left (it clears its text first) goes back to the
        // front; a window over the page takes its own.
        let back_key = !self.plugin_search.dialog_open() && !ui.ctx().memory(|m| m.any_popup_open()) && ui.input(|i| i.key_pressed(Key::Escape));
        let hits = self.plugin_search.results(entries);
        self.plugin_search.suggestions(ui, t, field, entries, &hits);
        let words = plugin_search::words(&self.plugin_search.query);
        let filter = self.plugin_search.filter;
        let total = entries.len();
        let summary = if words.is_empty() && filter == Filter::All {
            trf("Plugins: {total} · Enabled: {enabled}", &[("total", &total), ("enabled", &entries.iter().filter(|e| e.on()).count())])
        } else {
            trf("Plugins: {shown} of {total}", &[("shown", &hits.len()), ("total", &total)])
        };
        ui.add_space(8.0);
        self.plugin_tools(ui, t, &summary);
        ui.add_space(16.0);

        let mut asked = Asked::default();
        // Searching (or filtering on the front): what's found, from every
        // category. The open category waits underneath for the search to end.
        let found = !words.is_empty() || (filter != Filter::All && self.plugin_search.open.is_none());
        match self.plugin_search.open {
            _ if found && hits.is_empty() => self.nothing_found(ui, t, !words.is_empty()),
            _ if found => cards(ui, t, &self.plugin_search, self.rencord.entries(), &hits, &words, true, &mut asked),
            None => {
                self.vencord_offer(ui, t);
                match front(ui, t, self.rencord.entries(), &self.rencord.external) {
                    Some(Pick::Section(section)) => self.plugin_search.open = Some(section),
                    Some(Pick::Plugin(id)) => asked.window = Some(id),
                    Some(Pick::Enabled) => self.plugin_search.filter = Filter::Enabled,
                    None => {}
                }
            }
            Some(section) => {
                if back_row(ui, t, section) || back_key {
                    self.plugin_search.open = None;
                }
                let entries = self.rencord.entries();
                let mine: Vec<Hit> = hits.into_iter().filter(|h| section == Section::Category(entries[h.index].meta.category)).collect();
                match section {
                    Section::External => external_plugins(ui, t, &mut self.rencord.external),
                    _ if mine.is_empty() => self.nothing_found(ui, t, false),
                    _ => cards(ui, t, &self.plugin_search, entries, &mine, &words, false, &mut asked),
                }
            }
        }

        // The open plugin's window.
        self.mcp_page_poll(ui.ctx(), self.plugin_search.window == Some(rencord::plugins::mcp_server::ID));
        let entries = self.rencord.entries();
        if let Some(id) = self.plugin_search.window {
            match entries.iter().position(|e| e.meta.id == id) {
                Some(i) => {
                    // (The message log opens over it, and takes the keys and clicks.)
                    let covered = super::message_log::is_open(ui.ctx());
                    let ai_apps = (&self.plugin_search.mcp, &self.mcp);
                    if plugin_window::show(ui.ctx(), t, i, &entries[i], &words, &mut self.soundboard.mic_apps, ai_apps, &mut asked) && !covered {
                        self.plugin_search.window = None;
                    }
                }
                None => self.plugin_search.window = None,
            }
        }
        if asked.window.is_some() {
            self.plugin_search.window = asked.window;
        }
        self.vencord_import(ui.ctx(), t);
        if let Some((i, change)) = asked.rpc {
            self.switch_rpc(i, change);
        }
        if let Some(act) = asked.mcp {
            self.mcp_page_act(ui.ctx(), act);
        }
        for (i, on) in asked.toggles {
            self.switch_plugin(i, on);
        }
        for (i, key, value) in asked.changes {
            self.set_plugin(i, key, value);
        }
    }

    /// Under the search box: how many plugins there are, and the windows for all of them.
    fn plugin_tools(&mut self, ui: &mut Ui, t: &Theme, summary: &str) {
        let buttons = ["Import from Vencord…", "Plugin Profiles…", "Resource Use…"].map(|label| Button::secondary(label).size(Size::Sm));
        let width: f32 = buttons.iter().map(|b| b.measure(ui) + 8.0).sum();
        let count = ui.painter().layout_no_wrap(summary.to_owned(), FontId::proportional(14.0), t.text_muted);
        // (Beside the count, or in rows of their own where the page is too narrow for both.)
        let beside = count.size().x + width < ui.available_width();
        let mut clicked = [false; 3];
        let row = |ui: &mut Ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
            let order = if beside { [2, 1, 0] } else { [0, 1, 2] };
            let mut buttons = buttons.map(Some);
            for i in order {
                clicked[i] = buttons[i].take().is_some_and(|b| b.show(ui, t).clicked());
            }
        };
        if beside {
            ui.horizontal(|ui| {
                ui.label(count);
                ui.with_layout(Layout::right_to_left(Align::Center), row);
            });
        } else {
            ui.label(count);
            ui.add_space(8.0);
            ui.horizontal_wrapped(row);
        }
        let [import, profiles, used] = clicked;
        self.plugin_search.profiles.open |= profiles;
        self.plugin_search.used |= used;
        self.plugin_search.vencord.open |= import;
    }

    /// Change a setting of plugin number `i`, with what hangs on it.
    pub(crate) fn set_plugin(&mut self, i: usize, key: &str, value: SettingValue) {
        self.rencord.try_setting(i, key, value);
        self.apply_audio_plugins();
        let id = self.rencord.entries().get(i).map_or("", |e| e.meta.id);
        if id == rencord::plugins::custom_rpc::ID {
            self.custom_rpc_refresh();
        }
        if id == rencord::plugins::fake_profile_themes::ID {
            self.hidden_themes_changed();
        }
    }

    /// Turn plugin number `i` on or off, with what hangs on it.
    pub(crate) fn switch_plugin(&mut self, i: usize, on: bool) {
        self.rencord.set_enabled(i, on);
        let id = self.rencord.entries().get(i).map_or("", |e| e.meta.id);
        if on && id == "UserHistory" {
            self.history_contacts(true);
        }
        // (Switched off, the Spotify player forgets what it showed.)
        if !on && id == rencord::plugins::spotify_controls::ID {
            self.spotify_panel = Default::default();
        }
        self.apply_audio_plugins();
        if id == rencord::plugins::custom_rpc::ID {
            self.custom_rpc_refresh();
        }
        if id == rencord::plugins::fake_profile_themes::ID {
            self.hidden_themes_changed();
        }
    }

    /// Nothing to show: why, and the way back to everything.
    fn nothing_found(&mut self, ui: &mut Ui, t: &Theme, searching: bool) {
        ui.add_space(24.0);
        ui.vertical_centered(|ui| {
            let why = if searching { "No plugins match your search." } else { "No plugins match this filter." };
            ui.label(RichText::new(tr(why)).size(15.0).color(t.header_secondary));
            ui.add_space(10.0);
            if searching && Button::secondary("Clear search").size(Size::Sm).show(ui, t).clicked() {
                self.plugin_search.query.clear();
            }
            if self.plugin_search.filter != Filter::All && Button::secondary("Show all plugins").size(Size::Sm).show(ui, t).clicked() {
                self.plugin_search.filter = Filter::All;
            }
        });
    }
}

/// How many boxes at least `narrowest` wide fit side by side in `width`: three at most.
fn columns(width: f32, narrowest: f32) -> usize {
    (((width + GAP) / (narrowest + GAP)).floor() as usize).clamp(1, 3)
}

/// Room for `n` cells across the page, three (or fewer) to a row: each cell's rect. `cell` is
/// the narrowest they get, and their height.
fn grid(ui: &mut Ui, n: usize, cell: egui::Vec2) -> Vec<Rect> {
    let width = ui.available_width();
    let cols = columns(width, cell.x);
    let w = (width - GAP * (cols - 1) as f32) / cols as f32;
    let rows = n.div_ceil(cols);
    let (area, _) = ui.allocate_exact_size(vec2(width, rows as f32 * (cell.y + GAP)), Sense::hover());
    (0..n).map(|i| Rect::from_min_size(area.min + vec2((i % cols) as f32 * (w + GAP), (i / cols) as f32 * (cell.y + GAP)), vec2(w, cell.y))).collect()
}

/// A box or card's surface, lighter while the pointer is on it.
fn surface(p: &Painter, t: &Theme, rect: Rect, hover: f32) {
    p.rect_filled(rect, 8.0, t.bg_secondary);
    if hover > 0.0 {
        p.rect_filled(rect, 8.0, overlay(0.05 * hover));
    }
    p.rect_stroke(rect.shrink(0.5), 8.0, Stroke::new(1.0_f32, overlay(0.06 + 0.1 * hover)));
}

/// `job` laid out in `rows` lines at most, "…" where it's cut.
fn fit(ui: &Ui, mut job: LayoutJob, rows: usize) -> Arc<Galley> {
    job.wrap.max_rows = rows;
    job.wrap.overflow_character = Some('…');
    ui.fonts(|f| f.layout_job(job))
}

/// `job` on one line, as large as it fits: in `size`, or the first of `smaller` with room for
/// it. Cut in `size` where none is small enough.
fn on_a_line(ui: &Ui, size: f32, smaller: &[f32], job: impl Fn(f32) -> LayoutJob) -> Arc<Galley> {
    let line = |size: f32| {
        let mut job = job(size);
        job.wrap.break_anywhere = true;
        fit(ui, job, 1)
    };
    let largest = line(size);
    if !largest.elided {
        return largest;
    }
    smaller.iter().map(|size| line(*size)).find(|line| !line.elided).unwrap_or(largest)
}

/// A plugin's icon on a tile: in the accent colour while the plugin is on.
pub(super) fn icon_tile(ui: &Ui, t: &Theme, tile: Rect, id: Id, e: &Entry) {
    let on = follow(ui.ctx(), id, e.on(), 0.15);
    let p = ui.painter();
    p.rect_filled(tile, tile.width() / 4.0, overlay(0.14).lerp_to_gamma(t.accent, on));
    p.text(tile.center(), Align2::CENTER_CENTER, plugin_icons::of(e), icon_font(tile.width() / 2.0), t.interactive_normal.lerp_to_gamma(Color32::WHITE, on));
}

/// The front of the page: the plugins that are on, then a box for each category and one for
/// the plugins from files. What was clicked.
fn front(ui: &mut Ui, t: &Theme, entries: &[Entry], external: &rencord::wasm::External) -> Option<Pick> {
    let mut picked = None;
    let mut on: Vec<&Entry> = entries.iter().filter(|e| e.on()).collect();
    if !on.is_empty() {
        on.sort_by_cached_key(|e| e.title.to_lowercase());
        group(ui, t, "Enabled");
        picked = pills(ui, t, &on);
        ui.add_space(20.0);
        group(ui, t, "Categories");
    }
    let sections: Vec<Section> = Category::ALL.into_iter().map(Section::Category).chain([Section::External]).collect();
    for (section, rect) in sections.iter().zip(grid(ui, sections.len(), BOX)) {
        let (total, enabled) = match section {
            Section::Category(c) => {
                let mine = entries.iter().filter(|e| e.meta.category == *c);
                (mine.clone().count(), mine.filter(|e| e.on()).count())
            }
            Section::External => (external.entries().len(), external.entries().iter().filter(|e| e.enabled()).count()),
        };
        if section_box(ui, t, rect, *section, total, enabled) {
            picked = Some(Pick::Section(*section));
        }
    }
    picked
}

/// What a part of the front is called.
fn group(ui: &mut Ui, t: &Theme, name: &str) {
    ui.label(RichText::new(tr(name)).font(bold_font(16.0)).color(t.header_primary));
    ui.add_space(8.0);
}

/// The plugins that are on, side by side in two rows at most; where that isn't room enough,
/// the last one says how many more there are.
fn pills(ui: &mut Ui, t: &Theme, on: &[&Entry]) -> Option<Pick> {
    const ICON: f32 = 26.0;
    const SPACE: f32 = 8.0;
    let width = ui.available_width();
    let named = |ui: &Ui, name: String| on_a_line(ui, 14.0, &[], |size| LayoutJob::simple(name.clone(), medium(size), t.text_normal, width - 2.0 * 10.0 - ICON));
    let names: Vec<Arc<Galley>> = on.iter().map(|e| named(ui, e.title.clone())).collect();
    let wide = |g: &Arc<Galley>| (g.size().x + 2.0 * 10.0 + ICON).ceil();
    let more = |ui: &Ui, left: usize| named(ui, format!("+{left}"));
    let widths: Vec<f32> = names.iter().map(&wide).collect();
    let (places, rest) = in_rows(&widths, width, SPACE, more(ui, on.len()).size().x.ceil() + 2.0 * 10.0);
    let rows = rest.or(places.last().copied()).map_or(0, |(row, _)| row + 1);
    let (area, _) = ui.allocate_exact_size(vec2(width, rows as f32 * (PILL_H + SPACE) - SPACE), Sense::hover());
    let at = |(row, x): (usize, f32), w: f32| Rect::from_min_size(area.min + vec2(x, row as f32 * (PILL_H + SPACE)), vec2(w, PILL_H));
    let pill = |rect: Rect, id: Id, name: &str| {
        let resp = ui.interact(rect, id, Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        super::a11y(&resp, WidgetType::Button, name);
        let hover = follow(ui.ctx(), id.with("hover"), resp.hovered(), 0.12);
        ui.painter().rect_filled(rect, 8.0, overlay(0.08 + 0.08 * hover));
        resp.clicked()
    };
    let mut picked = None;
    for (e, (name, place)) in on.iter().zip(names.into_iter().zip(&places)) {
        let rect = at(*place, wide(&name));
        if pill(rect, Id::new(("plugin_pill", e.meta.id)), &e.title) {
            picked = Some(Pick::Plugin(e.meta.id));
        }
        ui.painter().text(pos2(rect.left() + 10.0 + 8.0, rect.center().y), Align2::CENTER_CENTER, plugin_icons::of(e), icon_font(16.0), t.accent);
        ui.painter().galley(pos2(rect.left() + 10.0 + ICON, rect.center().y - name.size().y / 2.0), name, t.text_normal);
    }
    if let Some(place) = rest {
        let text = more(ui, on.len() - places.len());
        let rect = at(place, text.size().x.ceil() + 2.0 * 10.0);
        if pill(rect, Id::new("plugin_pill_more"), tr("Show All")) {
            picked = Some(Pick::Enabled);
        }
        ui.painter().galley(rect.center() - text.size() / 2.0, text, t.text_normal);
    }
    picked
}

/// Where things `widths` wide go in two rows at most of `room`, `space` apart: each one's row
/// and left edge. Those that don't fit are left out; then there's also the place of the one that
/// says so, `more` wide.
#[allow(clippy::type_complexity)]
fn in_rows(widths: &[f32], room: f32, space: f32, more: f32) -> (Vec<(usize, f32)>, Option<(usize, f32)>) {
    let mut places: Vec<(usize, f32)> = Vec::new();
    let (mut row, mut x) = (0, 0.0);
    for &w in widths {
        if x > 0.0 && x + w > room {
            if row == 1 {
                // (The last ones make room for it.)
                while x + more > room && places.last().is_some_and(|(row, _)| *row == 1) {
                    x = places.pop().map_or(0.0, |(_, left)| left);
                }
                return (places, Some((1, x)));
            }
            (row, x) = (1, 0.0);
        }
        places.push((row, x));
        x += w + space;
    }
    (places, None)
}

/// A category's box: its icon, name, what's in it and how many are on.
fn section_box(ui: &mut Ui, t: &Theme, rect: Rect, section: Section, total: usize, enabled: usize) -> bool {
    let (name, blurb, glyph) = about(section);
    let id = Id::new(("plugin_section", section));
    let resp = ui.interact(rect, id, Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
    super::a11y(&resp, WidgetType::Button, tr(name));
    let hover = follow(ui.ctx(), id.with("hover"), resp.hovered(), 0.12);
    let p = ui.painter();
    surface(p, t, rect, hover);
    let inner = rect.shrink(PAD);
    let badge = Rect::from_min_size(inner.min, vec2(36.0, 36.0));
    p.rect_filled(badge, 10.0, t.accent.gamma_multiply(0.18));
    p.text(badge.center(), Align2::CENTER_CENTER, glyph, icon_font(18.0), t.accent);
    let x = badge.right() + 12.0;
    let title = fit(ui, LayoutJob::simple(tr(name).to_string(), bold_font(16.0), t.header_primary, inner.right() - x), 1);
    p.galley(pos2(x, badge.center().y - title.size().y / 2.0), title, t.header_primary);
    let what = fit(ui, LayoutJob::simple(tr(blurb).to_string(), FontId::proportional(13.0), t.text_muted, inner.width()), 2);
    p.galley(pos2(inner.left(), badge.bottom() + 10.0), what, t.text_muted);
    // The counts, and an arrow beside them that nudges along under the pointer.
    let count = trf("Plugins: {total} · Enabled: {enabled}", &[("total", &total), ("enabled", &enabled)]);
    let count = fit(ui, LayoutJob::simple(count, FontId::proportional(12.0), t.header_secondary, inner.width() - 24.0), 1);
    let mid = inner.bottom() - count.size().y / 2.0;
    p.galley(pos2(inner.left(), mid - count.size().y / 2.0), count, t.header_secondary);
    let arrow = pos2(inner.right() - 6.0 + 3.0 * hover, mid);
    p.text(arrow, Align2::CENTER_CENTER, icon::CHEVRON_SMALL_RIGHT, icon_font(14.0), if hover > 0.5 { t.interactive_hover } else { t.interactive_normal });
    resp.clicked()
}

/// Above an open category: the way back, its icon and name, what's in it.
fn back_row(ui: &mut Ui, t: &Theme, section: Section) -> bool {
    let (name, blurb, glyph) = about(section);
    let mut back = false;
    ui.horizontal(|ui| {
        back = Button::secondary("Back").icon(icon::ARROW_LEFT).size(Size::Sm).show(ui, t).clicked();
        ui.add_space(8.0);
        ui.label(RichText::new(glyph).font(icon_font(18.0)).color(t.accent));
        ui.label(RichText::new(tr(name)).font(bold_font(18.0)).color(t.header_primary));
    });
    ui.add_space(4.0);
    ui.label(RichText::new(tr(blurb)).color(t.text_muted));
    ui.add_space(12.0);
    back
}

/// Plugins as cards, three to a row; `with_category` names each one's
/// category (in search results).
#[allow(clippy::too_many_arguments)]
fn cards(ui: &mut Ui, t: &Theme, search: &plugin_search::PluginSearch, entries: &[Entry], hits: &[Hit], words: &[String], with_category: bool, asked: &mut Asked) {
    for (hit, rect) in hits.iter().zip(grid(ui, hits.len(), CARD)) {
        if !ui.is_rect_visible(rect) {
            continue;
        }
        let (i, e) = (hit.index, &entries[hit.index]);
        let (open, toggled) = card(ui, t, rect, e, hit, words, with_category);
        if open {
            asked.window = Some(e.meta.id);
        }
        if let Some(on) = toggled {
            asked.toggles.push((i, on));
        }
        // Picked from the suggestions: a ring that fades.
        let glow = search.glow(ui.ctx(), e.meta.id);
        if glow > 0.0 {
            ui.painter().rect_stroke(rect.shrink(1.0), 7.0, Stroke::new(2.0_f32, t.accent.gamma_multiply(glow)));
        }
    }
}

/// A plugin's card: its icon and name, who made it, what it does (and the
/// setting the search found), and its switch. Returns whether it was clicked
/// (to open its window) and the switch's new state if it was flipped.
fn card(ui: &mut Ui, t: &Theme, rect: Rect, e: &Entry, hit: &Hit, words: &[String], with_category: bool) -> (bool, Option<bool>) {
    let id = Id::new(("plugin_card", e.meta.id));
    let resp = ui.interact(rect, id, Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
    super::a11y(&resp, WidgetType::Button, &e.title);
    let hover = follow(ui.ctx(), id.with("hover"), resp.hovered(), 0.12);
    surface(ui.painter(), t, rect, hover);
    let inner = rect.shrink(PAD);
    let tile = Rect::from_min_size(inner.min, vec2(40.0, 40.0));
    icon_tile(ui, t, tile, id.with("on"), e);

    // Its name and who made it, beside the icon.
    let x = tile.right() + 12.0;
    let room = inner.right() - x;
    let name = on_a_line(ui, 16.0, &[15.0, 14.0], |size| plugin_search::marked(t, &e.title, words, true, medium(size), t.header_primary, room));
    let by = trf("by {authors}", &[("authors", &e.meta.authors.join(" & "))]);
    let credits = on_a_line(ui, 12.0, &[11.0], |size| plugin_search::marked(t, &by, words, false, FontId::proportional(size), t.text_muted, room));
    let strip = Rect::from_min_max(pos2(x, tile.center().y), pos2(inner.right(), tile.bottom() + 4.0));
    whole_on_hover(ui, strip, id.with("by"), &credits, &by);
    let p = ui.painter();
    p.galley(pos2(x, tile.top() + 10.0 - name.size().y / 2.0), name, t.header_primary);
    p.galley(pos2(x, tile.top() + 30.0 - credits.size().y / 2.0), credits, t.text_muted);

    // What it does, or why it stopped; under that, the setting the search found.
    let found = (hit.place == Place::Setting && !words.is_empty()).then(|| hit.settings.first().and_then(|&s| e.settings.defs().get(s))).flatten();
    let (text, color) = match &e.crashed {
        Some(why) => (tr(why), t.danger),
        None => (tr(e.meta.description), t.text_normal),
    };
    let what = fit(ui, plugin_search::marked(t, text, words, false, FontId::proportional(14.0), color, inner.width()), if found.is_some() { 2 } else { 3 });
    let top = tile.bottom() + 10.0;
    whole_on_hover(ui, Rect::from_min_size(pos2(inner.left(), top), what.size()), id.with("what"), &what, text);
    let p = ui.painter();
    let under = top + what.size().y + 2.0;
    p.galley(pos2(inner.left(), top), what, color);
    if let Some(def) = found {
        let line = trf("Setting: {name}", &[("name", &tr(def.label))]);
        let line = fit(ui, plugin_search::marked(t, &line, words, false, FontId::proportional(13.0), t.header_secondary, inner.width()), 1);
        p.galley(pos2(inner.left(), under), line, t.header_secondary);
    }

    // The bottom line: where it's from, whether it has settings, and its switch (over the card,
    // so it takes its own clicks).
    let switch = Rect::from_min_size(inner.max - SWITCH, SWITCH);
    let mid = switch.center().y;
    let mut right = switch.left() - 10.0;
    if !e.settings.defs().is_empty() {
        p.text(pos2(right - 9.0, mid), Align2::CENTER_CENTER, icon::SETTINGS, icon_font(18.0), if hover > 0.5 { t.interactive_hover } else { t.interactive_normal });
        right -= 28.0;
    }
    let category = with_category.then(|| tr(about(Section::Category(e.meta.category)).0));
    let from: Vec<&str> = category.into_iter().chain(about_port(e)).collect();
    let from = fit(ui, LayoutJob::simple(from.join(" · "), FontId::proportional(12.0), t.text_muted, right - inner.left()), 1);
    p.galley(pos2(inner.left(), mid - from.size().y / 2.0), from, t.text_muted);
    let mut on = e.on();
    let flip = ui.interact(switch, id.with("switch"), Sense::click());
    flip.widget_info(|| WidgetInfo::selected(WidgetType::Checkbox, true, on, &e.title));
    let flipped = switch_in(ui, t, flip, &mut on).changed();
    (resp.clicked(), flipped.then_some(on))
}

/// The whole of a text that was cut, while the pointer is on it.
fn whole_on_hover(ui: &Ui, rect: Rect, id: Id, shown: &Galley, whole: &str) {
    if shown.elided {
        ui.interact(rect, id, Sense::hover()).on_hover_ui(|ui| {
            ui.set_max_width(320.0);
            ui.add(Label::new(whole).wrap());
        });
    }
}

/// The plugins from files: each one's switch, and the warning to confirm
/// before one runs.
fn external_plugins(ui: &mut Ui, t: &Theme, plugins: &mut rencord::wasm::External) {
    let mut scan = false;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
        scan = Button::secondary("Reload").size(Size::Sm).show(ui, t).clicked();
        if Button::secondary("Open Plugins Folder").size(Size::Sm).show(ui, t).clicked() {
            if let Some(dir) = crate::paths::config_dir().map(|d| d.join("plugins")) {
                let _ = std::fs::create_dir_all(&dir);
                open_folder(&dir);
            }
        }
    });
    if scan {
        if let Some(dir) = crate::paths::config_dir() {
            plugins.reload(&dir.join("plugins"));
        }
    }
    ui.add_space(8.0);
    // (A folder without both files isn't listed, so say what one holds.)
    note(ui, t, "A plugin is a folder with two files: manifest.json and plugin.wasm (a WebAssembly module).");
    if plugins.entries().is_empty() {
        note(ui, t, "Put a plugin's folder in RustCord's plugins folder, then press Reload.");
        return;
    }
    for index in 0..plugins.entries().len() {
        let entry = &plugins.entries()[index];
        let mut enable = false;
        let mut disable = false;
        ui.push_id(&entry.id, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(&entry.id).color(t.text_normal));
                if entry.enabled() {
                    disable = Button::secondary("Disable").size(Size::Sm).show(ui, t).clicked();
                } else if !entry.pending {
                    enable = Button::secondary("Enable").size(Size::Sm).show(ui, t).clicked();
                }
                if entry.failed {
                    ui.label(RichText::new(tr("Plugin disabled after an error.")).color(t.danger));
                }
            });
            if let Some(hash) = &entry.hash {
                ui.add(egui::Label::new(RichText::new(hash.as_str()).monospace().size(12.0).color(t.text_muted)).wrap().selectable(true));
            }
            if entry.pending {
                ui.label(RichText::new(tr("This plugin can read and change messages you send or edit, including private messages. Only enable plugins you trust.")).color(t.danger));
                ui.horizontal_wrapped(|ui| {
                    disable = Button::secondary("Cancel").size(Size::Sm).show(ui, t).clicked();
                    enable = Button::critical("Confirm").size(Size::Sm).show(ui, t).clicked();
                });
            }
        });
        if disable {
            plugins.disable(index);
        } else if enable {
            plugins.enable(index);
        }
        ui.add_space(8.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_hold_three_at_most_and_fewer_when_narrow() {
        let three = 3.0 * BOX.x + 2.0 * GAP;
        assert_eq!([2000.0, three, three - 1.0, 2.0 * BOX.x + GAP - 1.0, 50.0].map(|w| columns(w, BOX.x)), [3, 3, 2, 1, 1]);
    }

    #[test]
    fn what_has_no_room_in_two_rows_is_counted() {
        let places = |n: usize| in_rows(&vec![40.0; n], 100.0, 10.0, 20.0);
        assert_eq!(places(0), (vec![], None));
        assert_eq!(places(4), (vec![(0, 0.0), (0, 50.0), (1, 0.0), (1, 50.0)], None));
        // (The fourth makes room for "+2".)
        assert_eq!(places(5), (vec![(0, 0.0), (0, 50.0), (1, 0.0)], Some((1, 50.0))));
        // One as wide as the page has a row to itself, or none.
        assert_eq!(in_rows(&[100.0, 40.0], 100.0, 10.0, 20.0), (vec![(0, 0.0), (1, 0.0)], None));
        assert_eq!(in_rows(&[40.0, 100.0, 40.0], 100.0, 10.0, 20.0), (vec![(0, 0.0)], Some((1, 0.0))));
    }

    #[test]
    fn every_category_has_its_own_name_and_icon() {
        let sections: Vec<Section> = Category::ALL.into_iter().map(Section::Category).chain([Section::External]).collect();
        let names: std::collections::HashSet<_> = sections.iter().map(|s| about(*s).0).collect();
        let icons: std::collections::HashSet<_> = sections.iter().map(|s| about(*s).2).collect();
        assert_eq!(names.len(), sections.len());
        assert_eq!(icons.len(), sections.len());
    }
}
