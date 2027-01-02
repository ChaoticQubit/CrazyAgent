use super::{Step, landed, record};
use crate::agents::AgentCaps;
use crate::agents::terminal::{Action, Answer};
use crate::agents::tests::{Case, PLUGIN};
use crate::daemon::dispatch::owner_trash::within;
use crate::daemon::dispatch::tests::{logged, over};
use crate::daemon::dispatch::{Dispatch, Phase, Picking};
use crate::poll_support::poll_until;
use crate::sdk_storage::{HostLog, StorageCaps};
use crate::serving::{self, Serving};
use kernel_storage::fs_home::add;
use kernel_storage::fs_home::home::{self, MoveMode, ProjectPending};
use kernel_storage::fs_home::landing::{self, FolderMark};
use rusqlite::{Connection, TransactionBehavior};
use sdk::generated::agents::Provide;
use sdk::generated::storage;
use serde_json::{Value, json};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// A store with a saved projects folder and one project, `p1`, kept at `kept` outside it.
struct Rig {
    _base: tempfile::TempDir,
    state: PathBuf,
    home: PathBuf,
    kept: PathBuf,
    dispatch: Dispatch,
    agents: Arc<AgentCaps>,
    case: Case,
}

fn grants() -> &'static bus_gateway::Grants {
    crate::gateway::bundled_grants()
}

fn rig() -> Rig {
    let base = tempfile::tempdir().unwrap();
    let real = base.path().canonicalize().unwrap();
    let case = Case::new();
    let state = real.join("state");
    fs::create_dir(&state).unwrap();
    let home = real.join("home");
    fs::create_dir(&home).unwrap();
    let kept = case.project.clone();
    fs::write(kept.join("notes.txt"), "uncommitted").unwrap();
    let agents = Arc::new(case.restarted());
    let dispatch =
        over(&state, grants(), &Arc::new(Serving::new())).with_agents(Arc::clone(&agents));
    let rig = Rig {
        _base: base,
        state,
        home,
        kept,
        dispatch,
        agents,
        case,
    };
    let mut db = rig.db();
    let tx = db.transaction().unwrap();
    home::set_home(&tx, &rig.home).unwrap();
    tx.commit().unwrap();
    add::keep(
        &db,
        &add::Source {
            path: rig.kept.clone(),
            name: "project".into(),
        },
    )
    .unwrap();
    let mut head = vec![1, 2];
    head.extend_from_slice(b"p1");
    head.extend_from_slice(&7u16.to_le_bytes());
    head.extend_from_slice(b"project");
    head.extend_from_slice(&1u16.to_le_bytes());
    put(&mut db, "projects", "p/p1", head);
    let policy = json!({
        "policy": null,
        "read_paths": ["/srv/docs"],
        "hidden_paths": [rig.kept.join("secret")],
        "version": 3,
    });
    put(
        &mut db,
        "host_policy",
        "p1",
        policy.to_string().into_bytes(),
    );
    rig
}

fn put(db: &mut Connection, owner: &'static str, key: &str, bytes: Vec<u8>) {
    let serving = Arc::new(Serving::new());
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    {
        let log = serving::writing(&tx, &serving);
        storage::Provide::put(&StorageCaps::new(&log, 0), owner, key.to_owned(), bytes).unwrap();
    }
    tx.commit().unwrap();
}

impl Rig {
    fn db(&self) -> Connection {
        crate::store::open(&self.state).unwrap()
    }

    fn pick(&self, picking: Picking, value: &str) -> Value {
        serde_json::from_slice(&self.dispatch.pick(picking, value)).unwrap()
    }

    /// Whether the project's page is told it is kept outside the projects folder.
    fn outside(&self) -> String {
        let reply = self.dispatch.call(
            "project-ui",
            Phase::Render,
            "project_policy.placed_outside",
            br#"{"project":"p1"}"#,
            None,
        );
        String::from_utf8(reply).unwrap()
    }

    fn plan(&self) -> Value {
        self.pick(Picking::PlanProjectMove, "p1")
    }

    fn move_it(&self, way: &str) -> Value {
        let plan = self.plan();
        let value = json!(["p1", plan["source"], plan["target"], way]);
        self.pick(Picking::MoveProject, &value.to_string())
    }

    /// The folder the host resolves for the project, or its refusal.
    fn folder(&self) -> Result<PathBuf, sdk::Refusal> {
        let mut db = self.db();
        let tx = db.transaction().unwrap();
        let log = HostLog::reading(&tx);
        crate::project_policy::project_folder(&StorageCaps::new(&log, 0), &tx, "p1")
    }

    fn hidden(&self) -> Value {
        let mut db = self.db();
        let tx = db.transaction().unwrap();
        let log = HostLog::reading(&tx);
        let held = storage::Provide::get(&StorageCaps::new(&log, 0), "host_policy", "p1".into())
            .unwrap()
            .unwrap();
        serde_json::from_slice::<Value>(&held).unwrap()["hidden_paths"].clone()
    }

    /// Adds a second project, `p2`, kept outside the projects folder.
    fn second(&self) -> PathBuf {
        let kept = self._base.path().canonicalize().unwrap().join("other");
        fs::create_dir(&kept).unwrap();
        fs::write(kept.join("a.txt"), "a").unwrap();
        let mut db = self.db();
        let source = add::Source {
            path: kept.clone(),
            name: "other".into(),
        };
        add::keep(&db, &source).unwrap();
        let mut head = vec![1, 2];
        head.extend_from_slice(b"p2");
        head.extend_from_slice(&5u16.to_le_bytes());
        head.extend_from_slice(b"other");
        head.extend_from_slice(&1u16.to_le_bytes());
        put(&mut db, "projects", "p/p2", head);
        kept
    }

    fn move_second(&self) -> Value {
        let plan = self.pick(Picking::PlanProjectMove, "p2");
        if plan.get("refused").is_some() {
            return plan;
        }
        let value = json!(["p2", plan["source"], plan["target"], "move"]);
        self.pick(Picking::MoveProject, &value.to_string())
    }

    /// Puts a move on record and lands its folder, as a host that ends right after.
    fn land(&self) -> PathBuf {
        let target = self.home.join("project");
        let mut db = self.db();
        let kept = self.kept.clone();
        let pending = record(&mut db, "p1", kept, target.clone(), MoveMode::Move).unwrap();
        super::land(&db, &self.home, &pending).unwrap();
        target
    }

