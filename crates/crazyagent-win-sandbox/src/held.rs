//! The order one helper takes its locks in, and the place of a file's own lock.
use std::cell::Cell;

/// What a helper holds of the locks all helpers of a user share.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Holds {
    Nothing,
    /// The turn: no other helper changes a list.
    Turn,
    /// One file or folder: no other helper changes its list, and none has the turn.
    File,
}

/// What one helper holds now. It takes the turn or one file's lock only when it holds neither, so no
/// two helpers ever wait for each other.
#[derive(Debug)]
pub struct Held(Cell<Holds>);

impl Default for Held {
    fn default() -> Self {
        Self(Cell::new(Holds::Nothing))
    }
}

impl Held {
    /// Notes that the turn or a file is about to be taken. Input: which.
    ///
    /// # Panics
    ///
    /// When the helper holds one of them already.
    pub fn takes(&self, what: Holds) {
        assert_ne!(what, Holds::Nothing);
        let held = self.0.replace(what);
        assert_eq!(held, Holds::Nothing, "a helper holds the turn or one file");
    }

    /// Notes that what [`Self::takes`] noted is held no more. Input: which.
    ///
    /// # Panics
    ///
    /// When the helper held something else.
    pub fn gives(&self, what: Holds) {
        let held = self.0.replace(Holds::Nothing);
        assert_eq!(held, what, "a helper gives back what it took");
    }
}

/// The place everybody passes on the way to the gate, so that one who wants it alone gets it next.
pub const DOOR: u64 = 0;
/// The place whoever has the turn holds alone and everybody who changes one file holds with others.
pub const GATE: u64 = 1;
const FIRST_FILE: u64 = 2;
const FILES: u64 = 1 << 62;

/// The place of one file's lock, the same for each of its names. Two files may share a place, which
/// makes one wait for the other and nothing else. Inputs: the file's volume and id. Output: a place
/// that is neither the door nor the gate.
pub fn place_of(volume: u64, id: [u8; 16]) -> u64 {
    const BASIS: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0100_0000_01b3;
    let bytes = volume.to_le_bytes().into_iter().chain(id);
    let mixed = bytes.fold(BASIS, |mixed, byte| {
        (mixed ^ u64::from(byte)).wrapping_mul(PRIME)
    });
    let place = FIRST_FILE + mixed % FILES;
    assert!(place > DOOR && place > GATE);
    place
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_turn_and_a_file_come_one_after_the_other() {
        let held = Held::default();
        for what in [Holds::Turn, Holds::File, Holds::File, Holds::Turn] {
            held.takes(what);
            held.gives(what);
        }
    }

    #[test]
    #[should_panic(expected = "a helper holds the turn or one file")]
    fn the_turn_is_never_taken_with_a_file_held() {
        let held = Held::default();
        held.takes(Holds::File);
        held.takes(Holds::Turn);
    }

    #[test]
    #[should_panic(expected = "a helper holds the turn or one file")]
    fn a_file_is_never_taken_with_the_turn_held() {
        let held = Held::default();
        held.takes(Holds::Turn);
        held.takes(Holds::File);
    }

    #[test]
    #[should_panic(expected = "a helper gives back what it took")]
    fn nothing_is_given_back_that_was_not_taken() {
        Held::default().gives(Holds::File);
    }

    #[test]
    fn files_one_after_another_have_places_of_their_own() {
        let mut places: Vec<u64> = (0..20_000_u64)
            .map(|number| {
                let mut id = [0; 16];
                id[..8].copy_from_slice(&number.to_le_bytes());
                place_of(7, id)
            })
            .collect();
        assert_eq!(place_of(7, [0; 16]), places[0]);
        assert_ne!(place_of(8, [0; 16]), places[0]);
        places.sort_unstable();
        places.dedup();
        assert_eq!(places.len(), 20_000);
        assert!(places[0] > GATE);
    }
}
