//! Built-in Rencord plugins. To add one: implement [`crate::Plugin`] in a new
//! module and register it in [`builtin`].

mod clear_urls;
pub mod copy_emoji_markdown;
pub mod game_activity_toggle;
mod message_logger;
pub mod message_select;
pub mod no_blocked_messages;
pub mod no_pending_count;
mod no_reply_mention;
mod silent_typing;
mod text_replace;

pub use clear_urls::ClearUrls;
pub use copy_emoji_markdown::CopyEmojiMarkdown;
pub use game_activity_toggle::GameActivityToggle;
pub use message_logger::MessageLogger;
pub use message_select::MessageSelect;
pub use no_blocked_messages::NoBlockedMessages;
pub use no_pending_count::NoPendingCount;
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
        Box::new(NoBlockedMessages),
        Box::new(NoPendingCount),
        Box::new(CopyEmojiMarkdown),
        Box::new(GameActivityToggle),
    ]
}
