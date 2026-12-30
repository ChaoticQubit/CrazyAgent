//! The workflow runner: it gives each waiting agent step one agent run and finishes the
//! step once with how that run ended.

use std::collections::{BTreeSet, HashMap};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use bus_gateway::Switches;
use crazyagent_plugin_workflow::{
    AgentStep, Caller, Delta, agent_steps, encode_delta, running_runs, serve,
};
use rusqlite::Connection;
use sdk::Refusal;
use sdk::generated::agents::{self, AgentOutput};
use sdk::generated::projects;
use sdk::generated::workflow::{self, BlockDone, Outcome};

use crate::agents::activity::{self, RunStage};
use crate::agents::reads::READING;
use crate::serving::Serving;
use crate::store;
use crate::switches::HostSwitches;
use crate::workflow_graphs::WORKFLOW_PLUGIN;
use crate::workflow_host;

mod bindings;
mod landed;
mod reading;
#[cfg(test)]
mod role_tests;
mod roles;
#[cfg(test)]
mod tests;
mod texts;

use bindings::{Binding, Bindings, End, Key};
use landed::Landed;
use reading::{Reading, failed};

/// The folder of the bindings under the host's state folder.
const BINDINGS_FOLDER: &str = "workflow-agents";

/// The harness every workflow agent runs.
const HARNESS: &str = "claude-code";

/// The refusals that mean no agent can start now but one can later.
const LATER: [&str; 3] = [
    "agents_running_full",
    "agents_store_unreadable",
    workflow_host::STORE_BUSY,
];

/// How long the runner waits between passes.
const EVERY: Duration = Duration::from_secs(1);

/// The workflow that writes a project's overview, and the ones whose live run it waits for.
const OVERVIEW: &str = "overview";
const BEFORE_OVERVIEW: [&str; 2] = ["research", OVERVIEW];

/// The most reads of one agent's output in one pass.
const READS_MAX: usize = 32;

/// The refusal for a run that ended and is gone.
const RUN_UNKNOWN: &str = "workflow_run_unknown";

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
        let tree = loop {
            match self.diff(WORKFLOW_PLUGIN, agent.to_owned(), 0) {
                Err(Refusal::Failed { code }) if code == READING => {}
                read => break read?.tree,
            }
        };
        self.discard(WORKFLOW_PLUGIN, agent.to_owned(), tree)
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

/// Runs the runner on a blocking thread until the host stops. Inputs: the state folder,
/// the host's agents provider and the serving flag. Output: the thread's handle, or none
/// when the store or the bindings cannot be opened, which is printed.
pub(crate) fn spawn(
    state_root: &Path,
    agents: Arc<dyn Agents>,
    serving: &Arc<Serving>,
    switches: &HostSwitches,
) -> Option<tokio::task::JoinHandle<()>> {
    let opened = store::open(state_root)
        .map_err(|error| error.0)
        .and_then(|db| {
            let runner = Runner::open(state_root, agents).map_err(|error| error.to_string())?;
            Ok((db, runner))
        });
    let (db, mut runner) = opened
        .inspect_err(|error| eprintln!("host_workflow_runner_unavailable {error}"))
        .ok()?;
    let serving = Arc::clone(serving);
    let switches = switches.clone();
    let db = Mutex::new(db);
    Some(tokio::task::spawn_blocking(move || {
        loop {
            let store = Store {
                db: &db,
                switches: &switches,
                serving: &serving,
            };
            if let Err(refusal) = runner.pass(&store) {
                eprintln!("host_workflow_runner_failed {refusal:?}");
            }
            if !serving.wait(EVERY) {
                return;
            }
        }
    }))
}

