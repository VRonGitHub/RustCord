//! Wishlists: the tab on a full profile, and the calls that add to, remove
//! from and reorder your own.

use super::button::{icon_button, Button, Size};
use crate::app::RustCord;
use discord::http::ProfileView;
use crate::style::{icon, overlay, Theme};
use discord::commerce::ShopItem;
use discord::Id;
use eframe::egui::{self, vec2, RichText, Sense, Ui};
use reqwest::Method;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;

const EDIT_TAG: &str = "wishlist:edit";

fn read_tag(wishlist: Id) -> String {
    format!("wishlist:{wishlist}")
}

#[derive(Default)]
pub struct State {
    lists: HashMap<Id, Result<Wishlist, String>>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Wishlist {
    pub id: Id,
    pub wishlist_items: Vec<Item>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Item {
    pub sku_id: Id,
    sku_name: Option<String>,
    is_owned: Option<bool>,
    sku: Option<Value>,
    collectibles_item: Option<Value>,
}

impl Item {
    fn name(&self) -> String {
        let of_sku = self.sku.as_ref().and_then(|s| s["name"].as_str());
        of_sku.map(str::to_string).or_else(|| self.sku_name.clone()).unwrap_or_default()
    }

    fn picture(&self) -> Option<String> {
        ShopItem::deserialize(self.collectibles_item.as_ref()?).ok()?.preview()
    }
}

/// The body that puts item `i` one place up or down: the items it then lies
/// between, an end of the list left out. `None` if it can't move that way.
fn moved(items: &[Item], i: usize, up: bool) -> Option<Value> {
    let to = if up { i.checked_sub(1)? } else { i + 1 };
    if to >= items.len() {
        return None;
    }
    let mut order: Vec<Id> = items.iter().map(|x| x.sku_id).collect();
    order.swap(i, to);
    let mut body = serde_json::Map::new();
    if let Some(before) = to.checked_sub(1) {
        body.insert("previous_sku_id".into(), json!(order[before].to_string()));
    }
    if let Some(after) = order.get(to + 1) {
        body.insert("next_sku_id".into(), json!(after.to_string()));
    }
    Some(Value::Object(body))
}

impl RustCord {
    /// The wishlist someone's profile names, once the profile is here.
    pub(super) fn wishlist_of(&self, user: Id, guild: Option<Id>) -> Option<Id> {
        match self.profiles.get(&(user, guild)) {
            Some(Ok(p)) => p.wishlist_settings.keys().filter_map(|k| k.parse().ok()).map(Id).min_by_key(|i| i.0),
            _ => None,
        }
    }

    fn want_wishlist(&mut self, id: Id) {
        if !self.commerce.wishlist.lists.contains_key(&id) {
            self.api_get_once(&read_tag(id), format!("/wishlists/{id}?source=user_profile"));
        }
    }

    /// Whether your wishlist holds `sku`: `None` until that is known.
    pub(super) fn wishlisted(&mut self, sku: Id) -> Option<bool> {
        let me = self.store.me_id()?;
        self.want_profile(me, None, ProfileView::Full);
        if !matches!(self.profiles.get(&(me, None)), Some(Ok(_))) {
            return None;
        }
        let Some(id) = self.wishlist_of(me, None) else { return Some(false) };
        self.want_wishlist(id);
        match self.commerce.wishlist.lists.get(&id) {
            Some(Ok(w)) => Some(w.wishlist_items.iter().any(|i| i.sku_id == sku)),
            _ => None,
        }
    }

    pub(super) fn wishlist_add(&mut self, sku: Id) {
        self.api(EDIT_TAG, Method::POST, "/users/@me/wishlist/items", Some(json!({ "sku_id": sku.to_string() })));
    }

    pub(super) fn wishlist_remove(&mut self, sku: Id) {
        let Some(id) = self.store.me_id().and_then(|me| self.wishlist_of(me, None)) else { return };
        self.api(EDIT_TAG, Method::DELETE, format!("/users/@me/wishlists/{id}/items/{sku}"), None);
    }

    /// Every change answers with the wishlist as it now is.
    pub(super) fn wishlist_answers(&mut self) {
        let tags: Vec<String> = self.api_results.keys().filter(|k| k.starts_with("wishlist:")).cloned().collect();
        for tag in tags {
            let Some(result) = self.api_take(&tag) else { continue };
            let list = result.and_then(|v| Wishlist::deserialize(&v).map_err(|e| e.to_string()));
            match (tag == EDIT_TAG, list) {
                (true, Ok(list)) => {
                    // Your first one: your profile names it only when read again.
                    if let Some(me) = self.store.me_id() {
                        if self.wishlist_of(me, None) != Some(list.id) {
                            self.profiles.remove(&(me, None));
                            self.profile_requested.remove(&(me, None));
                        }
                    }
                    self.commerce.wishlist.lists.insert(list.id, Ok(list));
                }
                (true, Err(e)) => self.toast(e, true),
                (false, list) => {
                    if let Some(id) = tag.strip_prefix("wishlist:").and_then(|s| s.parse().ok()) {
                        self.commerce.wishlist.lists.insert(Id(id), list);
                    }
                }
            }
        }
    }

    /// The Wishlist tab of `user`'s full profile.
    pub(super) fn wishlist_tab(&mut self, ui: &mut Ui, t: &Theme, user: Id, guild: Option<Id>) {
        let Some(id) = self.wishlist_of(user, guild) else { return };
        self.want_wishlist(id);
        let mine = self.store.me_id() == Some(user);
        let list = match self.commerce.wishlist.lists.get(&id) {
            None => return super::chat_placeholder::tiles(ui, t.text_normal, vec2(ui.available_width(), 72.0), 12.0, 3, 8.0),
            Some(Err(e)) => {
                ui.label(RichText::new(e).size(14.0).color(t.danger));
                if Button::secondary("Try again").size(Size::Sm).show(ui, t).clicked() {
                    self.commerce.wishlist.lists.remove(&id);
                }
                return;
            }
            Some(Ok(w)) => w.clone(),
        };
        let busy = self.api_busy(EDIT_TAG);
        let (mut open, mut remove, mut shift) = (None, None, None);
        for (i, item) in list.wishlist_items.iter().enumerate() {
            ui.horizontal(|ui| {
                let (r, resp) = ui.allocate_exact_size(vec2(64.0, 64.0), Sense::click());
                ui.painter().rect_filled(r, 8.0, overlay(0.08));
                match item.picture() {
                    Some(url) => egui::Image::new(url).maintain_aspect_ratio(true).paint_at(ui, r.shrink(4.0)),
                    None => {
                        ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, icon::GIFT, crate::style::icon_font(22.0), t.interactive_muted);
                    }
                }
                let name = ui.add(egui::Label::new(RichText::new(item.name()).font(crate::style::medium(15.0)).color(t.header_primary)).sense(Sense::click()));
                if resp.clicked() || name.clicked() {
                    open = Some(item.sku_id);
                }
                if item.is_owned == Some(true) {
                    ui.label(RichText::new(crate::i18n::tr("Owned")).size(12.0).color(t.text_muted));
                }
                if mine {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.add_enabled_ui(!busy, |ui| {
                            if icon_button(ui, t, icon::CLOSE, Size::Sm, "Remove from Wishlist").clicked() {
                                remove = Some(item.sku_id);
                            }
                            for (up, glyph, tip) in [(false, "\u{2193}", "Move Down"), (true, "\u{2191}", "Move Up")] {
                                let Some(body) = moved(&list.wishlist_items, i, up) else { continue };
                                if ui.small_button(glyph).on_hover_text(crate::i18n::tr(tip)).clicked() {
                                    shift = Some((item.sku_id, body));
                                }
                            }
                        });
                    });
                }
            });
            ui.add_space(8.0);
        }
        if let Some(sku) = remove {
            self.wishlist_remove(sku);
        }
        if let Some((sku, body)) = shift {
            self.api(EDIT_TAG, Method::PATCH, format!("/users/@me/wishlists/{id}/items/{sku}"), Some(body));
        }
        if let Some(sku) = open {
            let known = matches!(&self.shop, Some(Ok(s)) if s.categories.iter().flat_map(|c| &c.products).any(|p| p.sku_id == sku));
            if known {
                self.open_shop_product(sku);
            } else {
                self.ctx.open_url(egui::OpenUrl::new_tab(format!("https://discord.com/shop#itemSkuId={sku}")));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_move_names_the_new_neighbours() {
        let items: Vec<Item> = [1, 2, 3].map(|n| Item { sku_id: Id(n), ..Default::default() }).into();
        assert_eq!(moved(&items, 2, true), Some(json!({ "previous_sku_id": "1", "next_sku_id": "2" })));
        assert_eq!(moved(&items, 1, true), Some(json!({ "next_sku_id": "1" })));
        assert_eq!(moved(&items, 1, false), Some(json!({ "previous_sku_id": "3" })));
        assert_eq!(moved(&items, 0, true), None);
        assert_eq!(moved(&items, 2, false), None);
    }
}
