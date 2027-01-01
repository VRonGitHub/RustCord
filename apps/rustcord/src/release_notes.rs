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
    version: "0.4.68-beta.1",
    date: (2027, 1, 1),
    sections: &[
        Section {
            kind: Kind::Fixed,
            changes: &[
                ("A freeze while typing.", "Backspace and Delete no longer freeze RustCord when the message has an animated emoji in it."),
                ("Messages that failed with 403.", "When Discord's network turns one away, RustCord no longer sends it again three seconds later."),
                ("Stickers.", "They load from a second server where the first is blocked, as other pictures do."),
            ],
        },
        Section {
            kind: Kind::Improved,
            changes: &[
                ("RAM leaderboard.", "You see your real place as soon as you set a record, and the list has it within half an hour."),
                ("The official server.", "Its button is in Settings → About, and RustCord may ask you once whether you want to join."),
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
