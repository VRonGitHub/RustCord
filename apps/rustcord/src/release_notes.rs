//! What the "What's New" window (`ui::whats_new`) says about this version.
//!
//! Rewritten for every release, betas too, in the commit that raises the
//! version (a test fails until it is). Keep it short: the three to six changes
//! people will notice, one plain sentence each. Everything else, and who made
//! it, belongs in the release notes on GitHub, which the window links to.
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
    version: "0.4.65",
    date: (2026, 12, 30),
    sections: &[
        Section {
            kind: Kind::New,
            changes: &[
                ("Discord's checks, everywhere.", "A captcha or a request to verify it's you now shows for every action, as in Discord's own app."),
                ("Warnings from Discord.", "RustCord shows when Discord limits your account or a server, or needs something from you."),
                ("Call timers in the channel list.", "Voice channels with people in them show in green how long the call has been going, whether you're in it or not."),
                ("Two lists on the RAM Leaderboard.", "One for 10 MB and up, one for any number. Point at a name to see when it was recorded."),
            ],
        },
        Section {
            kind: Kind::Fixed,
            changes: &[
                ("Streams that crashed.", "RustCord no longer closes when your graphics card is busy for a moment."),
                ("Yellow borders.", "Windows 10 no longer draws one around the window or screen you share."),
                ("Custom invite links.", "Changing your server's link no longer hangs when Discord wants to verify you first."),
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
    fn they_stay_short() {
        let changes = || NOTES.sections.iter().flat_map(|s| s.changes);
        assert!((1..=7).contains(&changes().count()), "only the most important changes");
        for (what, about) in changes() {
            assert!(!what.is_empty() && what.len() <= 50, "{what}");
            assert!(about.len() <= 120, "{about}");
        }
    }
}
