//! Built-in Rencord plugins. To add one: implement [`crate::Plugin`] in a new
//! module and register it in [`builtin`].

mod anonymise_file_names;
mod clear_urls;
mod message_logger;
pub mod message_select;
mod no_reply_mention;
mod reverse_image_search;
mod silent_message_toggle;
mod silent_typing;
mod text_replace;
mod translate;
pub mod ui_plugins;
mod unindent;

pub use anonymise_file_names::AnonymiseFileNames;
pub use clear_urls::ClearUrls;
pub use message_logger::MessageLogger;
pub use message_select::MessageSelect;
pub use no_reply_mention::NoReplyMention;
pub use reverse_image_search::ReverseImageSearch;
pub use silent_message_toggle::SilentMessageToggle;
pub use silent_typing::SilentTyping;
pub use text_replace::TextReplace;
pub use translate::Translate;
pub use ui_plugins::{CallTimer, ReadAllNotificationsButton, ShowMeYourName, TypingIndicator};
pub use unindent::Unindent;

use crate::Plugin;

pub fn builtin() -> Vec<Box<dyn Plugin>> {
    vec![
        Box::new(MessageLogger),
        Box::new(ClearUrls),
        Box::new(MessageSelect),
        Box::new(SilentTyping),
        Box::new(NoReplyMention),
        Box::new(TextReplace),
        Box::new(AnonymiseFileNames),
        Box::new(Unindent),
        Box::new(ReverseImageSearch),
        Box::new(Translate),
        Box::new(SilentMessageToggle),
        Box::new(ReadAllNotificationsButton),
        Box::new(ShowMeYourName),
        Box::new(TypingIndicator),
        Box::new(CallTimer),
    ]
}
