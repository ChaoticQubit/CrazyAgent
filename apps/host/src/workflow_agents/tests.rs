use std::collections::HashMap;
use std::ffi::OsString;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bus_gateway::AllOn;
use crazyagent_plugin_workflow::{Delta, Value, encode_delta, serve};
use kernel_processes::finding::Places;
use kernel_storage::fs_home::home::{self, MoveMode, ProjectPending};
use rusqlite::{Connection, TransactionBehavior};
use sdk::Refusal;
use sdk::generated::agents::{AgentOutput, Provide as _};
use sdk::generated::projects::{self, ApplyWhen, OverviewTabId, RefreshSettings, RefreshWhen};
use sdk::generated::storage::Provide as _;
use sdk::generated::{model_store, workflow};

use super::bindings::{Binding, Bindings, End};
use super::{Agents, BINDINGS_FOLDER, EVERY, Runner, Store, spawn};
use crate::agents::AgentCaps;
use crate::agents::activity;
use crate::agents::host::{HostAccounts, HostProjects};
use crate::layout::{HostLayout, LayoutScope, host_finding_seed};
use crate::model_rows::ModelRows;
use crate::poll_support::poll_until;
use crate::sdk_storage::StorageCaps;
use crate::serving::{self, Serving};
use crate::store;
use crate::switches::HostSwitches;

const WAIT: Duration = Duration::from_secs(120);

const PROJECT: &str = "demo-1";

/// A harness program that answers each role's task with a reply of its shape and waits to
/// be stopped.
const ANSWERS: &str = r#"#!/bin/sh
read -r task
case "$task" in
*"research agent"*) reply='market facts' ;;
*"Overview tabs"*) reply='~~~quick-info\nAn app.\n~~~' ;;
*"planning agent"*) reply='# Roadmap\n## V1\nship\n# Release process\ntags' ;;
esac
printf '%s\n' "{\"type\":\"result\",\"subtype\":\"success\",\"result\":\"$reply\"}"
while read -r line; do :; done
"#;

/// A harness program that dies before it answers.
const DIES: &str = "#!/bin/sh\nread -r task\nexit 1\n";

/// A host store holding one project with an account, and a lock the runner writes through.
struct Rig {
    root: PathBuf,
    db: Mutex<Connection>,
    serving: Arc<Serving>,
    _temp: tempfile::TempDir,
}

/// Writes the project's head record, the projects folder and an account for it.
fn seed(root: &Path, projects: &Path) {
    let mut db = store::open(root).expect("the store");
    let tx = db.transaction().expect("a write");
    home::set_home(&tx, projects).expect("the projects folder");
    {
        let log = serving::writing(&tx, &Arc::new(Serving::new()));
        let storage = StorageCaps::new(&log, 1);
        let mut head = vec![1, 6];
        head.extend_from_slice(PROJECT.as_bytes());
        head.extend_from_slice(&4u16.to_le_bytes());
        head.extend_from_slice(b"demo");
        head.extend_from_slice(&0u16.to_le_bytes());
        let key = crazyagent_plugin_projects::head_key(PROJECT).expect("a head key");
        storage.put("projects", key, head).expect("the project");
        let rows = ModelRows::new(&tx, 1);
        let account = model_store::Provide::insert(
            &rows,
            "model-access",
            model_store::NewAccount {
                provider: "claude".into(),
                method: "subscription".into(),
                name: "Mine".into(),
                url: None,
                model: String::new(),
                keyed: false,
                signed_in: true,
            },
        )
        .expect("the account");
        let pool = model_store::PoolRow {
            id: "main".into(),
            name: "Main".into(),
            members: vec![account],
            projects: vec![PROJECT.into()],
            strategy: None,
            fallback_allowed: false,
        };
        model_store::Provide::save_pool(&rows, "model-access", pool).expect("the pool");
        sign_in(root, account);
    }
    tx.commit().expect("committed");
}

/// Gives one Claude account a sign-in record that stays usable.
fn sign_in(root: &Path, account: u64) {
    let home = root
        .join("sign-ins")
        .join("claude-code")
        .join(account.to_string());
    fs::create_dir_all(&home).expect("a sign-in home");
    let record = serde_json::json!({
        "claudeAiOauth": {
            "accessToken": "access-value",
            "expiresAt": u64::MAX / 2,
            "refreshToken": "refresh-never-copied",
            "scopes": ["user:inference"]
        }
    });
    fs::write(home.join(".credentials.json"), record.to_string()).expect("a record");
}

