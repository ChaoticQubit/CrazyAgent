use std::path::Path;

use kernel_processes::exec::End;
use kernel_sandbox::policy::{AgentAccess, HomeCaches};

use super::Held;
use crate::layout::HostLayout;
use crate::sdk_exec::{Leaves, torn_down};

/// What a run's home holds of its agent's caches: nothing to keep, or what goes to the shelf
/// when the run ends and under which label. Only macOS keeps any.
#[derive(Default)]
pub(super) struct Carried {
    #[cfg(target_os = "macos")]
    kept: Option<macos::Kept>,
}

/// The run whose home is about to start.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(super) struct Starting<'a> {
    pub(super) project: &'a Path,
    pub(super) agent: &'a str,
    pub(super) access: AgentAccess,
    pub(super) writes_checkout: bool,
    pub(super) choice: HomeCaches,
    pub(super) home: &'a Path,
}

/// Gives a new home the caches the project's choice allows this run. It never refuses: what
/// is unclear is set aside and logged, and the run starts with empty caches. The caller holds
/// the agents lock, and the run's program has not started. Inputs: the layout and the run.
/// Output: what to carry from this home when the run ends.
pub(super) fn take_in(layout: &HostLayout, starting: &Starting<'_>) -> Carried {
    #[cfg(target_os = "macos")]
    return Carried {
        kept: macos::take_in(layout, starting),
    };
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (layout, starting);
        Carried::default()
    }
}

/// Ends a run's files: its caches move to the shelf unless a process of the run may still
/// live, then everything else is removed. Inputs: the layout, what the home carries, how the
/// run ended and the run's files.
pub(super) fn leave(layout: &HostLayout, carried: Carried, end: End, leaves: &Leaves) {
    #[cfg(target_os = "macos")]
    if let Some(kept) = carried.kept
        && end != End::Unconfirmed
    {
        macos::put_out(layout, &kept, &leaves.home);
    }
    #[cfg(not(target_os = "macos"))]
    let _ = (layout, carried, end);
    torn_down(&leaves.folder, &leaves.profile);
}

/// Sets aside the shelves of agents that have no record or a discarded one, and none while a
/// record cannot be read. Inputs: the layout and what is held.
pub(super) fn discard_strays(layout: &HostLayout, held: &Held) {
    if !held.records.all_read() {
        return;
    }
    #[cfg(target_os = "macos")]
    macos::discard_strays(layout, held);
    #[cfg(not(target_os = "macos"))]
    let _ = layout;
}

#[cfg(target_os = "macos")]
mod macos {
    use std::path::Path;

    use kernel_sandbox::home_cache::{self, Label};
    use kernel_sandbox::policy::HomeCaches;

    use super::{Held, HostLayout, Starting};
    use crate::agents::records::State;
    use crate::project_policy::caches::{named, removing};

    pub(super) struct Kept {
        project: String,
        agent: String,
        label: Label,
    }

    pub(super) fn take_in(layout: &HostLayout, starting: &Starting<'_>) -> Option<Kept> {
        let project = named(starting.project)?;
        let run = Label::of(starting.access, starting.writes_checkout);
        let mut held = None;
        removing(layout, |runtime| {
            held = home_cache::move_in(
                runtime,
                &project,
                starting.agent,
                run,
                starting.choice,
                starting.home,
            )?;
            Ok(())
        });
        (starting.choice != HomeCaches::ClearEveryLaunch).then(|| Kept {
            project,
            agent: starting.agent.to_owned(),
            label: held.map_or(run, |held| held.lower(run)),
        })
    }

    pub(super) fn put_out(layout: &HostLayout, kept: &Kept, home: &Path) {
        removing(layout, |runtime| {
            home_cache::move_out(runtime, &kept.project, &kept.agent, kept.label, home)
        });
    }

    pub(super) fn discard_strays(layout: &HostLayout, held: &Held) {
        let kept: Vec<&str> = held
            .records
            .all()
            .filter(|record| record.state != State::Discarded)
            .map(|record| record.id.as_str())
            .collect();
        removing(layout, |runtime| {
            home_cache::set_aside_strays(runtime, &kept)
        });
    }
}
