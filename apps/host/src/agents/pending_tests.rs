use std::fs;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use kernel_storage::questions::{ClosedBy, NewQuestion};
use sdk::generated::agents::{Agent, AgentList, Provide};
use sdk::generated::context_rows::Edits;
use sdk::launch::{Asked, Bundle};
use serde_json::{Value, json};

use super::*;
use crate::agents::desk::{Briefing, Desk, Outcome};
use crate::agents::terminal::Action;
use crate::agents::tests::{Case, Counted, PLUGIN};
use crate::agents::watch::Watcher;
use crate::agents::{Accounts, Picked};
use crate::daemon::dispatch::tests::over;
use crate::daemon::dispatch::{Dispatch, Phase};
use crate::editor::bridge::Agents;
use crate::gateway::bundled_grants;
use crate::poll_support::poll_until;
use crate::sdk_emit::tests::logged;
use crate::serving::Serving;
use crate::switches::HostSwitches;
use crate::workflow_graphs::WORKFLOW_PLUGIN;

/// A harness that waits to be typed to.
const WAITS: &str = "#!/bin/sh\necho ready\nwhile read -r line; do echo got; done\n";

/// The longest a row waits, past a full table of starts one after another on a loaded computer.
const LONGEST: Duration = Duration::from_secs(240);

/// A door that holds whoever goes through it while it is shut.
#[derive(Default)]
struct Door {
    shut: Mutex<bool>,
    opened: Condvar,
    waiting: Mutex<usize>,
}

impl Door {
    fn shut(&self, shut: bool) {
        *self.shut.lock().unwrap_or_else(PoisonError::into_inner) = shut;
        self.opened.notify_all();
    }

    fn pass(&self) {
        *self.waiting.lock().expect("count") += 1;
        let shut = self.shut.lock().unwrap_or_else(PoisonError::into_inner);
        drop(self.opened.wait_while(shut, |shut| *shut));
    }

    fn reached(&self) {
        until(|| *self.waiting.lock().expect("count") > 0);
    }
}

#[derive(Default)]
struct Slow {
    picks: Counted,
    pick: Door,
    bundle: Door,
    refuses: Mutex<bool>,
    breaks: Mutex<bool>,
    unbuilt: Mutex<bool>,
}

struct Shared(Arc<Slow>);

impl Accounts for Shared {
    fn pick(&self, harness: &str, project: &str, task: &str) -> Result<Picked, &'static str> {
        self.0.pick.pass();
        let breaks = *self.0.breaks.lock().expect("flag");
        assert!(!breaks, "the pick breaks");
        if *self.0.refuses.lock().expect("flag") {
            return Err("agents_account_choice_refused");
        }
        self.0.picks.pick(harness, project, task)
    }

    fn release(&self, account: u64) {
        self.0.picks.release(account);
    }

    fn subscription(&self, harness: &str, account: u64) -> Result<(), &'static str> {
        self.0.picks.subscription(harness, account)
    }

    fn record_sign_in(&self, account: u64, signed_in: bool) {
        self.0.picks.record_sign_in(account, signed_in);
    }
}

impl Desk for Shared {
    fn briefing(&self, _: &str) -> Result<Briefing, Refusal> {
        Ok(Briefing {
            owner: String::new(),
            edits: Edits::Restart,
        })
    }

    fn bundle(&self, _: &Asked<'_>) -> Result<Bundle, Refusal> {
        self.0.bundle.pass();
        match *self.0.unbuilt.lock().expect("flag") {
            true => Err(failed("agents_sandbox_refused")),
            false => Ok(Bundle::default()),
        }
    }

    fn ask(&self, _: &str, _: &NewQuestion) -> Result<u64, Refusal> {
        Err(rejected("unused"))
    }

    fn outcome(&self, _: u64) -> Result<Outcome, Refusal> {
        Err(rejected("unused"))
    }

    fn close(&self, _: u64, _: ClosedBy) -> Result<(), Refusal> {
        Ok(())
    }