impl Rig {
    fn over(temp: tempfile::TempDir, root: PathBuf, projects: &Path) -> Self {
        seed(&root, projects);
        let db = Mutex::new(store::open(&root).unwrap());
        Self {
            root,
            db,
            serving: Arc::new(Serving::new()),
            _temp: temp,
        }
    }

    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = kernel_sandbox::paths::canonical(temp.path()).unwrap();
        Self::over(temp, root.clone(), &root)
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
                serve::start(host, PROJECT.to_owned(), name.to_owned(), input)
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
                crazyagent_plugin_workflow::recovery::recovery_banner(host, PROJECT)
            })
            .expect("the banner")
            .runs
            .into_iter()
            .map(|run| run.block)
            .collect()
    }

    /// The block, the reason and whether Retry is offered, of each held run.
    fn reasons(&self) -> Vec<(String, String, bool)> {
        self.store()
            .write(&workflow::RESUME, |host| {
                crazyagent_plugin_workflow::recovery::recovery_banner(host, PROJECT)
            })
            .expect("the banner")
            .runs
            .into_iter()
            .map(|run| (run.block, run.reason, run.retry))
            .collect()
    }

    /// The saved and proposed texts: each overview tab's proposal, then the roadmap's.
    fn proposals(&self) -> (Vec<(OverviewTabId, String)>, Option<String>) {
        let text = |bytes: Vec<u8>| String::from_utf8(bytes).unwrap();
        self.store()
            .projects(&projects::OVERVIEW_SAVE, |host| {
                let overview = crazyagent_plugin_projects::overview(host, PROJECT.into())?;
                let tabs = overview
                    .tabs
                    .into_iter()
                    .filter_map(|tab| Some((tab.tab, text(tab.proposal?))))
                    .collect();
                let roadmap = crazyagent_plugin_projects::roadmap(host, PROJECT.into())?;
                Ok((tabs, roadmap.proposal.map(text)))
            })
            .expect("the proposals")
    }

    fn runner(&self, agents: Arc<dyn Agents>) -> Runner {
        Runner::open(&self.root, agents).expect("a runner")
    }

    fn bindings(&self) -> Bindings {
        Bindings::open(&self.root.join(BINDINGS_FOLDER)).expect("bindings")
    }

    fn until(&self, runner: &mut Runner, done: impl Fn(&Self) -> bool) {
        let reached = poll_until(Instant::now() + WAIT, || {
            runner.pass(&self.store()).expect("a pass");
            done(self)
        });
        assert!(reached, "the run did not get there");
    }
}

/// The host's own agents provider over a prepared layout, a git project and a fake harness.
struct Host {
    rig: Rig,
    layout: HostLayout,
    places: Places,
    _scope: LayoutScope,
}

impl Host {
    fn new(harness: &str) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let base = kernel_sandbox::paths::canonical(temp.path()).unwrap();
        let [home, data, projects] = ["home", "data", "projects"].map(|name| base.join(name));
        let bin = home.join(".local/bin");
        let project = projects.join("demo");
        for folder in [&data, &bin, &project] {
            fs::create_dir_all(folder).unwrap();
        }
        fs::write(bin.join("claude"), harness).unwrap();
        fs::set_permissions(bin.join("claude"), fs::Permissions::from_mode(0o755)).unwrap();
        for args in [
            &["init", "-q", "-b", "main"][..],
            &["config", "user.name", "Owner"],
            &["config", "user.email", "owner@example.invalid"],
            &["commit", "-qm", "first", "--allow-empty"],
        ] {
            let done = Command::new("git")
                .args(args)
                .current_dir(&project)
                .status();
            assert!(done.unwrap().success());
        }
        let env: Vec<(&str, OsString)> = vec![
            ("HOME", home.clone().into_os_string()),
            ("LOCALAPPDATA", data.into_os_string()),
        ];
        let layout = HostLayout::from_env(|name| {
            env.iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| value.clone())
        })
        .expect("the fixture layout resolves");
        layout.prepare().expect("prepared");
        let scope = LayoutScope::enter(&layout);
        let folders = vec![bin, "/usr/bin".into(), "/bin".into()];
        let places = Places::new(folders, Some(home), host_finding_seed(&layout));
        let root = layout.state_root().to_path_buf();
        let rig = Rig::over(temp, root.clone(), &projects);
        crate::agents::tests::signed_in_as(&root, "claude-code", 1, u64::from(u32::MAX));
        Self {
            rig,
            layout,
            places,
            _scope: scope,
        }
    }

    /// The provider as a host that just started builds it.
    fn agents(&self) -> Arc<AgentCaps> {
        let root = self.layout.state_root().to_path_buf();
        Arc::new(
            AgentCaps::new(
                self.layout.clone(),
                self.places.clone(),
                Box::new(HostProjects(root.clone())),
                Box::new(HostAccounts(root, Box::new(crate::agents::tests::NoKeys))),
            )
            .expect("the provider"),
        )
    }
}

