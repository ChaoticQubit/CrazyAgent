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

/// A key a method has, whose turn it was typed in, since when, and whether the program it was
/// typed for has ended.
#[derive(Debug)]
struct Held {
    key: Key,
    turn: u64,
    since: Instant,
    ended: bool,
}

/// The keys input methods have and the turn of the keyboard each was typed in. A turn is one
/// view's, from the moment keys go to it until they no longer do, and one runs at a time. Of the
/// keys typed outside a turn only the time of the latest is kept. `before` is the latest key's
/// time as the turn that runs began, and `first` that of its own first key.
#[derive(Debug, Default)]
pub struct Handed {
    turns: u64,
    runs: Option<u64>,
    keys: VecDeque<Held>,
    latest: Option<u32>,
    before: Option<u32>,
    first: Option<u32>,
    returned: Option<Key>,
}

/// Whether a server's time is earlier than another, as its clock goes on from 0 after the largest.
/// Inputs: the two, less than 24 days apart. Output: the answer.
fn earlier(time_ms: u32, than: u32) -> bool {
    time_ms.wrapping_sub(than).cast_signed() < 0
}

impl Handed {
    /// Starts a view's turn, which ends any other. Output: the turn.
    pub fn begin(&mut self) -> u64 {
        self.turns += 1;
        self.runs = Some(self.turns);
        self.before = self.latest;
        self.first = None;
        self.turns
    }

    /// Ends a turn, unless another began since. Input: the turn.
    pub fn end(&mut self, turn: u64) {
        if self.runs == Some(turn) {
            self.runs = None;
        }
    }

    /// Refuses what a turn brought once the program it was typed for has ended: a kept key goes on
    /// nowhere, and one that is not kept only when it is from a key typed since. The method still
    /// has them, as `holds` says. Nothing changes unless that turn runs. Input: the turn.
    pub fn forget(&mut self, turn: u64) {
        if self.runs != Some(turn) {
            return;
        }
        self.before = self.latest;
        self.first = None;
        let held = self.keys.iter_mut().filter(|held| held.turn == turn);
        held.for_each(|held| held.ended = true);
    }

    /// Notes a new key on its way to an input method. One typed while no turn runs is not kept,
    /// and is from then on what a key like it that comes back is taken for. Inputs: the key and
    /// the time now.
    pub fn take(&mut self, key: Key, now: Instant) {
        self.age(now);
        self.returned = self.returned.filter(|returned| *returned != key);
        let time = (key.time_ms != 0).then_some(key.time_ms);
        self.latest = time.or(self.latest);
        let Some(turn) = self.runs else {
            self.keys.retain(|held| held.key != key);
            return;
        };
        self.first = self.first.or(time);
        if self.keys.len() == KEYS_MAX {
            self.keys.pop_front();
        }
        self.keys.push_back(Held {
            key,
            turn,
            since: now,
            ended: false,
        });
        assert!(self.keys.len() <= KEYS_MAX, "the list is bounded");
    }

    /// Forgets a new key its method left at once or is done with, the latest of those alike. One
    /// that was put back is forgotten already. Input: the key.
    pub fn done(&mut self, key: Key) {
        if self.returned == Some(key) {
            return;
        }
        if let Some(at) = self.keys.iter().rposition(|held| held.key == key) {
            self.keys.remove(at);
        }
    }

    /// Takes a key a method puts back, the earliest of those alike, or one it made itself. Inputs:
    /// the key and the time now. Output: whether it goes on. A key that is kept does in its own
    /// turn, unless its program has ended. Any other does while no turn runs, and in a turn when it is not from before it.
    pub fn back(&mut self, key: Key, now: Instant) -> bool {
        self.age(now);
        self.returned = Some(key);
        let at = self.keys.iter().position(|held| held.key == key);
        match at.and_then(|at| self.keys.remove(at)) {
            Some(held) => !held.ended && self.runs == Some(held.turn),
            None => self.runs.is_none() || self.since_it_began(key.time_ms),
        }
    }

