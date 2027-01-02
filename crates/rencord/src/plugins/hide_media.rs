//! Native Rencord port of Vencord's HideMedia (formerly HideAttachments).

use crate::{ActionIcon, ActionOutcome, Category, Cx, MessageAction, Plugin, PluginMeta};
use discord::model::{Id, Message};
use std::collections::BTreeSet;

pub const ID: &str = "HideMedia";

#[derive(Default)]
pub struct HideMedia {
    hidden: BTreeSet<Id>,
}

impl HideMedia {
    pub fn is_hidden(&self, id: Id) -> bool {
        self.hidden.contains(&id)
    }
}

/// Whether `msg` itself carries attachments, embeds, stickers or components.
pub fn has_media(msg: &Message) -> bool {
    !msg.attachments.is_empty()
        || !msg.embeds.is_empty()
        || !msg.sticker_items.is_empty()
        || !msg.components.is_empty()
}

/// Whether `msg` or any of its forwarded snapshots carries media.
pub fn message_has_media(msg: &Message) -> bool {
    has_media(msg) || msg.message_snapshots.iter().any(|s| has_media(&s.message))
}

impl Plugin for HideMedia {
    fn meta(&self) -> PluginMeta {
        PluginMeta {
            id: ID,
            name: ID,
            description: "Hide attachments and embeds for individual messages via hover button.",
            authors: &["RustCord", "SaadBelal", "Ven", "c0nnorgg"],
            vencord_equivalent: Some("HideMedia"),
            default_enabled: false,
            category: Category::Media,
        }
    }

    fn load_state(&mut self, state: &str, _cx: &Cx) {
        match serde_json::from_str::<BTreeSet<Id>>(state) {
            Ok(ids) => self.hidden = ids,
            Err(e) => log::warn!("HideMedia: couldn't read saved hidden message IDs: {e}"),
        }
    }

    fn save_state(&self, _cx: &Cx) -> Option<String> {
        if self.hidden.is_empty() {
            return None;
        }
        serde_json::to_string(&self.hidden).ok()
    }

    fn message_actions(&self, _cx: &Cx, msg: &Message) -> Vec<MessageAction> {
        if msg.meta.pending || msg.meta.failed || msg.meta.deleted || !message_has_media(msg) {
            return Vec::new();
        }
        let hidden = self.hidden.contains(&msg.id);
        vec![MessageAction {
            id: "toggle",
            label: if hidden { "Show Media" } else { "Hide Media" }.into(),
            danger: false,
            hover_bar: Some(if hidden { ActionIcon::ShowMedia } else { ActionIcon::HideMedia }),
        }]
    }

    fn run_message_action(&mut self, _cx: &Cx, action: &str, msg: &mut Message) -> ActionOutcome {
        if action != "toggle" {
            return ActionOutcome::Nothing;
        }
        if !self.hidden.remove(&msg.id) {
            self.hidden.insert(msg.id);
        }
        ActionOutcome::SaveState
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::PluginSettings;
    use discord::model::{Attachment, MessageSnapshot};

    fn cx() -> (PluginSettings, Option<Id>) {
        (PluginSettings::new(Vec::new(), Default::default()), None)
    }

    #[test]
    fn offers_toggle_only_for_messages_with_media() {
        let plugin = HideMedia::default();
        let (settings, me) = cx();
        let c = Cx { me, settings: &settings };

        let plain = Message { id: Id(1), content: "hello".into(), ..Default::default() };
        assert!(plugin.message_actions(&c, &plain).is_empty());

        let with_att = Message {
            id: Id(2),
            attachments: vec![Attachment { filename: "pic.png".into(), ..Default::default() }],
            ..Default::default()
        };
        let actions = plugin.message_actions(&c, &with_att);
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].label, "Hide Media");
        assert_eq!(actions[0].hover_bar, Some(ActionIcon::HideMedia));

        let with_snap = Message {
            id: Id(3),
            message_snapshots: vec![MessageSnapshot {
                message: Box::new(Message {
                    attachments: vec![Attachment { filename: "fwd.png".into(), ..Default::default() }],
                    ..Default::default()
                }),
            }],
            ..Default::default()
        };
        assert_eq!(plugin.message_actions(&c, &with_snap).len(), 1);
    }

    #[test]
    fn toggles_and_persists_hidden_ids() {
        let mut plugin = HideMedia::default();
        let (settings, me) = cx();
        let c = Cx { me, settings: &settings };
        let mut msg = Message {
            id: Id(42),
            attachments: vec![Attachment { filename: "pic.png".into(), ..Default::default() }],
            ..Default::default()
        };

        assert!(!plugin.is_hidden(Id(42)));
        assert_eq!(plugin.run_message_action(&c, "toggle", &mut msg), ActionOutcome::SaveState);
        assert!(plugin.is_hidden(Id(42)));
        assert_eq!(plugin.message_actions(&c, &msg)[0].label, "Show Media");
        assert_eq!(plugin.message_actions(&c, &msg)[0].hover_bar, Some(ActionIcon::ShowMedia));

        let saved = plugin.save_state(&c).expect("state saved");
        let mut restored = HideMedia::default();
        restored.load_state(&saved, &c);
        assert!(restored.is_hidden(Id(42)));

        assert_eq!(restored.run_message_action(&c, "toggle", &mut msg), ActionOutcome::SaveState);
        assert!(!restored.is_hidden(Id(42)));
        assert!(restored.save_state(&c).is_none());
    }
}
