//! What the Quests, Shop and wishlist windows remember, and where they are
//! drawn each frame.

use crate::app::RustCord;
use eframe::egui;

#[derive(Default)]
pub struct Commerce {
    pub(super) quests: super::quests::State,
    pub(super) shop: super::shop_product::State,
    pub(super) billing: super::settings_billing::State,
    pub(super) wishlist: super::wishlist::State,
    pub(super) squad: super::nitro_squad::State,
}

impl RustCord {
    pub(super) fn commerce_ui(&mut self, ctx: &egui::Context) {
        self.quest_claim_ui(ctx);
        self.quests_claimed_answers();
        self.wishlist_answers();
        self.billing_ui(ctx);
        self.shop_product_ui(ctx);
        self.squad_ui(ctx);
    }
}
