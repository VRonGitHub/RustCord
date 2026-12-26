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
    version: "0.4.59",
    date: (2026, 12, 25),
    sections: &[
        Section {
            kind: Kind::Improved,
            changes: &[
                ("Much less work for your PC.", "Reading a chat takes about a quarter of the processor time it took, and a 1080p stream about an eighth."),
                ("Less memory.", "About 45 MB less with a chat open, and 80 MB less while you watch a stream."),
                ("Quicker.", "Messages in the open channel show at once, and RustCord starts with half the work."),
                ("Direct3D on Windows.", "Lighter than OpenGL, which still takes over by itself where Direct3D can't start."),
            ],
        },
        Section {
            kind: Kind::New,
            changes: &[("App icons.", "Five to pick from in Settings → Appearance: for the taskbar or Dock, the tray and RustCord's shortcuts.")],
        },
        Section {
            kind: Kind::Fixed,
            changes: &[
                ("Pictures from Win + V.", "A picture you pick from Windows' clipboard history goes into the message box."),
                ("Your own profile card.", "Your profile effect and frame show when you click your name at the bottom left."),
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