    /// Puts a copy on record. Output: it and the folder it is to become.
    fn copying(&self) -> (ProjectPending, PathBuf) {
        let target = self.home.join("project");
        let mut db = self.db();
        let kept = self.kept.clone();
        let pending = record(&mut db, "p1", kept, target.clone(), MoveMode::Copy).unwrap();
        (pending, target)
    }

    /// Leaves the hidden folder of a copy as a host that ends half way does. Output: it.
    fn half_copied(&self, db: &Connection, pending: &ProjectPending) -> PathBuf {
        let name = format!(
            ".crazyagent-adding-p{:016x}-0123456789abcdef",
            pending.exchange
        );
        let folder = self.home.join(name);
        fs::create_dir(&folder).unwrap();
        landing::record(db, pending.exchange, &FolderMark::of(&folder).unwrap()).unwrap();
        fs::write(folder.join("half"), "x").unwrap();
        folder
    }

    /// Takes the disk with the projects folder away. Output: where it is until it is back.
    fn unplug(&self) -> PathBuf {
        let away = self.home.with_file_name("away");
        fs::rename(&self.home, &away).unwrap();
        away
    }

    /// Loses the folder of a move and puts a backup of it at a place. Output: its files.
    fn restored_at(&self, place: &Path) -> Vec<(PathBuf, Vec<u8>)> {
        let landed = self.land();
        let before = files(&landed);
        fs::rename(&landed, self.home.with_file_name("gone")).unwrap();
        copy_of(&before, place);
        before
    }

    /// What the owner is shown for a folder picked as the project.
    fn found(&self, picked: &Path) -> Value {
        let value = json!(["p1", picked]).to_string();
        self.pick(Picking::PlanProjectFolder, &value)
    }

    /// The owner picks a folder as the project and says yes to what is shown.
    fn choose(&self, picked: &Path) -> Value {
        let shown = self.found(picked);
        assert_eq!(shown["folder"], json!(picked), "{shown}");
        self.pick(Picking::UseProjectFolder, &shown.to_string())
    }

    /// Starts an agent and accepts its work, which leaves its copy. Output: its id.
    fn accepted(&self) -> String {
        let agents = &self.agents;
        let started = agents.start(PLUGIN, "p1".into(), "claude-code".into(), "work".into());
        let id = started.unwrap().id;
        let until = Instant::now() + Duration::from_secs(60);
        assert!(poll_until(until, || {
            let out = agents.output(PLUGIN, id.clone(), 0).unwrap();
            String::from_utf8_lossy(&out.data).contains("ready")
        }));
        let tree = agents.diff(PLUGIN, id.clone(), 0).unwrap().tree;
        let done = agents.accept(PLUGIN, id.clone(), tree, "agent: work".into());
        done.unwrap();
        id
    }

    fn pending(&self) -> bool {
        home::project_pending(&self.db()).unwrap().is_some()
    }

    /// What the project's page is told of its move.
    fn state(&self) -> Value {
        let input = br#"{"project":"p1"}"#;
        let call = "project_policy.move_state";
        let reply = self
            .dispatch
            .call("project-ui", Phase::Render, call, input, None);
        serde_json::from_slice::<Value>(&reply).unwrap()["output"].clone()
    }

    /// Starts a copy that nothing waits for, and waits until it ended.
    fn copy_unwatched(&self) -> Value {
        let plan = self.plan();
        let value = json!(["p1", plan["source"], plan["target"], "copy"]).to_string();
        assert_eq!(self.dispatch.start_move(&value, Duration::ZERO), Ok(true));
        let over = || !self.pending() && self.state() != "projects_move_copying";
        assert!(poll_until(Instant::now() + Duration::from_secs(60), || {
            over() && self.told() == 1
        }));
        self.state()
    }

    /// How often open pages were told that projects changed.
    fn told(&self) -> i64 {
        logged(&self.db(), "plugin.projects.ProjectsChanged")
    }

    fn places(&self) -> Vec<String> {
        add::places(&self.db()).unwrap()
    }

    /// The host as it starts again after ending part way.
    fn restart(&self) {
        let again = over(&self.state, grants(), &Arc::new(Serving::new()))
            .with_agents(self.case.restarted());
        again.settle_project_move();
    }
}

/// Every file below a folder with its bytes, links left as their target.
fn files(root: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut found = Vec::new();
    let mut folders = vec![root.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            let meta = fs::symlink_metadata(&path).unwrap();
            let relative = path.strip_prefix(root).unwrap().to_path_buf();
            if meta.is_dir() {
                folders.push(path);
            } else if meta.is_symlink() {
                let to = fs::read_link(&path).unwrap();
                found.push((relative, to.to_str().unwrap().into()));
            } else {
                found.push((relative, fs::read(&path).unwrap()));
            }
        }
    }
    found.sort();
    found
}

/// Writes files below a folder that is made for them.
fn copy_of(files: &[(PathBuf, Vec<u8>)], to: &Path) {
    for (path, bytes) in files {
        let at = to.join(path);
        fs::create_dir_all(at.parent().unwrap()).unwrap();
        fs::write(at, bytes).unwrap();
    }
}

#[test]
fn a_move_stopped_after_any_step_finishes_at_the_next_start() {
    for mode in [MoveMode::Move, MoveMode::Copy] {
        for done in 0..=Step::ALL.len() {
            let rig = rig();
            let target = rig.home.join("project");
            let before = files(&rig.kept);
            let mut db = rig.db();
            let pending = record(&mut db, "p1", rig.kept.clone(), target.clone(), mode).unwrap();
            super::land(&db, &rig.home, &pending).unwrap();
            assert!(landed(&db, &pending).unwrap());
            let serving = Arc::new(Serving::new());
            for step in &Step::ALL[..done] {
                super::step(*step, &mut db, &rig.agents, &serving, &pending).unwrap();
            }
            drop(db);
            for _ in 0..2 {
                rig.restart();
                let at = format!("{mode:?} after {done} steps");
                assert_eq!(rig.folder(), Ok(target.clone()), "{at}");
                assert_eq!(files(&target), before, "{at}");
                assert!(rig.places().is_empty() && !rig.pending(), "{at}");
                assert_eq!(rig.hidden(), json!([target.join("secret")]), "{at}");
                assert_eq!(rig.kept.exists(), mode == MoveMode::Copy, "{at}");
            }
        }
    }
}