    fn end(&self, _: Option<&str>) -> Result<(), Refusal> {
        Ok(())
    }
}

fn provided(case: &Case) -> (Arc<AgentCaps>, Arc<Slow>) {
    case.fake("codex", WAITS);
    let slow = Arc::new(Slow::default());
    let mut caps = case
        .restarted()
        .with_desk(Arc::new(Shared(Arc::clone(&slow))));
    caps.accounts = Arc::new(Shared(Arc::clone(&slow)));
    caps.answer_within = Duration::from_millis(20);
    let caps = Arc::new(caps);
    caps.share();
    (caps, slow)
}

fn start(caps: &AgentCaps, task: &str) -> Result<Agent, Refusal> {
    caps.start(PLUGIN, "p1".into(), "codex".into(), task.into())
}

fn listed(caps: &AgentCaps) -> Vec<Agent> {
    let AgentList { items, .. } = caps.list(PLUGIN, "p1".into(), 0).expect("listed");
    items
}

#[track_caller]
fn until(done: impl Fn() -> bool) {
    assert!(
        poll_until(Instant::now() + LONGEST, done),
        "it never happened"
    );
}

#[track_caller]
fn nothing_left(caps: &AgentCaps, slow: &Slow, id: &str) {
    until(|| !caps.held.look().starts.holds(id));
    let held = caps.held.look();
    assert!(held.records.all().next().is_none() && held.live.is_empty());
    let log = slow.picks.0.lock().expect("log");
    let releases = log.iter().filter(|line| line.starts_with("release"));
    assert_eq!(releases.count(), 1, "the account is given back once");
}

#[test]
fn a_slow_start_is_answered_as_starting_and_the_list_follows_it() {
    let case = Case::new();
    let (caps, slow) = provided(&case);
    slow.bundle.shut(true);
    let asked = start(&caps, "fix it").expect("answered");
    assert_eq!(asked.state, "starting");
    slow.bundle.reached();
    let shown = listed(&caps);
    assert_eq!(shown.len(), 1, "{shown:?}");
    assert_eq!(
        (&shown[0].id, shown[0].state.as_str()),
        (&asked.id, "starting")
    );
    let editor = Agents::listed(caps.as_ref(), "p1").expect("listed");
    assert!(editor.is_empty(), "no copy to open yet: {editor:?}");
    slow.bundle.shut(false);
    until(|| listed(&caps)[0].state == "running");
    assert_eq!(listed(&caps)[0].id, asked.id);
    assert_eq!(listed(&caps).len(), 1);
}

#[test]
fn a_slow_start_on_a_terminal_is_answered_as_starting() {
    let case = Case::new();
    let (caps, slow) = provided(&case);
    slow.pick.shut(true);
    let asked = caps
        .open(PLUGIN, "p1".into(), "codex".into(), "fix it".into())
        .expect("answered");
    assert_eq!((asked.state.as_str(), asked.terminal), ("starting", true));
    slow.pick.shut(false);
    until(|| listed(&caps)[0].state == "running");
}

#[test]
fn the_same_ask_again_while_it_starts_shares_the_one_agent() {
    let case = Case::new();
    let (caps, slow) = provided(&case);
    slow.pick.shut(true);
    let first = start(&caps, "fix it").expect("answered");
    let again = start(&caps, "fix it").expect("answered");
    assert_eq!(first.id, again.id);
    slow.pick.shut(false);
    until(|| listed(&caps).iter().all(|agent| agent.state == "running"));
    assert_eq!(listed(&caps).len(), 1);
}

