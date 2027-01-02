//! How long a helper goes on in folders that agents change meanwhile.
use std::fmt;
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
    longest: Duration,
    reached: Reached,
}

/// Where a pass ended: the most files and folders it may come to, how long it waited for other programs
/// when that was too long, and the folder that held the most of what it came to, with how many.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Reached {
    pub entries: u64,
    pub waited: Option<Duration>,
    pub most: Option<(String, u64)>,
}

impl fmt::Display for Reached {
    /// Names the limit and the folder in words that follow a colon.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.waited {
            Some(waited) => write!(
                f,
                "other programs kept files there locked for more than {} seconds in all, the longest \
                 CrazyAgent waits",
                waited.as_secs()
            )?,
            None => write!(
                f,
                "they hold more than {} files and folders, the most CrazyAgent goes through",
                thousands(self.entries)
            )?,
        }
        match &self.most {
            Some((path, entries)) => write!(
                f,
                "; the folder with the most is {path} with {}",
                thousands(*entries)
            ),
            None => Ok(()),
        }
    }
}

/// A number with a comma between each three digits.
pub fn thousands(number: u64) -> String {
    let digits = number.to_string();
    let mut text = String::with_capacity(digits.len() + digits.len() / 3);
    for (at, digit) in digits.chars().enumerate() {
        if at > 0 && (digits.len() - at).is_multiple_of(3) {
            text.push(',');
        }
        text.push(digit);
    }
    assert_eq!(text.replace(',', ""), digits);
    text
}

impl Default for Limit {
    fn default() -> Self {
        Self::of(ENTRIES_MAX, WAITS_MAX)
    }
}

impl Limit {
    /// Inputs: the most files and folders and the longest wait.
    pub fn of(entries: u64, waits: Duration) -> Self {
        Self {
            entries,
            waits,
            longest: waits,
            reached: Reached {
                entries,
                ..Reached::default()
            },
        }
    }

    /// Counts one file or folder the pass comes to. Output: whether the pass goes on with it, and never
    /// again once it did not.
    pub fn goes_on(&mut self) -> bool {
        if self.waits.is_zero() {
            self.reached.waited = Some(self.longest);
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

    /// Takes note of how many files and folders one folder holds. Inputs: how many the pass came to in
    /// it, and its path, asked for only when no folder before held as many.
    pub fn held(&mut self, entries: u64, path: impl FnOnce() -> String) {
        if self.reached.most.as_ref().map_or(0, |(_, most)| *most) < entries {
            self.reached.most = Some((path(), entries));
        }
    }

    /// Where the pass ended, or would end.
    pub fn reached(&self) -> Reached {
        self.reached.clone()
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

    /// The words name the limit that ended the pass and the folder that held the most.
    #[test]
    fn what_ended_a_pass_is_told_with_the_fullest_folder() {
        let mut limit = Limit::default();
        limit.held(3, || r"C:\work".to_owned());
        limit.held(1_234_567, || r"C:\work\cache".to_owned());
        limit.held(1_234_567, || unreachable!("no more than before"));
        assert_eq!(
            limit.reached().to_string(),
            "they hold more than 4,000,000 files and folders, the most CrazyAgent goes through; the \
             folder with the most is C:\\work\\cache with 1,234,567"
        );
        limit.waited(WAITS_MAX);
        assert!(!limit.goes_on());
        let told = limit.reached().to_string();
        assert!(
            told.starts_with("other programs kept files there locked for more than 300 seconds"),
            "{told}"
        );
        assert!(told.ends_with(r"is C:\work\cache with 1,234,567"), "{told}");
        for (number, text) in [(0, "0"), (999, "999"), (1_000, "1,000")] {
            assert_eq!(thousands(number), text);
        }
    }
}
