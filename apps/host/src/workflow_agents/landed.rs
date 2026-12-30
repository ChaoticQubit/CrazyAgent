//! The overview refresh that follows landed changes.

use std::collections::HashMap;
use std::path::Path;
use std::sync::PoisonError;

use sdk::Refusal;
use sdk::generated::projects;

use super::{HARNESS, Store};
use crate::agents::{activity, host};

/// How long after the last accepted change the overview is written again.
const QUIET_MS: u64 = 10 * 60 * 1000;

/// How long a refresh that cannot start waits before the next look.
const RETRY_MS: u64 = 60 * 1000;

/// The landings the runner has settled, and the projects whose refresh waits.
#[derive(Default)]
pub(super) struct Landed {
    settled: HashMap<String, u64>,
    held: HashMap<String, u64>,
}

impl Landed {
    /// Tells the projects plugin of each landing that has been quiet long enough, once.
    pub(super) fn settle(
        &mut self,
        store: &Store<'_>,
        state_root: &Path,
        now_ms: u64,
    ) -> Result<(), Refusal> {
        for (project, at_ms) in activity::accepted(state_root) {
            let quiet = now_ms.saturating_sub(at_ms) >= QUIET_MS;
            if !quiet || self.settled.get(&project) == Some(&at_ms) {
                continue;
            }
            store.projects(&projects::OVERVIEW_SAVE, |host| {
                crazyagent_plugin_projects::landing_settled(host, &project, at_ms)
            })?;
            self.settled.insert(project, at_ms);
        }
        Ok(())
    }

    /// Whether a landed project's overview may start now. One that may not is not looked at
    /// again for [`RETRY_MS`].
    pub(super) fn ready(&mut self, store: &Store<'_>, project: &str, now_ms: u64) -> bool {
        if self.held.get(project).is_some_and(|until| now_ms < *until) {
            return false;
        }
        let db = store.db.lock().unwrap_or_else(PoisonError::into_inner);
        let ready = host::could_pick(&db, HARNESS, project, now_ms);
        drop(db);
        if !ready {
            self.wait(project, now_ms);
        }
        ready
    }

    /// Holds a project's refresh for [`RETRY_MS`].
    pub(super) fn wait(&mut self, project: &str, now_ms: u64) {
        self.held
            .insert(project.to_owned(), now_ms.saturating_add(RETRY_MS));
    }
}
