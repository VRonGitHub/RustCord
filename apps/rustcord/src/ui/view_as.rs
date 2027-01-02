//! "View Server As Role", as in Discord: the server as somebody sees it who
//! has only the roles you pick, with a bar over it to pick others, to go back
//! to the role settings or to stop.

use crate::app::RustCord;
use crate::i18n::{tr, trf};
use crate::store::RoleRank;
use crate::style::{bold_font, icon, icon_font, medium, rgb, POPOUT_SHADOW};
use discord::model::{Id, Role};
use eframe::egui::{self, pos2, vec2, Align2, Color32, CursorIcon, FontId, Frame, Key, Margin, Rect, Response, RichText, Sense, Stroke, TopBottomPanel, Ui};

/// The bar is this tall, and so is a role in the menu.
const BAR: f32 = 40.0;
const ROW: f32 = 40.0;
/// The menu is this wide and shows this many roles before it scrolls.
const MENU_W: f32 = 250.0;
const MENU_ROWS: f32 = 5.0;

/// The open menu of roles.
#[derive(Clone, Default)]
struct RoleMenu {
    query: String,
    /// The search box has had its focus.
    focused: bool,
}

/// What was clicked in the bar.
enum Did {
    /// "Back to Roles Settings".
    Back,
    /// "Disable".
    Stop,
    /// A role in the menu: the roles to view the server as now.
    Roles(Vec<Id>),
}

impl RustCord {
    /// Show the server as someone with only this role sees it.
    pub(super) fn view_server_as(&mut self, g: Id, role: Id) {
        // (@everyone's role has the server's ID, and everyone has it anyway.)
        self.view_server_as_roles(g, if role == g { Vec::new() } else { vec![role] });
    }

    fn view_server_as_roles(&mut self, g: Id, roles: Vec<Id>) {
        self.store.set_view_as(g, Some(roles));
        // The open channel stays as long as these roles can see it.
        let here = self.current_guild == Some(g)
            && self.current_channel.is_some_and(|c| self.store.can_open_unasked(c) && self.store.channels.get(&c).is_some_and(|ch| ch.guild_id == Some(g)));
        if !here {
            self.select_guild(Some(g));
        }
    }

    /// The bar over a server you view as other roles. Whether there is one.
    pub fn view_as_bar(&mut self, ctx: &egui::Context) -> bool {
        let Some(g) = self.current_guild else { return false };
        let Some(viewed) = self.store.viewed_roles(g).map(<[Id]>::to_vec) else { return false };
        let t = self.theme.clone();
        let (bg, hover) = (t.brand_shade(rgb(0x3a48a3)), t.brand_shade(rgb(0x505ddb)));
        // (With none picked, the text says "as @everyone".)
        let text = trf("You are viewing this server as {count} roles.", &[("count", &viewed.len())]);
        let menu_id = egui::Id::new("view_as_roles");
        let mut menu = ctx.data(|d| d.get_temp::<RoleMenu>(menu_id));
        let mut did = None;
        TopBottomPanel::top("view_as_bar").exact_height(BAR).show_separator_line(false).frame(Frame::none().fill(bg)).show(ctx, |ui| {
            let bar = ui.max_rect();
            let mid = bar.center().y;
            let (back, off) = (tr("Back to Roles Settings"), tr("Disable"));
            let left = Rect::from_min_size(pos2(bar.left() + 24.0, mid - 13.0), vec2(button_width(ui, back, true), 26.0));
            let stop_w = button_width(ui, off, false);
            let right = Rect::from_min_size(pos2(bar.right() - 24.0 - stop_w, mid - 13.0), vec2(stop_w, 26.0));
            if bar_button(ui, left, back, Some((icon::ARROW_LEFT, false)), hover).clicked() {
                did = Some(Did::Back);
            }
            if bar_button(ui, right, off, None, hover).clicked() {
                did = Some(Did::Stop);
            }
            // The sentence and the menu's button, in the middle of what is left.
            let select = tr("Select Roles");
            let select_w = button_width(ui, select, true);
            let room = Rect::from_min_max(pos2(left.right() + 16.0, bar.top()), pos2(right.left() - 16.0, bar.bottom()));
            let text = super::elide_text_emoji(ui, &text, &bold_font(14.0), (room.width() - 16.0 - select_w).max(0.0));
            let said = ui.painter().layout_no_wrap(text.into_owned(), bold_font(14.0), Color32::WHITE);
            let said_w = said.size().x;
            let start = (room.center().x - (said_w + 16.0 + select_w) / 2.0).max(room.left());
            ui.painter().galley(pos2(start, mid - said.size().y / 2.0), said, Color32::WHITE);
            let button = Rect::from_min_size(pos2(start + said_w + 16.0, mid - 13.0), vec2(select_w, 26.0));
            if bar_button(ui, button, select, Some((icon::CHEVRON_DOWN, true)), hover).clicked() {
                menu = if menu.is_some() { None } else { Some(RoleMenu::default()) };
            }
            if let Some(mut m) = menu.take() {
                let (roles, open) = self.view_as_menu(ui, button, g, &viewed, &mut m);
                if let Some(roles) = roles {
                    did = Some(Did::Roles(roles));
                }
                menu = open.then_some(m);
            }
        });
        if matches!(did, Some(Did::Back | Did::Stop)) {
            menu = None;
        }
        ctx.data_mut(|d| match menu {
            Some(m) => d.insert_temp(menu_id, m),
            None => d.remove::<RoleMenu>(menu_id),
        });
        match did {
            Some(Did::Back) => {
                self.store.set_view_as(g, None);
                self.open_server_roles(g);
            }
            Some(Did::Stop) => self.store.set_view_as(g, None),
            Some(Did::Roles(roles)) => self.view_server_as_roles(g, roles),
            None => {}
        }
        true
    }

