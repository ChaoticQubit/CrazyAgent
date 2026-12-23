//! The workflow runner: it gives each waiting agent step one agent run and finishes the
//! step once with how that run ended.

use std::collections::{BTreeSet, HashMap};
use std::io;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use bus_gateway::Switches;
use crazyagent_plugin_workflow::{AgentStep, Caller, Delta, agent_steps, encode_delta, serve};
use rusqlite::Connection;
use sdk::Refusal;
use sdk::generated::agents::{self, AgentOutput};
use sdk::generated::workflow::{self, Outcome};

use crate::serving::Serving;
use crate::workflow_graphs::WORKFLOW_PLUGIN;
use crate::workflow_host;

mod bindings;
mod reading;
#[cfg(test)]
mod role_tests;
mod roles;
#[cfg(test)]
mod tests;

use bindings::{Binding, Bindings, End, Key};
use reading::{Reading, failed};

/// The folder of the bindings under the host's state folder.
const BINDINGS_FOLDER: &str = "workflow-agents";

/// The harness every workflow agent runs.
const HARNESS: &str = "claude-code";

/// The refusal that means no agent can start now but one can later.
const BUSY: &str = "agents_running_full";

/// The most reads of one agent's output in one pass.
const READS_MAX: usize = 32;

/// What the runner needs of the agents provider.
pub(crate) trait Agents: Send + Sync {
    /// Starts an agent of a project on a task. Output: its id, or the provider's refusal.
    fn begin(&self, project: &str, task: String) -> Result<String, Refusal>;

    /// What an agent wrote from a position on.
    fn written(&self, agent: &str, from: u64) -> Result<AgentOutput, Refusal>;

    /// Stops an agent and drops its copy of the project.
    fn end(&self, agent: &str) -> Result<(), Refusal>;
}

impl<T: agents::Provide + Send + Sync> Agents for T {
    fn begin(&self, project: &str, task: String) -> Result<String, Refusal> {
        self.start(
            WORKFLOW_PLUGIN,
            project.to_owned(),
            HARNESS.to_owned(),
            task,
        )
        .map(|agent| agent.id)
    }

    fn written(&self, agent: &str, from: u64) -> Result<AgentOutput, Refusal> {
        self.output(WORKFLOW_PLUGIN, agent.to_owned(), from)
    }

    fn end(&self, agent: &str) -> Result<(), Refusal> {
        self.stop(WORKFLOW_PLUGIN, agent.to_owned())?;
        self.discard(WORKFLOW_PLUGIN, agent.to_owned())
    }
}

/// The store a pass writes through. The connection is locked for one short write at a time
/// and never while an agent starts, is read or stops.
pub(crate) struct Store<'a> {
    pub(crate) db: &'a Mutex<Connection>,
    pub(crate) switches: &'a dyn Switches,
    pub(crate) serving: &'a Arc<Serving>,
}

impl Store<'_> {
    fn write<T>(
        &self,
        capability: &'static sdk::Capability,
        request: impl FnOnce(&sdk_host::Bound<'_, '_>) -> Result<T, Refusal>,
    ) -> Result<T, Refusal> {
        let mut db = self.db.lock().unwrap_or_else(PoisonError::into_inner);
        workflow_host::write(&mut db, self.switches, self.serving, capability, request)
    }
}

/// The agents of the live workflow runs.
pub(crate) struct Runner {
    agents: Arc<dyn Agents>,
    bindings: Bindings,
    readings: HashMap<Key, Reading>,
}

impl Runner {
    /// A runner over the agents provider and the host's state folder.
    ///
    /// # Errors
    ///
    /// The error reading its bindings.
    pub(crate) fn open(state_root: &Path, agents: Arc<dyn Agents>) -> io::Result<Self> {
        Ok(Self {
            agents,
            bindings: Bindings::open(&state_root.join(BINDINGS_FOLDER))?,
            readings: HashMap::new(),
        })
    }

