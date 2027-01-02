use super::Picking;
use crate::agents::AgentCaps;
use crate::agents::terminal::{Action, Answer};
use crate::agents::tests::{Case, PLUGIN};
use crate::daemon::dispatch::tests::over;
use crate::daemon::dispatch::{Dispatch, Phase};
use crate::poll_support::poll_until;
use crate::serving::Serving;
use bus_gateway::Confirms;
use bus_gateway::Grants;
use kernel_plugin_host::generated::permissions::PERMISSIONS;
use kernel_storage::fs_home::home;
use sdk::Tier;
use sdk::generated::agents::Provide;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

fn read(reply: Vec<u8>) -> Value {
    serde_json::from_slice(&reply).unwrap()
}

fn grants() -> &'static Grants {
    Box::leak(Box::new(
        Grants::new_serving(
            &[
                ("projects", Tier::T1, &["fs.move"]),
                ("viewer", Tier::T3, &["projects.move"]),
            ],
            &[("projects", "projects")],
            &PERMISSIONS,
        )
        .unwrap(),
    ))
}

struct Rig {
    _base: tempfile::TempDir,
    base: PathBuf,
    state: PathBuf,
    dispatch: Dispatch,
    agents: Arc<AgentCaps>,
    case: Case,
}

fn rig() -> Rig {
    let base = tempfile::tempdir().unwrap();
    let real = base.path().canonicalize().unwrap();
    let state = real.join("state");
    for folder in ["state", "home", "next"] {
        std::fs::create_dir(real.join(folder)).unwrap();
    }
    let case = Case::new();
    let agents = Arc::new(case.restarted());
    let dispatch =
        over(&state, grants(), &Arc::new(Serving::new())).with_agents(Arc::clone(&agents));
    Rig {
        _base: base,
        base: real,
        state,
        dispatch,
        agents,
        case,
    }
}

impl Rig {
    fn pick(&self, picking: Picking, value: &str) -> Value {
        read(self.dispatch.pick(picking, value))
    }

    fn folder(&self, name: &str) -> String {
        self.base.join(name).to_str().unwrap().to_owned()
    }

    fn saved(&self) -> Option<PathBuf> {
        let db = crate::store::reader(&self.state).unwrap();
        home::home(&db).unwrap()
    }
}

#[test]
fn the_projects_folder_is_set_once_and_never_to_the_hosts_data_or_a_root() {
    let rig = rig();
    for path in [rig.folder("state"), "/".to_owned(), "relative".to_owned()] {
        assert!(
            rig.pick(Picking::SetHome, &path)["refused"].is_string(),
            "{path}"
        );
    }
    assert_eq!(rig.saved(), None);
    assert_eq!(
        rig.pick(Picking::SetHome, &rig.folder("home")),
        json!({"done": true})
    );
    assert_eq!(
        rig.pick(Picking::SetHome, &rig.folder("next")),
        json!({"refused": "projects_home_set"})
    );
    assert_eq!(rig.saved(), Some(rig.base.join("home")));
}

#[test]
fn a_new_folder_is_one_name_inside_the_projects_folder() {
    let rig = rig();
    rig.pick(Picking::SetHome, &rig.folder("home"));
    for name in ["", "..", ".hidden", "a/b", "a\\b", "c:"] {
        assert_eq!(
            rig.pick(Picking::NewFolder, name),
            json!({"refused": "home_folder_name"}),
            "{name}"
        );
    }
    assert_eq!(rig.pick(Picking::NewFolder, "app"), json!({"done": true}));
    assert!(rig.base.join("home/app").is_dir());
    assert_eq!(
        rig.pick(Picking::NewFolder, "app"),
        json!({"refused": "home_folder_exists"})
    );
}

