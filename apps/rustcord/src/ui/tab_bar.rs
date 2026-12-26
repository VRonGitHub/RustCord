//! Discord's channel tabs: the app's side (following navigation, opening and
//! closing) and the bar in the title bar. The tabs themselves are `tabs.rs`.

use super::guild_menu::{draw_menu, item, Row};
use super::*;
use crate::app::FAVORITES;
use crate::features::StorePage;
use crate::tabs::{Page, Place, Visit, MAX};
use discord::model::{channel_kind, Id};
use egui::{Key, Pos2};

const GAP: f32 = 4.0;
const MIN_WIDTH: f32 = 96.0;
const MAX_WIDTH: f32 = 200.0;
const HEIGHT: f32 = 26.0;
/// Title bar left free after the tabs, to drag the window by.
const DRAG_ROOM: f32 = 40.0;
/// Dropping a tab this close to the window's right edge opens it beside the chat.
const SPLIT_EDGE: f32 = 240.0;

/// What the screen knows about the tabs; nothing of it is saved.
#[derive(Default)]
pub struct TabUi {
    /// Where the app was at the last frame: only a change moves the tabs.
    seen: Option<Place>,
    /// The open context menu: its tab, where, and the frame it opened.
    menu: Option<(u64, Pos2, u64)>,
    drag: Option<u64>,
    offset: f32,
    /// The tab last scrolled into view.
    shown: u64,
    /// The quick switcher was opened by "New Tab": what it picks gets one.
    pub pick: bool,
    /// A Ctrl / middle click in a list, opened after the frame's drawing.
    pub wanted: std::cell::Cell<Option<Wanted>>,
}

/// Something to open in a tab of its own.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Wanted {
    Channel(Id),
    /// A server, or Home.
    Server(Option<Id>),
}

/// Whether this click on a row asked for a new tab (Ctrl / Cmd + click or
/// the middle button), which it then records. The row's own click is off.
pub fn tab_click(resp: &egui::Response, wanted: &std::cell::Cell<Option<Wanted>>, what: Wanted) -> bool {
    if resp.hovered() {
        super::autoscroll::leave_middle_button(&resp.ctx, resp.rect);
    }
    let asked = resp.middle_clicked() || (resp.clicked() && resp.ctx.input(|i| i.modifiers.command));
    if asked {
        wanted.set(Some(what));
    }
    asked
}

/// One tab as drawn.
struct View {
    id: u64,
    pinned: bool,
    active: bool,
    label: String,
    /// As `paint_place_icon` takes it.
    icon: Option<String>,
    server: Option<String>,
    mentions: u32,
    unread: bool,
}

/// A tab's widget.
pub(super) fn tab_id(tab: u64) -> egui::Id {
    egui::Id::new(("channel_tab", tab))
}

/// An icon before a place's name: a picture's address, or "glyph:…",
/// "acronym:…", "discover:" or "logo:".
pub(super) fn paint_place_icon(ui: &mut Ui, t: &Theme, r: Rect, icon: &str) {
    if let Some(a) = icon.strip_prefix("acronym:") {
        ui.painter().rect_filled(r, 4.0, Color32::from_rgb(15, 15, 29));
        ui.painter().with_clip_rect(r.intersect(ui.clip_rect())).text(r.center(), Align2::CENTER_CENTER, a, crate::style::medium(6.0), t.text_normal);
    } else if let Some(g) = icon.strip_prefix("glyph:") {
        paint_icon(ui.painter(), r, g, t.interactive_normal);
    } else if icon == "discover:" {
        egui::Image::new(add_server::tinted_svg("title-discover", add_server::RAIL_DISCOVER, t.interactive_normal)).paint_at(ui, r);
    } else if icon == "logo:" {
        let c = t.interactive_normal;
        let rgb = (c.r() as u32) << 16 | (c.g() as u32) << 8 | c.b() as u32;
        egui::Image::new(brand_icons::discord_logo(rgb)).paint_at(ui, r);
    } else {
        egui::Image::new(icon).rounding(4.0).paint_at(ui, r);
    }
}

