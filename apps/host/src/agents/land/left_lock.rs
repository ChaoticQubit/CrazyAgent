use std::time::Duration;

use sdk::Refusal;

use super::super::records::{Record, State};
use super::super::writer::{boot, since_boot};
use super::super::{AgentCaps, Held, now_ms};
use kernel_storage::folder::{Below, Stood};

/// The refusal while another git holds the index the host reads an agent's copy with.
pub(in super::super) const LOCKED: &str = "agents_copy_locked";

/// Whether an index lock counts as left: no git of this boot can hold one that is older, and one
/// may hold it for up to `longest`. Inputs: the lock's age, how long ago the computer started and
/// `longest`.
fn is_left(age: Duration, since_boot: Duration, longest: Duration) -> bool {
    age >= longest.min(since_boot)
}

impl AgentCaps {
    /// Frees the index of an open agent's copy from a git that stopped with it, once nothing of
    /// that agent and no read of its copy runs. The project's own index is another one and stays as
    /// it is. Inputs: what is held and the agent's record.
    pub(super) fn unlocked(&self, held: &Held, record: &Record) {
        let id = record.id.as_str();
        let gone = matches!(record.state, State::Stopped | State::Finished)
            && !held.live.contains_key(id)
            && !record.writer.may_remain(boot())
            && self.reads.none_of(id);
        if !gone {
            return;
        }
        let Ok(root) = Below::open(&record.root) else {
            return;
        };
        let lock = format!(".git/worktrees/{id}/index.lock").into_bytes();
        let left = matches!(root.stood(&lock), Ok(Stood::Thing(_)))
            && root.changed_ms(&lock).is_ok_and(|at| {
                let age = Duration::from_millis(now_ms().saturating_sub(at));
                is_left(age, since_boot(), self.git_limits.lock_left)
            });
        if left {
            match root.remove_own(&lock) {
                Ok(()) => eprintln!("agents_left_lock_removed id={id}"),
                Err(error) => eprintln!("agents_left_lock_stays id={id} {}", error.kind()),
            }
        }
    }

    /// [`AgentCaps::unlocked`] before a read of an agent's copy, unless the agent is decided on.
    /// Input: the agent's id.
    pub(in super::super) fn unlocked_for(&self, id: &str) -> Result<(), Refusal> {
        let held = self.held.look();
        let record = Self::record(&held, id)?;
        if held.deciding.as_deref() != Some(id) {
            self.unlocked(&held, &record);
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "left_lock_tests.rs"]
mod tests;
