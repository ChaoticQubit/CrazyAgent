//! Starts that go on behind their call. An agent whose start takes longer than its caller
//! waits is answered as starting, and the lists show it so until it runs or is refused.

use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Weak, mpsc};

use kernel_processes::exec::Size;
use sdk::Refusal;
use sdk::generated::agents::Agent;
use sdk::launch::Role;

use super::refusals::start_refused;
use super::starting::Born;
use super::{AgentCaps, Held, Live, RUNNING_MAX, failed, rejected};

/// The state of an agent whose start goes on.
const STARTING: &str = "starting";

/// The state of an agent whose start was refused after its call was answered.
const REFUSED: &str = "refused";

/// The most refused starts that stay listed.
const REFUSED_KEPT: usize = 8;

/// The refusal of a start that ended without an answer.
const LOST: &str = "agents_start_lost";

/// One start, going on or refused.
struct Start {
    agent: Agent,
    stopped: bool,
    told: bool,
}

/// The starts that go on behind their call and those that were refused after it, by id.
#[derive(Default)]
pub(super) struct Starts(BTreeMap<String, Start>);

impl Starts {
    /// Whether the start of this agent goes on.
    pub(super) fn going(&self, id: &str) -> bool {
        self.0
            .get(id)
            .is_some_and(|start| start.agent.state == STARTING)
    }

    /// Whether a list shows this agent as its start, not as its record. A refused start whose
    /// copy would not go still has one.
    pub(super) fn holds(&self, id: &str) -> bool {
        self.0.contains_key(id)
    }

    /// Whether the owner stopped this agent while it starts.
    pub(super) fn stopped(&self, id: &str) -> bool {
        self.0.get(id).is_some_and(|start| start.stopped)
    }

    /// The going start that was asked for the same, which a second ask shares.
    fn same(&self, asked: &Agent) -> Option<String> {
        let same = |start: &&Start| {
            let agent = &start.agent;
            !start.stopped
                && agent.state == STARTING
                && agent.project == asked.project
                && agent.harness == asked.harness
                && agent.task == asked.task
                && agent.terminal == asked.terminal
        };
        let found = self.0.values().find(same)?;
        Some(found.agent.id.clone())
    }

    /// The going starts whose harness does not run yet. Input: the runs.
    pub(super) fn unlaunched<'a>(
        &'a self,
        live: &'a HashMap<String, Live>,
    ) -> impl Iterator<Item = &'a Agent> {
        let going = self
            .0
            .values()
            .filter(|start| start.agent.state == STARTING);
        let agents = going.map(|start| &start.agent);
        agents.filter(|agent| !live.contains_key(&agent.id))
    }

    /// A project's starts as a list shows them, the newest first. Input: the project.
    pub(super) fn shown(&self, project: &str) -> Vec<Agent> {
        let listed = |start: &&Start| start.agent.project == project && !start.stopped;
        let starts = self.0.values().filter(listed);
        let mut shown: Vec<Agent> = starts.map(|start| start.agent.clone()).collect();
        shown.sort_by_key(|agent| Reverse(agent.started_ms));
        shown
    }

    /// Each start a list shows, by id and state.
    pub(super) fn seen(&self) -> Vec<(String, String)> {
        let shown = self.0.iter().filter(|(_, start)| !start.stopped);
        shown
            .map(|(id, start)| (id.clone(), start.agent.state.clone()))
            .collect()
    }

    /// The agent of a start, which its caller is now told of. Input: the id.
    fn tell(&mut self, id: &str) -> Option<Agent> {
        let start = self.0.get_mut(id)?;
        start.told = true;
        Some(start.agent.clone())
    }

    /// Stops a going start or drops a refused one. Input: the id. Output: whether it was one.
    pub(super) fn stop(&mut self, id: &str) -> bool {
        match self.going(id) {
            true => self.0.get_mut(id).is_some_and(|start| {
                start.stopped = true;
                true
            }),
            false => self.0.remove(id).is_some(),
        }
    }

    /// Forgets the start of an agent that now runs, so a later stop ends its run.
    pub(super) fn launched(&mut self, id: &str) {
        self.0.remove(id);
    }

    /// Ends a start. A refusal nobody was told of yet, and a stopped start, leave nothing.
    /// Inputs: the id and the refusal, if any.
    fn end(&mut self, id: &str, refusal: Option<&Refusal>) {
        let Some(start) = self.0.get_mut(id) else {
            return;
        };
        let Some(refusal) = refusal.filter(|_| start.told && !start.stopped) else {
            self.0.remove(id);
            return;
        };
        start_refused("agent", refusal);
        start.agent.state = REFUSED.to_owned();
        start.agent.refused = Some(match refusal {
            Refusal::Rejected { code } | Refusal::Failed { code } => code.clone(),
            _ => "not_allowed".to_owned(),
        });
        let refused = self
            .0
            .iter()
            .filter(|(_, start)| start.agent.state == REFUSED);
        let refused: Vec<String> = refused.map(|(id, _)| id.clone()).collect();
        for oldest in refused.iter().rev().skip(REFUSED_KEPT) {
            self.0.remove(oldest);
        }
    }
}

/// A point of a start or of its caller's wait where a test can hold it or change things.
#[cfg(test)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Moment {
    /// The start has prepared and not taken the turn yet.
    Turn,
    /// The harness runs and its record does not say so yet.
    Launched,
    /// The start has ended and its answer is not sent yet.
    Ended,
    /// The caller has waited its time out and not looked again.
    Waited,
}

