//! Tells pages when an agent starts, stops or ends, whoever asks or nobody at all.

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bus_gateway::Switches;
use rusqlite::Connection;
use sdk::Refusal;
use sdk::generated::agent_desk::{self, AgentsChanged};

use super::AgentCaps;
use super::records::State;
use super::{Held, typing};
use crate::serving::Serving;
use crate::store;
use crate::switches::HostSwitches;
use crate::workflow_host;

/// The plugin the event is sent as.
const PLUGIN: &str = "agents";

/// How long the watcher rests between two looks.
const EVERY: Duration = Duration::from_secs(1);

/// One agent as a look found it: its id, its state, when its run started, whether it is an
/// untouched session and whether its running terminal was left without the task.
type Seen = (String, State, u64, bool, bool);

/// The agents, the starts by id and state, and the count of changes to the projects' graphs.
type Found = (Vec<Seen>, Vec<(String, String)>, u64);

/// What the last look found, with the count of changes to the projects' graphs, and whether
/// pages are still to be told of it.
pub(super) struct Watcher {
    seen: Found,
    owed: bool,
}

impl Watcher {
    /// A watcher that takes the agents as they stand as already known.
    pub(super) fn new(agents: &AgentCaps) -> Self {
        let held = agents.held.look();
        Self {
            seen: states(agents, &held),
            owed: false,
        }
    }

    /// Records how each ended run ended and sends one `AgentsChanged` when what the lists show
    /// of an id, a state, a start time, an untyped task or a graph differs from the last look.
    /// A change that has the turn is not waited for, and runs are recorded at a later look.
    /// The agents lock is let go before the store is written.
    /// Inputs: the agents, the store's writer, the switches and the serving flag.
    ///
    /// # Errors
    ///
    /// The refusal of the write, which the next look tries again, or of a record that
    /// could not be written.
    pub(super) fn pass(
        &mut self,
        agents: &AgentCaps,
        db: &mut Connection,
        switches: &dyn Switches,
        serving: &Arc<Serving>,
    ) -> Result<(), Refusal> {
        let mut reaped = Ok(());
        let settled = agents.held.look_settled(|held| {
            reaped = agents
                .reap(held)
                .and_then(|()| agents.end_unseen(held, Instant::now()));
            Ok::<(), Refusal>(())
        });
        let held = settled?;
        let found = states(agents, &held);
        drop(held);
        if found != self.seen {
            self.seen = found;
            self.owed = true;
        }
        if self.owed {
            workflow_host::write_as(PLUGIN, db, switches, serving, &agent_desk::START, |host| {
                agent_desk::emit_agents_changed(host, &AgentsChanged { changed: true })
            })?;
            self.owed = false;
        }
        reaped
    }
}

/// The agents as the lists show them: the records that no start stands for, the starts, and
/// the count of changes to the graphs.
fn states(agents: &AgentCaps, held: &Held) -> Found {
    let records = &held.records;
    let seen = records
        .all()
        .filter(|record| !held.making.contains(&record.id))
        .filter(|record| !held.starts.holds(&record.id))
        .map(|record| {
            let untouched = records.untouched(&record.id);
            let unsent = record.state == State::Running
                && record.terminal
                && typing::is_unsent(agents.layout.state_root(), &record.id);
            (
                record.id.clone(),
                record.state,
                record.started_ms,
                untouched,
                unsent,
            )
        })
        .collect();
    (seen, held.starts.seen(), agents.graphs.changes())
}