#[test]
fn a_move_stopped_before_the_folder_landed_keeps_the_project_where_it_is() {
    for mode in [MoveMode::Move, MoveMode::Copy] {
        let rig = rig();
        let target = rig.home.join("project");
        let before = files(&rig.kept);
        record(&mut rig.db(), "p1", rig.kept.clone(), target.clone(), mode).unwrap();
        assert_eq!(
            rig.folder(),
            Err(sdk::Refusal::Rejected {
                code: "projects_moving".into()
            })
        );
        rig.restart();
        assert_eq!(rig.folder(), Ok(rig.kept.clone()));
        assert_eq!(files(&rig.kept), before);
        assert!(!target.exists() && !rig.pending());
        assert_eq!(rig.places(), ["project"]);
    }
}

#[test]
fn a_move_keeps_every_file_and_a_copy_leaves_the_original_as_it_was() {
    for way in ["move", "copy"] {
        let rig = rig();
        let before = files(&rig.kept);
        let target = rig.home.join("project");
        let plan = rig.plan();
        assert_eq!(plan["source"], rig.kept.to_str().unwrap(), "{plan}");
        assert_eq!(plan["target"], target.to_str().unwrap());
        assert_eq!(plan["can_move"], true);
        assert_eq!(plan["can_copy"], true);
        assert!(rig.outside().contains("true"), "{}", rig.outside());
        assert_eq!(rig.move_it(way), json!({ "done": true }));
        assert_eq!(rig.folder(), Ok(target.clone()));
        assert_eq!(files(&target), before);
        if way == "copy" {
            assert_eq!(files(&rig.kept), before);
        } else {
            assert!(!rig.kept.exists());
        }
        assert!(rig.outside().contains("false"), "{}", rig.outside());
        assert_eq!(rig.plan()["refused"], "projects_move_inside");
    }
}

#[test]
fn a_move_is_refused_with_nothing_changed() {
    let rig = rig();
    let before = files(&rig.kept);
    let target = rig.home.join("project");

    fs::create_dir(&target).unwrap();
    fs::write(target.join("theirs"), "theirs").unwrap();
    let shown = json!(["p1", rig.kept, target, "move"]).to_string();
    assert_eq!(rig.plan()["refused"], "projects_move_exists");
    assert_eq!(
        rig.pick(Picking::MoveProject, &shown)["refused"],
        "projects_move_exists"
    );
    assert_eq!(
        files(&target),
        [(PathBuf::from("theirs"), b"theirs".to_vec())]
    );
    fs::remove_file(target.join("theirs")).unwrap();
    fs::remove_dir(&target).unwrap();

    let other = json!(["p1", "/elsewhere", target, "move"]).to_string();
    assert_eq!(
        rig.pick(Picking::MoveProject, &other)["refused"],
        "projects_move_changed"
    );
    assert_eq!(rig.plan()["can_move"], true);

    assert_eq!(files(&rig.kept), before);
    assert_eq!(rig.folder(), Ok(rig.kept.clone()));
    assert!(!rig.pending());
}

/// While a shell of a project is open neither a move nor the Trash takes its folder, and the shell
/// works on in it.
#[test]
fn a_project_with_an_open_shell_is_neither_moved_nor_put_in_the_trash() {
    let rig = rig();
    let asked = |action: Value| -> Value {
        serde_json::from_slice(&rig.dispatch.terminal(action)).unwrap()
    };
    let trash = || rig.pick(Picking::PlanTrash, "p1")["refused"].clone();
    let free = trash();
    assert_ne!(free, "projects_trash_terminals");
    let shown = json!(["p1", rig.kept, rig.home.join("project"), "move"]).to_string();
    let id = open_shell(&rig);
    let moved = rig.pick(Picking::MoveProject, &shown);
    for refused in [&moved, &rig.plan()] {
        assert_eq!(refused["refused"], "projects_move_terminals");
    }
    if free != "projects_trash_unsupported" {
        let value = json!(["p1", rig.kept]).to_string();
        let put = rig.pick(Picking::Trash, &value);
        assert_eq!(put["refused"], "projects_trash_terminals");
        assert_eq!(trash(), "projects_trash_terminals");
    }
    let keys: String = "echo on > after\r"
        .bytes()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let typed = asked(json!({ "do": "input", "id": id, "data_hex": keys }));
    assert_eq!(typed["done"], true, "{typed}");
    let after = rig.kept.join("after");
    let works = poll_until(Instant::now() + Duration::from_secs(60), || after.is_file());
    assert!(works, "the shell does not work on");
    asked(json!({ "do": "close", "id": id }));
    assert_eq!(trash(), free);
    assert_eq!(rig.plan()["can_move"], true);
    assert_eq!(rig.folder(), Ok(rig.kept.clone()));
}

/// Opens a shell of the rig's project and waits until it is open. Output: its id.
fn open_shell(rig: &Rig) -> String {
    let asked = |action: Value| -> Value {
        serde_json::from_slice(&rig.dispatch.terminal(action)).unwrap()
    };
    let mut opened = asked(json!({ "do": "shell", "project": "p1", "rows": 24, "cols": 80 }));
    while let Some(id) = opened["opening"].as_str() {
        opened = asked(json!({ "do": "opening", "id": id }));
    }
    let id = opened["terminal"].as_str();
    id.unwrap_or_else(|| panic!("{opened}")).to_owned()
}

/// A shell that ended by itself and was never closed holds back neither the move of its project nor
/// the Trash.
#[test]
fn a_shell_that_ended_holds_back_neither_a_move_nor_the_trash() {
    let rig = rig();
    let asked = |action: Value| -> Value {
        serde_json::from_slice(&rig.dispatch.terminal(action)).unwrap()
    };
    let trash = || rig.pick(Picking::PlanTrash, "p1");
    let free = trash();
    let id = open_shell(&rig);
    let keys = json!({ "do": "input", "id": id, "data_hex": "657869740d" });
    assert_eq!(asked(keys)["done"], true);
    let gone = || asked(json!({ "do": "shells" }))["shells"] == json!([]);
    assert!(poll_until(Instant::now() + Duration::from_secs(60), gone));
    assert_eq!(trash(), free);
    assert_eq!(rig.plan()["can_move"], true, "{}", rig.plan());
    assert_eq!(rig.move_it("move")["done"], true);
    assert_eq!(rig.folder(), Ok(rig.home.join("project")));
    if free["refused"] != "projects_trash_unsupported" {
        assert_eq!(trash(), json!({ "path": rig.home.join("project") }));
    }
}