#[test]
fn a_refusal_after_the_answer_stays_listed_with_its_code_until_stopped() {
    let case = Case::new();
    let (caps, slow) = provided(&case);
    *slow.refuses.lock().expect("flag") = true;
    slow.pick.shut(true);
    let asked = start(&caps, "fix it").expect("answered");
    slow.pick.shut(false);
    until(|| listed(&caps).iter().any(|agent| agent.state == "refused"));
    let shown = listed(&caps);
    assert_eq!(shown[0].id, asked.id);
    assert_eq!(
        shown[0].refused.as_deref(),
        Some("agents_account_choice_refused")
    );
    caps.stop(PLUGIN, asked.id).expect("dismissed");
    assert!(listed(&caps).is_empty());
}

#[test]
fn a_refusal_in_time_is_the_answer_and_leaves_nothing() {
    let case = Case::new();
    case.fake("codex", WAITS);
    let (mut caps, slow) = (case.restarted(), Arc::new(Slow::default()));
    *slow.refuses.lock().expect("flag") = true;
    caps.accounts = Arc::new(Shared(Arc::clone(&slow)));
    caps.answer_within = LONGEST;
    let caps = Arc::new(caps);
    caps.share();
    let refused = start(&caps, "fix it").expect_err("refused");
    assert_eq!(refused, failed("agents_account_choice_refused"));
    assert!(listed(&caps).is_empty());
}

#[test]
fn a_stop_while_it_starts_is_answered_at_once_and_leaves_nothing() {
    for late in [false, true] {
        let case = Case::new();
        let (caps, slow) = provided(&case);
        let door = if late { &slow.bundle } else { &slow.pick };
        door.shut(true);
        let asked = start(&caps, "fix it").expect("answered");
        door.reached();
        caps.stop(PLUGIN, asked.id.clone()).expect("stopped");
        assert!(listed(&caps).is_empty(), "late {late}");
        door.shut(false);
        nothing_left(&caps, &slow, &asked.id);
        assert!(listed(&caps).is_empty(), "late {late}");
    }
}

#[test]
fn a_change_of_a_starting_agent_is_refused_at_once() {
    let case = Case::new();
    let (caps, slow) = provided(&case);
    slow.pick.shut(true);
    let id = start(&caps, "fix it").expect("answered").id;
    let refused = Err(rejected("agents_starting"));
    let tree = || "tree".to_owned();
    assert_eq!(caps.discard(PLUGIN, id.clone(), tree()), refused);
    let accepted = caps.accept(PLUGIN, id.clone(), tree(), "words".into());
    assert_eq!(accepted.map(drop), refused);
    assert_eq!(caps.restart(PLUGIN, id.clone()), refused);
    assert_eq!(caps.send(PLUGIN, id.clone(), "hello".into()), refused);
    assert_eq!(caps.remove(PLUGIN, id.clone()), refused);
    assert_eq!(caps.interrupt(PLUGIN, id), refused);
    slow.pick.shut(false);
    until(|| listed(&caps)[0].state == "running");
}

#[test]
fn the_agents_that_still_start_count_to_the_running_limit() {
    let case = Case::new();
    let (caps, slow) = provided(&case);
    slow.pick.shut(true);
    for task in 0..RUNNING_MAX {
        start(&caps, &format!("task {task}")).expect("a place");
    }
    let full = start(&caps, "one more").map(|agent| agent.state);
    assert_eq!(full, Err(failed("agents_running_full")));
    let places = caps.counts(PLUGIN).expect("counted").places;
    let taken: u32 = places.iter().map(|count| count.running).sum();
    assert_eq!(taken as usize, RUNNING_MAX);
    slow.pick.shut(false);
    until(|| listed(&caps).iter().all(|agent| agent.state == "running"));
    assert_eq!(listed(&caps).len(), RUNNING_MAX);
}

#[test]
fn a_workflow_start_is_answered_only_once_its_agent_runs() {
    let case = Case::new();
    let (caps, slow) = provided(&case);
    slow.pick.shut(true);
    let (send, answered) = std::sync::mpsc::channel();
    let asking = Arc::clone(&caps);
    let workflow = std::thread::spawn(move || {
        let _scope = asking.scoped();
        let task = "step".to_owned();
        let agent = asking.start(WORKFLOW_PLUGIN, "p1".into(), "codex".into(), task);
        send.send(agent.expect("started").state).expect("heard");
    });
    slow.pick.reached();
    assert!(answered.recv_timeout(Duration::from_millis(300)).is_err());
    slow.pick.shut(false);
    assert_eq!(answered.recv_timeout(LONGEST), Ok("running".to_owned()));
    workflow.join().expect("ran");
}