    /// The menu under "Select Roles". Returns the roles picked with a click
    /// (the others stay as they are) and whether the menu stays open.
    fn view_as_menu(&self, ui: &Ui, button: Rect, g: Id, viewed: &[Id], m: &mut RoleMenu) -> (Option<Vec<Id>>, bool) {
        let t = &self.theme;
        let mine = self.store.own_top_role(g);
        let roles = self.store.guilds.get(&g).map_or(Vec::new(), |gs| offered(&gs.guild.roles, g, mine, &m.query));
        let mut picked = None;
        let area = egui::Area::new(egui::Id::new("view_as_menu")).order(egui::Order::Foreground).fixed_pos(button.left_bottom() + vec2(0.0, 4.0)).constrain(true).show(ui.ctx(), |ui| {
            let frame = Frame::none().fill(t.surface_high).rounding(4.0).stroke(Stroke::new(1.0_f32, t.border_subtle)).shadow(POPOUT_SHADOW);
            frame.inner_margin(Margin { left: 8.0, right: 8.0, top: 8.0, bottom: 4.0 }).show(ui, |ui| {
                ui.set_width(MENU_W - 16.0);
                ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                Frame::none().fill(t.input_bg).rounding(8.0).stroke(Stroke::new(1.0_f32, t.accent)).inner_margin(Margin::symmetric(12.0, 9.0)).show(ui, |ui| {
                    let hint = RichText::new(tr("Search Roles")).color(t.text_muted);
                    let edit = ui.add(egui::TextEdit::singleline(&mut m.query).frame(false).font(FontId::proportional(16.0)).hint_text(hint).desired_width(f32::INFINITY));
                    if !std::mem::replace(&mut m.focused, true) {
                        edit.request_focus();
                    }
                });
                ui.add_space(8.0);
                crate::ui::scroll::vertical().max_height(ROW * MENU_ROWS).show(ui, |ui| {
                    if roles.is_empty() {
                        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::hover());
                        ui.painter().text(r.left_center() + vec2(8.0, 0.0), Align2::LEFT_CENTER, tr("No results found."), FontId::proportional(14.0), t.text_muted);
                    }
                    for r in roles {
                        // (Everybody has @everyone, so that one stays.)
                        let (on, fixed) = (r.id == g || viewed.contains(&r.id), r.id == g);
                        let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), if fixed { Sense::hover() } else { Sense::click() });
                        super::a11y(&resp, egui::WidgetType::Checkbox, &r.name);
                        let fade = if fixed { 0.5 } else { 1.0 };
                        if resp.hovered() && !fixed {
                            ui.painter().rect_filled(rect, 4.0, t.bg_hover);
                        }
                        let colour = if r.color == 0 { t.text_normal } else { rgb(r.color) };
                        ui.painter().circle_filled(pos2(rect.left() + 14.0, rect.center().y), 6.0, colour.gamma_multiply(fade));
                        let check = Rect::from_center_size(pos2(rect.right() - 18.0, rect.center().y), vec2(20.0, 20.0));
                        let (from, font) = (pos2(rect.left() + 28.0, rect.center().y), FontId::proportional(16.0));
                        let name = super::elide_text_emoji(ui, &r.name, &font, check.left() - 8.0 - from.x);
                        super::paint_text_emoji(ui, ui.painter(), from, &name, font, t.text_normal.gamma_multiply(fade));
                        ui.scope(|ui| {
                            ui.multiply_opacity(fade);
                            super::guild_menu::paint_check(ui, t, check, on);
                        });
                        if resp.on_hover_cursor(if fixed { CursorIcon::NotAllowed } else { CursorIcon::PointingHand }).clicked() && !fixed {
                            let mut now = viewed.to_vec();
                            match now.iter().position(|v| *v == r.id) {
                                Some(i) => drop(now.remove(i)),
                                None => now.push(r.id),
                            }
                            picked = Some(now);
                        }
                    }
                });
            });
        });
        // A click anywhere else (the button has its own say) or Esc closes it.
        let outside = area.response.clicked_elsewhere() && !ui.rect_contains_pointer(button);
        let open = !outside && !ui.input(|i| i.key_pressed(Key::Escape));
        (picked, open)
    }
}