/// From the look for open shells until the Trash has the folder nothing starts in any project, and
/// what is open can still be looked at. Each start that waits meanwhile, asked for while the folder
/// was there, finds it gone once its turn comes.
#[test]
fn no_shell_opens_while_the_trash_takes_a_project() {
    let (project, rows, cols) = ("p1", 24, 80);
    let starts = [
        json!({ "do": "shell", "project": project, "rows": rows, "cols": cols }),
        json!({ "do": "project", "project": project, "rows": rows, "cols": cols }),
        json!({ "do": "session", "project": project, "harness": "codex", "rows": rows, "cols": cols }),
    ];
    let starts = starts.map(Some).into_iter().chain([None]);
    for start in starts {
        let rig = rig();
        if rig.pick(Picking::PlanTrash, "p1")["refused"] == "projects_trash_unsupported" {
            return;
        }
        let folder = rig.kept.clone();
        let projects = folder.parent().unwrap();
        let mut db = rig.db();
        let tx = db.transaction().unwrap();
        home::set_home(&tx, projects).unwrap();
        tx.commit().unwrap();
        let away = projects.join("away");
        let (tell, waits) = std::sync::mpsc::channel();
        rig.agents
            .when_a_start_waits(move || tell.send(()).unwrap());
        let begin = || match &start {
            Some(asked) => {
                let action = serde_json::from_value(asked.clone()).unwrap();
                rig.agents.terminal(action).map(drop)
            }
            None => {
                let (harness, task) = ("codex".into(), "fix it".into());
                rig.agents
                    .start(PLUGIN, project.into(), harness, task)
                    .map(drop)
            }
        };
        let value = json!([project, folder]).to_string();
        let asked = std::thread::scope(|scope| {
            let mut asked = None;
            let done = rig.dispatch.trash_by(&value, |at, _| {
                assert!(rig.agents.working().is_none(), "a shell could start");
                asked = Some(scope.spawn(begin));
                let waited = waits.recv_timeout(Duration::from_secs(60));
                assert!(waited.is_ok(), "{start:?} never waited");
                let listed = rig.agents.terminal(Action::Shells {});
                assert_eq!(listed, Ok(Answer::Shells(Vec::new())));
                Some(fs::rename(at, &away).is_ok())
            });
            assert_eq!(done, Ok(()));
            asked.expect("the command ran").join().expect("answered")
        });
        let missing = sdk::Refusal::Failed {
            code: "agents_project_missing".into(),
        };
        assert_eq!(asked, Err(missing), "{start:?}");
        assert!(!folder.exists() && away.is_dir());
        let working = rig.agents.working().expect("nothing holds the agents");
        assert!(working.iter().all(|(_, count)| *count == 0), "{working:?}");
    }
}

/// A Trash command that outlasts its answer leaves the agents free, and nothing starts in its project,
/// which neither moves nor goes to the Trash again, until the command ended.
#[test]
fn a_trash_command_that_goes_on_holds_only_its_own_project_back() {
    let rig = rig();
    if rig.pick(Picking::PlanTrash, "p1")["refused"] == "projects_trash_unsupported" {
        return;
    }
    let mut db = rig.db();
    let tx = db.transaction().unwrap();
    home::set_home(&tx, rig.kept.parent().unwrap()).unwrap();
    tx.commit().unwrap();
    let shell = Action::Shell {
        project: "p1".into(),
        rows: 24,
        cols: 80,
    };
    let (end, ends) = std::sync::mpsc::channel::<()>();
    let value = json!(["p1", rig.kept]).to_string();
    let put = rig.dispatch.trash_by(&value, |_, taken| {
        within(Duration::from_millis(50), taken, move || {
            ends.recv_timeout(Duration::from_secs(60)).is_err()
        })
    });
    assert_eq!(put, Err("projects_trash_unfinished"));
    assert!(rig.agents.working().is_some(), "the agents are free");
    let refused = format!("{:?}", rig.agents.terminal(shell));
    assert!(refused.contains("agents_project_trashing"), "{refused}");
    let agent = || {
        rig.agents
            .start(PLUGIN, "p1".into(), "claude-code".into(), "work".into())
    };
    let refused = format!("{:?}", agent().unwrap_err());
    assert!(refused.contains("agents_project_trashing"), "{refused}");
    let again = rig.pick(Picking::PlanTrash, "p1");
    assert_eq!(again["refused"], "projects_trash_unfinished");
    assert_eq!(
        rig.agents.at_work("p1"),
        Some(crate::agents::project_move::AtWork::Trash)
    );
    drop(end);
    let free = || rig.agents.at_work("p1").is_none();
    assert!(poll_until(Instant::now() + Duration::from_secs(60), free));
    open_shell(&rig);
    agent().expect("started");
}

#[test]
fn a_project_with_an_agent_at_work_is_not_moved() {
    let rig = rig();
    let agent = rig
        .agents
        .start(PLUGIN, "p1".into(), "claude-code".into(), "work".into())
        .unwrap();
    assert_eq!(rig.plan()["refused"], "projects_move_agents");
    let shown = json!(["p1", rig.kept, rig.home.join("project"), "move"]).to_string();
    assert_eq!(
        rig.pick(Picking::MoveProject, &shown)["refused"],
        "projects_move_agents"
    );
    assert!(
        rig.kept
            .join(".crazyagent/worktrees")
            .join(&agent.id)
            .is_dir()
    );
    assert!(rig.kept.is_dir() && !rig.home.join("project").exists());
}

#[test]
fn a_move_that_cannot_change_an_agent_copys_git_link_ends_and_says_which_copy() {
    for way in ["move", "copy", "restart"] {
        let rig = rig();
        let id = rig.accepted();
        let target = rig.home.join("project");
        let note = |root: &Path| root.join(".git/worktrees").join(&id);
        let mode = |at: &Path, bits| {
            fs::set_permissions(note(at), fs::Permissions::from_mode(bits)).unwrap();
        };
        mode(&rig.kept, 0o555);
        match way {
            "move" => assert_eq!(rig.move_it("move"), json!({ "done": true })),
            "copy" => drop(rig.copy_unwatched()),
            _ => {
                rig.land();
                rig.restart();
            }
        }
        for root in [&rig.kept, &target].into_iter().filter(|at| at.exists()) {
            mode(root, 0o755);
        }
        assert_eq!(rig.state(), "projects_move_unlinked", "{way}");
        assert_eq!(rig.folder(), Ok(target), "{way}");
        assert!(!rig.pending(), "{way}");
        let rows = rig.agents.activity(PLUGIN, "p1".into(), 0).unwrap().items;
        let place = format!(".crazyagent/worktrees/{id} in the project's folder");
        let told: Vec<_> = rows
            .iter()
            .filter(|row| row.text.contains(&place))
            .collect();
        assert_eq!(told.len(), 1, "{way}");
        assert!(!told[0].text.contains(rig.home.to_str().unwrap()), "{way}");
    }
}