#[test]
fn a_folder_this_call_made_starts_with_one_empty_commit_and_an_older_one_gets_none() {
    let rig = rig();
    rig.pick(Picking::SetHome, &rig.folder("home"));
    assert_eq!(rig.pick(Picking::NewFolder, "fresh"), json!({"done": true}));
    let fresh = rig.base.join("home/fresh");
    let head = fresh.join(".git");
    let branch = std::fs::read_to_string(head.join("HEAD")).unwrap();
    let branch = branch.trim_end().strip_prefix("ref: ").unwrap();
    assert!(head.join(branch).is_file(), "{branch} has a commit");
    let listed = std::process::Command::new("/usr/bin/git")
        .args(["log", "--format=%H", "--name-only"])
        .current_dir(&fresh)
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8(listed.stdout).unwrap().lines().count(),
        1,
        "one commit holding no file"
    );
    let old = rig.base.join("home/old");
    std::fs::create_dir(&old).unwrap();
    std::fs::write(old.join("notes.txt"), "mine").unwrap();
    assert_eq!(
        rig.pick(Picking::NewFolder, "old"),
        json!({"refused": "home_folder_exists"})
    );
    assert!(!old.join(".git").exists());
}

#[test]
fn the_demo_folder_is_made_once_with_its_five_files_and_never_in_an_owners_folder() {
    let rig = rig();
    assert_eq!(
        rig.pick(Picking::NewDemoFolder, ""),
        json!({"refused": "projects_home_unset"})
    );
    assert_eq!(
        rig.pick(Picking::SetHome, &rig.folder("home")),
        json!({"done": true})
    );
    assert_eq!(rig.pick(Picking::NewDemoFolder, ""), json!({"done": true}));
    let demo = rig.base.join("home").join("CrazyAgent demo");
    let files = [
        "README.md",
        "app.js",
        "index.html",
        "style.css",
        "test/app.test.js",
    ];
    for file in files {
        assert!(demo.join(file).is_file(), "{file}");
    }
    std::fs::write(demo.join("app.js"), "mine").unwrap();
    assert_eq!(rig.pick(Picking::NewDemoFolder, ""), json!({"done": true}));
    assert_eq!(
        std::fs::read_to_string(demo.join("app.js")).unwrap(),
        "mine"
    );
    std::fs::rename(&demo, rig.base.join("home/mine")).unwrap();
    std::fs::create_dir(&demo).unwrap();
    std::fs::write(demo.join("app.js"), "mine").unwrap();
    assert_eq!(
        rig.pick(Picking::NewDemoFolder, ""),
        json!({"refused": "home_folder_exists"})
    );
    assert_eq!(
        std::fs::read_to_string(demo.join("app.js")).unwrap(),
        "mine"
    );
}

#[test]
fn a_new_folder_below_a_repository_gets_none_of_its_own() {
    let rig = rig();
    rig.pick(Picking::SetHome, &rig.folder("home"));
    std::fs::create_dir(rig.base.join(".git")).unwrap();
    assert_eq!(rig.pick(Picking::NewFolder, "inner"), json!({"done": true}));
    let inner = rig.base.join("home/inner");
    assert!(inner.is_dir() && !inner.join(".git").exists());
}

#[test]
fn a_planned_move_runs_only_confirmed_and_only_to_its_pick() {
    let rig = rig();
    rig.pick(Picking::SetHome, &rig.folder("home"));
    rig.pick(Picking::NewFolder, "app");
    let planned = rig.pick(Picking::MoveHome, &rig.folder("next"));
    let id = planned["pick"]
        .as_str()
        .expect("a move is planned")
        .to_owned();
    let input = json!({"target": id}).to_string();
    let bare = rig.dispatch.call(
        "viewer",
        Phase::Act,
        "projects.move_home",
        input.as_bytes(),
        None,
    );
    assert_eq!(read(bare)["refusal"]["code"], "capability_needs_owner");
    assert!(rig.base.join("home/app").is_dir());
    let mut confirms = Confirms::new();
    confirms
        .mint(
            b"token",
            b"session",
            "projects.move_home",
            input.as_bytes(),
            0,
        )
        .unwrap();
    let confirmed = confirms
        .spend(
            b"token",
            b"session",
            "projects.move_home",
            input.as_bytes(),
            1,
        )
        .unwrap();
    let moved = rig.dispatch.call(
        "viewer",
        Phase::Act,
        "projects.move_home",
        input.as_bytes(),
        Some(confirmed),
    );
    assert_eq!(read(moved)["output"]["folders"], 1);
    assert!(rig.base.join("next/app").is_dir());
    assert_eq!(rig.saved(), Some(rig.base.join("next")));
}

