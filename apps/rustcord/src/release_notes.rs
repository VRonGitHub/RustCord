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
    version: "0.4.67",
    date: (2026, 12, 31),
    sections: &[
        Section {
            kind: Kind::New,
            changes: &[
                ("Happy New Year!", "A countdown to midnight in your own time zone, and a card on New Year's Day."),
                ("Streams without end-to-end encryption.", "RustCord asks whether you want to watch one anyway, instead of turning it away."),
                ("Friend requests where you see the person.", "Accept or ignore one in the direct message or on the profile."),
            ],
        },
        Section {
            kind: Kind::Improved,
            changes: &[
                ("RAM leaderboard.", "Everybody stays listed with their record, even if their RustCord uses more later."),
                ("Plugins.", "Tags such as \"Vencord port\" stand above the name, so that the credits fit."),
                ("GIFs, stickers and emoji.", "The picker starts at the top each time you open it or search."),
                ("This window.", "It shows everything that changed, and scrolls."),
                ("Log files.", "The last five runs are kept, which helps to find the cause of a problem."),
            ],
        },
        Section {
            kind: Kind::Fixed,
            changes: &[
                ("Pictures that stayed blurred.", "They load the way a browser loads them, and from a second server where the first is blocked."),
                ("Sound of programs run as administrator.", "RustCord can restart as administrator, so that your viewers hear the program you share."),
                ("Scrambled shapes and text.", "Some graphics drivers cause them. A switch in Settings → System helps: Draw with OpenGL."),
                ("Messages that failed with 403.", "When Discord's network turns one away, RustCord sends it once more by itself."),
                ("\"Too many requests\".", "Skipping through SoundCloud songs no longer sets this notice off: RustCord waits until you stay on one."),
                ("Flashing notes.", "The note under the mouse no longer flashes, in the RAM leaderboard or anywhere else."),
                ("Installer.", "It no longer waits five seconds at the end, which some antivirus programs held against it."),
                ("Save Video.", "A download that breaks off no longer replaces a file you already had."),
                ("Switching accounts.", "What you typed on the Friends page doesn't stay for the next account."),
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
