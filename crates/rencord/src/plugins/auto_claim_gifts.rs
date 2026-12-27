//! AutoClaimGifts: claims the gifts in the chat you have open. The looking up
//! and claiming are the client's (its gift cards do the same by hand); this
//! plugin only switches it on and off.

use crate::{Category, Plugin, PluginMeta};

pub const ID: &str = "AutoClaimGifts";

pub struct AutoClaimGifts;

impl Plugin for AutoClaimGifts {
    fn meta(&self) -> PluginMeta {
        PluginMeta {
            id: ID,
            name: ID,
            description: "Claims every gift in the chat you have open, as soon as it shows up. Your own gifts and ones that are already claimed are left alone. Discord doesn't allow automating an account, so using this is at your own risk.",
            authors: &["RustCord"],
            vencord_equivalent: None,
            default_enabled: false,
            category: Category::Utility,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_off_until_you_turn_it_on() {
        let mut found = crate::plugins::builtin()
            .into_iter()
            .map(|p| p.meta())
            .filter(|m| m.id == ID);
        assert!(!found.next().expect("registered").default_enabled);
        assert!(found.next().is_none());
    }
}