/// The agents of the live workflow runs.
pub(crate) struct Runner {
    agents: Arc<dyn Agents>,
    bindings: Bindings,
    state_root: PathBuf,
    readings: HashMap<Key, Reading>,
    landed: Landed,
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
            state_root: state_root.to_path_buf(),
            readings: HashMap::new(),
            landed: Landed::default(),
        })
    }

    /// One look at every waiting agent step: stops the agents no step waits on, starts one
    /// for each step that has none, and finishes each step whose agent ended.
    ///
    /// # Errors
    ///
    /// The store's or the workflow plugin's refusal, or `workflow_binding_write_failed`.
    pub(crate) fn pass(&mut self, store: &Store<'_>) -> Result<(), Refusal> {
        self.pass_at(store, clock_ms())
    }

    /// [`Self::pass`] at a given time.
    pub(crate) fn pass_at(&mut self, store: &Store<'_>, now_ms: u64) -> Result<(), Refusal> {
        if !store.switches.is_on(WORKFLOW_PLUGIN) {
            return Ok(());
        }
        let mut steps = store.write(&workflow::RESUME, |host| agent_steps(host))?;
        steps.retain(|step| roles::known(&step.role));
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
            self.unwish(store, &binding)?;
            self.release(&binding)?;
        }
        self.refresh(store, now_ms)?;
        for step in &steps {
            match self.bindings.get((step.run, step.step, step.item)).cloned() {
                None => self.launch(store, step)?,
                Some(binding) => self.follow(store, binding)?,
            }
        }
        Ok(())
    }

    /// Starts the overview run of each project that wants one and has neither research
    /// nor an overview being written.
    fn refresh(&mut self, store: &Store<'_>, now_ms: u64) -> Result<(), Refusal> {
        if !store.switches.is_on(texts::PROJECTS_PLUGIN) {
            return Ok(());
        }
        self.landed.settle(store, &self.state_root, now_ms)?;
        let wanted = store.projects(&projects::OVERVIEW_SAVE, |host| {
            crazyagent_plugin_projects::refreshes_wanted(host)
        })?;
        if wanted.is_empty() {
            return Ok(());
        }
        let running = store.write(&workflow::RESUME, |host| running_runs(host))?;
        for project in wanted {
            let waits = running.iter().any(|(of, workflow)| {
                *of == project && BEFORE_OVERVIEW.contains(&workflow.as_str())
            });
            if waits {
                continue;
            }
            let landing = store.projects(&projects::OVERVIEW_SAVE, |host| {
                crazyagent_plugin_projects::landing_wished(host, &project)
            })?;
            if landing && !self.landed.ready(store, &project, now_ms) {
                continue;
            }
            let started = store.write(&workflow::START, |host| {
                let input = encode_delta(&Delta { sets: Vec::new() });
                serve::start(host, project.clone(), OVERVIEW.to_owned(), input)
            });
            match started {
                Ok(_) => store.projects(&projects::OVERVIEW_SAVE, |host| {
                    crazyagent_plugin_projects::refresh_started(host, &project)
                })?,
                Err(refusal) => {
                    self.landed.wait(&project, now_ms);
                    eprintln!("workflow_overview_not_started {refusal:?}");
                }
            }
        }
        Ok(())
    }

    /// Takes back the wish for an overview that a cancelled research run had left: its
    /// researcher was still at work and the run is gone.
    fn unwish(&mut self, store: &Store<'_>, binding: &Binding) -> Result<(), Refusal> {
        if binding.role != "researcher" || binding.end.is_some() {
            return Ok(());
        }
        match store.write(&workflow::RESUME, |host| serve::status(host, binding.run)) {
            Err(Refusal::Rejected { code }) if code == RUN_UNKNOWN => {}
            other => return other.map(drop),
        }
        store.projects(&projects::OVERVIEW_SAVE, |host| {
            crazyagent_plugin_projects::research_wish_dropped(host, &binding.project)
        })
    }

    fn launch(&mut self, store: &Store<'_>, step: &AgentStep) -> Result<(), Refusal> {
        if !store.switches.is_on(texts::PROJECTS_PLUGIN) {
            return Ok(());
        }
        let mut binding = Binding::claim(step);
        self.keep(binding.clone())?;
        let started =
            texts::task(store, step).and_then(|task| self.agents.begin(&step.project, task));
        match started {
            Ok(agent) => {
                binding.agent = Some(agent);
                self.note(&step.project, step.run, &step.workflow, RunStage::Started);
                self.keep(binding)
            }
            Err(Refusal::Failed { code }) if LATER.contains(&code.as_str()) => {
                self.forget(binding.key())
            }
            Err(refusal) => {
                eprintln!("workflow_agent_refused run={} {refusal:?}", step.run);
                binding.end = Some(match &refusal {
                    Refusal::Failed { code } | Refusal::Rejected { code } => failed(code),
                    _ => failed("workflow_agent_refused"),
                });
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
        let ended = match binding.end.as_ref().expect("only an ended run finishes") {
            End::Replied(reply) => texts::keep(store, binding, reply)?,
            End::Failed(code) => {
                eprintln!("workflow_agent_failed run={} {code}", binding.run);
                Some(code.clone())
            }
        };
        let run = binding.run;
        let workflow = store.write(&workflow::RESUME, |host| serve::status(host, run));
        let done = store.write(&workflow::BLOCK_DONE, |host| {
            let output = encode_delta(&Delta { sets: Vec::new() });
            let (run, step, item) = binding.key();
            let block = binding.block.clone();
            match &ended {
                Some(code) => {
                    serve::block_failed(host, run, step, block, item, output, Caller::Plugin, code)
                }
                None => serve::block_done(
                    host,
                    run,
                    step,
                    block,
                    item,
                    Outcome::Done,
                    output,
                    Caller::Plugin,
                ),
            }
        })?;
        if let (BlockDone::Accepted, Ok(view)) = (done, workflow) {
            let after = store.write(&workflow::RESUME, |host| serve::status(host, run));
            let gone = matches!(&after, Err(Refusal::Rejected { code }) if code == RUN_UNKNOWN);
            if ended.is_some() {
                self.note(&binding.project, run, &view.workflow, RunStage::Failed);
            } else if gone {
                self.note(&binding.project, run, &view.workflow, RunStage::Saved);
            }
        }
        self.release(binding)
    }

    /// Tells a project's activity how far one of its runs is.
    fn note(&self, project: &str, run: u64, workflow: &str, stage: RunStage) {
        activity::note_run(&self.state_root, project, run, workflow, stage, clock_ms());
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

fn clock_ms() -> u64 {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    u64::try_from(now.as_millis()).unwrap_or(u64::MAX)
}

fn unwritten(error: io::Error) -> Refusal {
    eprintln!("workflow_binding_write_failed {error}");
    Refusal::Failed {
        code: "workflow_binding_write_failed".to_owned(),
    }
}