/// A look of the watcher that sends through a store of its own.
fn watched(case: &Case, caps: Arc<AgentCaps>) -> impl FnMut() -> usize {
    let mut db = crate::store::open(&case.state_root()).expect("the store");
    let switches = HostSwitches::load(&db);
    let serving = Arc::new(Serving::new());
    let mut watcher = Watcher::new(&caps);
    move || {
        watcher
            .pass(&caps, &mut db, &switches, &serving)
            .expect("looked");
        let told = logged(&db);
        let told = told.iter().filter(|line| line.1.contains("AgentsChanged"));
        told.count()
    }
}

#[test]
fn a_slow_start_is_told_to_the_pages_once_when_it_ends_however_it_ends() {
    let cases = [
        ("running", false),
        ("running", true),
        ("refused", false),
        ("refused", true),
        ("stopped", false),
        ("stopped", true),
        ("broken", false),
    ];
    for (ending, copied) in cases {
        let case = Case::new();
        let (caps, slow) = provided(&case);
        let mut told = watched(&case, Arc::clone(&caps));
        *slow.refuses.lock().expect("flag") = ending == "refused" && !copied;
        *slow.unbuilt.lock().expect("flag") = ending == "refused" && copied;
        *slow.breaks.lock().expect("flag") = ending == "broken";
        let door = if copied { &slow.bundle } else { &slow.pick };
        door.shut(true);
        let asked = start(&caps, "fix it").expect("answered");
        door.reached();
        let begun = told();
        assert_eq!(begun, 1, "{ending} {copied}: the start itself");
        assert_eq!(told(), begun, "{ending} {copied}: nothing has changed");
        if ending == "stopped" {
            caps.stop(PLUGIN, asked.id.clone()).expect("stopped");
            assert!(listed(&caps).is_empty());
        } else {
            door.shut(false);
            until(|| listed(&caps).iter().all(|agent| agent.state != "starting"));
        }
        assert_eq!(told(), begun + 1, "{ending} {copied}");
        door.shut(false);
        until(|| !caps.held.look().starts.going(&asked.id));
        drop(caps.held.turn());
        assert_eq!(told(), begun + 1, "{ending} {copied}: told once");
    }
}

#[test]
fn a_refused_start_whose_copy_stays_shows_the_refusal_and_keeps_the_copy_in_sight() {
    let case = Case::new();
    let (caps, slow) = provided(&case);
    *slow.unbuilt.lock().expect("flag") = true;
    slow.bundle.shut(true);
    let asked = start(&caps, "fix it").expect("answered");
    slow.bundle.reached();
    let copy = case.worktree(&asked);
    let moved = copy.with_extension("moved");
    fs::write(copy.join("kept"), "work").expect("a file");
    fs::rename(&copy, &moved).expect("moved away");
    symlink(&moved, &copy).expect("a link the host will not remove through");
    slow.bundle.shut(false);
    until(|| listed(&caps).iter().any(|agent| agent.state == "refused"));
    let shown = listed(&caps);
    assert_eq!(shown.len(), 1, "one row for the one agent: {shown:?}");
    assert_eq!(shown[0].refused.as_deref(), Some("agents_sandbox_refused"));
    caps.stop(PLUGIN, asked.id.clone()).expect("dismissed");
    let shown = listed(&caps);
    assert!(copy.join("kept").exists());
    assert_eq!(shown.len(), 1, "the copy is still an agent's: {shown:?}");
    assert_eq!(shown[0].id, asked.id);
    assert_ne!(shown[0].state, "running", "nothing runs it");
}

