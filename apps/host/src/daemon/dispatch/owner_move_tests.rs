use super::{Step, landed, record};
use crate::agents::AgentCaps;
use crate::agents::tests::{Case, PLUGIN};
use crate::daemon::dispatch::tests::over;
use crate::daemon::dispatch::{Dispatch, Phase, Picking};
use crate::sdk_storage::{HostLog, StorageCaps};
use crate::serving::{self, Serving};
use kernel_storage::fs_home::add;
use kernel_storage::fs_home::home::{self, MoveMode};
use rusqlite::{Connection, TransactionBehavior};
use sdk::generated::agents::Provide;
use sdk::generated::storage;
use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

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

    fn pending(&self) -> bool {
        home::project_pending(&self.db()).unwrap().is_some()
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

#[test]
fn a_move_stopped_after_any_step_finishes_at_the_next_start() {
    for mode in [MoveMode::Move, MoveMode::Copy] {
        for done in 0..=Step::ALL.len() {
            let rig = rig();
            let target = rig.home.join("project");
            let before = files(&rig.kept);
            let mut db = rig.db();
            let pending = record(&mut db, "p1", rig.kept.clone(), target.clone(), mode).unwrap();
            super::land(&rig.home, &pending).unwrap();
            assert!(landed(&pending));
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

    let opened = rig.dispatch.terminal(json!({
        "do": "shell", "project": "p1", "rows": 24, "cols": 80,
    }));
    let opened: Value = serde_json::from_slice(&opened).unwrap();
    assert!(opened["terminal"].is_string(), "{opened}");
    assert_eq!(rig.plan()["refused"], "projects_move_terminals");
    rig.dispatch
        .terminal(json!({ "do": "close", "id": opened["terminal"] }));
    assert_eq!(rig.plan()["can_move"], true);

    assert_eq!(files(&rig.kept), before);
    assert_eq!(rig.folder(), Ok(rig.kept.clone()));
    assert!(!rig.pending());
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
