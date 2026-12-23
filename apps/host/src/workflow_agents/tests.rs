use std::collections::HashMap;
use std::fs;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bus_gateway::AllOn;
use crazyagent_plugin_workflow::{Delta, Value, encode_delta, serve};
use rusqlite::{Connection, TransactionBehavior};
use sdk::Refusal;
use sdk::generated::agents::{AgentOutput, Provide as _};
use sdk::generated::workflow;

use super::bindings::{Binding, Bindings, End};
use super::{Agents, BINDINGS_FOLDER, Runner, Store};
use crate::agents::tests::Case;
use crate::poll_support::poll_until;
use crate::serving::Serving;
use crate::store;

const WAIT: Duration = Duration::from_secs(60);

/// A harness program that answers its task with one result line and waits to be stopped.
const ANSWERS: &str = "#!/bin/sh\n\
    read -r task\n\
    printf '%s\\n' '{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false,\"result\":\"ok\"}'\n\
    while read -r line; do :; done\n";

/// A harness program that dies before it answers.
const DIES: &str = "#!/bin/sh\nread -r task\nexit 1\n";

struct Rig {
    root: tempfile::TempDir,
    db: Mutex<Connection>,
    serving: Arc<Serving>,
}

impl Rig {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let db = Mutex::new(store::open(root.path()).unwrap());
        Self {
            root,
            db,
            serving: Arc::new(Serving::new()),
        }
    }

    fn store(&self) -> Store<'_> {
        Store {
            db: &self.db,
            switches: &AllOn,
            serving: &self.serving,
        }
    }

    fn start(&self, name: &str, kinds: &[&str]) -> u64 {
        let sets = if kinds.is_empty() {
            Vec::new()
        } else {
            let kinds = kinds.iter().map(|kind| (*kind).to_owned()).collect();
            vec![(0, Value::List(kinds))]
        };
        self.store()
            .write(&workflow::START, |host| {
                let input = encode_delta(&Delta { sets });
                serve::start(host, "p1".to_owned(), name.to_owned(), input)
            })
            .expect("the run starts")
    }

    fn live(&self) -> usize {
        self.store()
            .write(&workflow::RESUME, |host| serve::runs(host, None, 8))
            .expect("the runs")
            .runs
            .len()
    }

    fn held(&self) -> Vec<String> {
        self.store()
            .write(&workflow::RESUME, |host| {
                crazyagent_plugin_workflow::recovery::recovery_banner(host, "p1")
            })
            .expect("the banner")
            .runs
            .into_iter()
            .map(|run| run.block)
            .collect()
    }

    fn runner(&self, agents: Arc<dyn Agents>) -> Runner {
        Runner::open(self.root.path(), agents).expect("a runner")
    }

    fn bindings(&self) -> Bindings {
        Bindings::open(&self.root.path().join(BINDINGS_FOLDER)).expect("bindings")
    }

    fn until(&self, runner: &mut Runner, done: impl Fn(&Self) -> bool) {
        let reached = poll_until(Instant::now() + WAIT, || {
            runner.pass(&self.store()).expect("a pass");
            done(self)
        });
        assert!(reached, "the run did not get there");
    }
}

/// Agents that only count, and check the store is free while they start.
#[derive(Default)]
struct Fake {
    started: AtomicUsize,
    ended: AtomicUsize,
    busy: AtomicBool,
    store: Mutex<Option<std::path::PathBuf>>,
    output: Mutex<HashMap<String, Vec<u8>>>,
}

impl Agents for Fake {
    fn begin(&self, _: &str, _: String) -> Result<String, Refusal> {
        if self.busy.load(Ordering::SeqCst) {
            return Err(Refusal::Failed {
                code: "agents_running_full".to_owned(),
            });
        }
        if let Some(root) = self.store.lock().unwrap().as_deref() {
            let mut other = store::open(root).expect("a second connection");
            other.busy_timeout(Duration::ZERO).unwrap();
            other
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .expect("a launch holds no write lock");
        }
        Ok(format!(
            "ag-{}",
            self.started.fetch_add(1, Ordering::SeqCst)
        ))
    }

    fn written(&self, agent: &str, from: u64) -> Result<AgentOutput, Refusal> {
        let all = self.output.lock().unwrap();
        let data = all.get(agent).cloned().unwrap_or_default();
        let data = data[usize::try_from(from).unwrap()..].to_vec();
        Ok(AgentOutput {
            next: from + data.len() as u64,
            data,
            ended: false,
            dropped: 0,
        })
    }

