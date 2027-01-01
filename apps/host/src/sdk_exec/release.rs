use std::path::Path;
use std::time::Duration;

use crate::layout::HostLayout;

#[cfg(any(windows, test))]
pub(super) mod later;
#[cfg_attr(
    not(any(windows, test)),
    expect(dead_code, reason = "only Windows has access that stays")
)]
mod told;

#[cfg(windows)]
use told::Fullest;
pub(super) use told::Kept;

/// How long the end of one run that somebody waits for waits for other agents that are starting or
/// ending.
pub(super) const AT_ITS_END: Duration = Duration::from_secs(5);

/// How long a release nobody waits for waits for other agents.
#[cfg(windows)]
pub(super) const AFTER_IT: Duration = Duration::from_secs(300);

/// What the release of a run did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Release {
    /// The run has no access to anything any more.
    Done,
    /// A program of the run is still there, and keeps all it has.
    Running,
    /// Some access stays recorded in the grants folder, where [`left`] finds it, with what it is on
    /// when that is known.
    Failed(Option<Kept>),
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
            Release::Failed(kept(error))
        }
    }
}

#[cfg(windows)]
fn kept(error: crazyagent_win_sandbox::BoundaryError) -> Option<Kept> {
    use crazyagent_win_sandbox::BoundaryError::Stays;
    use crazyagent_win_sandbox::limit::thousands;
    let Stays {
        count,
        first,
        away,
        endless,
    } = error
    else {
        return None;
    };
    let fullest = endless.filter(|reached| reached.waited.is_none());
    let fullest = fullest.and_then(|reached| {
        let (path, entries) = reached.most?;
        Some(Fullest {
            limit: thousands(reached.entries),
            path,
            entries: thousands(entries),
        })
    });
    Some(Kept {
        count,
        first,
        away,
        fullest,
    })
}

#[cfg(not(windows))]
pub(super) fn release(_profile: &Path, _longest: Duration) -> Release {
    Release::Done
}

/// The name of the container a run's profile file is for, none when it cannot be read.
#[cfg(windows)]
pub(super) fn container(profile: &Path) -> Option<String> {
    boundary(profile).map(|boundary| boundary.container)
}

#[cfg(windows)]
fn boundary(profile: &Path) -> Option<crazyagent_win_sandbox::profile::BoundaryProfile> {
    let text = std::fs::read_to_string(profile).ok()?;
    crazyagent_win_sandbox::profile::BoundaryProfile::decode(&text).ok()
}

/// Tells the owner, once, what a run that ended still has access to. Inputs: the run's profile file,
/// which names the grants folder in the host's state root, and what is left.
#[cfg(windows)]
pub(super) fn tell(profile: &Path, kept: &Kept) {
    let Some(boundary) = boundary(profile) else {
        return;
    };
    if let Some(root) = Path::new(&boundary.grants).parent() {
        told::tell(root, &boundary.container, Some(kept), say);
    }
}

#[cfg(not(windows))]
pub(super) fn tell(_profile: &Path, _kept: &Kept) {}

/// Says words for the owner to the program that started the host, which shows them.
#[cfg(windows)]
fn say(words: &str) {
    eprintln!("host_says {words}");
}

/// Releases every run that ended and still has access, whoever started it: one whose release failed,
/// one whose host was killed, one of an earlier version. A run that is starting or still there is
/// passed over, and the owner is told, once, of each that stays. It waits for other agents as long
/// as a release nobody waits for does, in all. Input: the layout. Output: the containers whose
/// access stays.
#[cfg(windows)]
pub(super) fn left(layout: &HostLayout) -> Vec<String> {
    let root = layout.state_root();
    let grants = root.join(kernel_sandbox::windows::GRANTS_FOLDER);
    let failed = match crazyagent_win_sandbox::release_left(&grants, AFTER_IT) {
        Ok(failed) => failed,
        Err(error) => {
            eprintln!("exec_runs_not_released cause={error:?}");
            return Vec::new();
        }
    };
    let names: Vec<String> = failed.iter().map(|(name, _)| name.clone()).collect();
    if !names.is_empty() {
        eprintln!("exec_runs_not_released count={}", names.len());
    }
    told::keep_only(root, &names);
    for (name, error) in failed {
        told::tell(root, &name, kept(error).as_ref(), say);
    }
    names
}

#[cfg(not(windows))]
pub(super) fn left(_layout: &HostLayout) -> Vec<String> {
    Vec::new()
}
