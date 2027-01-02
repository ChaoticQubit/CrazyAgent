//! Whether this computer can hold an agent, asked before anything is made or ended for one.

use std::path::Path;
use std::sync::atomic::Ordering;

use kernel_processes::exec::Owner;
use kernel_sandbox::error::SandboxError;
use kernel_sandbox::lines::refusal_code;
use sdk::Refusal;

use super::{AgentCaps, SEQ, failed};
use crate::layout::agents_held;
use crate::project_policy;
use crate::sdk_exec::{run_key, torn_down};

/// The refusal of a run whose sandbox was not installed, for a reason with no code of its own.
const REFUSED: &str = "agents_sandbox_refused";

/// The code of an agent's sandbox that was not installed: what the computer lacks for it, what
/// the project's choices refuse, or [`REFUSED`]. Input: the error. Output: the code.
pub(super) fn code_of(error: &SandboxError) -> &'static str {
    refusal_code(error)
        .or_else(|| project_policy::refusal(error))
        .unwrap_or(REFUSED)
}

/// The refusal of an agent whose sandbox was not installed, with its reason in the host's log.
pub(super) fn refused(error: &SandboxError) -> Refusal {
    eprintln!("{REFUSED} {error}");
    failed(code_of(error))
}

impl AgentCaps {
    /// Whether this computer can hold an agent of a project, asked before a start makes a copy, a
    /// branch or a record and before it ends the run it replaces. Only Linux can lack something, so
    /// only there is it tried ([`AgentCaps::tries_a_hold`]). Inputs: the project's id and folder.
    /// Output: nothing, or the refusal the start itself would give.
    pub(super) fn holds_agents(&self, project: &str, root: &Path) -> Result<(), Refusal> {
        #[cfg(test)]
        if let Some(code) = self.unheld {
            return Err(failed(code));
        }
        self.stays(project)?;
        if !cfg!(target_os = "linux") {
            return Ok(());
        }
        self.tries_a_hold(project, root)
    }

    /// Installs a sandbox like an agent's over a project, starts nothing in it and removes its
    /// files. Inputs: the project's id and folder. Output: nothing, or the refusal.
    pub(super) fn tries_a_hold(&self, project: &str, root: &Path) -> Result<(), Refusal> {
        let paths = self.projects.launch_paths(project)?;
        let key = run_key(std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed));
        let leaves = self.exec.reserve(&key, Owner(0)).map_err(failed)?;
        let tmp = leaves.folder.join("tmp");
        let run = [leaves.home.as_path(), tmp.as_path(), &leaves.profile];
        let held = agents_held(&self.layout, root, run, &paths);
        torn_down(&leaves.folder, &leaves.profile);
        held.map_err(|error| refused(&error))
    }
}