#[test]
fn what_a_move_could_not_relink_is_said_for_as_long_as_that_it_is_done() {
    let rig = rig();
    let ended = |at_ms| landing::MoveEnd {
        project: "p1".into(),
        code: Some("projects_move_unlinked".into()),
        at_ms,
    };
    landing::keep_end(&rig.db(), &ended(crate::daemon::dispatch::now_ms())).unwrap();
    assert_eq!(rig.state(), "projects_move_unlinked");
    landing::keep_end(&rig.db(), &ended(1)).unwrap();
    assert_eq!(rig.state(), Value::Null);
}

#[test]
fn another_disk_is_told_apart_so_only_a_copy_is_offered() {
    let temp = tempfile::tempdir().unwrap();
    assert!(super::same_disk(temp.path(), temp.path()));
    assert!(!super::same_disk(temp.path(), Path::new("/dev")));
    assert!(!super::same_disk(temp.path(), &temp.path().join("absent")));
}

#[test]
fn a_linked_checkout_is_not_copied() {
    let rig = rig();
    fs::rename(rig.kept.join(".git"), rig.kept.join("kept-git")).unwrap();
    fs::write(
        rig.kept.join(".git"),
        "gitdir: /elsewhere/.git/worktrees/x\n",
    )
    .unwrap();
    let before = files(&rig.kept);
    let plan = rig.plan();
    assert_eq!(
        (&plan["can_copy"], &plan["linked"]),
        (&json!(false), &json!(true))
    );
    assert_eq!(rig.move_it("copy")["refused"], "home_copy_linked_checkout");
    assert_eq!(files(&rig.kept), before);
    assert_eq!(rig.folder(), Ok(rig.kept.clone()));
    assert!(!rig.home.join("project").exists() && !rig.pending());
}

#[test]
fn a_checkout_whose_git_entry_is_a_link_offers_no_copy() {
    let rig = rig();
    let outside = rig.home.with_file_name("outside");
    let git = rig.kept.join(".git");
    fs::rename(&git, &outside).unwrap();
    let file = rig.home.with_file_name("file");
    fs::write(&file, "gitdir: /elsewhere/.git/worktrees/x\n").unwrap();
    for (to, linked) in [(&outside, false), (&file, true)] {
        std::os::unix::fs::symlink(to, &git).unwrap();
        let before = files(&rig.kept);
        let plan = rig.plan();
        assert_eq!(
            (&plan["can_copy"], &plan["linked"]),
            (&json!(false), &json!(linked)),
            "{to:?}"
        );
        assert_eq!(rig.move_it("copy")["refused"], "home_copy_linked_checkout");
        assert_eq!(files(&rig.kept), before);
        assert_eq!(rig.folder(), Ok(rig.kept.clone()));
        assert!(!rig.home.join("project").exists() && !rig.pending());
        fs::remove_file(&git).unwrap();
    }
    fs::write(&git, vec![b'x'; 65 * 1024]).unwrap();
    assert_eq!(rig.plan()["can_copy"], false);
}

/// Puts a move on record as the builds before folder marks did: with no folder on record.
fn record_unmarked(rig: &Rig, target: &Path) {
    let mut db = rig.db();
    let (origin, to) = (rig.kept.clone(), target.to_path_buf());
    record(&mut db, "p1", origin, to, MoveMode::Move).unwrap();
    db.execute("DELETE FROM fs_home_project_move_marks", [])
        .unwrap();
}

#[test]
fn a_move_with_no_folder_on_record_that_was_renamed_is_finished() {
    let rig = rig();
    let target = rig.home.join("project");
    let before = files(&rig.kept);
    record_unmarked(&rig, &target);
    fs::rename(&rig.kept, &target).unwrap();
    rig.restart();
    assert_eq!(rig.folder(), Ok(target.clone()));
    assert_eq!(files(&target), before);
    assert!(rig.places().is_empty() && !rig.pending());
}

#[test]
fn a_folder_that_may_not_be_the_project_ends_a_move_with_none_on_record() {
    for doubt in ["made after the move was recorded", "origin still there"] {
        let rig = rig();
        let target = rig.home.join("project");
        record_unmarked(&rig, &target);
        if doubt == "origin still there" {
            fs::create_dir(&target).unwrap();
        } else {
            rig.db()
                .execute("UPDATE fs_home_project_moves SET exchange = 1", [])
                .unwrap();
            fs::rename(&rig.kept, rig.home.with_file_name("gone")).unwrap();
            fs::create_dir(&target).unwrap();
        }
        rig.restart();
        assert!(!rig.pending(), "{doubt}");
        assert_ne!(rig.folder(), Ok(target.clone()), "{doubt}");
        assert_eq!(files(&target), Vec::new(), "{doubt}");
    }
}

#[test]
fn a_folder_the_host_did_not_put_there_is_never_taken_for_the_project() {
    let rig = rig();
    let target = rig.home.join("project");
    let before = files(&rig.kept);
    record(
        &mut rig.db(),
        "p1",
        rig.kept.clone(),
        target.clone(),
        MoveMode::Copy,
    )
    .unwrap();
    fs::create_dir(&target).unwrap();
    fs::write(target.join("theirs"), "theirs").unwrap();
    rig.restart();
    assert_eq!(rig.folder(), Ok(rig.kept.clone()));
    assert_eq!(files(&rig.kept), before);
    let theirs = [(PathBuf::from("theirs"), b"theirs".to_vec())];
    assert_eq!(files(&target), theirs);
    assert!(!rig.pending());
}

#[test]
fn a_moved_folder_is_found_when_its_old_place_is_made_again() {
    let rig = rig();
    let target = rig.home.join("project");
    let before = files(&rig.kept);
    let mut db = rig.db();
    let kept = rig.kept.clone();
    let pending = record(&mut db, "p1", kept.clone(), target.clone(), MoveMode::Move).unwrap();
    super::land(&db, &rig.home, &pending).unwrap();
    drop(db);
    fs::create_dir(&kept).unwrap();
    rig.restart();
    assert_eq!(rig.folder(), Ok(target.clone()));
    assert_eq!(files(&target), before);
    assert!(kept.is_dir() && !rig.pending());
}

