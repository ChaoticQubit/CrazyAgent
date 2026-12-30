//! Whether the administrator step of the Windows installer was done: without it no agent works
//! on Windows, while everything else in the app does.

use std::path::Path;

/// A start refused because a place that agents need is closed to them.
pub(crate) const CLOSED: &str = "agents_places_closed";

/// Refuses an agent's start on Windows while one of the places the administrator step opens is
/// closed, read from the places themselves at each start; one that cannot be read counts as
/// closed. Other systems have no such step. Input: the folders the start uses. Output: nothing,
/// or [`CLOSED`].
pub(crate) fn open_for(folders: &[&Path]) -> Result<(), &'static str> {
    judged(closed(folders))
}

fn judged(closed: Option<String>) -> Result<(), &'static str> {
    match closed {
        None => Ok(()),
        Some(place) => {
            eprintln!("host_agent_places_closed {place}");
            Err(CLOSED)
        }
    }
}

#[cfg(windows)]
fn closed(folders: &[&Path]) -> Option<String> {
    crazyagent_win_sandbox::closed_to_agents(folders.iter().copied())
}

#[cfg(not(windows))]
const fn closed(_: &[&Path]) -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_declined_step_refuses_an_agent_with_its_own_code() {
        assert_eq!(judged(Some("the null device".into())), Err(CLOSED));
        assert_eq!(judged(None), Ok(()));
    }

    #[cfg(not(windows))]
    #[test]
    fn a_system_without_the_step_refuses_nothing() {
        assert_eq!(open_for(&[Path::new("/")]), Ok(()));
    }

    /// On a computer where the step was not done.
    #[cfg(windows)]
    #[test]
    #[ignore = "needs a computer without the administrator step"]
    fn a_start_is_refused_where_the_step_was_not_done() {
        let folder = std::env::temp_dir();
        assert_eq!(open_for(&[folder.as_path()]), Err(CLOSED));
    }
}
