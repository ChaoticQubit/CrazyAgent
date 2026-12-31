//! What one answer of a list holds, and taking back a start that never ran.

use sdk::generated::agents::{Agent, AgentCount, AgentCounts, AgentList};

use super::hold::Hold;
use super::records::{Record, State};
use super::{AgentCaps, Held};
use sdk::Refusal;
use std::collections::BTreeMap;

/// Whether an agent is running or waiting to be started again.
pub(super) fn at_work(record: &Record) -> bool {
    matches!(record.state, State::Running | State::Stopped)
}

/// The items from `after` that fit one list of the bus, and whether more follow.
pub(super) fn paged<T>(items: Vec<T>, after: u32) -> (Vec<T>, bool) {
    let start = usize::try_from(after).unwrap_or(usize::MAX);
    let more = items.len() > start.saturating_add(sdk::LIST_ITEMS_MAX);
    let page = items
        .into_iter()
        .skip(start)
        .take(sdk::LIST_ITEMS_MAX)
        .collect();
    (page, more)
}

impl AgentCaps {
    /// Whether the owner's agents show any at all, and any whose work was accepted.
    pub(crate) fn made(&self) -> (bool, bool) {
        let held = self.held.look();
        let mut all = held.records.all().peekable();
        let any = all.peek().is_some();
        (any, all.any(|record| record.state == State::Accepted))
    }

    /// The task one of a project's agents was started with. Inputs: the project's id and
    /// the agent's. Output: it, none when the project has no record of that agent.
    pub(crate) fn task_of(&self, project: &str, agent: &str) -> Option<String> {
        self.held
            .look()
            .records
            .get(agent)
            .filter(|record| record.project == project)
            .map(|record| record.task.clone())
    }

    /// What is held for a list of agents: those that ended are settled and what is past its
    /// time is removed, unless a change is under way.
    pub(super) fn shown(&self) -> Result<Hold<'_>, Refusal> {
        self.held.look_settled(|held| {
            self.reap(held)?;
            self.expire(held);
            Ok(())
        })
    }

    /// One page of a project's agents, those at work first and the newest first within each.
    /// Inputs: what is held, the project, how many to skip and which to keep. Output: the page.
    pub(super) fn listed(
        held: &Held,
        project: &str,
        after: u32,
        keep: fn(&Record) -> bool,
        first: Vec<Agent>,
    ) -> AgentList {
        let mut all: Vec<&Record> = held
            .records
            .all()
            .filter(|record| record.project == project && keep(record))
            .filter(|record| !held.making.contains(&record.id))
            .filter(|record| !held.starts.holds(&record.id))
            .collect();
        all.sort_by(|a, b| at_work(b).cmp(&at_work(a)).then_with(|| b.id.cmp(&a.id)));
        let chosen = Self::landing_of(held, project)
            .ok()
            .and_then(|landing| landing.branch);
        let goes = |record: &Record| {
            let mut agent = Self::view(record);
            let open = record.accepted.is_none().then(|| chosen.clone()).flatten();
            if let Some(branch) = record.landed_on.clone().or(open) {
                agent.target = branch;
            }
            agent
        };
        let all = first.into_iter().chain(all.into_iter().map(goes)).collect();
        let (items, more) = paged(all, after);
        AgentList { items, more }
    }

    /// The running agents of each project that has any. Input: what is held. Output: at
    /// most one list of the bus, in project id order, and whether more projects follow.
    pub(super) fn counted(held: &Held) -> AgentCounts {
        let all = held
            .records
            .running()
            .into_iter()
            .map(|(project, running)| AgentCount {
                project: project.to_owned(),
                running,
            })
            .collect();
        let (items, more) = paged(all, 0);
        let mut taken = BTreeMap::new();
        let places = held
            .live
            .iter()
            .filter(|(id, live)| live.account.is_some() && !held.records.untouched(id))
            .filter_map(|(id, _)| held.records.get(id))
            .map(|record| &record.project);
        let starting = held.starts.unlaunched(&held.live);
        for project in places.chain(starting.map(|agent| &agent.project)) {
            *taken.entry(project.clone()).or_insert(0) += 1;
        }
        let places = taken
            .into_iter()
            .map(|(project, running)| AgentCount { project, running })
            .collect();
        AgentCounts {
            items,
            places,
            more,
        }
    }

    /// Takes back a start that never ran: its copy, its branch and its record. A copy that
    /// will not go keeps its record, so the owner still sees it.
    pub(super) fn abandon(&self, held: &mut super::turn::Turn<'_>, record: &Record) {
        let gone = held.apart(|| self.remove_copy(record)).and_then(|()| {
            held.records
                .remove(&record.id)
                .map_err(|_| "agents_record_write_failed")
        });
        if let Err(code) = gone {
            eprintln!("agents_abandon_failed id={} code={code}", record.id);
        }
    }
}
