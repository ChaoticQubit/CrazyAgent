use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// How long a key a method took is kept. IBus gives a key back after 25 seconds at the latest,
/// D-Bus' own limit for an answer, and may first wait as long for its daemon.
const AGE_MAX: Duration = Duration::from_secs(60);

/// The most keys kept: more than a held key repeats while IBus waits for an answer.
const KEYS_MAX: usize = 4_096;

/// What tells one key event from another, which a copy of it keeps: the server's time, the key's
/// number on the keyboard, and whether it went down.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Key {
    pub time_ms: u32,
    pub code: u16,
    pub down: bool,
}

/// A key a method has, whose turn it was typed in, and since when.
#[derive(Debug)]
struct Held {
    key: Key,
    turn: u64,
    since: Instant,
}

/// The keys input methods have and the turn of the keyboard each was typed in. A turn is one
/// view's, from the moment keys go to it until they no longer do, and one runs at a time.
#[derive(Debug, Default)]
pub struct Handed {
    turns: u64,
    runs: Option<u64>,
    keys: VecDeque<Held>,
}

impl Handed {
    /// Starts a view's turn, which ends any other. Output: the turn.
    pub fn begin(&mut self) -> u64 {
        self.turns += 1;
        self.runs = Some(self.turns);
        self.turns
    }

    /// Ends a turn, unless another began since. Input: the turn.
    pub fn end(&mut self, turn: u64) {
        if self.runs == Some(turn) {
            self.runs = None;
        }
    }

    /// Notes a key on its way to the method of the view whose turn runs, if one does. Inputs: the
    /// key and the time now.
    pub fn take(&mut self, key: Key, now: Instant) {
        self.age(now);
        let Some(turn) = self.runs else {
            return;
        };
        if self.keys.len() == KEYS_MAX {
            self.keys.pop_front();
        }
        self.keys.push_back(Held {
            key,
            turn,
            since: now,
        });
        assert!(self.keys.len() <= KEYS_MAX, "the list is bounded");
    }

    /// Forgets a key its method left at once or is done with, the latest of those alike. Input:
    /// the key.
    pub fn done(&mut self, key: Key) {
        if let Some(at) = self.keys.iter().rposition(|held| held.key == key) {
            self.keys.remove(at);
        }
    }

    /// Takes a key a method puts back, the earliest of those alike. Inputs: the key and the time
    /// now. Output: whether it goes on, as all do but one typed in a turn that is over.
    pub fn back(&mut self, key: Key, now: Instant) -> bool {
        self.age(now);
        let at = self.keys.iter().position(|held| held.key == key);
        let held = at.and_then(|at| self.keys.remove(at));
        held.is_none_or(|held| self.runs == Some(held.turn))
    }

    /// Whether the method still has a key of the turn that runs. Input: the time now. Output: the
    /// answer.
    pub fn holds(&mut self, now: Instant) -> bool {
        self.age(now);
        self.keys.iter().any(|held| self.runs == Some(held.turn))
    }

    /// Forgets the keys that are too old. Input: the time now.
    fn age(&mut self, now: Instant) {
        let old = |held: &Held| now.saturating_duration_since(held.since) > AGE_MAX;
        while self.keys.front().is_some_and(old) {
            self.keys.pop_front();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(time_ms: u32, code: u16) -> Key {
        Key {
            time_ms,
            code,
            down: true,
        }
    }

    #[test]
    fn a_key_put_back_goes_on_while_its_turn_runs_and_nowhere_after() {
        let (mut handed, now) = (Handed::default(), Instant::now());
        let first = handed.begin();
        for code in 1..=4 {
            handed.take(key(10, code), now);
        }
        assert!(handed.back(key(10, 1), now), "its turn runs");
        let second = handed.begin();
        assert_ne!(first, second);
        assert!(!handed.back(key(10, 2), now), "another view has the keys");
        handed.end(first);
        handed.take(key(20, 9), now);
        assert!(handed.back(key(20, 9), now), "the second turn still runs");
        handed.end(second);
        assert!(!handed.back(key(10, 3), now), "the page has the keys");
        handed.begin();
        assert!(!handed.back(key(10, 4), now), "a new turn is not the old");
    }

    #[test]
    fn a_key_no_method_took_in_a_turn_always_goes_on() {
        let (mut handed, now) = (Handed::default(), Instant::now());
        handed.take(key(5, 1), now);
        let turn = handed.begin();
        handed.take(key(10, 1), now);
        handed.end(turn);
        handed.take(key(20, 1), now);
        let up = Key {
            down: false,
            ..key(10, 1)
        };
        for other in [key(5, 1), key(20, 1), key(11, 1), key(10, 2), up] {
            assert!(handed.back(other, now), "{other:?}");
        }
        assert!(!handed.back(key(10, 1), now));
        assert!(handed.back(key(10, 1), now), "one key is stopped once");
    }

    #[test]
    fn a_held_key_that_repeats_across_two_turns_is_told_apart_by_its_order() {
        let (mut handed, now) = (Handed::default(), Instant::now());
        for _ in 0..2 {
            handed.begin();
            handed.take(key(10, 1), now);
            handed.take(key(10, 1), now);
        }
        let back: Vec<bool> = (0..4).map(|_| handed.back(key(10, 1), now)).collect();
        assert_eq!(back, [false, false, true, true]);
    }

    #[test]
    fn a_key_its_method_left_or_is_done_with_is_no_longer_held() {
        let (mut handed, now) = (Handed::default(), Instant::now());
        assert!(!handed.holds(now));
        handed.begin();
        assert!(!handed.holds(now));
        handed.take(key(10, 1), now);
        handed.take(key(20, 2), now);
        assert!(handed.holds(now));
        handed.done(key(10, 1));
        assert!(handed.holds(now));
        assert!(handed.back(key(20, 2), now));
        assert!(!handed.holds(now));
        handed.take(key(30, 3), now);
        handed.begin();
        assert!(!handed.holds(now), "a key of the turn before");
        handed.done(key(99, 9));
        assert!(!handed.back(key(30, 3), now));
    }

    #[test]
    fn keys_are_kept_up_to_an_age_and_a_number() {
        let (mut handed, now) = (Handed::default(), Instant::now());
        let turn = handed.begin();
        handed.take(key(1, 1), now);
        let late = now + AGE_MAX;
        assert!(handed.holds(late));
        let later = late + Duration::from_millis(1);
        assert!(!handed.holds(later));
        handed.end(turn);
        assert!(handed.back(key(1, 1), later), "too old to be known");

        handed.begin();
        for at in 0..=KEYS_MAX as u32 {
            handed.take(key(at, 1), now);
        }
        assert_eq!(handed.keys.len(), KEYS_MAX);
        handed.begin();
        assert!(handed.back(key(0, 1), now), "the oldest went");
        assert!(!handed.back(key(1, 1), now));
        assert!(!handed.back(key(KEYS_MAX as u32, 1), now));
    }
}