#[test]
fn a_wait_that_ends_between_the_launch_and_the_answer_is_told_the_agent_runs() {
    let case = Case::new();
    let (caps, _slow) = provided(&case);
    let ended = Arc::new(Door::default());
    ended.shut(true);
    let door = Arc::clone(&ended);
    let watched = move |moment| match moment {
        Moment::Ended => door.pass(),
        Moment::Waited => door.reached(),
        Moment::Turn | Moment::Launched => {}
    };
    assert!(caps.moments.set(Box::new(watched)).is_ok());
    let answer = start(&caps, "fix it");
    ended.shut(false);
    let agent = answer.expect("the agent that runs");
    assert_eq!(agent.state, "running");
    let shown = listed(&caps);
    assert_eq!(shown.len(), 1, "{shown:?}");
    assert_eq!(shown[0].id, agent.id);
}

#[test]
fn a_refused_start_that_is_started_again_is_listed_as_the_agent_that_runs() {
    for on_terminal in [false, true] {
        let case = Case::new();
        let (caps, slow) = provided(&case);
        *slow.unbuilt.lock().expect("flag") = true;
        slow.bundle.shut(true);
        let asked = start(&caps, "fix it").expect("answered");
        slow.bundle.reached();
        let copy = case.worktree(&asked);
        let moved = copy.with_extension("moved");
        fs::rename(&copy, &moved).expect("moved away");
        symlink(&moved, &copy).expect("a link the host will not remove through");
        slow.bundle.shut(false);
        until(|| listed(&caps).iter().any(|agent| agent.state == "refused"));
        fs::remove_file(&copy).expect("the link gone");
        fs::rename(&moved, &copy).expect("moved back");
        *slow.unbuilt.lock().expect("flag") = false;
        let id = asked.id.clone();
        if on_terminal {
            let (rows, cols) = (24, 80);
            caps.terminal(Action::Agent { id, rows, cols })
                .expect("opened");
        } else {
            caps.restart(PLUGIN, id).expect("started again");
        }
        let shown = listed(&caps);
        assert_eq!(shown.len(), 1, "terminal {on_terminal}: {shown:?}");
        let seen = (shown[0].state.as_str(), shown[0].refused.as_deref());
        assert_eq!(seen, ("running", None), "terminal {on_terminal}");
        caps.stop(PLUGIN, asked.id.clone()).expect("stopped");
        assert!(caps.held.look().live.is_empty(), "one stop ends the run");
        assert_eq!(listed(&caps)[0].state, "stopped");
    }
}

#[test]
fn a_run_whose_record_cannot_be_saved_is_ended() {
    let case = Case::new();
    let (caps, slow) = provided(&case);
    let records = caps.held.look().records.folder().to_path_buf();
    let folder = records.clone();
    let watched = move |moment| {
        if moment == Moment::Launched {
            let closed = fs::Permissions::from_mode(0o500);
            fs::set_permissions(&folder, closed).expect("closed");
        }
    };
    assert!(caps.moments.set(Box::new(watched)).is_ok());
    let unsaved = Err(failed("agents_record_write_failed"));
    let ended = |runs: usize| {
        let open = fs::Permissions::from_mode(0o700);
        fs::set_permissions(&records, open).expect("opened again");
        assert!(caps.held.look().live.is_empty(), "nothing runs unseen");
        let log = slow.picks.0.lock().expect("log");
        let released = log.iter().filter(|line| line.starts_with("release"));
        assert_eq!(released.count(), runs, "each account is given back once");
    };
    let task = "fix it".to_owned();
    let started = caps.start(WORKFLOW_PLUGIN, "p1".into(), "codex".into(), task);
    assert_eq!(started.map(drop), unsaved);
    ended(1);
    let id = listed(&caps)[0].id.clone();
    assert_eq!(caps.restart(PLUGIN, id.clone()), unsaved, "started again");
    ended(2);
    let (rows, cols) = (24, 80);
    let opened = caps.terminal(Action::Agent { id, rows, cols });
    assert_eq!(opened.map(drop), unsaved, "opened on a terminal");
    ended(3);
}