impl RustCord {
    /// The menu rows that open `channel` in a tab, or beside the chat.
    pub(super) fn tab_rows<A>(&self, channel: Id, new: A, split: A) -> Vec<Row<A>> {
        let mut rows = vec![item(None, crate::i18n::tr("Open in New Tab"), new)];
        if Some(channel) != self.current_channel {
            rows.push(item(None, crate::i18n::tr("Open in Split View"), split));
        }
        rows
    }

    /// Where the app is now.
    pub(crate) fn place_here(&self) -> Place {
        let page = if self.discover.is_some() {
            Some(Page::Discover)
        } else if self.current_guild.is_none() && (self.current_channel.is_none() || self.friends_open) {
            Some(match self.store_page {
                _ if self.requests_open => Page::Requests,
                Some(StorePage::Nitro) => Page::Nitro,
                Some(StorePage::Shop) => Page::Shop,
                Some(StorePage::Quests) => Page::Quests,
                None => Page::Friends,
            })
        } else {
            None
        };
        match page {
            Some(_) => Place { page, ..Default::default() },
            None => Place { guild: self.current_guild, channel: self.current_channel, page },
        }
    }

    pub(super) fn tabs_changed(&self) {
        self.nav_dirty.set(Some(std::time::Instant::now()));
    }

    fn tabs_full_toast(&mut self) {
        self.toast(crate::i18n::trf("You can have up to {count} tabs open. Close one to open another.", &[("count", &MAX)]), true);
    }

    /// Once a frame: the active tab follows the app, and clicks that asked
    /// for a new tab get theirs.
    pub fn track_navigation(&mut self) {
        // (Until READY has put you back, "here" is nowhere in particular.)
        if self.restore_nav.is_some() {
            return;
        }
        if let Some(what) = self.tab_ui.wanted.take() {
            self.open_in_new_tab(what);
        }
        let here = self.place_here();
        if self.tab_ui.seen == Some(here) {
            if self.switcher.is_none() {
                self.tab_ui.pick = false;
            }
            return;
        }
        // At start, a tab left on a page (which nav.json doesn't keep) goes
        // back to it.
        let first = self.tab_ui.seen.replace(here).is_none();
        if first && here.page == Some(Page::Friends) && self.tabs.active().is_some_and(|t| t.place().page.is_some()) {
            return self.show_active_tab();
        }
        if std::mem::take(&mut self.tab_ui.pick) {
            self.keep_tab_scroll();
            if self.tabs.open(here, true).is_none() {
                self.tabs.visit(here);
                self.tabs_full_toast();
            }
        } else {
            match self.tabs.visit(here) {
                Visit::Same => return,
                Visit::Unpinned => self.toast(crate::i18n::trf("Unpinned this tab because you have the maximum of {count} tabs open.", &[("count", &MAX)]), false),
                Visit::Moved | Visit::Switched => {}
            }
        }
        self.tabs_changed();
    }

    /// Note where the active tab's chat is scrolled to, before leaving it.
    fn keep_tab_scroll(&mut self) {
        if let Some(tab) = self.tabs.active_mut() {
            tab.scroll = tab.place().channel.map(|c| (c, self.scroll_marks.borrow().get(&c).copied()));
        }
    }

    /// Whether a place in a tab's history can still be gone to.
    fn place_exists(&self, p: Place) -> bool {
        p.guild.is_none_or(|g| g == FAVORITES || self.store.guilds.contains_key(&g)) && p.channel.is_none_or(|c| self.store.channels.contains_key(&c))
    }

    fn show_place(&mut self, place: Place) {
        self.guild_pages.open = None;
        self.discover = None;
        match place.page {
            Some(Page::Discover) => self.open_discover(),
            Some(page) => {
                self.current_guild = None;
                self.select_channel(None);
                self.friends_open = true;
                match page {
                    Page::Requests => self.open_message_requests(),
                    Page::Nitro => self.open_store_page(StorePage::Nitro),
                    Page::Shop => self.open_store_page(StorePage::Shop),
                    Page::Quests => self.open_store_page(StorePage::Quests),
                    Page::Friends | Page::Discover => {
                        self.requests_open = false;
                        self.store_page = None;
                    }
                }
            }
            None => {
                // A server you've left: home. A channel that's gone: its server.
                let guild = place.guild.filter(|&g| g == FAVORITES || self.store.guilds.contains_key(&g));
                match place.channel.filter(|c| guild == place.guild && self.store.channels.contains_key(c)) {
                    Some(c) => {
                        self.current_guild = guild;
                        self.select_channel(Some(c));
                    }
                    None => self.select_guild(guild),
                }
            }
        }
    }