    /// Whether a key was typed in the turn that runs, by its time alone. Input: the server's time,
    /// where 0 is none and says nothing. Output: the answer, no when it cannot be told.
    fn since_it_began(&self, time_ms: u32) -> bool {
        let after = self.before.is_none_or(|before| earlier(before, time_ms));
        let own = self.first.is_some_and(|first| !earlier(time_ms, first));
        time_ms != 0 && after && own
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
    fn a_key_no_method_took_in_a_turn_goes_on_while_the_page_has_the_keys() {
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
        handed.take(key(70_000, 1), later);
        assert!(!handed.back(key(1, 1), later), "a terminal has the keys");

        handed.begin();
        let times = 80_000..=80_000 + KEYS_MAX as u32;
        for time_ms in times.clone() {
            handed.take(key(time_ms, 1), now);
        }
        assert_eq!(handed.keys.len(), KEYS_MAX);
        assert!(handed.back(key(*times.start(), 1), now), "its turn runs");
        handed.begin();
        assert!(!handed.back(key(*times.start(), 1), now), "the oldest");
        assert!(!handed.back(key(*times.start() + 1, 1), now));
        assert!(!handed.back(key(*times.end(), 1), now));
    }

    #[test]
    fn a_key_typed_in_the_page_goes_to_no_terminal_that_took_the_keys_since() {
        let (mut handed, now) = (Handed::default(), Instant::now());
        for time_ms in [100, 110] {
            handed.take(key(time_ms, 1), now);
        }
        assert!(handed.keys.is_empty(), "no key of the page is kept");
        assert!(handed.back(key(100, 1), now), "the page still has the keys");
        let turn = handed.begin();
        assert!(!handed.back(key(110, 1), now), "nothing was typed since");
        handed.take(key(200, 1), now);
        for late in [key(110, 1), key(110, 9), key(199, 1)] {
            assert!(!handed.back(late, now), "{late:?}");
        }
        assert!(handed.back(key(200, 9), now), "sent on under another code");
        assert!(handed.back(key(200, 1), now));
        handed.end(turn);
        assert!(handed.back(key(110, 1), now), "the page has the keys again");
    }

    #[test]
    fn the_first_turn_of_all_stops_what_was_typed_before_it() {
        let (mut handed, now) = (Handed::default(), Instant::now());
        handed.begin();
        assert!(!handed.back(key(100, 1), now));
        handed.take(key(200, 1), now);
        assert!(!handed.back(key(100, 1), now));
        assert!(handed.back(key(200, 9), now));
    }

    #[test]
    fn the_servers_time_goes_on_from_0_after_its_largest() {
        let (mut handed, now) = (Handed::default(), Instant::now());
        let before = u32::MAX - 20;
        handed.take(key(before, 1), now);
        handed.begin();
        handed.take(key(u32::MAX - 10, 2), now);
        handed.take(key(5, 2), now);
        assert!(!handed.back(key(before, 1), now));
        assert!(handed.back(key(u32::MAX - 10, 9), now));
        assert!(handed.back(key(5, 9), now));
        handed.begin();
        handed.take(key(30, 2), now);
        assert!(!handed.back(key(before, 1), now));
        assert!(!handed.back(key(5, 9), now));
        assert!(handed.back(key(30, 9), now));
    }

    #[test]
    fn a_key_with_no_time_goes_on_only_when_it_is_known_or_the_page_has_the_keys() {
        let (mut handed, now) = (Handed::default(), Instant::now());
        handed.take(key(100, 1), now);
        let turn = handed.begin();
        handed.take(key(0, 2), now);
        assert!(!handed.back(key(100, 1), now), "no time tells them apart");
        assert!(!handed.back(key(0, 9), now), "nobody knows its turn");
        assert!(handed.back(key(0, 2), now), "typed in this turn");
        handed.take(key(200, 2), now);
        assert!(handed.back(key(200, 9), now));
        for _ in 0..2 {
            handed.take(key(0, 3), now);
        }
        handed.take(key(0, 4), now);
        handed.end(turn);
        handed.take(key(0, 3), now);
        assert!(handed.back(key(0, 3), now), "the page's own key");
        assert!(!handed.back(key(0, 4), now), "the terminal's");
    }

    #[test]
    fn a_key_put_back_forgets_no_other_like_it_and_a_new_one_marked_later_is_forgotten() {
        let (mut handed, now) = (Handed::default(), Instant::now());
        handed.begin();
        for _ in 0..2 {
            handed.take(key(0, 1), now);
        }
        assert!(handed.back(key(0, 1), now));
        handed.done(key(0, 1));
        assert!(handed.holds(now), "the other is still with the method");
        handed.take(key(0, 1), now);
        handed.done(key(0, 1));
        assert!(handed.holds(now));
        assert!(handed.back(key(0, 1), now));
        assert!(!handed.holds(now));
    }

    #[test]
    fn a_key_held_as_its_program_ends_goes_to_no_program_after() {
        let (mut handed, now) = (Handed::default(), Instant::now());
        let old = handed.begin();
        handed.take(key(10, 1), now);
        handed.take(key(20, 2), now);
        handed.forget(old);
        assert!(handed.holds(now), "the method has not answered");
        assert!(!handed.back(key(10, 1), now));
        assert!(!handed.back(key(20, 9), now), "sent on under another code");
        handed.take(key(30, 3), now);
        assert!(handed.back(key(30, 3), now), "typed since");
        assert!(!handed.back(key(20, 2), now));
        assert!(!handed.holds(now));
    }

    #[test]
    fn a_program_that_ends_in_a_view_without_the_keys_changes_nothing() {
        let (mut handed, now) = (Handed::default(), Instant::now());
        let other = handed.begin();
        let turn = handed.begin();
        handed.take(key(10, 1), now);
        handed.forget(other);
        assert!(handed.back(key(10, 9), now));
        assert!(handed.back(key(10, 1), now), "its turn runs");
        handed.end(turn);
        handed.take(key(20, 1), now);
        handed.forget(turn);
        assert!(handed.back(key(20, 1), now), "the page's own key");
    }
}
