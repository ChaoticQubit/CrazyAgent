use std::path::Path;
use std::time::Duration;

use crate::layout::HostLayout;

/// How long the end of one run waits for other agents that are starting or ending.
pub(super) const AT_ITS_END: Duration = Duration::from_secs(5);

/// What the release of a run did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(
    not(any(windows, test)),
    expect(dead_code, reason = "only Windows has one")
)]
pub(super) enum Release {
    /// The run has no access to anything any more.
    Done,
    /// A program of the run is still there, and keeps all it has.
    Running,
    /// The access stays recorded in the grants folder, where [`left`] finds it.
    Failed,
}

/// Takes the access of a run's container off every folder the run had, its home included. macOS and
/// Linux give a run nothing that stays, so there is nothing to do. Inputs: the run's profile file,
/// empty or missing for a run that never had a sandbox, and the longest wait for other agents.
#[cfg(windows)]
pub(super) fn release(profile: &Path, longest: Duration) -> Release {
    use crazyagent_win_sandbox::{BoundaryError, release_run};
    let never = std::fs::symlink_metadata(profile).map_or_else(
        |error| error.kind() == std::io::ErrorKind::NotFound,
        |found| found.is_file() && found.len() == 0,
    );
    if never {
        return Release::Done;
    }
    match release_run(profile, longest) {
        Ok(()) => Release::Done,
        Err(BoundaryError::Running) => {
            eprintln!("exec_run_not_released cause=running");
            Release::Running
        }
        Err(error) => {
            eprintln!("exec_run_not_released cause={error:?}");
            Release::Failed
        }
    }
}

#[cfg(not(windows))]
pub(super) fn release(_profile: &Path, _longest: Duration) -> Release {
    Release::Done
}

/// Releases every run that ended and still has access, whoever started it: one whose release failed,
/// one whose host was killed, one of an earlier version. A run that is starting or still there is
/// passed over. Inputs: the layout and the longest wait for other agents in all.
#[cfg(windows)]
pub(super) fn left(layout: &HostLayout, longest: Duration) {
    let grants = layout
        .state_root()
        .join(kernel_sandbox::windows::GRANTS_FOLDER);
    match crazyagent_win_sandbox::release_left(&grants, longest) {
        Ok(kept) if kept.is_empty() => {}
        Ok(kept) => eprintln!("exec_runs_not_released count={}", kept.len()),
        Err(error) => eprintln!("exec_runs_not_released cause={error:?}"),
    }
}

#[cfg(not(windows))]
pub(super) fn left(_layout: &HostLayout, _longest: Duration) {}