    /// Bring the active tab's place (and scroll position) to the screen.
    fn show_active_tab(&mut self) {
        let Some(tab) = self.tabs.active() else { return };
        let (place, scroll) = (tab.place(), tab.scroll.filter(|s| Some(s.0) == tab.place().channel));
        if let Some((c, mark)) = scroll {
            let mut marks = self.scroll_marks.borrow_mut();
            match mark {
                Some(m) => marks.insert(c, m),
                None => marks.remove(&c),
            };
        }
        let same = self.current_channel == place.channel;
        self.show_place(place);
        // (Two tabs on one channel: opening it again wouldn't move the chat.)
        if let Some((c, mark)) = scroll.filter(|_| same) {
            match mark {
                Some((m, off)) => self.scroll_restore.set(Some((c, m, off, 0))),
                None => self.scroll_to_present(c),
            }
        }
        // The tab now says where it really is, should its channel be gone.
        let here = self.place_here();
        self.tab_ui.seen = Some(here);
        self.tabs.visit(here);
        self.subscribe_beside();
    }

    pub fn switch_tab(&mut self, id: u64) {
        self.keep_tab_scroll();
        if self.tabs.activate(id) {
            self.show_active_tab();
            self.tabs_changed();
        }
    }

    /// Switch to a tab already on `channel`, if there is another one.
    pub(crate) fn switch_to_tab_of(&mut self, channel: Id) -> bool {
        if self.current_channel == Some(channel) {
            return false;
        }
        let found = self.tabs.all().iter().find(|t| t.place().channel == Some(channel)).map(|t| t.id);
        found.map(|id| self.switch_tab(id)).is_some()
    }

    pub fn close_tab(&mut self, id: u64) {
        let front = id == self.tabs.active_id();
        if self.tabs.close(id) {
            if front {
                self.show_active_tab();
            }
            self.tabs_changed();
        }
    }

    fn close_tabs(&mut self, id: u64, right: bool) {
        let front = self.tabs.active_id();
        self.keep_tab_scroll();
        self.tabs.close_many(id, right);
        if self.tabs.active_id() != front {
            self.show_active_tab();
        }
        self.tabs_changed();
    }

    pub fn reopen_tab(&mut self) {
        self.keep_tab_scroll();
        match self.tabs.reopen() {
            Some(_) => {
                self.show_active_tab();
                self.tabs_changed();
            }
            None if self.tabs.is_full() => self.tabs_full_toast(),
            None => {}
        }
    }

    fn duplicate_tab(&mut self, id: u64) {
        self.keep_tab_scroll();
        match self.tabs.duplicate(id) {
            Some(_) => {
                self.show_active_tab();
                self.tabs_changed();
            }
            None => self.tabs_full_toast(),
        }
    }

    pub fn toggle_tab_pin(&mut self, id: u64) {
        if let Some(pinned) = self.tabs.get(id).map(|t| t.pinned) {
            self.tabs.set_pinned(id, !pinned);
            self.tabs_changed();
        }
    }

    /// Discord's "Open in New Tab": behind the one in front.
    pub(crate) fn open_in_new_tab(&mut self, what: Wanted) {
        let place = match what {
            Wanted::Channel(c) => {
                let Some(channel) = self.store.channels.get(&c) else { return };
                let guild = if self.current_guild == Some(FAVORITES) { Some(FAVORITES) } else { channel.guild_id };
                Place { guild, channel: Some(c), page: None }
            }
            Wanted::Server(guild) => {
                let remembered = self.last_channel.get(&guild).copied().filter(|&c| self.store.can_open_unasked(c));
                match remembered.or_else(|| guild.and_then(|_| self.store.first_text_channel(guild))) {
                    Some(c) => Place { guild, channel: Some(c), page: None },
                    None if guild.is_some() => Place { guild, ..Default::default() },
                    None => Place { page: Some(Page::Friends), ..Default::default() },
                }
            }
        };
        if self.tabs.open(place, false).is_none() {
            return self.tabs_full_toast();
        }
        self.tabs_changed();
    }