/// Agents that only count, and check the store is free while they start.
#[derive(Default)]
struct Fake {
    started: AtomicUsize,
    ended: AtomicUsize,
    busy: AtomicBool,
    refusing: Mutex<Option<&'static str>>,
    store: Mutex<Option<std::path::PathBuf>>,
    output: Mutex<HashMap<String, Vec<u8>>>,
}

impl Agents for Fake {
    fn begin(&self, _: &str, _: String) -> Result<String, Refusal> {
        if let Some(code) = *self.refusing.lock().unwrap() {
            return Err(Refusal::Failed {
                code: code.to_owned(),
            });
        }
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

#[test]
fn research_and_planning_end_in_overview_and_roadmap_proposals() {
    let host = Host::new(ANSWERS);
    let rig = &host.rig;
    let agents = host.agents();
    let mut runner = rig.runner(agents.clone());
    rig.start("research", &["market_research", "competitor_research"]);
    rig.until(&mut runner, |rig| {
        !rig.proposals().0.is_empty() && rig.live() == 0
    });
    rig.start("planning", &[]);
    rig.until(&mut runner, |rig| rig.live() == 0);
    let (tabs, roadmap) = rig.proposals();
    assert_eq!(tabs, [(OverviewTabId::QuickInfo, "An app.\n".to_owned())]);
    assert_eq!(
        roadmap.as_deref(),
        Some("# Roadmap\n\n## V1\nship\n\n# Release process\n\ntags\n")
    );
    assert!(rig.held().is_empty());
    let listed = agents
        .list("t", PROJECT.to_owned(), 0)
        .expect("agents")
        .items;
    assert_eq!(listed.len(), 4);
    assert!(
        listed.iter().all(|agent| agent.state == "discarded"),
        "{listed:?}"
    );
    assert_eq!(rig.bindings().all().count(), 0);
}

fn planner_held(reason: &str) -> Vec<(String, String, bool)> {
    vec![("planner".to_owned(), reason.to_owned(), true)]
}

#[test]
fn a_refused_start_names_its_code_on_the_held_run() {
    for (refusal, held) in [
        ("agents_project_no_pool", "agents_project_no_pool"),
        ("token sk-abc: refused", "workflow_run_failed"),
    ] {
        let rig = Rig::new();
        let fake = Arc::new(Fake::default());
        *fake.refusing.lock().unwrap() = Some(refusal);
        rig.start("planning", &[]);
        rig.runner(fake).pass(&rig.store()).expect("a pass");
        assert_eq!(rig.reasons(), planner_held(held));
    }
}

#[test]
fn a_reply_of_the_wrong_shape_names_what_it_lacks() {
    let rig = Rig::new();
    let fake = Arc::new(Fake::default());
    fake.output.lock().unwrap().insert(
        "ag-0".to_owned(),
        b"{\"type\":\"result\",\"subtype\":\"success\",\"result\":\"words\"}\n".to_vec(),
    );
    rig.start("planning", &[]);
    let mut runner = rig.runner(fake);
    runner.pass(&rig.store()).expect("a pass");
    runner.pass(&rig.store()).expect("a pass");
    assert_eq!(rig.reasons(), planner_held("workflow_reply_has_no_roadmap"));
}

#[test]
fn a_failed_item_is_still_named_when_a_later_item_succeeds() {
    let rig = Rig::new();
    let fake = Arc::new(Fake::default());
    for (agent, subtype) in [("ag-0", "error_during_execution"), ("ag-1", "success")] {
        fake.output.lock().unwrap().insert(
            agent.to_owned(),
            format!("{{\"type\":\"result\",\"subtype\":\"{subtype}\",\"result\":\"facts\"}}\n")
                .into_bytes(),
        );
    }
    rig.start("research", &["market_research", "competitor_research"]);
    let mut runner = rig.runner(fake);
    runner.pass(&rig.store()).expect("a pass");
    runner.pass(&rig.store()).expect("a pass");
    let reasons: Vec<String> = rig.reasons().into_iter().map(|held| held.1).collect();
    assert_eq!(reasons, ["workflow_agent_reported_an_error"]);
}

#[test]
fn an_agent_that_dies_fails_the_step_and_recovery_holds_the_run() {
    let host = Host::new(DIES);
    let rig = &host.rig;
    rig.start("planning", &[]);
    let mut runner = rig.runner(host.agents());
    rig.until(&mut runner, |rig| !rig.held().is_empty());
    assert_eq!(
        rig.reasons(),
        planner_held("workflow_agent_ended_without_a_result")
    );
}

#[test]
fn an_agent_lost_with_the_host_fails_the_step() {
    let host = Host::new(ANSWERS);
    let rig = &host.rig;
    rig.start("planning", &[]);
    rig.runner(host.agents())
        .pass(&rig.store())
        .expect("a pass");
    let mut runner = rig.runner(host.agents());
    runner.pass(&rig.store()).expect("a pass");
    assert_eq!(rig.held(), ["planner"]);
}

#[test]
fn a_launch_holds_no_write_lock_and_a_full_house_waits() {
    let rig = Rig::new();
    let fake = Arc::new(Fake::default());
    *fake.store.lock().unwrap() = Some(rig.root.clone());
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
            project: PROJECT.to_owned(),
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
    saved.end = Some(End::Replied(
        "# Roadmap\nV1\n# Release process\ntags".to_owned(),
    ));
    rig.bindings().put(saved).unwrap();
    let mut restarted = rig.runner(fake.clone());
    restarted.pass(&rig.store()).expect("a pass");
    restarted.pass(&rig.store()).expect("a pass");
    assert_eq!((rig.live(), run), (0, run));
    assert_eq!(fake.started.load(Ordering::SeqCst), 1);
    assert_eq!(fake.ended.load(Ordering::SeqCst), 1);
}

#[test]
fn cancel_stops_the_agents_and_leaves_no_overview_wanted() {
    let rig = Rig::new();
    let fake = Arc::new(Fake::default());
    let run = rig.start("research", &["market_research", "design_research"]);
    let mut runner = rig.runner(fake.clone());
    runner.pass(&rig.store()).expect("a pass");
    rig.store()
        .projects(&projects::OVERVIEW_SAVE, |host| {
            let report = "found".to_owned();
            crazyagent_plugin_projects::report_save(host, PROJECT, "market_research", report)
        })
        .expect("a report");
    rig.store()
        .write(&workflow::CANCEL, |host| {
            crazyagent_plugin_workflow::recovery::cancel(host, run)
        })
        .expect("cancelled");
    runner.pass(&rig.store()).expect("a pass");
    runner.pass(&rig.store()).expect("a pass");
    assert_eq!(fake.ended.load(Ordering::SeqCst), 2);
    assert_eq!(fake.started.load(Ordering::SeqCst), 2);
    assert_eq!((rig.live(), rig.bindings().all().count()), (0, 0));
}

#[test]
fn a_busy_store_leaves_the_step_waiting() {
    let rig = Rig::new();
    let fake = Arc::new(Fake::default());
    rig.start("planning", &[]);
    let mut runner = rig.runner(fake.clone());
    for code in ["host_store_busy", "agents_store_unreadable"] {
        *fake.refusing.lock().unwrap() = Some(code);
        runner.pass(&rig.store()).expect("a pass");
        assert!(rig.held().is_empty(), "{code}");
        assert_eq!(rig.bindings().all().count(), 0, "{code}");
    }
    *fake.refusing.lock().unwrap() = Some("agents_no_account");
    runner.pass(&rig.store()).expect("a pass");
    assert_eq!(rig.held(), ["planner"]);
}

#[test]
fn the_spawned_runner_works_until_the_host_stops() {
    let rig = Rig::new();
    let fake = Arc::new(Fake::default());
    rig.start("planning", &[]);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("a runtime");
    let working = {
        let _inside = runtime.enter();
        let db = crate::store::open(&rig.root).expect("a store");
        let switches = HostSwitches::load(&db);
        spawn(&rig.root, fake.clone(), &rig.serving, &switches).expect("the runner")
    };
    let started = poll_until(Instant::now() + WAIT, || {
        fake.started.load(Ordering::SeqCst) == 1
    });
    rig.serving.stop();
    runtime.block_on(working).expect("the runner stops");
    assert!(started, "no agent started");
}

/// The project's activity rows, oldest first, as kind, goal and words.
fn logged(rig: &Rig) -> Vec<(String, String, String)> {
    let mut rows = crate::agents::activity::page(&rig.root, PROJECT, 0)
        .unwrap()
        .items;
    rows.reverse();
    rows.into_iter()
        .map(|row| (row.kind, row.goal, row.text))
        .collect()
}

fn entry(kind: &str, goal: &str, text: &str) -> (String, String, String) {
    (kind.to_owned(), goal.to_owned(), text.to_owned())
}

#[test]
fn a_run_is_logged_once_as_started_and_once_as_saved() {
    let host = Host::new(ANSWERS);
    let rig = &host.rig;
    let agents = host.agents();
    rig.start("research", &["market_research", "competitor_research"]);
    let mut runner = rig.runner(agents.clone());
    runner.pass(&rig.store()).expect("a pass");
    let mut runner = rig.runner(agents);
    rig.until(&mut runner, |rig| {
        !rig.proposals().0.is_empty() && rig.live() == 0
    });
    rig.start("planning", &[]);
    rig.until(&mut runner, |rig| rig.live() == 0);
    assert_eq!(
        logged(rig),
        [
            entry("run_started", "Research", "Research started"),
            entry("run_saved", "Research", "Research finished"),
            entry("run_started", "Overview", "Overview started"),
            entry("run_saved", "Overview", "Overview finished"),
            entry("run_started", "Planning", "Planning started"),
            entry("run_saved", "Planning", "Planning finished"),
        ]
    );
}

#[test]
fn a_run_that_fails_is_logged_as_failed_with_no_agent_words() {
    let host = Host::new(DIES);
    let rig = &host.rig;
    rig.start("planning", &[]);
    let mut runner = rig.runner(host.agents());
    rig.until(&mut runner, |rig| !rig.held().is_empty());
    runner.pass(&rig.store()).expect("a pass");
    assert_eq!(
        logged(rig),
        [
            entry("run_started", "Planning", "Planning started"),
            entry("run_failed", "Planning", "Planning failed"),
        ]
    );
}

#[test]
fn a_run_whose_agent_is_refused_is_logged_as_failed_only() {
    let rig = Rig::new();
    let fake = Arc::new(Fake::default());
    *fake.refusing.lock().unwrap() = Some("token sk-abc: refused");
    rig.start("planning", &[]);
    rig.runner(fake).pass(&rig.store()).expect("a pass");
    assert_eq!(
        logged(&rig),
        [entry("run_failed", "Planning", "Planning failed")]
    );
}

#[test]
fn the_spawned_runner_follows_the_switches_it_is_given() {
    let rig = Rig::new();
    let fake = Arc::new(Fake::default());
    rig.start("planning", &[]);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("a runtime");
    let db = crate::store::open(&rig.root).expect("a store");
    let switches = HostSwitches::load(&db);
    switches.switched(&Connection::open_in_memory().unwrap(), "workflow", false);
    let working = {
        let _inside = runtime.enter();
        spawn(&rig.root, fake.clone(), &rig.serving, &switches).expect("the runner")
    };
    let early = poll_until(Instant::now() + EVERY * 3, || {
        fake.started.load(Ordering::SeqCst) > 0
    });
    switches.switched(&Connection::open_in_memory().unwrap(), "workflow", true);
    let started = poll_until(Instant::now() + WAIT, || {
        fake.started.load(Ordering::SeqCst) == 1
    });
    rig.serving.stop();
    runtime.block_on(working).expect("the runner stops");
    assert!(!early, "an agent started with the plugin off");
    assert!(started, "no agent started once it was on");
}

const MINUTE: u64 = 60 * 1000;
const START: u64 = 1_800_000_000_000;

fn accepted(rig: &Rig, at_ms: u64) {
    activity::note_accepted(&rig.root, PROJECT, at_ms);
}

fn passes(rig: &Rig, runner: &mut Runner, now_ms: u64) {
    for _ in 0..3 {
        runner.pass_at(&rig.store(), now_ms).expect("a pass");
    }
}

fn started(fake: &Fake) -> usize {
    fake.started.load(Ordering::SeqCst)
}

/// Ends the overview run whose agent has this number with a saved reply.
fn answer(fake: &Fake, agent: usize) {
    fake.output.lock().unwrap().insert(
        format!("ag-{agent}"),
        b"{\"type\":\"result\",\"subtype\":\"success\",\"result\":\"~~~quick-info\\nAn app.\\n~~~\"}\n"
            .to_vec(),
    );
}

fn refresh_choice(rig: &Rig, overview: RefreshWhen) {
    rig.store()
        .projects(&projects::OVERVIEW_SAVE, |host| {
            let choices = RefreshSettings {
                overview,
                apply: ApplyWhen::AlwaysAsk,
                roadmap: RefreshWhen::Off,
            };
            crazyagent_plugin_projects::save_refresh(host, PROJECT.into(), choices)
        })
        .expect("the choice is saved");
}

fn pool_of(rig: &Rig, projects: Vec<String>) {
    let mut db = rig.db.lock().unwrap();
    let tx = db.transaction().expect("a write");
    let pool = model_store::PoolRow {
        id: "main".into(),
        name: "Main".into(),
        members: vec![1],
        projects,
        strategy: None,
        fallback_allowed: false,
    };
    model_store::Provide::save_pool(&ModelRows::new(&tx, 1), "model-access", pool)
        .expect("the pool");
    tx.commit().expect("committed");
}

#[test]
fn two_accepts_inside_ten_minutes_give_one_overview_run() {
    let rig = Rig::new();
    let fake = Arc::new(Fake::default());
    let mut runner = rig.runner(fake.clone());
    accepted(&rig, START);
    passes(&rig, &mut runner, START + 9 * MINUTE);
    accepted(&rig, START + 9 * MINUTE);
    passes(&rig, &mut runner, START + 18 * MINUTE);
    assert_eq!(
        started(&fake),
        0,
        "the wait is counted from the last accept"
    );
    passes(&rig, &mut runner, START + 19 * MINUTE);
    assert_eq!(started(&fake), 1);
    answer(&fake, 0);
    passes(&rig, &mut runner, START + 40 * MINUTE);
    assert_eq!(started(&fake), 1, "one landing is refreshed once");
}

#[test]
fn a_restart_inside_the_wait_and_after_a_run_keeps_one_run() {
    let rig = Rig::new();
    let fake = Arc::new(Fake::default());
    accepted(&rig, START);
    passes(&rig, &mut rig.runner(fake.clone()), START + MINUTE);
    passes(&rig, &mut rig.runner(fake.clone()), START + 10 * MINUTE);
    assert_eq!(started(&fake), 1);
    answer(&fake, 0);
    passes(&rig, &mut rig.runner(fake.clone()), START + 30 * MINUTE);
    passes(&rig, &mut rig.runner(fake.clone()), START + 60 * MINUTE);
    assert_eq!(started(&fake), 1);
}

#[test]
fn a_project_that_refreshes_only_on_request_gets_no_run_after_an_accept() {
    for choice in [RefreshWhen::RefreshOnly, RefreshWhen::Off] {
        let rig = Rig::new();
        refresh_choice(&rig, choice);
        let fake = Arc::new(Fake::default());
        accepted(&rig, START);
        passes(&rig, &mut rig.runner(fake.clone()), START + 11 * MINUTE);
        assert_eq!(started(&fake), 0, "{choice:?}");
        refresh_choice(&rig, RefreshWhen::AfterLanding);
        passes(&rig, &mut rig.runner(fake.clone()), START + 12 * MINUTE);
        assert_eq!(started(&fake), 0, "an old landing stays settled");
    }
}

#[test]
fn an_accept_during_an_overview_run_gives_one_more_run_after_it() {
    let rig = Rig::new();
    let fake = Arc::new(Fake::default());
    let mut runner = rig.runner(fake.clone());
    accepted(&rig, START);
    passes(&rig, &mut runner, START + 10 * MINUTE);
    accepted(&rig, START + 11 * MINUTE);
    passes(&rig, &mut runner, START + 25 * MINUTE);
    assert_eq!(started(&fake), 1, "never two at once");
    answer(&fake, 0);
    passes(&rig, &mut runner, START + 26 * MINUTE);
    assert_eq!(started(&fake), 2);
}

#[test]
fn a_landing_whose_refresh_could_not_be_asked_for_is_settled_by_a_later_pass() {
    let rig = Rig::new();
    let fake = Arc::new(Fake::default());
    let mut runner = rig.runner(fake.clone());
    accepted(&rig, START);
    let at = START + 10 * MINUTE;
    let sql = |text: &str| rig.db.lock().unwrap().execute_batch(text).unwrap();
    sql(
        "CREATE TRIGGER no_wish BEFORE INSERT ON plugin_records WHEN NEW.key LIKE 'q/%'
         BEGIN SELECT RAISE(ABORT, 'no wish'); END;",
    );
    assert!(
        runner.pass_at(&rig.store(), at).is_err(),
        "the pass says so"
    );
    sql("DROP TRIGGER no_wish;");
    passes(&rig, &mut runner, at + MINUTE);
    assert_eq!(started(&fake), 1);
}

#[test]
fn a_failed_refresh_is_not_tried_again_until_something_else_lands() {
    let rig = Rig::new();
    let fake = Arc::new(Fake::default());
    *fake.refusing.lock().unwrap() = Some("agents_copy_failed");
    let mut runner = rig.runner(fake.clone());
    accepted(&rig, START);
    passes(&rig, &mut runner, START + 10 * MINUTE);
    *fake.refusing.lock().unwrap() = None;
    passes(&rig, &mut runner, START + 90 * MINUTE);
    assert_eq!(started(&fake), 0, "a failed refresh waits");
    accepted(&rig, START + 100 * MINUTE);
    passes(&rig, &mut runner, START + 110 * MINUTE);
    assert_eq!(started(&fake), 1);
}

#[test]
fn a_project_without_a_usable_pool_waits_and_looks_again_a_minute_later() {
    let rig = Rig::new();
    pool_of(&rig, Vec::new());
    let fake = Arc::new(Fake::default());
    let mut runner = rig.runner(fake.clone());
    accepted(&rig, START);
    passes(&rig, &mut runner, START + 10 * MINUTE);
    assert_eq!(started(&fake), 0);
    assert_eq!(rig.live(), 0, "no run is made to fail");
    pool_of(&rig, vec![PROJECT.into()]);
    passes(&rig, &mut runner, START + 10 * MINUTE + MINUTE / 2);
    assert_eq!(started(&fake), 0, "not looked at again yet");
    passes(&rig, &mut runner, START + 11 * MINUTE);
    assert_eq!(started(&fake), 1);
}

#[test]
fn a_project_whose_accounts_are_at_a_limit_or_that_is_moving_gets_no_run() {
    let rig = Rig::new();
    let sql = |statement: &str| {
        let db = rig.db.lock().unwrap();
        db.execute_batch(statement).expect("a write");
    };
    sql(
        "INSERT INTO model_limit_polls(account, five_used, five_resets)
         VALUES (1, 100.0, 9000000000000)",
    );
    let fake = Arc::new(Fake::default());
    let mut runner = rig.runner(fake.clone());
    accepted(&rig, START);
    passes(&rig, &mut runner, START + 10 * MINUTE);
    assert_eq!(started(&fake), 0);
    sql("DELETE FROM model_limit_polls");
    let mut db = rig.db.lock().unwrap();
    let tx = db.transaction().expect("a write");
    let pending = ProjectPending {
        request: "move-7".into(),
        exchange: 7,
        project: PROJECT.into(),
        origin: rig.root.join("demo"),
        target: rig.root.join("there"),
        mode: MoveMode::Move,
    };
    home::record_project_pending(&tx, &pending).expect("a move on record");
    tx.commit().expect("committed");
    drop(db);
    passes(&rig, &mut runner, START + 20 * MINUTE);
    assert_eq!(started(&fake), 0);
    let mut db = rig.db.lock().unwrap();
    let tx = db.transaction().expect("a write");
    home::clear_project_pending(&tx, 7).expect("the move ends");
    tx.commit().expect("committed");
    drop(db);
    passes(&rig, &mut runner, START + 30 * MINUTE);
    assert_eq!(started(&fake), 1);
}