#[test]
fn a_move_that_landed_but_is_not_finished_says_so_and_finishes_on_the_next_try() {
    let rig = rig();
    let target = rig.home.join("project");
    let broken = |bytes: &[u8]| put(&mut rig.db(), "host_policy", "p1", bytes.to_vec());
    broken(b"not a policy");
    assert_eq!(rig.move_it("move")["refused"], "projects_move_unfinished");
    assert_eq!(rig.state(), "projects_move_unfinished");
    assert!(target.is_dir() && !rig.kept.exists());
    assert_eq!(rig.plan()["refused"], "projects_move_unfinished");
    let policy = json!({
        "policy": null, "read_paths": [], "hidden_paths": [rig.kept.join("secret")], "version": 3,
    });
    broken(policy.to_string().as_bytes());
    assert_eq!(rig.plan()["refused"], "projects_move_inside");
    assert_eq!(rig.folder(), Ok(target.clone()));
    assert_eq!(rig.hidden(), json!([target.join("secret")]));
    assert!(!rig.pending());
    assert_eq!(rig.state(), "projects_move_finished");
}

#[test]
fn a_copy_nobody_waits_for_says_how_it_ended() {
    let rig = rig();
    let target = rig.home.join("project");
    let before = files(&rig.kept);
    assert_eq!(rig.state(), Value::Null);
    assert_eq!(rig.copy_unwatched(), "projects_move_finished");
    assert_eq!(rig.folder(), Ok(target.clone()));
    assert_eq!(files(&target), before);
}

#[test]
fn a_copy_left_unfinished_while_nobody_waited_is_not_called_so_once_it_is_done() {
    let rig = rig();
    let policy = |bytes: &[u8]| put(&mut rig.db(), "host_policy", "p1", bytes.to_vec());
    let plan = rig.plan();
    let value = json!(["p1", plan["source"], plan["target"], "copy"]).to_string();
    policy(b"not a policy");
    assert_eq!(rig.dispatch.start_move(&value, Duration::ZERO), Ok(true));
    let until = Instant::now() + Duration::from_secs(60);
    assert!(poll_until(until, || rig.told() == 1));
    assert_eq!(rig.state(), "projects_move_unfinished");
    let good = json!({ "policy": null, "read_paths": [], "hidden_paths": [], "version": 3 });
    policy(good.to_string().as_bytes());
    assert_eq!(rig.plan()["refused"], "projects_move_inside");
    assert_eq!(rig.state(), "projects_move_finished");
}

#[test]
fn a_copy_that_fails_while_nobody_waits_says_why_and_may_be_tried_again() {
    let rig = rig();
    let locked = rig.kept.join("notes.txt");
    let mode = |bits| fs::set_permissions(&locked, fs::Permissions::from_mode(bits)).unwrap();
    mode(0o000);
    assert_eq!(rig.copy_unwatched(), "home_permission_denied");
    mode(0o644);
    assert_eq!(rig.folder(), Ok(rig.kept.clone()));
    assert_eq!(fs::read_dir(&rig.home).unwrap().count(), 0);
    assert_eq!(rig.move_it("copy"), json!({ "done": true }));
    assert_eq!(rig.state(), Value::Null);
}

#[test]
fn a_stopped_copy_leaves_nothing_of_its_own_and_everything_else() {
    let rig = rig();
    let target = rig.home.join("project");
    let mut db = rig.db();
    let kept = rig.kept.clone();
    let pending = record(&mut db, "p1", kept, target.clone(), MoveMode::Copy).unwrap();
    let own = rig.half_copied(&db, &pending);
    drop(db);
    let lookalike = own.with_file_name(format!(
        ".crazyagent-adding-p{:016x}-fedcba9876543210",
        pending.exchange
    ));
    let other = rig.home.join(".crazyagent-adding-0123456789abcdef");
    for name in [&lookalike, &other] {
        fs::create_dir(name).unwrap();
        fs::write(name.join("theirs"), "x").unwrap();
    }
    rig.restart();
    assert!(!own.exists());
    assert!(other.join("theirs").is_file());
    assert!(lookalike.join("theirs").is_file(), "not made by this copy");
    assert_eq!(rig.state(), "projects_move_stopped");
    assert_eq!(rig.folder(), Ok(rig.kept.clone()));
}

#[test]
fn a_project_stays_while_the_projects_folder_is_being_moved() {
    let rig = rig();
    let mut db = rig.db();
    let tx = db.transaction().unwrap();
    let pending = home::PendingHome {
        request: "pick-1".into(),
        exchange: 1,
        origin: rig.home.clone(),
        target: rig.state.join("next"),
        folders: Vec::new(),
    };
    home::record_pending(&tx, &pending).unwrap();
    tx.commit().unwrap();
    assert_eq!(rig.plan()["refused"], "projects_move_home_moving");
    assert!(rig.kept.is_dir() && !rig.pending());
}

#[test]
fn a_project_that_holds_the_projects_folder_is_neither_moved_nor_copied() {
    let rig = rig();
    let inside = rig.kept.join("Projects");
    fs::create_dir(&inside).unwrap();
    let mut db = rig.db();
    let tx = db.transaction().unwrap();
    home::set_home(&tx, &inside).unwrap();
    tx.commit().unwrap();
    assert_eq!(rig.plan()["refused"], "projects_move_holds_home");
}

#[test]
fn only_worktrees_outside_the_project_are_counted_however_they_are_linked() {
    let temp = tempfile::tempdir().unwrap();
    let origin = temp.path().canonicalize().unwrap().join("project");
    let inside = origin.join("kept/.git");
    for (name, link) in [
        ("a", inside.to_str().unwrap()),
        ("b", "../../../kept/.git"),
        ("c", "../../../../beside/.git"),
        ("d", "/elsewhere/.git"),
    ] {
        let note = origin.join(".git/worktrees").join(name);
        fs::create_dir_all(&note).unwrap();
        fs::write(note.join("gitdir"), format!("{link}\n")).unwrap();
    }
    assert_eq!(super::outside_worktrees(&origin), 2);
}

/// A link file that a program swaps for a named pipe at any moment never makes the count of a
/// project's worktrees or the look at its git link wait.
#[test]
fn a_git_link_swapped_for_a_pipe_never_stops_the_look_at_it() {
    use crate::plain_file::pipes::{pipe, soon};
    const LOOKS: usize = 20_000;
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let note = base.join("project/.git/worktrees/one");
    fs::create_dir_all(&note).unwrap();
    fs::write(base.join("link"), "/elsewhere/.git\n").unwrap();
    pipe(&base.join("pipe"));
    let over = Arc::new(AtomicBool::new(false));
    let swapper = {
        let (over, base) = (Arc::clone(&over), base.clone());
        std::thread::spawn(move || {
            while !over.load(Ordering::SeqCst) {
                for from in ["link", "pipe"] {
                    fs::hard_link(base.join(from), base.join("next")).unwrap();
                    fs::rename(base.join("next"), note.join("gitdir")).unwrap();
                }
            }
        })
    };
    let origin = base.join("project");
    let seen = soon(move || {
        (0..LOOKS)
            .filter(|_| super::outside_worktrees(&origin) == 1)
            .count()
    });
    over.store(true, Ordering::SeqCst);
    swapper.join().unwrap();
    assert!(seen > 0, "the look never met the link");
}