    /// Title bar arrows: back or forward in the active tab's history, past
    /// places that no longer exist.
    pub fn navigate_history(&mut self, forward: bool) {
        let step = if forward { 1 } else { -1 };
        let mut skipped = 0;
        let target = loop {
            match self.tabs.step(step) {
                Some(p) if self.place_exists(p) => break p,
                Some(_) => skipped += 1,
                None => {
                    for _ in 0..skipped {
                        self.tabs.step(-step);
                    }
                    return;
                }
            }
        };
        self.show_place(target);
        self.tab_ui.seen = Some(self.place_here());
        self.tabs_changed();
    }

    pub fn can_go_back(&self) -> bool {
        self.tabs.can_step(-1)
    }

    /// The channel open beside this tab's chat (split view), if it can show.
    pub(crate) fn beside_channel(&self) -> Option<Id> {
        let c = self.tabs.active()?.beside?;
        let shows = Some(c) != self.current_channel && self.store.channels.get(&c).is_some_and(|ch| !self.store.is_hidden(ch));
        shows.then_some(c)
    }

    pub(crate) fn open_beside(&mut self, channel: Id) {
        if let Some(tab) = self.tabs.active_mut() {
            tab.beside = Some(channel);
            self.thread_panel = None;
            self.tabs_changed();
            self.subscribe_beside();
        }
    }

    /// The × of the chat beside: the thread's, else the split view's.
    pub(crate) fn close_beside(&mut self, channel: Id) {
        if self.thread_panel == Some(channel) {
            self.thread_panel = None;
        } else if let Some(tab) = self.tabs.active_mut() {
            tab.beside = None;
            self.tabs_changed();
        }
    }

    /// New messages of the chat beside arrive only once Discord is told it's
    /// being looked at.
    pub(crate) fn subscribe_beside(&mut self) {
        let Some(c) = self.tabs.active().and_then(|t| t.beside).and_then(|c| self.store.channels.get(&c)) else { return };
        let new = match c.guild_id {
            None => self.subs.open_dm(c.id),
            Some(g) if !self.store.unavailable_guilds.contains(&g) => self.subs.open(g, None),
            Some(_) => None,
        };
        self.subscribe(new);
    }

    fn tab_view(&self, ctx: &egui::Context, tab: &crate::tabs::Tab) -> View {
        let p = tab.place();
        let active = tab.id == self.tabs.active_id();
        let guild = p.guild.and_then(|g| self.store.guilds.get(&g));
        let guild_icon = |g: &crate::store::GuildState| g.guild.icon_url(32).unwrap_or_else(|| format!("acronym:{}", acronym(&g.guild.name)));
        let channel = p.channel.and_then(|c| self.store.channels.get(&c));
        let (label, icon) = if let Some(page) = p.page {
            let (icon, name) = match page {
                Page::Friends => (format!("glyph:{}", icon::FRIENDS), "Friends"),
                Page::Requests => (format!("glyph:{}", icon::MAIL), "Message Requests"),
                Page::Nitro => (format!("glyph:{}", icon::NITRO), "Nitro"),
                Page::Shop => (format!("glyph:{}", icon::SHOP), "Shop"),
                Page::Quests => (format!("glyph:{}", icon::QUESTS), "Quests"),
                Page::Discover => ("discover:".into(), "Discover"),
            };
            (crate::i18n::tr(name).to_string(), Some(icon))
        } else if let Some(c) = channel {
            let icon = if p.guild == Some(FAVORITES) {
                Some(format!("glyph:{}", icon::STAR))
            } else if c.kind == channel_kind::DM {
                c.recipients.first().map(|u| u.avatar_or_default(32))
            } else if c.kind == channel_kind::GROUP_DM {
                Some(group_dm_icon(ctx, c, 32))
            } else {
                c.guild_id.and_then(|g| self.store.guilds.get(&g)).map(guild_icon)
            };
            (self.store.label(c), icon)
        } else if p.channel.is_none() && guild.is_some() {
            (guild.map(|g| g.guild.name.clone()).unwrap_or_default(), guild.map(guild_icon))
        } else {
            (crate::i18n::tr("Unknown").to_string(), None)
        };
        // (The tab in front is being read: no badges, as in Discord.)
        let id = p.channel.filter(|_| !active);
        let mentions = id.map_or(0, |c| self.store.mentions(c));
        let muted = |c: Id| self.store.channel_muted(c) || channel.and_then(|ch| ch.guild_id).is_some_and(|g| self.store.guild_muted(g));
        let unread = mentions == 0 && id.is_some_and(|c| !muted(c) && self.store.is_unread(c));
        View { id: tab.id, pinned: tab.pinned, active, label, icon, server: guild.map(|g| g.guild.name.clone()), mentions, unread }
    }

