//! What the "What's New" window (`ui::whats_new`) says about this version.
//!
//! Rewritten for every release, betas too, in the commit that raises the
//! version (a test fails until it is). Everything people can notice is in it,
//! the most important first, one plain sentence each: the window scrolls. More
//! about a change, and who made it, belongs in the release notes on GitHub,
//! which the window links to.
//!
//! The texts go through `i18n::tr`: with an entry in `i18n/<locale>.json` they
//! are shown in that language, and in English without one.

/// The headings of Discord's change logs, each in its colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)] // (Not every release has all of them.)
pub enum Kind {
    New,
    Improved,
    Fixed,
}

pub struct Section {
    pub kind: Kind,
    /// Each change: what it is, and a sentence about it.
    pub changes: &'static [(&'static str, &'static str)],
}

pub struct ReleaseNotes {
    /// The version they are for: with any other one running, nothing shows.
    pub version: &'static str,
    /// The release day: year, month, day.
    pub date: (i32, u32, u32),
    pub sections: &'static [Section],
}

pub const NOTES: ReleaseNotes = ReleaseNotes {
    version: "0.4.68",
    date: (2027, 1, 2),
    sections: &[
        Section {
            kind: Kind::New,
            changes: &[
                ("AI apps can use RustCord for you.", "Claude, Codex and others read, write and click, and ask you first. The McpServer plugin turns that on."),
                ("A new page for plugins.", "Cards with pictures and categories, and a window for each plugin's settings."),
                ("From Vencord to RustCord.", "RustCord turns on the plugins you use there, with the same settings."),
                ("A library for your profile.", "Color themes, texts for your bio, and saved profiles to switch between. Some of it works without Nitro."),
                ("Push to Talk on macOS and Linux.", "It works there now, and so do the other keybinds."),
                ("Deleting several messages.", "Select them with the MessageSelect plugin and right-click one. RustCord waits a few seconds after each."),
                ("New messages below.", "What you send no longer scrolls you away from what you read. A button takes you down."),
                ("Back to the start.", "An arrow takes you to the first message of a channel, thread or post."),
                ("Your own ringtone.", "For all calls, or for one person, channel or server."),
                ("Who is in your call.", "Their pictures at the bottom left while you look at another chat: Settings → Voice & Video."),
                ("Who watches your stream.", "Your own stream shows its viewers."),
                ("Chats hidden while you stream.", "The HideChatsOnStream plugin covers them until you click Show."),
                ("Private channels.", "Pick the members and roles that may see one while you create it."),
                ("Game invites.", "Join a friend's game from the chat, where the game supports it. Friends can join yours, too."),
                ("The overlay's chat.", "React, reply and mention people without leaving your game."),
                ("What people wear.", "Switches for banners, decorations, nameplates, effects and frames. What is off isn't loaded."),
                ("Usage in the title bar.", "RustCord can show there how much processor, memory and graphics card it uses."),
                ("Repeated messages.", "The RepeatCounter plugin shows how many times somebody has said the same thing."),
                ("Several roles at once.", "View a server as several roles, and save the permissions of several with one click."),
                ("Voice regions.", "A voice channel's region stands beside its name. Whoever may edit the channel can change it there."),
                ("The official server.", "Its button is in Settings → About, and RustCord may ask you once whether you want to join."),
            ],
        },
        Section {
            kind: Kind::Improved,
            changes: &[
                ("Less memory while idle.", "Pictures and GIFs you no longer see give their memory back."),
                ("Smoother transitions.", "Pages, folders, lists and menus glide. Reduced Motion turns that off."),
                ("Nothing jumps.", "A chat opens where it belongs, and the channel list holds still while people join calls."),
                ("Copying messages.", "Names and times come along when you select across several."),
                ("Search.", "Ctrl + F looks through the thread or post you have open. Ctrl + K lists channels before threads."),
                ("Mentions.", "Type @ and the nickname you gave a friend."),
                ("Apps.", "Their menus take several picks, and their forms have every kind of field."),
                ("Pictures.", "The viewer shows the small one until the big one is there."),
                ("Uploading a file.", "Double-click the plus beside the message box to pick one right away."),
                ("Links.", "The question before you leave names the site a link really leads to."),
                ("Jumping far up in a chat.", "RustCord counts down for a moment first, so that Discord doesn't take you for a bot."),
                ("The StaffTag plugin.", "A crown for the owner, a shield for administrators and moderators, and nothing beside bots."),
                ("The PlatformIndicators plugin.", "It can line its icons up at the right end of the lists."),
                ("The rows above your direct messages.", "Right-click Friends, Nitro, Shop or Quests to hide it."),
                ("RAM leaderboard.", "You see your real place as soon as you set a record, and the list has it within half an hour."),
            ],
        },
        Section {
            kind: Kind::Fixed,
            changes: &[
                ("A freeze while typing.", "Backspace and Delete no longer freeze RustCord when the message has an animated emoji in it."),
                ("Calls that reconnected again and again.", "They stay connected, and your camera comes back on after a lost connection."),
                ("Messages that didn't go out.", "They get through when the connection had died in the meantime."),
                ("Messages that failed with 403.", "When Discord's network turns one away, RustCord no longer sends it again three seconds later."),
                ("The yellow border on Windows 10.", "A window you share has none any more."),
                ("Streams that stayed black.", "More kinds of streams play, and yours shows even when Windows' recording service hangs."),
                ("Online people shown as offline.", "They show as online again."),
                ("Red numbers.", "They count what the channel list shows. A channel you unmute on another device is unmuted here too."),
                ("Private profiles.", "They show what Discord shows, instead of an error."),
                ("The server boost role.", "Whoever may edit roles can edit it."),
                ("Calls in groups.", "A shared screen gets its room, and groups can have 25 people with Nitro."),
                ("Pinned messages.", "They show everything that is in them."),
                ("Menus and windows that were cut off.", "They fit, from the slash commands to the gift button."),
                ("Emoji in bots' messages.", "Names such as :basketball: show as the emoji."),
                ("The three dots under bots' messages.", "The button shows, with everything in its menu."),
                ("Icons on Linux and macOS.", "Bookmarks, reminders, full screen and others show theirs instead of an empty box."),
                ("Invites to voice channels.", "They list friends who are in the server already, too."),
                ("Friend requests.", "When Discord refuses one, RustCord says why."),
                ("Custom status.", "Its emoji picker opens and takes your pick."),
                ("Boosts.", "The cards have round corners and sharp pictures."),
                ("Server Mute and Server Deafen.", "They are in the menus of the people in your voice channel."),
                ("Typing Vietnamese, Japanese, Chinese, Korean.", "The word you are writing is underlined, no longer marked."),
                ("Threads beside their channel.", "They stay inside the window."),
                ("Switching accounts.", "Nothing of the last one is left waiting."),
                ("Stickers.", "They load from a second server where the first is blocked, as other pictures do."),
                ("Recent Activity.", "Your own profile has the games you played on this PC."),
                ("Super Reactions.", "The ones you add burst, too."),
                ("The game overlay.", "It no longer loses a click now and then."),
                ("The light theme.", "The logos of GitHub, X, TikTok and others can be seen there."),
                ("The tray icon on Linux.", "It has its red dot for unread messages."),
            ],
        },
    ],
};

#[cfg(test)]
mod tests {
    use super::*;

    /// A new version comes with its own notes.
    #[test]
    fn they_are_this_versions() {
        assert_eq!(NOTES.version, env!("CARGO_PKG_VERSION"), "write what's new in this version in release_notes.rs");
        let (year, month, day) = NOTES.date;
        assert!(chrono::NaiveDate::from_ymd_opt(year, month, day).is_some());
    }

    #[test]
    fn each_change_stays_short() {
        let changes = || NOTES.sections.iter().flat_map(|s| s.changes);
        assert!(changes().count() > 0);
        for (what, about) in changes() {
            assert!(!what.is_empty() && what.len() <= 50, "{what}");
            assert!(about.len() <= 120, "{about}");
        }
    }
}