#[test]
fn a_submodule_is_told_from_a_worktree() {
    for (link, linked, submodule) in [
        ("/elsewhere/.git/worktrees/x", true, false),
        ("../.git/modules/x", false, true),
    ] {
        let rig = rig();
        fs::rename(rig.kept.join(".git"), rig.kept.join("kept-git")).unwrap();
        fs::write(rig.kept.join(".git"), format!("gitdir: {link}\n")).unwrap();
        let plan = rig.plan();
        assert_eq!(plan["can_copy"], false, "{link}");
        assert_eq!(
            (&plan["linked"], &plan["submodule"]),
            (&json!(linked), &json!(submodule)),
            "{link}"
        );
    }
}

#[test]
fn a_landed_move_on_a_disk_that_is_away_is_kept_until_it_is_back() {
    let rig = rig();
    let before = files(&rig.kept);
    let target = rig.land();
    let away = rig.home.with_file_name("away");
    fs::rename(&rig.home, &away).unwrap();
    rig.restart();
    assert!(rig.pending());
    assert_eq!(rig.state(), "projects_move_disk_away");
    let look = rig.dispatch.project_mover();
    look().unwrap();
    assert!(rig.pending());
    assert_eq!(rig.told(), 0);
    fs::rename(&away, &rig.home).unwrap();
    look().unwrap();
    assert_eq!(rig.told(), 1);
    assert_eq!(rig.folder(), Ok(target.clone()));
    assert_eq!(files(&target), before);
    assert_eq!(rig.hidden(), json!([target.join("secret")]));
    assert!(!rig.pending());
    assert_eq!(rig.state(), "projects_move_finished");
}

#[test]
fn a_move_whose_folder_is_nowhere_is_kept_and_does_not_hold_up_another_project() {
    let rig = rig();
    let target = rig.land();
    let elsewhere = rig.home.with_file_name("elsewhere");
    fs::rename(&target, &elsewhere).unwrap();
    rig.second();
    assert_eq!(rig.move_second(), json!({ "done": true }));
    assert!(rig.pending());
    assert_eq!(rig.state(), "projects_move_lost");
    assert_eq!(rig.plan()["refused"], "projects_move_lost");
    fs::rename(&elsewhere, &target).unwrap();
    rig.restart();
    assert_eq!(rig.folder(), Ok(target));
    assert!(!rig.pending());
}

#[test]
fn a_move_that_cannot_be_finished_does_not_hold_up_another_project() {
    let rig = rig();
    put(&mut rig.db(), "host_policy", "p1", b"not a policy".to_vec());
    assert_eq!(rig.move_it("move")["refused"], "projects_move_unfinished");
    let other = rig.second();
    assert_eq!(rig.move_second(), json!({ "done": true }));
    assert!(!other.exists() && rig.home.join("other").join("a.txt").is_file());
    assert_eq!(rig.state(), "projects_move_unfinished");
}

#[test]
fn a_copy_on_record_that_nothing_is_running_is_not_said_to_be_copying() {
    let rig = rig();
    let target = rig.home.join("project");
    let kept = rig.kept.clone();
    record(&mut rig.db(), "p1", kept, target, MoveMode::Copy).unwrap();
    assert_eq!(rig.state(), "projects_move_interrupted");
}

#[test]
fn a_finished_copy_on_a_disk_that_is_away_is_the_project_once_the_disk_is_back() {
    let rig = rig();
    let before = files(&rig.kept);
    let (pending, target) = rig.copying();
    super::land(&rig.db(), &rig.home, &pending).unwrap();
    let away = rig.unplug();
    rig.restart();
    assert_eq!(rig.state(), "projects_copy_disk_away");
    assert_eq!(rig.plan()["refused"], "projects_copy_disk_away");
    fs::rename(&away, &rig.home).unwrap();
    rig.dispatch.project_mover()().unwrap();
    assert_eq!(rig.folder(), Ok(target.clone()));
    assert_eq!(files(&target), before);
    assert_eq!(files(&rig.kept), before);
    assert_eq!(rig.state(), "projects_move_finished");
}

#[test]
fn a_half_copy_on_a_disk_that_is_away_is_cleaned_up_once_the_disk_is_back() {
    let rig = rig();
    let (pending, _) = rig.copying();
    let half = rig.half_copied(&rig.db(), &pending);
    let away = rig.unplug();
    rig.restart();
    assert!(rig.pending());
    fs::rename(&away, &rig.home).unwrap();
    assert!(half.is_dir());
    rig.dispatch.project_mover()().unwrap();
    assert_eq!(fs::read_dir(&rig.home).unwrap().count(), 0);
    assert_eq!(rig.folder(), Ok(rig.kept.clone()));
    assert_eq!(rig.state(), "projects_move_stopped");
}

#[test]
fn an_empty_folder_where_the_disk_was_is_not_taken_for_the_projects_folder() {
    let rig = rig();
    let (pending, target) = rig.copying();
    super::land(&rig.db(), &rig.home, &pending).unwrap();
    let away = rig.unplug();
    fs::create_dir(&rig.home).unwrap();
    rig.restart();
    assert_eq!(rig.state(), "projects_copy_disk_away");
    fs::remove_dir(&rig.home).unwrap();
    fs::rename(&away, &rig.home).unwrap();
    rig.restart();
    assert_eq!(rig.folder(), Ok(target));
}