    /// Whether the title bar shows the tabs instead of where you are.
    pub(super) fn tab_bar_shown(&self) -> bool {
        self.screen == Screen::Main && (self.tabs.len() > 1 || (self.prefs.channel_tabs_always && self.tabs.len() == 1))
    }

    /// The tabs, in `area` of the title bar.
    pub(super) fn tab_bar(&mut self, ui: &mut Ui, area: Rect) {
        let t = self.theme.clone();
        let ctx = ui.ctx().clone();
        let views: Vec<View> = self.tabs.all().iter().map(|tab| self.tab_view(&ctx, tab)).collect();
        let n = views.len() as f32;
        let room = (area.width() - DRAG_ROOM - HEIGHT - GAP).max(MIN_WIDTH);
        let width = ((room - GAP * (n - 1.0)) / n).clamp(MIN_WIDTH, MAX_WIDTH);
        let total = n * (width + GAP) - GAP;
        let strip = Rect::from_min_size(pos2(area.left(), area.center().y - HEIGHT / 2.0), vec2(total.min(room), HEIGHT));
        let step = width + GAP;
        let ui_state = &mut self.tab_ui;
        if ui.rect_contains_pointer(strip) {
            ui_state.offset -= ctx.input(|i| i.smooth_scroll_delta.x + i.smooth_scroll_delta.y);
        }
        let active = views.iter().position(|v| v.active).unwrap_or(0);
        if ui_state.shown != views.get(active).map_or(0, |v| v.id) {
            ui_state.shown = views.get(active).map_or(0, |v| v.id);
            let left = active as f32 * step;
            ui_state.offset = ui_state.offset.clamp(left + width - strip.width(), left.max(left + width - strip.width()));
        }
        ui_state.offset = ui_state.offset.clamp(0.0, (total - strip.width()).max(0.0));
        let offset = ui_state.offset;

        let (mut switch, mut close, mut menu, mut dropped) = (None, None, None, None);
        for (i, v) in views.iter().enumerate() {
            let r = Rect::from_min_size(pos2(strip.left() + i as f32 * step - offset, strip.top()), vec2(width, HEIGHT));
            let visible = r.intersect(strip);
            if visible.width() <= 0.0 {
                continue;
            }
            let resp = ui.interact(visible, tab_id(v.id), Sense::click_and_drag()).on_hover_cursor(egui::CursorIcon::PointingHand);
            let hovered = ui.rect_contains_pointer(visible);
            // (Its middle click closes: no autoscroll from here.)
            if hovered {
                super::autoscroll::leave_middle_button(&ctx, visible);
            }
            let p = ui.painter().with_clip_rect(strip);
            if v.active || hovered {
                p.rect_filled(r, 6.0, if v.active { t.bg_selected } else { t.bg_hover });
            }
            let colour = if v.active { t.header_primary } else if v.unread || v.mentions > 0 || hovered { t.text_normal } else { t.interactive_normal };
            let mut x = r.left() + 8.0;
            if v.pinned {
                paint_icon(&p, Rect::from_center_size(pos2(x + 6.0, r.center().y), vec2(12.0, 12.0)), icon::PIN, colour);
                x += 16.0;
            } else if let Some(icon_url) = &v.icon {
                let at = Rect::from_center_size(pos2(x + 8.0, r.center().y), vec2(16.0, 16.0));
                let clip = ui.clip_rect();
                ui.set_clip_rect(strip.intersect(clip));
                paint_place_icon(ui, &t, at, icon_url);
                ui.set_clip_rect(clip);
                x += 22.0;
            }
            // Pinned tabs have a menu button where the others have their ×.
            let button = v.pinned || views.len() > 1;
            let button = button && (v.active || hovered);
            let mut right = r.right() - 6.0;
            if button {
                let b = Rect::from_center_size(pos2(right - 9.0, r.center().y), vec2(18.0, 18.0));
                let (glyph, tip) = if v.pinned { (icon::MORE, "Tab actions") } else { (icon::CLOSE, "Close Tab") };
                if strip.contains_rect(b) {
                    let br = ui.interact(b, egui::Id::new(("channel_tab_button", v.id)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
                    if br.hovered() {
                        p.rect_filled(b, 4.0, t.bg_hover);
                    }
                    p.text(b.center(), Align2::CENTER_CENTER, glyph, icon_font(10.0), colour);
                    if br.clicked() {
                        if v.pinned {
                            menu = Some((v.id, pos2(b.left(), r.bottom() + 4.0)));
                        } else {
                            close = Some(v.id);
                        }
                    }
                    br.on_hover_text(crate::i18n::tr(tip));
                }
                right -= 20.0;
            }
            if v.mentions > 0 {
                let w = if v.mentions > 9 { 24.0 } else { 16.0 };
                let badge = Rect::from_center_size(pos2(right - w / 2.0, r.center().y), vec2(w, 16.0));
                p.rect_filled(badge, 8.0, t.danger);
                let count = if v.mentions > 999 { "1k+".to_string() } else { v.mentions.to_string() };
                p.text(badge.center(), Align2::CENTER_CENTER, count, crate::style::medium(11.0), Color32::WHITE);
                right -= w + 4.0;
            } else if v.unread {
                p.circle_filled(pos2(right - 4.0, r.center().y), 4.0, t.header_primary);
                right -= 12.0;
            }
            let mut job = egui::text::LayoutJob::simple_singleline(v.label.clone(), crate::style::medium(14.0), colour);
            job.wrap = egui::text::TextWrapping::truncate_at_width((right - x).max(0.0));
            let galley = ui.fonts(|f| f.layout_job(job));
            p.galley(pos2(x, r.center().y - galley.size().y / 2.0), galley, colour);

            if resp.clicked() {
                switch = Some(v.id);
            }
            if resp.middle_clicked() {
                close = Some(v.id);
            }
            if resp.secondary_clicked() {
                menu = resp.interact_pointer_pos().map(|at| (v.id, at));
            }
            if resp.drag_started_by(egui::PointerButton::Primary) {
                self.tab_ui.drag = Some(v.id);
            }
            if resp.drag_stopped() {
                dropped = self.tab_ui.drag.take().zip(ctx.input(|i| i.pointer.latest_pos()));
            }
            if self.tab_ui.drag.is_none() {
                resp.on_hover_text(match &v.server {
                    Some(server) if *server != v.label => crate::i18n::trf("{channelName} in {guildName}", &[("channelName", &v.label), ("guildName", server)]),
                    _ => v.label.clone(),
                });
            }
        }

        // "+": the quick switcher, its pick in a new tab.
        let plus = Rect::from_min_size(pos2(strip.right() + GAP, strip.top()), vec2(HEIGHT, HEIGHT));
        let full = self.tabs.is_full();
        let b = ui.interact(plus, egui::Id::new("channel_tab_new"), if full { Sense::hover() } else { Sense::click() });
        if b.hovered() && !full {
            ui.painter().rect_filled(plus, 6.0, t.bg_hover);
        }
        let c = if full { t.interactive_muted } else if b.hovered() { t.header_primary } else { t.interactive_normal };
        ui.painter().text(plus.center(), Align2::CENTER_CENTER, icon::ADD, icon_font(12.0), c);
        let new_tab = b.clicked();
        if full {
            b.on_hover_text(crate::i18n::trf("You can have up to {count} tabs open. Close one to open another.", &[("count", &MAX)]));
        } else {
            b.on_hover_text(crate::i18n::tr("New Tab"));
        }

        // A dragged tab: where it would land.
        let screen = ctx.screen_rect();
        let slot = |x: f32| ((x - strip.left() + offset) / step).floor().max(0.0) as usize;
        let beside = |at: Pos2| at.y > TITLE_BAR && at.x > screen.right() - SPLIT_EDGE;
        if let Some(at) = self.tab_ui.drag.and_then(|_| ctx.input(|i| i.pointer.latest_pos())) {
            ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
            if beside(at) {
                let half = Rect::from_min_max(pos2(screen.right() - SPLIT_EDGE, TITLE_BAR), screen.max);
                let layer = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::new("tab_split_hint")));
                layer.rect(half, 8.0, t.accent.gamma_multiply(0.15), Stroke::new(2.0_f32, t.accent));
                layer.text(half.center(), Align2::CENTER_CENTER, crate::i18n::tr("Open in Split View"), crate::style::medium(14.0), t.header_primary);
            } else if at.y <= TITLE_BAR {
                let x = strip.left() + slot(at.x).min(views.len() - 1) as f32 * step - offset + width / 2.0;
                ui.painter().hline((x - width / 2.0)..=(x + width / 2.0), strip.bottom() + 1.0, Stroke::new(2.0_f32, t.accent));
            }
        }

        if let Some((id, at)) = dropped {
            if beside(at) {
                if let Some(c) = self.tabs.get(id).and_then(|tab| tab.place().channel) {
                    self.open_beside(c);
                }
            } else if at.y <= TITLE_BAR && self.tabs.move_to(id, slot(at.x)) {
                self.tabs_changed();
            }
        }
        if let Some((id, at)) = menu {
            self.tab_ui.menu = Some((id, at, ctx.cumulative_pass_nr()));
        }
        if let Some(id) = close {
            self.close_tab(id);
        } else if let Some(id) = switch {
            self.switch_tab(id);
        }
        if new_tab {
            self.open_new_tab_picker(&ctx);
        }
    }