/// A token the owner confirmed the planned move with.
fn confirmed(input: &str) -> bus_gateway::Confirmed {
    let mut confirms = Confirms::new();
    let call = input.as_bytes();
    confirms
        .mint(b"token", b"session", "projects.move_home", call, 0)
        .unwrap();
    confirms
        .spend(b"token", b"session", "projects.move_home", call, 1)
        .unwrap()
}

#[test]
fn a_move_is_not_planned_while_an_agents_work_is_neither_accepted_nor_discarded() {
    let rig = rig();
    rig.pick(Picking::SetHome, &rig.folder("home"));
    rig.case.start().expect("started");
    let dispatch =
        over(&rig.state, grants(), &Arc::new(Serving::new())).with_agents(rig.case.restarted());
    let planned = read(dispatch.pick(Picking::MoveHome, &rig.folder("next")));
    assert_eq!(planned, json!({"refused": "home_move_agents_open"}));
}

/// Plans and asks for a move of the projects folder while a shell is open, which refuses it, and
/// again after `end`, given the agents and the shell's id, which lets it go.
fn moves_only_after(end: impl Fn(&AgentCaps, &str)) {
    let rig = rig();
    rig.pick(Picking::SetHome, &rig.folder("home"));
    rig.pick(Picking::NewFolder, "app");
    let planned = rig.pick(Picking::MoveHome, &rig.folder("next"));
    let input = json!({"target": planned["pick"]}).to_string();
    let shell = Action::Shell {
        project: "p1".into(),
        rows: 24,
        cols: 80,
    };
    let opened = rig.agents.terminal(shell);
    let Ok(Answer::Opened(id)) = opened else {
        panic!("{opened:?}");
    };
    let again = rig.pick(Picking::MoveHome, &rig.folder("next"));
    assert_eq!(again, json!({"refused": "home_move_terminals_open"}));
    let moved = || {
        read(rig.dispatch.call(
            "viewer",
            Phase::Act,
            "projects.move_home",
            input.as_bytes(),
            Some(confirmed(&input)),
        ))
    };
    assert_eq!(moved()["refusal"]["code"], "home_move_terminals_open");
    assert!(rig.base.join("home/app").is_dir());
    end(&rig.agents, &id);
    assert_eq!(moved()["output"]["folders"], 1);
    assert!(rig.base.join("next/app").is_dir());
}

#[test]
fn the_projects_folder_does_not_move_while_a_shell_is_open() {
    moves_only_after(|agents, id| {
        let closed = agents.terminal(Action::Close { id: id.to_owned() });
        assert_eq!(closed, Ok(Answer::Done));
    });
}

/// A shell that ended by itself and was never closed does not hold the projects folder back.
#[test]
fn the_projects_folder_moves_once_its_shell_ended_by_itself() {
    moves_only_after(|agents, id| {
        let typed = agents.terminal(Action::Input {
            id: id.to_owned(),
            data_hex: "657869740d".into(),
        });
        assert_eq!(typed, Ok(Answer::Done));
        let gone = || agents.terminal(Action::Shells {}) == Ok(Answer::Shells(Vec::new()));
        assert!(poll_until(Instant::now() + Duration::from_secs(60), gone));
    });
}