/// What a test does at each [`Moment`].
#[cfg(test)]
pub(super) type Watched = dyn Fn(Moment) + Send + Sync;

/// Ends a start however its thread ends, so none stays starting for good.
struct Ending {
    caps: Arc<AgentCaps>,
    id: String,
    send: Option<mpsc::SyncSender<Result<Agent, Refusal>>>,
}

impl Ending {
    fn end(&mut self, answer: Result<Agent, Refusal>) {
        let Some(send) = self.send.take() else {
            return;
        };
        let mut held = self.caps.held.look();
        held.starts.end(&self.id, answer.as_ref().err());
        let _ = send.send(answer);
    }
}

impl Drop for Ending {
    fn drop(&mut self) {
        self.end(Err(failed(LOST)));
    }
}

impl AgentCaps {
    /// Lets a test act at a point of a start. Input: the point.
    #[cfg(test)]
    pub(super) fn at(&self, moment: Moment) {
        if let Some(watched) = self.moments.get() {
            watched(moment);
        }
    }

    /// Has a test told each time a start is about to wait for its turn. Input: what is told.
    #[cfg(test)]
    pub(crate) fn when_a_start_waits(&self, told: impl Fn() + Send + Sync + 'static) {
        let watched = move |moment| {
            if moment == Moment::Turn {
                told();
            }
        };
        assert!(self.moments.set(Box::new(watched)).is_ok());
    }

    /// Keeps the provider's own shared handle, which a start needs to go on behind its call.
    pub(crate) fn share(self: &Arc<Self>) {
        let _ = self.me.set(Arc::downgrade(self));
    }

    /// Refuses a change of an agent that still starts, before it would wait for the start.
    /// Input: the id.
    pub(super) fn not_starting(&self, id: &str) -> Result<(), Refusal> {
        match self.held.look().starts.going(id) {
            true => Err(rejected("agents_starting")),
            false => Ok(()),
        }
    }

    /// Refuses a start beyond the running limit, those that still start counted. A session
    /// nothing was typed into gives its place up. Input: what is held.
    fn a_place_is_free(held: &Held) -> Result<(), Refusal> {
        let running = held.live.iter().filter(|(_, live)| live.account.is_some());
        let spare = running.clone().filter(|(id, _)| held.records.untouched(id));
        let taken = running.count() + held.starts.unlaunched(&held.live).count();
        match taken - spare.count() < RUNNING_MAX {
            true => Ok(()),
            false => Err(failed("agents_running_full")),
        }
    }

    /// Starts a new agent and answers within the time a caller waits. Inputs: the project,
    /// the harness, the task and, for a run on a terminal, its size. Output: the agent as it
    /// runs, or as starting while its start goes on. Asking the same again meanwhile answers
    /// with that agent.
    ///
    /// # Errors
    ///
    /// What [`Self::start_new`] refuses, when it refuses in time.
    pub(super) fn start_answered(
        &self,
        project: String,
        harness: String,
        task: String,
        screen: Option<Size>,
    ) -> Result<Agent, Refusal> {
        let Some(caps) = self.me.get().and_then(Weak::upgrade) else {
            return self.start_new(project, harness, task, screen, Role::Agent);
        };
        Self::askable(&harness, &task)?;
        self.project_root(&project)?;
        let born = Born::now();
        let id = born.id.clone();
        {
            let mut held = self.held.look();
            let asked = Agent {
                id: id.clone(),
                project: project.clone(),
                harness: harness.clone(),
                task: task.clone(),
                state: STARTING.to_owned(),
                branch: format!("agent/{id}"),
                base: String::new(),
                target: String::new(),
                terminal: screen.is_some(),
                started_ms: born.at_ms,
                session: false,
                refused: None,
                copy_left: false,
            };
            let shared = held.starts.same(&asked);
            if let Some(agent) = shared.and_then(|id| held.starts.tell(&id)) {
                return Ok(agent);
            }
            if held.closing {
                return Err(failed("agents_host_stopping"));
            }
            Self::a_place_is_free(&held)?;
            let start = Start {
                agent: asked,
                stopped: false,
                told: false,
            };
            held.starts.0.insert(id.clone(), start);
        }
        let (send, answered) = mpsc::sync_channel(1);
        let mut ending = Ending {
            caps,
            id: id.clone(),
            send: Some(send),
        };
        let work = move || {
            #[cfg(test)]
            let _scope = ending.caps.scoped();
            let caps = Arc::clone(&ending.caps);
            let answer = caps.start_as(born, project, harness, task, screen, Role::Agent);
            #[cfg(test)]
            ending.caps.at(Moment::Ended);
            ending.end(answer);
        };
        std::thread::Builder::new()
            .name("agent-start".to_owned())
            .spawn(work)
            .map_err(|_| failed(LOST))?;
        if let Ok(answer) = answered.recv_timeout(self.answer_within) {
            return answer;
        }
        #[cfg(test)]
        self.at(Moment::Waited);
        let mut held = self.held.look();
        if let Ok(answer) = answered.try_recv() {
            return answer;
        }
        let going = held.starts.tell(&id);
        let launched = || held.records.get(&id).map(Self::view);
        going.or_else(launched).ok_or_else(|| failed(LOST))
    }
}

#[cfg(all(test, unix))]
#[path = "pending_tests.rs"]
mod tests;