    /// "New Tab": the quick switcher, its pick in a tab of its own.
    pub(crate) fn open_new_tab_picker(&mut self, ctx: &egui::Context) {
        if self.tabs.is_full() {
            return self.tabs_full_toast();
        }
        self.open_switcher(ctx);
        self.tab_ui.pick = true;
    }

    /// A tab's right-click menu (called every frame).
    pub(super) fn tab_menu_ui(&mut self, ctx: &egui::Context) {
        let Some((id, at, opened)) = self.tab_ui.menu else { return };
        let Some(tab) = self.tabs.get(id) else {
            self.tab_ui.menu = None;
            return;
        };
        #[derive(Clone, Copy)]
        enum Act {
            Pin,
            Duplicate,
            Split(Id),
            Close,
            CloseOthers,
            CloseRight,
        }
        let mut rows = vec![item(None, crate::i18n::tr(if tab.pinned { "Unpin Tab" } else { "Pin Tab" }), Act::Pin)];
        if !self.tabs.is_full() {
            rows.push(item(None, crate::i18n::tr("Duplicate Tab"), Act::Duplicate));
        }
        if let Some(c) = tab.place().channel.filter(|&c| Some(c) != self.current_channel && self.store.channels.contains_key(&c)) {
            rows.push(item(None, crate::i18n::tr("Open in Split View"), Act::Split(c)));
        }
        let mut closing = Vec::new();
        if self.tabs.len() > 1 {
            closing.push(item(None, crate::i18n::tr("Close Tab"), Act::Close));
        }
        if !self.tabs.closable(id, false).is_empty() {
            closing.push(item(None, crate::i18n::tr("Close Other Tabs"), Act::CloseOthers));
        }
        if !self.tabs.closable(id, true).is_empty() {
            closing.push(item(None, crate::i18n::tr("Close Tabs to the Right"), Act::CloseRight));
        }
        if !closing.is_empty() {
            rows.push(Row::Sep);
            rows.append(&mut closing);
        }
        let t = self.theme.clone();
        let mut picked = None;
        let mut rects = Vec::new();
        draw_menu(ctx, &t, egui::Id::new("channel_tab_menu"), at, &rows, 0, &mut picked, &mut rects);
        let outside = ctx.cumulative_pass_nr() > opened + 1
            && ctx.input(|i| i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|p| !rects.iter().any(|r: &Rect| r.contains(p))));
        if picked.is_some() || outside || ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.tab_ui.menu = None;
        }
        match picked {
            Some(Act::Pin) => self.toggle_tab_pin(id),
            Some(Act::Duplicate) => self.duplicate_tab(id),
            Some(Act::Split(c)) => self.open_beside(c),
            Some(Act::Close) => self.close_tab(id),
            Some(Act::CloseOthers) => self.close_tabs(id, false),
            Some(Act::CloseRight) => self.close_tabs(id, true),
            None => {}
        }
    }
}
