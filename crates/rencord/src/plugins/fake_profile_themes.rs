//! FakeProfileThemes: a profile theme without Nitro, as Vencord's plugin of
//! that name does it. The two colours hide in the bio as characters nobody
//! sees, in Vencord's own form, so people with either client see each
//! other's. The client puts them there and shows them (Settings → Profiles,
//! apps/rustcord/src/ui/profile_library.rs).

use crate::{Category, Plugin, PluginMeta, SettingDef};

pub const ID: &str = "FakeProfileThemes";
/// The setting: somebody's Nitro theme is shown rather than hidden colours.
pub const NITRO_FIRST: &str = "nitroFirst";

/// Unicode's tag characters: ASCII once more, 0xE0000 further up, and drawn
/// by no font.
const TAGS: u32 = 0xE0000;
const OPEN: char = '\u{E005B}';
const CLOSE: char = '\u{E005D}';

/// How many of a bio's characters hidden colours take up.
pub const HIDDEN: usize = 18;

/// The colours (0xRRGGBB, the card's top and bottom) as they go after a
/// bio's text.
pub fn hide([primary, accent]: [u32; 2]) -> String {
    let text = format!("[#{primary:06x},#{accent:06x}]");
    std::iter::once(' ').chain(text.bytes().filter_map(|b| char::from_u32(TAGS + u32::from(b)))).collect()
}

/// The colours hidden in a bio.
pub fn find(bio: &str) -> Option<[u32; 2]> {
    let hidden: String = bio.chars().filter_map(|c| u32::from(c).checked_sub(TAGS).filter(|c| (0x20..0x7f).contains(c)).and_then(char::from_u32)).collect();
    hidden.split('[').skip(1).find_map(|part| {
        let (primary, accent) = part.split_once(']')?.0.split_once(',')?;
        Some([colour(primary)?, colour(accent)?])
    })
}

fn colour(text: &str) -> Option<u32> {
    let hex = text.strip_prefix('#').filter(|h| (1..=6).contains(&h.len()) && h.bytes().all(|b| b.is_ascii_hexdigit()))?;
    u32::from_str_radix(hex, 16).ok()
}

/// A bio without its hidden colours (and the space they were put after).
pub fn strip(bio: &str) -> String {
    let Some(start) = bio.find(OPEN).filter(|_| find(bio).is_some()) else { return bio.to_string() };
    let end = bio[start..].find(CLOSE).map_or(bio.len(), |at| start + at + CLOSE.len_utf8());
    let before = bio[..start].strip_suffix(' ').unwrap_or(&bio[..start]);
    format!("{before}{}", &bio[end..])
}

pub struct FakeProfileThemes;

impl Plugin for FakeProfileThemes {
    fn meta(&self) -> PluginMeta {
        PluginMeta {
            id: ID,
            name: ID,
            description: "Profile themes without Nitro: RustCord hides the two colors in your bio, where nobody sees them. People with this plugin, in RustCord or Vencord, see your profile in those colors, and you see theirs.",
            authors: &["RustCord"],
            vencord_equivalent: Some(ID),
            default_enabled: false,
            category: Category::FriendsAndProfiles,
        }
    }

    fn settings(&self) -> Vec<SettingDef> {
        vec![SettingDef::bool(NITRO_FIRST, "Nitro themes first", "When somebody has a Nitro theme and hidden colors, show the Nitro theme.", true)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_hide_in_a_bio_and_come_out_again() {
        let bio = format!("Crabs and code{}", hide([0x5865F2, 0x00000A]));
        assert_eq!(bio.chars().count(), "Crabs and code".len() + HIDDEN);
        assert_eq!(find(&bio), Some([0x5865F2, 0x00000A]));
        assert_eq!(strip(&bio), "Crabs and code");
        // (An empty bio can hold them, too.)
        assert_eq!(strip(&hide([1, 2])), "");
    }

    #[test]
    fn reads_what_vencord_writes() {
        // `encode(0xff0000, 0xc0ffee)` of Vencord's fakeProfileThemes.
        let theirs: String = "[#ff0000,#c0ffee]".chars().map(|c| char::from_u32(c as u32 + 0xe0000).unwrap()).collect();
        assert_eq!(find(&format!("hi {theirs} there")), Some([0xff0000, 0xc0ffee]));
        assert_eq!(strip(&format!("hi {theirs} there")), "hi there");
        assert_eq!(hide([0xff0000, 0xc0ffee]), format!(" {theirs}"));
    }

    #[test]
    fn other_bios_stay_as_they_are() {
        // A flag's own tag characters (England's) are no colours.
        for bio in ["", "plain [#ff0000,#00ff00]", "🏴\u{E0067}\u{E0062}\u{E0065}\u{E006E}\u{E0067}\u{E007F}", "\u{E005B}\u{E0023}\u{E005D}"] {
            assert_eq!(find(bio), None, "{bio:?}");
            assert_eq!(strip(bio), bio);
        }
    }
}