#[test]
fn a_planned_move_does_not_run_once_an_agent_has_work_of_its_own() {
    let rig = rig();
    rig.pick(Picking::SetHome, &rig.folder("home"));
    rig.pick(Picking::NewFolder, "app");
    let planned = rig.pick(Picking::MoveHome, &rig.folder("next"));
    let input = json!({"target": planned["pick"]}).to_string();
    let call = |input: &str| {
        read(rig.dispatch.call(
            "viewer",
            Phase::Act,
            "projects.move_home",
            input.as_bytes(),
            Some(confirmed(input)),
        ))
    };
    let agent = rig
        .agents
        .start(PLUGIN, "p1".into(), "claude-code".into(), "work".into())
        .expect("started");
    assert_eq!(call(&input)["refusal"]["code"], "home_move_agents_open",);
    assert!(rig.base.join("home/app").is_dir());
    assert_eq!(rig.saved(), Some(rig.base.join("home")));
    let discarded = (0..2).any(|_| {
        let shown = rig.agents.diff(PLUGIN, agent.id.clone(), 0);
        let tree = shown.expect("a diff").tree;
        rig.agents.discard(PLUGIN, agent.id.clone(), tree).is_ok()
    });
    assert!(
        discarded,
        "the first refusal stops the agent, so the second diff holds"
    );
    assert_eq!(call(&input)["output"]["folders"], 1);
    assert!(rig.base.join("next/app").is_dir());
}

#[test]
fn a_dropped_move_leaves_nothing_pending() {
    let rig = rig();
    rig.pick(Picking::SetHome, &rig.folder("home"));
    assert!(rig.pick(Picking::MoveHome, &rig.folder("next"))["pick"].is_string());
    assert_eq!(rig.pick(Picking::DropMove, ""), json!({"done": true}));
    let db = crate::store::reader(&rig.state).unwrap();
    assert!(home::pending(&db).unwrap().is_none());
    assert_eq!(
        rig.pick(Picking::MoveHome, &rig.folder("home")),
        json!({"refused": "home_move_same"})
    );
}

#[test]
fn a_move_stopped_part_way_is_undone_before_the_next_one_is_planned() {
    let rig = rig();
    let home = PathBuf::from(rig.folder("home"));
    for project in ["alpha", "beta"] {
        std::fs::create_dir(home.join(project)).unwrap();
        std::fs::write(home.join(project).join("file"), project).unwrap();
    }
    rig.pick(Picking::SetHome, &rig.folder("home"));
    assert!(rig.pick(Picking::MoveHome, &rig.folder("next"))["pick"].is_string());
    let next = PathBuf::from(rig.folder("next"));
    std::fs::rename(home.join("alpha"), next.join("alpha")).unwrap();
    assert!(rig.pick(Picking::MoveHome, &rig.folder("next"))["pick"].is_string());
    assert_eq!(
        std::fs::read_to_string(home.join("alpha").join("file")).unwrap(),
        "alpha"
    );
    assert_eq!(rig.saved().as_ref(), Some(&home));
}

#[cfg(target_os = "macos")]
#[test]
fn a_move_that_split_the_folders_survives_the_drop_the_frame_sends() {
    let rig = rig();
    let home = PathBuf::from(rig.folder("home"));
    for project in ["alpha", "beta"] {
        std::fs::create_dir(home.join(project)).unwrap();
        std::fs::write(home.join(project).join("file"), project).unwrap();
    }
    rig.pick(Picking::SetHome, &rig.folder("home"));
    let planned = rig.pick(Picking::MoveHome, &rig.folder("next"));
    let input = json!({"target": planned["pick"].as_str().unwrap()}).to_string();
    let next = PathBuf::from(rig.folder("next"));
    std::fs::create_dir(next.join("beta")).unwrap();
    let acl = |change: &str| {
        let done = std::process::Command::new("/bin/chmod")
            .args([change, "everyone deny add_subdirectory"])
            .arg(&home)
            .status()
            .unwrap();
        assert!(done.success());
    };
    acl("+a");
    let mut confirms = Confirms::new();
    confirms
        .mint(
            b"token",
            b"session",
            "projects.move_home",
            input.as_bytes(),
            0,
        )
        .unwrap();
    let confirmed = confirms
        .spend(
            b"token",
            b"session",
            "projects.move_home",
            input.as_bytes(),
            1,
        )
        .unwrap();
    let moved = rig.dispatch.call(
        "viewer",
        Phase::Act,
        "projects.move_home",
        input.as_bytes(),
        Some(confirmed),
    );
    acl("-a");
    assert_eq!(read(moved)["refusal"]["code"], "home_move_partial");
    assert_eq!(rig.pick(Picking::DropMove, ""), json!({"done": true}));
    let db = crate::store::reader(&rig.state).unwrap();
    assert!(home::pending(&db).unwrap().is_some());
    assert!(next.join("alpha/file").is_file());
    assert!(home.join("beta/file").is_file());
}