/// Watches the agents on a blocking thread until the host stops. Inputs: the state folder,
/// the agents and the serving flag. Output: the thread's handle, or none when the store
/// cannot be opened, which is printed.
pub(crate) fn spawn(
    state_root: &Path,
    agents: Arc<AgentCaps>,
    serving: &Arc<Serving>,
    switches: &HostSwitches,
) -> Option<tokio::task::JoinHandle<()>> {
    let mut db = store::open(state_root)
        .inspect_err(|error| eprintln!("host_agent_watcher_unavailable {}", error.0))
        .ok()?;
    let switches = switches.clone();
    let serving = Arc::clone(serving);
    let mut watcher = Watcher::new(&agents);
    Some(tokio::task::spawn_blocking(move || {
        let mut said = None;
        while serving.wait(EVERY) {
            let refused = watcher.pass(&agents, &mut db, &switches, &serving).err();
            if refused != said {
                if let Some(refusal) = &refused {
                    eprintln!("host_agent_watcher_failed {refusal:?}");
                }
                said = refused;
            }
        }
    }))
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::thread;
    use std::time::Instant;

    use rusqlite::TransactionBehavior;
    use sdk::generated::agents::{Agent, Provide};

    use super::*;
    use crate::agents::records::Records;
    use crate::agents::tests::Case;
    use crate::poll_support::poll_until;
    use crate::sdk_emit::tests::logged;

    const WAITS: &str = "#!/bin/sh\nwhile [ ! -f release ]; do sleep 0.05; done\n";
    const LOUD: &str = "#!/bin/sh\nwhile [ ! -f release ]; do sleep 0.05; done\n\
        head -c 300000 /dev/zero | tr '\\0' a\n";
    const PATIENCE: Duration = Duration::from_secs(20);

    fn harness(script: &str) -> Case {
        let case = Case::new();
        case.fake("claude", script);
        case
    }

    fn release(case: &Case, agent: &Agent) {
        fs::write(case.worktree(agent).join("release"), "").expect("released");
    }

    fn told(db: &Connection) -> usize {
        logged(db)
            .iter()
            .filter(|(_, kind, _, _)| kind.contains("AgentsChanged"))
            .count()
    }

    /// Changes whenever another connection commits.
    fn version(db: &Connection) -> i64 {
        db.query_row("PRAGMA data_version", [], |row| row.get(0))
            .expect("the data version")
    }

    fn kept(case: &Case, agent: &Agent) -> State {
        let records = Records::open(&case.records_folder()).expect("the records");
        records.get(&agent.id).expect("the record").state
    }

    struct Writer {
        db: Connection,
        switches: HostSwitches,
        serving: Arc<Serving>,
    }

    impl Writer {
        fn new(case: &Case) -> Self {
            let db = store::open(&case.state_root()).expect("the store");
            let switches = HostSwitches::load(&db);
            Self {
                db,
                switches,
                serving: Arc::new(Serving::new()),
            }
        }

        fn pass(&mut self, watcher: &mut Watcher, agents: &AgentCaps) -> Result<(), Refusal> {
            watcher.pass(agents, &mut self.db, &self.switches, &self.serving)
        }
    }

    /// Stops the watcher when a test ends, a failed one too.
    struct Stops(Arc<Serving>);

    impl Drop for Stops {
        fn drop(&mut self) {
            self.0.stop();
        }
    }

    fn ends_by_itself(script: &str) {
        let case = harness(script);
        let observer = store::open(&case.state_root()).expect("the store");
        let agents = Arc::new(case.restarted());
        let agent = agents
            .start(
                "agents",
                "p1".into(),
                "claude-code".into(),
                "fix the thing".into(),
            )
            .expect("started");
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("a runtime");
        let serving = Arc::new(Serving::new());
        let _stops = Stops(Arc::clone(&serving));
        let working = {
            let _inside = runtime.enter();
            let switches = HostSwitches::load(&observer);
            spawn(&case.state_root(), Arc::clone(&agents), &serving, &switches).expect("watching")
        };
        release(&case, &agent);
        let heard = poll_until(Instant::now() + PATIENCE, || told(&observer) > 0);
        assert!(heard, "no event for the end of the run");
        assert_eq!(kept(&case, &agent), State::Finished);
        let after = version(&observer);
        let again = poll_until(Instant::now() + EVERY * 3, || told(&observer) > 1);
        assert!(!again, "the end was told twice");
        assert_eq!(version(&observer), after);
        let asked = Instant::now();
        serving.stop();
        runtime.block_on(working).expect("the watcher ended");
        assert!(asked.elapsed() < EVERY, "{:?}", asked.elapsed());
    }

    #[test]
    fn a_harness_that_exits_by_itself_is_told_once_and_finished_with_no_call_made() {
        ends_by_itself(WAITS);
    }

    #[test]
    fn a_run_that_printed_more_than_one_read_holds_still_finishes() {
        ends_by_itself(LOUD);
    }

    #[test]
    fn the_spawned_watcher_follows_the_switches_it_is_given() {
        let case = harness(WAITS);
        let observer = store::open(&case.state_root()).expect("the store");
        let agents = Arc::new(case.restarted());
        let agent = agents
            .start("agents", "p1".into(), "claude-code".into(), "fix it".into())
            .expect("started");
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("a runtime");
        let serving = Arc::new(Serving::new());
        let _stops = Stops(Arc::clone(&serving));
        let switches = HostSwitches::load(&observer);
        let unread = Connection::open_in_memory().expect("a store with no switches");
        switches.switched(&unread, "agents", false);
        let working = {
            let _inside = runtime.enter();
            spawn(&case.state_root(), Arc::clone(&agents), &serving, &switches).expect("watching")
        };
        release(&case, &agent);
        let early = poll_until(Instant::now() + EVERY * 3, || told(&observer) > 0);
        switches.switched(&unread, "agents", true);
        let heard = poll_until(Instant::now() + PATIENCE, || told(&observer) > 0);
        serving.stop();
        runtime.block_on(working).expect("the watcher ended");
        assert!(!early, "told with the plugin off");
        assert!(heard, "not told once it was on");
    }

    #[test]
    fn an_idle_host_writes_nothing() {
        let case = harness(WAITS);
        let observer = store::open(&case.state_root()).expect("the store");
        let mut writer = Writer::new(&case);
        let mut watcher = Watcher::new(&case.caps);
        let empty = version(&observer);
        for _ in 0..3 {
            writer.pass(&mut watcher, &case.caps).expect("a look");
        }
        assert_eq!(version(&observer), empty);
        case.start().expect("started");
        writer.pass(&mut watcher, &case.caps).expect("a look");
        assert_eq!(told(&observer), 1);
        let running = version(&observer);
        for _ in 0..3 {
            writer.pass(&mut watcher, &case.caps).expect("a look");
        }
        assert_eq!(version(&observer), running);
    }

    #[test]
    fn a_change_to_a_projects_graph_is_told_once() {
        let case = harness(WAITS);
        let observer = store::open(&case.state_root()).expect("the store");
        let mut writer = Writer::new(&case);
        let mut watcher = Watcher::new(&case.caps);
        case.caps.graphs.changed();
        for _ in 0..3 {
            writer.pass(&mut watcher, &case.caps).expect("a look");
            assert_eq!(told(&observer), 1);
        }
    }

    #[test]
    fn a_stop_is_told_and_a_busy_store_only_delays_it() {
        let case = harness(WAITS);
        let mut other = store::open(&case.state_root()).expect("the store");
        let mut writer = Writer::new(&case);
        let agent = case.start().expect("started");
        let mut watcher = Watcher::new(&case.caps);
        case.caps.stop("agents", agent.id.clone()).expect("stopped");
        let busy = other
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .expect("the write lock");
        for _ in 0..2 {
            assert!(writer.pass(&mut watcher, &case.caps).is_err());
        }
        busy.commit().expect("let go");
        writer.pass(&mut watcher, &case.caps).expect("a look");
        writer.pass(&mut watcher, &case.caps).expect("a look");
        assert_eq!(told(&other), 1);
    }

    #[test]
    fn a_task_left_untyped_is_told_once() {
        let mut case = harness(WAITS);
        case.caps.ready_within = Duration::from_secs(2);
        let mut writer = Writer::new(&case);
        let agent = case
            .caps
            .open(
                "agents",
                "p1".into(),
                "claude-code".into(),
                "fix the thing".into(),
            )
            .expect("started");
        let mut watcher = Watcher::new(&case.caps);
        writer.pass(&mut watcher, &case.caps).expect("a look");
        assert_eq!(told(&writer.db), 0);
        let given = || case.caps.given("agents", agent.id.clone()).expect("read");
        assert!(!given().unsent);
        assert!(poll_until(Instant::now() + PATIENCE, || given().unsent));
        for _ in 0..2 {
            writer.pass(&mut watcher, &case.caps).expect("a look");
        }
        assert_eq!(told(&writer.db), 1);
    }

    #[test]
    fn a_restart_of_a_running_agent_is_told() {
        let case = harness(WAITS);
        let mut writer = Writer::new(&case);
        let agent = case.start().expect("started");
        let mut watcher = Watcher::new(&case.caps);
        let moved_on = poll_until(Instant::now() + PATIENCE, || {
            std::time::UNIX_EPOCH
                .elapsed()
                .is_ok_and(|now| now.as_millis() > u128::from(agent.started_ms))
        });
        assert!(moved_on, "the clock stood still");
        case.caps
            .restart("agents", agent.id.clone())
            .expect("restarted");
        writer.pass(&mut watcher, &case.caps).expect("a look");
        assert_eq!(told(&writer.db), 1);
    }

    #[test]
    fn a_look_waiting_for_the_agents_holds_no_write_lock() {
        let case = harness(WAITS);
        let mut other = store::open(&case.state_root()).expect("the store");
        let mut writer = Writer::new(&case);
        case.start().expect("started");
        let mut watcher = Watcher {
            seen: (Vec::new(), Vec::new(), 0),
            owed: true,
        };
        thread::scope(|scope| {
            let held = case.caps.held();
            let looking = scope.spawn(|| writer.pass(&mut watcher, &case.caps));
            let early = Instant::now() + Duration::from_millis(300);
            assert!(!poll_until(early, || looking.is_finished()));
            other
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .expect("the store takes a writer while the agents are held")
                .commit()
                .expect("let go");
            drop(held);
            looking.join().expect("joined").expect("a look");
        });
        assert_eq!(told(&other), 1);
    }
}