#[test]
fn a_start_that_waits_for_its_turn_takes_the_owners_word_to_be_cut_off() {
    let case = Case::new();
    let (caps, _slow) = provided(&case);
    let turn = Arc::new(Door::default());
    turn.shut(true);
    let door = Arc::clone(&turn);
    let watched = move |moment| {
        if moment == Moment::Turn {
            door.pass();
        }
    };
    assert!(caps.moments.set(Box::new(watched)).is_ok());
    let asked = start(&caps, "fix it").expect("answered");
    turn.reached();
    assert_eq!(caps.running().expect("counted"), 1);
    let unasked = caps.close(false);
    turn.shut(false);
    assert_eq!(unasked, Err(failed("agents_running")));
    until(|| listed(&caps).iter().any(|agent| agent.state == "running"));
    assert_eq!(listed(&caps)[0].id, asked.id, "the task is kept");
}

/// What a screen's call of the agents answers through the dispatcher.
fn called(dispatch: &Dispatch, cap: &str, input: &Value) -> Value {
    let phase = match cap {
        "agent_desk.list" => Phase::Render,
        _ => Phase::Act,
    };
    let reply = dispatch.call("agents-ui", phase, cap, input.to_string().as_bytes(), None);
    serde_json::from_slice(&reply).expect("a reply")
}

#[test]
fn a_slow_start_through_the_dispatcher_is_answered_as_starting_and_then_runs() {
    for (cap, terminal) in [("agent_desk.start", false), ("agent_desk.open", true)] {
        let case = Case::new();
        let (caps, slow) = provided(&case);
        let root = tempfile::tempdir().expect("a folder");
        let dispatch =
            over(root.path(), bundled_grants(), &Arc::new(Serving::new())).with_agents(caps);
        slow.bundle.shut(true);
        let input = json!({"project": "p1", "harness": "codex", "task": "fix it"});
        let asked = called(&dispatch, cap, &input)["output"].clone();
        assert_eq!(asked["state"], "starting", "{cap}: {asked}");
        assert_eq!(asked["terminal"], terminal, "{cap}");
        let again = called(&dispatch, cap, &input)["output"].clone();
        assert_eq!(again["id"], asked["id"], "{cap}: {again}");
        let listed = || {
            let input = json!({"project": "p1", "after": 0});
            called(&dispatch, "agent_desk.list", &input)["output"]["items"].clone()
        };
        let shown = listed();
        assert_eq!(shown[0]["state"], "starting", "{cap}: {shown}");
        slow.bundle.shut(false);
        until(|| listed()[0]["state"] == "running");
        assert_eq!(listed()[0]["id"], asked["id"], "{cap}");
    }
}

#[test]
fn a_slow_refusal_through_the_dispatcher_is_on_the_list() {
    for cap in ["agent_desk.start", "agent_desk.open"] {
        let case = Case::new();
        let (caps, slow) = provided(&case);
        let root = tempfile::tempdir().expect("a folder");
        let dispatch =
            over(root.path(), bundled_grants(), &Arc::new(Serving::new())).with_agents(caps);
        *slow.refuses.lock().expect("flag") = true;
        slow.pick.shut(true);
        let input = json!({"project": "p1", "harness": "codex", "task": "fix it"});
        let asked = called(&dispatch, cap, &input)["output"].clone();
        assert_eq!(asked["state"], "starting", "{cap}: {asked}");
        slow.pick.shut(false);
        let listed = || {
            let input = json!({"project": "p1", "after": 0});
            called(&dispatch, "agent_desk.list", &input)["output"]["items"].clone()
        };
        until(|| listed()[0]["state"] == "refused");
        assert_eq!(
            listed()[0]["refused"],
            "agents_account_choice_refused",
            "{cap}"
        );
    }
}
