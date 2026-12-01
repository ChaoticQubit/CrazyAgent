#![cfg(unix)]

use super::{ENDING_POLL, Ending, Leftovers, Lineage, SETTLE, Unstopped};
use std::time::Instant;

impl Lineage {
    /// A lineage of `leader` read from `table`, a listing command a unit row controls, in
    /// place of the process table; every other read of the lineage stays the real one.
    /// Inputs: the leader's process id and the listing command. Output: as for
    /// [`Lineage::of`].
    #[cfg(test)]
    pub(crate) fn listed_by(
        leader: u32,
        table: &'static [&'static str],
    ) -> Result<Self, super::Unstopped> {
        Self::reading(leader, table, None)
    }

    /// Ends every process the lineage knows now and waits for them, as a hold's End does
    /// but on the caller's thread: SIGTERM once, then SIGKILL on each pass once `SETTLE`
    /// has passed, each signal only through [`Lineage::pass`], which sends it to one process
    /// at a time and only to one a fresh listing still shows with the start it was known by.
    /// Bounded by `SETTLE` of grace plus `SETTLE` of SIGKILL passes. A lineage whose first
    /// read did not find its leader, so whose session cannot be followed, is never taken as
    /// ended. Input: the lineage, read before its pane was killed. Output: Ok once a checked
    /// pass finds none of its processes, else the processes still running or, when a read
    /// failed, unchecked.
    pub(crate) fn end_now(mut self) -> Result<(), Unstopped> {
        if self.leader_started.is_none() {
            self.unchecked = true;
            self.name();
            return Err(Unstopped::Left(Leftovers(Box::new(self))));
        }
        let started = Instant::now();
        let mut signal = Some(Ending::Term);
        loop {
            let checked = self.pass(signal, false) == Some(true);
            assert_eq!(checked, !self.unchecked);
            if checked && self.known.is_empty() {
                return Ok(());
            }
            let waited = started.elapsed();
            if waited >= SETTLE * 2 {
                self.name();
                return Err(Unstopped::Left(Leftovers(Box::new(self))));
            }
            signal = (waited >= SETTLE).then_some(Ending::Kill);
            std::thread::sleep(ENDING_POLL);
        }
    }
}