/// The roles you can view a server as: yours and those below it, highest
/// first, then @everyone. Not the ones people get by linking an account.
fn offered<'a>(roles: &'a [Role], everyone: Id, mine: RoleRank, query: &str) -> Vec<&'a Role> {
    let query = query.trim().to_lowercase();
    // (Names that begin with what you search come first, as in Discord.)
    let rank = |r: &Role| {
        let name = r.name.to_lowercase();
        if name.starts_with(&query) { Some(0u8) } else { name.contains(&query).then_some(1) }
    };
    let mut found: Vec<(u8, &Role)> =
        roles.iter().filter(|r| r.id == everyone || (!r.is_linked() && RoleRank::of(r) <= mine)).filter_map(|r| rank(r).map(|k| (k, r))).collect();
    found.sort_by_key(|(k, r)| (*k, r.id == everyone, std::cmp::Reverse(RoleRank::of(r))));
    found.into_iter().map(|(_, r)| r).collect()
}

/// How wide [`bar_button`] is with this label, and an icon or none.
fn button_width(ui: &Ui, label: &str, icon: bool) -> f32 {
    let g = ui.painter().layout_no_wrap(label.to_owned(), medium(14.0), Color32::WHITE);
    (g.size().x + 18.0 + if icon { 24.0 } else { 0.0 }).round()
}

/// One of the bar's white outlined buttons, 26 px tall, with a 16 px `icon`
/// before its label or (`true`) after it.
fn bar_button(ui: &Ui, rect: Rect, label: &str, icon: Option<(&str, bool)>, hover: Color32) -> Response {
    let resp = ui.interact(rect, ui.id().with(("view_as", label)), Sense::click());
    super::a11y(&resp, egui::WidgetType::Button, label);
    let p = ui.painter();
    if resp.hovered() {
        p.rect_filled(rect, 8.0, hover);
    }
    p.rect_stroke(rect.shrink(0.5), 7.5, Stroke::new(1.0_f32, Color32::WHITE));
    let mut x = rect.left() + 9.0;
    if let Some((glyph, after)) = icon {
        let at = if after { rect.right() - 17.0 } else { rect.left() + 17.0 };
        p.text(pos2(at, rect.center().y), Align2::CENTER_CENTER, glyph, icon_font(if after { 10.0 } else { 14.0 }), Color32::WHITE);
        x += if after { 0.0 } else { 24.0 };
    }
    p.text(pos2(x, rect.center().y), Align2::LEFT_CENTER, label, medium(14.0), Color32::WHITE);
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn role(id: u64, name: &str, position: i32) -> Role {
        serde_json::from_value(serde_json::json!({ "id": id.to_string(), "name": name, "position": position })).unwrap()
    }

    #[test]
    fn the_menu_offers_your_roles_and_those_below() {
        let mut linked = role(5, "Linked", 1);
        linked.tags = serde_json::from_value(serde_json::json!({ "guild_connections": null })).ok();
        let roles = [role(1, "@everyone", 0), role(2, "Mods", 3), role(3, "Members", 2), role(4, "Owners", 9), linked];
        let ids = |mine: RoleRank, query: &str| offered(&roles, Id(1), mine, query).iter().map(|r| r.id.0).collect::<Vec<_>>();
        assert_eq!(ids(RoleRank::of(&roles[1]), ""), [2, 3, 1], "not the role above, nor one people link");
        assert_eq!(ids(RoleRank::OWNER, ""), [4, 2, 3, 1]);
        assert_eq!(ids(RoleRank::OWNER, " M"), [2, 3], "those that begin with it first");
        assert_eq!(ids(RoleRank::OWNER, "er"), [4, 3, 1]);
        assert_eq!(ids(RoleRank::NONE, ""), [1]);
    }
}
