//! Built-in Rencord plugins. To add one: implement [`crate::Plugin`] in a new
//! module and register it in [`builtin`].

mod always_trust;
mod better_nsfw_tag;
mod call_time_counter;
mod clear_urls;
mod game_activity_toggle;
mod message_logger;
pub mod message_select;
mod no_blocked_messages;
mod no_reply_mention;
mod silent_typing;
mod text_replace;

pub use always_trust::AlwaysTrust;
pub use better_nsfw_tag::BetterNsfwTag;
pub use call_time_counter::CallTimeCounter;
pub use clear_urls::ClearUrls;
pub use game_activity_toggle::GameActivityToggle;
pub use message_logger::MessageLogger;
pub use message_select::MessageSelect;
pub use no_blocked_messages::NoBlockedMessages;
pub use no_reply_mention::NoReplyMention;
pub use silent_typing::SilentTyping;
pub use text_replace::TextReplace;

use crate::Plugin;

pub fn builtin() -> Vec<Box<dyn Plugin>> {
    vec![
        Box::new(MessageLogger),
        Box::new(ClearUrls),
        Box::new(MessageSelect),
        Box::new(SilentTyping),
        Box::new(NoReplyMention),
        Box::new(TextReplace),
        Box::new(AlwaysTrust),
        Box::new(NoBlockedMessages),
        Box::new(BetterNsfwTag),
        Box::new(CallTimeCounter),
        Box::new(GameActivityToggle),
    ]
}