    /// One look at every waiting agent step: stops the agents no step waits on, starts one
    /// for each step that has none, and finishes each step whose agent ended.
    ///
    /// # Errors
    ///
    /// The store's or the workflow plugin's refusal, or `workflow_binding_write_failed`.
    pub(crate) fn pass(&mut self, store: &Store<'_>) -> Result<(), Refusal> {
        if !store.switches.is_on(WORKFLOW_PLUGIN) {
            return Ok(());
        }
        let steps = store.write(&workflow::RESUME, |host| agent_steps(host))?;
        let waiting: BTreeSet<Key> = steps
            .iter()
            .map(|step| (step.run, step.step, step.item))
            .collect();
        let stale: Vec<Binding> = self
            .bindings
            .all()
            .filter(|binding| !waiting.contains(&binding.key()))
            .cloned()
            .collect();
        for binding in stale {
            self.release(&binding)?;
        }
        for step in &steps {
            match self.bindings.get((step.run, step.step, step.item)).cloned() {
                None => self.launch(store, step)?,
                Some(binding) => self.follow(store, binding)?,
            }
        }
        Ok(())
    }

    fn launch(&mut self, store: &Store<'_>, step: &AgentStep) -> Result<(), Refusal> {
        let mut binding = Binding::claim(step);
        self.keep(binding.clone())?;
        let task = task(step);
        match self.agents.begin(&step.project, task) {
            Ok(agent) => {
                binding.agent = Some(agent);
                self.keep(binding)
            }
            Err(Refusal::Failed { code }) if code == BUSY => self.forget(binding.key()),
            Err(refusal) => {
                eprintln!("workflow_agent_refused run={} {refusal:?}", step.run);
                binding.end = Some(failed("workflow_agent_refused"));
                self.keep(binding.clone())?;
                self.finish(store, &binding)
            }
        }
    }

    fn follow(&mut self, store: &Store<'_>, mut binding: Binding) -> Result<(), Refusal> {
        if binding.end.is_none() {
            let end = match binding.agent.clone() {
                Some(agent) => self.poll(binding.key(), &agent),
                None => Some(failed("workflow_agent_lost")),
            };
            let Some(end) = end else {
                return Ok(());
            };
            binding.end = Some(end);
            self.keep(binding.clone())?;
        }
        self.finish(store, &binding)
    }

    /// Reads what an agent wrote since the last pass. Output: how its run ended, or none
    /// while it runs.
    fn poll(&mut self, key: Key, agent: &str) -> Option<End> {
        let reading = self.readings.entry(key).or_default();
        for _ in 0..READS_MAX {
            let Ok(output) = self.agents.written(agent, reading.from) else {
                return Some(failed("workflow_agent_lost"));
            };
            let empty = output.data.is_empty();
            if let Some(end) = reading.take(&output) {
                return Some(end);
            }
            if empty {
                return None;
            }
        }
        None
    }

    /// Finishes the step of an ended run. The workflow takes a step's finish once, so doing
    /// this again after a restart changes nothing.
    fn finish(&mut self, store: &Store<'_>, binding: &Binding) -> Result<(), Refusal> {
        let outcome = match binding.end.as_ref().expect("only an ended run finishes") {
            End::Replied(_) => Outcome::Done,
            End::Failed(code) => {
                eprintln!("workflow_agent_failed run={} {code}", binding.run);
                Outcome::Failed
            }
        };
        store.write(&workflow::BLOCK_DONE, |host| {
            serve::block_done(
                host,
                binding.run,
                binding.step,
                binding.block.clone(),
                binding.item,
                outcome,
                encode_delta(&Delta { sets: Vec::new() }),
                Caller::Plugin,
            )
        })?;
        self.release(binding)
    }

    /// Stops a binding's agent, drops its copy of the project and forgets the binding.
    fn release(&mut self, binding: &Binding) -> Result<(), Refusal> {
        if let Some(agent) = &binding.agent
            && let Err(refusal) = self.agents.end(agent)
        {
            eprintln!("workflow_agent_cleanup run={} {refusal:?}", binding.run);
        }
        self.forget(binding.key())
    }

    fn keep(&mut self, binding: Binding) -> Result<(), Refusal> {
        self.bindings.put(binding).map_err(unwritten)
    }

    fn forget(&mut self, key: Key) -> Result<(), Refusal> {
        self.readings.remove(&key);
        self.bindings.remove(key).map_err(unwritten)
    }
}

fn unwritten(error: io::Error) -> Refusal {
    eprintln!("workflow_binding_write_failed {error}");
    Refusal::Failed {
        code: "workflow_binding_write_failed".to_owned(),
    }
}

/// What the agent of a step is asked to do.
fn task(step: &AgentStep) -> String {
    format!(
        "You are the {} of the {} workflow.",
        step.role, step.workflow
    )
}