    fn end(&self, _: &str) -> Result<(), Refusal> {
        self.ended.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

fn case(harness: &str) -> Case {
    let case = Case::new();
    let program = case
        .project
        .parent()
        .unwrap()
        .join("home/.local/bin/claude");
    fs::write(program, harness).expect("the fake harness");
    case
}

#[test]
fn each_waiting_step_gets_one_agent_and_its_end_finishes_the_run() {
    let case = case(ANSWERS);
    let rig = Rig::new();
    rig.start("research", &["market_research", "design_research"]);
    let caps = Arc::new(case.restarted());
    let mut runner = rig.runner(caps.clone());
    rig.until(&mut runner, |rig| rig.live() == 0);
    let agents = caps.list("t", "p1".to_owned()).expect("agents").items;
    assert_eq!(agents.len(), 2);
    assert!(
        agents.iter().all(|agent| agent.state == "discarded"),
        "{agents:?}"
    );
    assert_eq!(rig.bindings().all().count(), 0);
}

#[test]
fn an_agent_that_dies_fails_the_step_and_recovery_holds_the_run() {
    let case = case(DIES);
    let rig = Rig::new();
    rig.start("planning", &[]);
    let mut runner = rig.runner(Arc::new(case.restarted()));
    rig.until(&mut runner, |rig| !rig.held().is_empty());
    assert_eq!(rig.held(), ["planner"]);
}

#[test]
fn an_agent_lost_with_the_host_fails_the_step() {
    let case = case(ANSWERS);
    let rig = Rig::new();
    rig.start("planning", &[]);
    rig.runner(Arc::new(case.restarted()))
        .pass(&rig.store())
        .expect("a pass");
    let mut runner = rig.runner(Arc::new(case.restarted()));
    runner.pass(&rig.store()).expect("a pass");
    assert_eq!(rig.held(), ["planner"]);
}

#[test]
fn a_launch_holds_no_write_lock_and_a_full_house_waits() {
    let rig = Rig::new();
    let fake = Arc::new(Fake::default());
    *fake.store.lock().unwrap() = Some(rig.root.path().to_path_buf());
    fake.busy.store(true, Ordering::SeqCst);
    rig.start("planning", &[]);
    let mut runner = rig.runner(fake.clone());
    runner.pass(&rig.store()).expect("a pass");
    assert_eq!(rig.live(), 1);
    assert_eq!(rig.bindings().all().count(), 0);
    fake.busy.store(false, Ordering::SeqCst);
    runner.pass(&rig.store()).expect("a pass");
    runner.pass(&rig.store()).expect("a pass");
    assert_eq!(fake.started.load(Ordering::SeqCst), 1, "one agent per step");
}

#[test]
fn a_claim_without_an_agent_fails_the_step_after_a_restart() {
    let rig = Rig::new();
    let fake = Arc::new(Fake::default());
    fake.busy.store(true, Ordering::SeqCst);
    let run = rig.start("planning", &[]);
    rig.bindings()
        .put(Binding {
            run,
            step: 0,
            item: None,
            block: "planner".to_owned(),
            project: "p1".to_owned(),
            role: "planner".to_owned(),
            item_text: None,
            agent: None,
            end: None,
        })
        .unwrap();
    rig.runner(fake.clone()).pass(&rig.store()).expect("a pass");
    assert_eq!(rig.held(), ["planner"]);
}

#[test]
fn an_end_saved_before_a_restart_finishes_the_step_once() {
    let rig = Rig::new();
    let fake = Arc::new(Fake::default());
    let run = rig.start("planning", &[]);
    rig.runner(fake.clone()).pass(&rig.store()).expect("a pass");
    let mut saved = rig.bindings().all().next().cloned().expect("a binding");
    saved.end = Some(End::Replied("ok".to_owned()));
    rig.bindings().put(saved).unwrap();
    let mut restarted = rig.runner(fake.clone());
    restarted.pass(&rig.store()).expect("a pass");
    restarted.pass(&rig.store()).expect("a pass");
    assert_eq!((rig.live(), run), (0, run));
    assert_eq!(fake.started.load(Ordering::SeqCst), 1);
    assert_eq!(fake.ended.load(Ordering::SeqCst), 1);
}