#[test]
fn a_move_on_record_is_finished_or_undone_only_with_the_owners_confirmation() {
    for (finish, holds) in [(true, "next"), (false, "home")] {
        let rig = rig();
        let home = PathBuf::from(rig.folder("home"));
        for project in ["alpha", "beta"] {
            std::fs::create_dir(home.join(project)).unwrap();
            std::fs::write(home.join(project).join("file"), project).unwrap();
        }
        rig.pick(Picking::SetHome, &rig.folder("home"));
        assert!(rig.pick(Picking::MoveHome, &rig.folder("next"))["pick"].is_string());
        let next = PathBuf::from(rig.folder("next"));
        std::fs::rename(home.join("alpha"), next.join("alpha")).unwrap();
        let input = json!({"finish": finish}).to_string();
        let call = |confirmed| {
            read(rig.dispatch.call(
                "viewer",
                Phase::Act,
                "projects.end_move",
                input.as_bytes(),
                confirmed,
            ))
        };
        assert_eq!(call(None)["refusal"]["code"], "capability_needs_owner");
        assert!(next.join("alpha").is_dir() && home.join("beta").is_dir());
        let mut confirms = Confirms::new();
        confirms
            .mint(
                b"token",
                b"session",
                "projects.end_move",
                input.as_bytes(),
                0,
            )
            .unwrap();
        let confirmed = confirms
            .spend(
                b"token",
                b"session",
                "projects.end_move",
                input.as_bytes(),
                1,
            )
            .unwrap();
        let ended = call(Some(confirmed));
        assert!(ended.get("refusal").is_none(), "{ended}");
        for project in ["alpha", "beta"] {
            let file = rig.base.join(holds).join(project).join("file");
            assert_eq!(std::fs::read_to_string(file).unwrap(), project);
        }
        assert_eq!(rig.saved(), Some(rig.base.join(holds)));
    }
}

#[test]
fn a_picked_folder_is_copied_into_the_projects_folder_and_kept_where_it_was() {
    let rig = rig();
    assert_eq!(
        rig.pick(Picking::CopyIn, &rig.folder("elsewhere")),
        json!({"refused": "projects_home_unset"})
    );
    rig.pick(Picking::SetHome, &rig.folder("home"));
    let source = rig.base.join("Ledger");
    std::fs::create_dir(&source).unwrap();
    std::fs::write(source.join("notes"), "mine\n").unwrap();
    assert_eq!(
        rig.pick(Picking::CopyIn, &rig.folder("state")),
        json!({"refused": "home_source_unsafe"})
    );
    assert_eq!(
        rig.pick(Picking::CopyIn, source.to_str().unwrap()),
        json!({"done": true, "folder": "Ledger", "copying": false})
    );
    assert_eq!(
        std::fs::read(rig.base.join("home/Ledger/notes")).unwrap(),
        b"mine\n"
    );
    assert_eq!(std::fs::read(source.join("notes")).unwrap(), b"mine\n");
}

#[test]
fn a_picked_folder_is_kept_where_it_is_and_its_name_is_then_taken() {
    let rig = rig();
    rig.pick(Picking::SetHome, &rig.folder("home"));
    let source = rig.base.join("Ledger");
    std::fs::create_dir(&source).unwrap();
    let picked = source.to_str().unwrap().to_owned();
    assert_eq!(
        rig.pick(Picking::KeepPlace, &picked),
        json!({"done": true, "folder": "Ledger"})
    );
    assert!(!rig.base.join("home/Ledger").exists());
    for picking in [Picking::KeepPlace, Picking::CopyIn] {
        assert_eq!(
            rig.pick(picking, &picked),
            json!({"refused": "home_destination_exists"})
        );
    }
    assert_eq!(
        rig.pick(Picking::NewFolder, "Ledger"),
        json!({"refused": "home_folder_exists"})
    );
}