#[test]
fn the_folder_the_owner_picks_is_the_project_of_a_lost_move_and_nothing_else_changes() {
    for place in ["target", "origin", "elsewhere"] {
        let rig = rig();
        let target = rig.home.join("project");
        let elsewhere = rig.home.with_file_name("restored");
        let picked = match place {
            "target" => &target,
            "origin" => &rig.kept,
            _ => &elsewhere,
        };
        let before = rig.restored_at(picked);
        rig.restart();
        assert_eq!(rig.state(), "projects_move_lost", "{place}");
        let shown = rig.found(picked);
        let others: Vec<&PathBuf> = [&rig.kept, &target]
            .into_iter()
            .filter(|path| *path != picked)
            .collect();
        let told: Vec<Value> = others
            .iter()
            .map(|path| json!({ "path": path, "there": false }))
            .collect();
        assert_eq!(shown["others"], json!(told), "{place}");
        assert!(rig.pending(), "nothing changes before the owner said yes");
        assert_eq!(rig.choose(picked), json!({ "done": true }), "{place}");
        assert_eq!(rig.folder().as_ref(), Ok(picked), "{place}");
        assert_eq!(files(picked), before, "{place}");
        assert_eq!(rig.hidden(), json!([picked.join("secret")]), "{place}");
        assert!(!rig.pending() && rig.state() != "projects_move_lost");
        assert_eq!(rig.told(), 1, "{place}");
        rig.restart();
        assert_eq!(rig.folder().as_ref(), Ok(picked), "{place}");

        let plan = rig.plan();
        if place == "target" {
            assert_eq!(plan["refused"], "projects_move_inside");
        } else {
            assert_eq!(plan["can_move"], true, "{place}: {plan}");
            assert_eq!(plan["can_copy"], true, "{place}: {plan}");
        }
        let other = rig.home.with_file_name("newhome");
        fs::create_dir(&other).unwrap();
        let home = rig.pick(Picking::MoveHome, other.to_str().unwrap());
        assert!(home["pick"].is_string(), "{place}: {home}");
        rig.pick(Picking::DropMove, "");
        if place != "target" {
            assert_eq!(rig.move_it("move"), json!({ "done": true }), "{place}");
            assert_eq!(rig.folder().as_ref(), Ok(&target), "{place}");
        }
        let trash = rig.pick(Picking::PlanTrash, "p1");
        assert_eq!(trash["path"], json!(target), "{place}: {trash}");
    }
}

#[test]
fn the_other_folder_is_shown_and_left_as_it_is() {
    let rig = rig();
    let target = rig.home.join("project");
    let before = rig.restored_at(&target);
    copy_of(&before, &rig.kept);
    fs::write(rig.kept.join("mine"), "x").unwrap();
    let other = files(&rig.kept);
    let shown = rig.found(&target);
    assert_eq!(
        shown["others"],
        json!([{ "path": rig.kept, "there": true }])
    );
    assert_eq!(rig.choose(&target), json!({ "done": true }));
    assert_eq!(files(&rig.kept), other);
    assert_eq!(files(&target), before);
    assert_eq!(rig.folder(), Ok(target));
}

#[test]
fn a_project_whose_copy_is_on_a_disk_that_never_comes_back_stays_where_the_owner_says() {
    let rig = rig();
    let (pending, target) = rig.copying();
    super::land(&rig.db(), &rig.home, &pending).unwrap();
    rig.unplug();
    rig.restart();
    assert_eq!(rig.state(), "projects_copy_disk_away");
    let before = files(&rig.kept);
    let shown = rig.found(&rig.kept);
    assert_eq!(shown["others"], json!([{ "path": target, "there": false }]));
    assert_eq!(rig.choose(&rig.kept), json!({ "done": true }));
    assert_eq!(rig.folder(), Ok(rig.kept.clone()));
    assert_eq!(files(&rig.kept), before);
    assert_eq!(rig.state(), Value::Null);
}

#[test]
fn a_folder_that_may_not_be_the_project_is_refused_and_the_move_stays_on_record() {
    let rig = rig();
    let second = rig.second();
    let target = rig.home.join("project");
    let base = rig.home.parent().unwrap().to_path_buf();
    rig.restored_at(&target);
    let renamed = rig.home.join("renamed");
    let link = base.join("link");
    let file = base.join("file");
    fs::create_dir(&renamed).unwrap();
    std::os::unix::fs::symlink(&target, &link).unwrap();
    fs::write(&file, "x").unwrap();
    let refused = [
        (renamed.as_path(), "projects_folder_renamed"),
        (rig.home.as_path(), "home_source_unsafe"),
        (rig.state.as_path(), "home_source_unsafe"),
        (Path::new("/usr"), "home_source_unsafe"),
        (link.as_path(), "home_source_not_folder"),
        (file.as_path(), "home_source_not_folder"),
        (second.as_path(), "home_source_added"),
        (Path::new("project"), "home_source_invalid"),
        (&base.join("nothing"), "home_source_missing"),
    ];
    for (picked, code) in refused {
        assert_eq!(rig.found(picked)["refused"], code, "{picked:?}");
    }
    let mut shown = rig.found(&target);
    shown["folder"] = json!(second);
    let forged = rig.pick(Picking::UseProjectFolder, &shown.to_string());
    assert_eq!(forged["refused"], "home_source_added");
    let shown = rig.found(&target).to_string();
    fs::create_dir(&rig.kept).unwrap();
    let late = rig.pick(Picking::UseProjectFolder, &shown);
    assert_eq!(late["refused"], "projects_move_changed");
    fs::remove_dir(&rig.kept).unwrap();
    fs::rename(&target, base.join("aside")).unwrap();
    fs::create_dir(&target).unwrap();
    let swapped = rig.pick(Picking::UseProjectFolder, &shown);
    assert_eq!(swapped["refused"], "projects_move_changed");
    assert!(rig.pending());
    assert_eq!(rig.state(), "projects_move_lost");
}

#[test]
fn a_project_whose_folder_is_known_takes_no_other_from_the_owner() {
    let rig = rig();
    let elsewhere = rig.home.with_file_name("restored");
    fs::create_dir(&elsewhere).unwrap();
    assert_eq!(rig.found(&elsewhere)["refused"], "projects_move_settled");
    let target = rig.land();
    let away = rig.home.with_file_name("gone");
    fs::rename(&target, &away).unwrap();
    let shown = rig.found(&elsewhere).to_string();
    fs::rename(&away, &target).unwrap();
    let late = rig.pick(Picking::UseProjectFolder, &shown);
    assert_eq!(late["refused"], "projects_move_settled");
    assert_eq!(rig.folder(), Ok(target));
}

#[test]
fn a_choice_the_host_did_not_finish_is_finished_at_its_next_start() {
    let rig = rig();
    let elsewhere = rig.home.with_file_name("restored");
    let before = rig.restored_at(&elsewhere);
    let mut db = rig.db();
    let pending = home::project_pending(&db).unwrap().unwrap();
    super::found::switch(&mut db, &pending, "project", &elsewhere, &rig.home).unwrap();
    drop(db);
    assert!(rig.pending());
    rig.restart();
    assert!(!rig.pending());
    assert_eq!(rig.folder(), Ok(elsewhere.clone()));
    assert_eq!(files(&elsewhere), before);
    assert_eq!(rig.hidden(), json!([elsewhere.join("secret")]));
}
