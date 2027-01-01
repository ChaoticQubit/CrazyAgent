//! How long a helper goes on in folders that agents change meanwhile.
use std::time::Duration;

/// The most files and folders one pass comes to. A project with 36 worktrees and the build folders of
/// ten of them holds 2.7 million.
pub const ENTRIES_MAX: u64 = 4_000_000;
/// The longest one pass waits in all for programs that keep files locked, which is as long as a start
/// waits for other agents.
pub const WAITS_MAX: Duration = Duration::from_secs(300);

/// What one pass may still do. It counts the files it comes to and the time other programs make it
/// wait, and never how long the disk takes, so a slow disk ends no pass, and new files, folders that
/// are moved about and locks end it at last.
#[derive(Debug)]
pub struct Limit {
    entries: u64,
    waits: Duration,
}

impl Default for Limit {
    fn default() -> Self {
        Self::of(ENTRIES_MAX, WAITS_MAX)
    }
}

impl Limit {
    /// Inputs: the most files and folders and the longest wait.
    pub fn of(entries: u64, waits: Duration) -> Self {
        Self { entries, waits }
    }

    /// Counts one file or folder the pass comes to. Output: whether the pass goes on with it, and never
    /// again once it did not.
    pub fn goes_on(&mut self) -> bool {
        if self.waits.is_zero() {
            self.entries = 0;
        }
        let goes_on = self.entries > 0;
        self.entries = self.entries.saturating_sub(1);
        goes_on
    }

    /// Takes off what the pass waited for other programs.
    pub fn waited(&mut self, time: Duration) {
        self.waits = self.waits.saturating_sub(time);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LONG: Duration = Duration::from_secs(1);

    /// Goes through folders an agent fills as fast as they are gone through: each file passed makes
    /// another one to come. Output: how many it passed.
    fn passed(mut limit: Limit, wait: Duration) -> u64 {
        let mut passed = 0;
        while limit.goes_on() {
            limit.waited(wait);
            passed += 1;
        }
        passed
    }

    #[test]
    fn files_without_end_end_a_pass() {
        assert_eq!(passed(Limit::of(5_000, LONG), Duration::ZERO), 5_000);
        assert_eq!(passed(Limit::default(), Duration::ZERO), ENTRIES_MAX);
    }

    #[test]
    fn locks_end_a_pass_long_before_its_files_do() {
        let wait = Duration::from_millis(500);
        assert_eq!(passed(Limit::default(), wait), 600);
        assert_eq!(passed(Limit::of(5_000, LONG), LONG * 2), 1);
    }

    #[test]
    fn a_pass_that_ended_stays_ended() {
        let mut limit = Limit::of(1, LONG);
        assert_eq!([(); 3].map(|()| limit.goes_on()), [true, false, false]);
        let mut limit = Limit::of(5, LONG);
        limit.waited(LONG);
        assert_eq!([(); 2].map(|()| limit.goes_on()), [false; 2]);
    }
}