#[test]
fn a_note_left_out_by_its_name_is_named_before_the_hidden_files() {
    let rig = rig();
    let picked = rig.base.join("next");
    std::fs::write(picked.join("style.md"), "Use tabs.").unwrap();
    for at in 0..33 {
        let folder = picked.join(format!("a{at:02}"));
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join(".DS_Store"), "").unwrap();
    }
    std::fs::write(picked.join("key-decisions.md"), "Ship weekly.").unwrap();
    let value = json!(["notes", rig.folder("next")]).to_string();
    let kept = rig.pick(Picking::KeepFolder, &value);
    let named = kept["left_out"].as_array().expect("names");
    assert_eq!((named.len(), &kept["left_out_count"]), (32, &json!(34)));
    assert_eq!(named[0], "key-decisions.md");
    assert_eq!(named[1], "a00/.DS_Store");
}

#[test]
fn a_file_that_writes_about_keys_stays_with_a_skill_or_hooks_and_out_of_the_notes() {
    let rig = rig();
    let picked = rig.base.join("next");
    let about = ["api-keys.md", "key-rotation.md", "token.md"];
    for name in about.into_iter().chain(["style.md", "secrets.md"]) {
        std::fs::write(picked.join(name), "Ship weekly.").unwrap();
    }
    let left_out = |purpose: &str| {
        let value = json!([purpose, rig.folder("next")]).to_string();
        let kept = rig.pick(Picking::KeepFolder, &value);
        let mut named: Vec<String> = serde_json::from_value(kept["left_out"].clone()).unwrap();
        named.sort();
        named
    };
    assert_eq!(left_out("skill"), ["secrets.md"]);
    assert_eq!(left_out("hooks"), ["secrets.md"]);
    assert_eq!(
        left_out("notes"),
        ["api-keys.md", "key-rotation.md", "secrets.md", "token.md"]
    );
}

#[test]
fn a_picked_folder_is_kept_as_the_apps_own_copy_and_no_path_is_answered() {
    let rig = rig();
    let skill = |path: &str| json!(["skill", path]).to_string();
    for path in [rig.folder("state"), "/".to_owned(), rig.folder("")] {
        assert_eq!(
            rig.pick(Picking::KeepFolder, &skill(&path)),
            json!({"refused": "folders_unsafe"}),
            "{path}"
        );
    }
    for path in ["relative".to_owned(), rig.folder("nothing")] {
        assert_eq!(
            rig.pick(Picking::KeepFolder, &skill(&path)),
            json!({"refused": "folders_not_folder"}),
            "{path}"
        );
    }
    std::fs::write(rig.base.join("next/SKILL.md"), "body\n").unwrap();
    std::fs::write(rig.base.join("next/.env"), "private\n").unwrap();
    let kept = rig.pick(Picking::KeepFolder, &skill(&rig.folder("next")));
    let id = kept["folder"].as_str().expect("an id").to_owned();
    assert_eq!(
        kept,
        json!({"done": true, "folder": id, "left_out": [".env"], "left_out_count": 1})
    );
    let copy = rig.state.join("plugin-folders").join(&id);
    assert_eq!(std::fs::read(copy.join("SKILL.md")).unwrap(), b"body\n");
    let kept_for = [
        ("skill", Some("packs.write")),
        ("hooks", Some("packs.write")),
        ("notes", Some("memory.write")),
        ("folders", None),
    ];
    for (purpose, needs) in kept_for {
        let value = json!([purpose, "/picked"]).to_string();
        assert_eq!(Picking::KeepFolder.needs(&value), needs, "{purpose}");
    }
}
