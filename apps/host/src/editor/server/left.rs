//! What a stop of an editor could not end, asked again at each later try.

use std::path::{Path, PathBuf};

use kernel_processes::exec::Containment;
use rustix::process::Pid;

#[cfg(target_os = "macos")]
const ASK_TIME: std::time::Duration = std::time::Duration::from_secs(2);

/// What tells whether anything an editor started still runs.
pub(super) enum Ask {
    /// The folder only its sandbox may write into.
    Sandbox(PathBuf),
    /// What follows a Full access editor, none where nothing does.
    Followed(Option<Box<dyn Containment>>),
}

/// What a stop could not end.
pub(super) struct Left {
    /// Processes known by their own id.
    pub(super) processes: Vec<Pid>,
    /// The server's group, when it still had a member.
    pub(super) group: Option<Pid>,
    /// What to ask, none once it told that nothing is left.
    pub(super) ask: Option<Ask>,
}

impl Left {
    /// Asks whether any of it still runs, and ends what it may end.
    ///
    /// # Errors
    ///
    /// The name and number of each program that still runs, or none when it cannot be told which or
    /// whether one does.
    pub(super) fn asked(&mut self) -> Result<(), Vec<String>> {
        match self.ask.take() {
            Some(Ask::Sandbox(home)) => end_sandboxed(&home).inspect_err(|_| {
                self.ask = Some(Ask::Sandbox(home));
            }),
            Some(Ask::Followed(ends)) => {
                let Some(ends) = ends else {
                    self.ask = Some(Ask::Followed(None));
                    return Err(Vec::new());
                };
                ends.end_or_keep().map_err(|(_, kept)| {
                    let named = kept.as_ref().map(|kept| kept.named());
                    self.ask = Some(Ask::Followed(kept));
                    named.unwrap_or_default()
                })
            }
            None => {
                let there = self.processes.iter().any(|pid| there(*pid))
                    || self.group.is_some_and(group_there);
                (!there).then_some(()).ok_or_else(Vec::new)
            }
        }
    }
}

pub(super) fn there(process: Pid) -> bool {
    rustix::process::test_kill_process(process).is_ok()
}

pub(super) fn group_there(group: Pid) -> bool {
    rustix::process::test_kill_process_group(group).is_ok()
}

/// Ends what runs in the sandbox of a project's editor, which must not run. Input: its data folder.
///
/// # Errors
///
/// As [`Left::asked`].
#[cfg(target_os = "macos")]
pub(super) fn end_sandboxed(home: &Path) -> Result<(), Vec<String>> {
    crazyagent_macos_fs::end_boxed(home, ASK_TIME)
}

/// Where no editor runs confined, nothing tells of one.
#[cfg(not(target_os = "macos"))]
pub(super) fn end_sandboxed(_: &Path) -> Result<(), Vec<String>> {
    Err(Vec::new())
}
