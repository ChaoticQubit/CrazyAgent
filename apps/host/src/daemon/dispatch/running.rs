use std::collections::BTreeMap;
use std::sync::Arc;

use bus_gateway::{Gateway, Switches};
use crazyagent_plugin_workflow::running_runs;
use sdk::Refusal;
use sdk::generated::workflow;
use sdk_host::{Bound, Providers};

use super::{Dispatch, STORE_FAILED, Security};
use crate::gateway::host_refusals;
use crate::sdk_install::{Installs, STOP_LAPSED, Task};
use crate::sdk_storage::{HostLog, StorageCaps};
use crate::store;
use crate::workflow_graphs::{Graphs, WORKFLOW_PLUGIN};

/// The refusal of a stop while work runs that the owner did not agree to stop.
const WORK_RUNNING: &str = "agents_running";

/// The kind of counted work a call does, if it does one a stop would cut off.
pub(super) fn task_of(capability: &str) -> Option<Task> {
    match capability {
        "projects.move_home" | "projects.end_move" | "projects.move_project" => Some(Task::Moves),
        "agent_desk.accept" | "agent_desk.undo" | "agents.accept" | "agents.undo" => {
            Some(Task::Landings)
        }
        "model.spend_reset" | "model.spend_reset_now" => Some(Task::Resets),
        _ => None,
    }
}

/// The work that runs now, by kind, and whether some of it could not be counted.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Working {
    pub(crate) kinds: BTreeMap<&'static str, usize>,
    pub(crate) uncounted: bool,
}

impl Working {
    fn add(&mut self, counted: Option<impl IntoIterator<Item = (&'static str, usize)>>) {
        let Some(counted) = counted else {
            self.uncounted = true;
            return;
        };
        for (kind, count) in counted.into_iter().filter(|(_, count)| *count > 0) {
            *self.kinds.entry(kind).or_default() += count;
        }
    }

    /// The pieces of work in one number. What could not be counted counts as one, so the
    /// owner is asked.
    pub(crate) fn total(&self) -> usize {
        self.kinds.values().sum::<usize>() + usize::from(self.uncounted)
    }
}

fn failed(code: &str) -> Refusal {
    Refusal::Failed {
        code: code.to_owned(),
    }
}

impl Dispatch {
    /// The count of harness installs this dispatcher and the host's install drain run.
    pub(crate) fn installs(&self) -> Arc<Installs> {
        Arc::clone(&self.installs)
    }

    /// The secret store, egress and capture rules this dispatcher's calls reach, which the
    /// host's GitHub worker shares.
    pub(crate) fn security(&self) -> Arc<Security> {
        Arc::clone(&self.security)
    }

    /// The work a stop of the host would cut off, by kind: agents, project shells, sign-ins,
    /// the work [`Task`] names and workflow runs.
    pub(crate) fn running_work(&self) -> Working {
        let mut work = Working::default();
        #[cfg(unix)]
        if let Some(agents) = &self.agents {
            work.add(agents.working());
        }
        work.add(
            self.installs
                .by_kind()
                .map(|kinds| kinds.into_iter().map(|(task, count)| (task.word(), count))),
        );
        let runs = self.running_workflows().ok();
        work.add(runs.map(|runs| [("workflows", runs)]));
        work
    }

    /// Readies the host to stop: no agent, shell, sign-in or counted work starts afterwards.
    /// Inputs: whether the owner agreed to stop running work, and whether the stop is still
    /// wanted, asked once nothing holds it back any more.
    ///
    /// # Errors
    ///
    /// `agents_running` when work runs and the owner did not agree and `host_stop_lapsed` for
    /// a stop no longer wanted, both with nothing changed; else the refusal of counting or
    /// stopping the work.
    pub(crate) fn close_work(
        &self,
        stop_running: bool,
        wanted: &dyn Fn() -> bool,
    ) -> Result<(), Refusal> {
        self.installs.close(|installs| {
            if !stop_running && installs + self.running_workflows()? > 0 {
                return Err(failed(WORK_RUNNING));
            }
            #[cfg(unix)]
            if let Some(agents) = &self.agents {
                return agents.close_if(stop_running, wanted);
            }
            wanted().then_some(()).ok_or_else(|| failed(STOP_LAPSED))
        })
    }

    /// The workflow runs that are neither paused nor ended, read on a connection of its own
    /// so a long write never holds the answer back.
    fn running_workflows(&self) -> Result<usize, Refusal> {
        if !self.switches.is_on(WORKFLOW_PLUGIN) {
            return Ok(0);
        }
        let mut db = store::reader(&self.state_root).map_err(|_| failed(STORE_FAILED))?;
        let tx = db.transaction().map_err(|_| failed(STORE_FAILED))?;
        let log = HostLog::reading(&tx);
        let storage = StorageCaps::new(&log, super::now_ms());
        let gateway = Gateway::new(self.grants, host_refusals(), &self.switches);
        let providers = Providers {
            storage: &storage,
            workflow_graphs: &Graphs,
            ..Providers::NONE
        };
        gateway
            .bind_for(WORKFLOW_PLUGIN, &workflow::RESUME, |caller| {
                running_runs(&Bound::new(caller, &providers))
            })
            .map(|runs| runs.len())
    }
}
