//! Whether the sound input a stream shares (a capture card's, a webcam's) is also the
//! microphone of the call. While it is, the stream sends nothing of it: your voice is in the
//! call already, and muting yourself reaches it only there.
//!
//! A stream says which input it uses before opening it, a call before it takes anything from
//! the microphone it has opened, so nothing slips through between.

use std::sync::{
    Mutex, PoisonError,
    atomic::{AtomicBool, AtomicU64, Ordering},
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Microphone,
    Shared,
}

/// An input in use.
struct Use {
    side: Side,
    owner: u64,
    /// "" when the system doesn't say which it is: then it may be any.
    input: String,
}

/// Every input in use. A call or stream can end after the next one began, so for a moment
/// there may be two of a side.
struct Uses(Vec<Use>);

impl Uses {
    fn set(&mut self, side: Side, owner: u64, input: &str) {
        self.leave(owner);
        self.0.push(Use {
            side,
            owner,
            input: input.to_owned(),
        });
    }

    fn leave(&mut self, owner: u64) {
        self.0.retain(|input| input.owner != owner);
    }

    fn same(&self) -> bool {
        let of = |side| self.0.iter().filter(move |input| input.side == side).map(|input| card(&input.input));
        of(Side::Microphone).any(|microphone| {
            of(Side::Shared).any(|shared| microphone == shared || microphone.is_empty() || shared.is_empty())
        })
    }
}

/// The part of an input's id that tells one device from another. ALSA lists a card several
/// times: "hw:CARD=C920,DEV=0", "sysdefault:CARD=C920".
fn card(id: &str) -> &str {
    id.split_once("CARD=").map_or(id, |(_, card)| card.split(',').next().unwrap_or(card))
}

static USES: Mutex<Uses> = Mutex::new(Uses(Vec::new()));
/// [`Uses::same`], for the sound's own thread.
static SAME: AtomicBool = AtomicBool::new(false);
static NEXT: AtomicU64 = AtomicU64::new(0);

/// One side's say in it, over when dropped.
pub(crate) struct Input {
    side: Side,
    owner: u64,
}

impl Input {
    /// A call's microphone.
    pub(crate) fn microphone() -> Self {
        Self::of(Side::Microphone)
    }

    /// The sound input a stream shares.
    pub(crate) fn shared() -> Self {
        Self::of(Side::Shared)
    }

    fn of(side: Side) -> Self {
        Self {
            side,
            owner: NEXT.fetch_add(1, Ordering::Relaxed),
        }
    }

    /// The input `id` is about to be used. It stays the one in use until another is: a lost
    /// one is looked for again.
    pub(crate) fn uses(&self, id: Option<&str>) {
        change(|uses| uses.set(self.side, self.owner, id.unwrap_or_default()));
    }
}

impl Drop for Input {
    fn drop(&mut self) {
        change(|uses| uses.leave(self.owner));
    }
}

fn change(change: impl FnOnce(&mut Uses)) {
    let mut uses = USES.lock().unwrap_or_else(PoisonError::into_inner);
    change(&mut uses);
    SAME.store(uses.same(), Ordering::Release);
}

/// The stream's sound input is the microphone of the call.
pub(crate) fn is_shared() -> bool {
    SAME.load(Ordering::Acquire)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shared_webcam_is_silent_while_it_is_the_microphone() {
        let mut uses = Uses(Vec::new());
        uses.set(Side::Microphone, 1, "wasapi:headset");
        uses.set(Side::Shared, 2, "wasapi:webcam");
        assert!(!uses.same());
        // The headset is unplugged, and the call goes on with the webcam's microphone.
        uses.set(Side::Microphone, 1, "wasapi:webcam");
        assert!(uses.same());
        uses.set(Side::Microphone, 1, "wasapi:headset");
        assert!(!uses.same());
        uses.set(Side::Microphone, 1, "");
        assert!(uses.same(), "which one it is can't be told");
        uses.leave(2);
        assert!(!uses.same(), "nothing is shared any more");
    }

    #[test]
    fn a_stream_that_ends_late_leaves_the_next_ones_input() {
        let mut uses = Uses(Vec::new());
        uses.set(Side::Microphone, 1, "wasapi:webcam");
        uses.set(Side::Shared, 2, "wasapi:card");
        uses.set(Side::Shared, 3, "wasapi:webcam");
        assert!(uses.same());
        uses.set(Side::Shared, 2, "wasapi:card");
        uses.leave(2);
        assert!(uses.same());
        uses.leave(3);
        assert!(!uses.same());
    }

    #[test]
    fn a_card_has_several_names_on_linux() {
        assert_eq!(card("alsa:hw:CARD=C920,DEV=0"), card("alsa:sysdefault:CARD=C920"));
        assert_ne!(card("alsa:hw:CARD=C920,DEV=0"), card("alsa:hw:CARD=Headset,DEV=0"));
        assert_ne!(card("alsa:default"), card("alsa:hw:CARD=C920,DEV=0"));
        assert_ne!(card("wasapi:{0.0.1.00000000}.{a}"), card("wasapi:{0.0.1.00000000}.{b}"));
    }
}
