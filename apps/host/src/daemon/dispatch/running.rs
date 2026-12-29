use std::sync::Arc;

use bus_gateway::{Gateway, Switches};
use crazyagent_plugin_workflow::running_runs;
use sdk::Refusal;
use sdk::generated::workflow;
use sdk_host::{Bound, Providers};

use super::{Dispatch, STORE_FAILED, Security};
use crate::gateway::host_refusals;
use crate::sdk_install::Installs;
use crate::sdk_storage::{HostLog, StorageCaps};
use crate::store;
use crate::workflow_graphs::{Graphs, WORKFLOW_PLUGIN};

/// The refusal of a stop while work runs that the owner did not agree to stop.
const WORK_RUNNING: &str = "agents_running";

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

    /// How much work a stop of the host would cut off: agents, project shells, sign-ins,
    /// harness installs and workflow runs. A kind that cannot be counted counts as one, so
    /// the owner is asked.
    pub(crate) fn running_work(&self) -> usize {
        #[cfg(unix)]
        let agents = self
            .agents
            .as_ref()
            .map_or(0, |agents| agents.running().unwrap_or(1));
        #[cfg(not(unix))]
        let agents = 0;
        agents + self.installs.running() + self.running_workflows().unwrap_or(1)
    }

    /// Readies the host to stop: no agent, shell, sign-in or install starts afterwards.
    /// Input: whether the owner agreed to stop running work.
    ///
    /// # Errors
    ///
    /// `agents_running`, with nothing changed, when work runs and the owner did not agree;
    /// else the refusal of counting or stopping the work.
    pub(crate) fn close_work(&self, stop_running: bool) -> Result<(), Refusal> {
        self.installs.close(|installs| {
            if !stop_running && installs + self.running_workflows()? > 0 {
                return Err(failed(WORK_RUNNING));
            }
            #[cfg(unix)]
            if let Some(agents) = &self.agents {
                return agents.close(stop_running);
            }
            Ok(())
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
