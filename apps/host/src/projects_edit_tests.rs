use bus_gateway::AllOn;
use kernel_storage::fs_home::home::{self, MoveMode, PendingHome, ProjectPending};
use kernel_storage::fs_home::pick::Picks;
use kernel_storage::fs_home::ticket::Tickets;
use rusqlite::Connection;
use sdk::Refusal;
use sdk::generated::projects::{self, HomePick, ProjectPlatform, SetupFields};
use sdk_host::Providers;
use std::fs as disk;
use std::path::PathBuf;

use crate::projects_ns_tests::TestStorage;
use crate::projects_served_tests::{BARE, READER, Recorded, served_call};
use crate::sdk_fs::FsCaps;

/// A projects home on disk holding the folders `alpha` and `Beta App`, the kernel state that
/// saves it, a writable namespace and the tables a move reads.
struct Case {
    _temp: tempfile::TempDir,
    root: PathBuf,
    home: PathBuf,
    state: Connection,
    store: TestStorage,
    tickets: Tickets,
    picks: Picks,
    state_root: PathBuf,
}

impl Case {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = disk::canonicalize(temp.path()).unwrap();
        let home_dir = root.join("home");
        let state_root = root.join("state");
        disk::create_dir_all(home_dir.join("alpha")).unwrap();
        disk::create_dir_all(home_dir.join("Beta App")).unwrap();
        disk::create_dir(&state_root).unwrap();
        let state = Connection::open(state_root.join("state.sqlite")).unwrap();
        home::initialize(&state).unwrap();
        let store = TestStorage::new();
        store.writable.set(true);
        Self {
            _temp: temp,
            root,
            home: home_dir,
            state,
            store,
            tickets: Tickets::new(),
            picks: Picks::new(),
            state_root,
        }
    }

    fn with_home() -> Self {
        let mut case = Self::new();
        let tx = case.state.transaction().unwrap();
        home::set_home(&tx, &case.home).unwrap();
        tx.commit().unwrap();
        case
    }

    fn call<T>(&self, caller: &'static str, call: impl FnOnce(&dyn sdk::Host) -> T) -> T {
        let fs = FsCaps::new(&self.state, None, &self.tickets)
            .with_home_move(&self.picks, &self.state_root);
        let providers = Providers {
            storage: &self.store,
            fs: &fs,
            ..Providers::NONE
        };
        served_call(&providers, &AllOn, &Recorded::default(), caller, call)
    }

    fn adopt(&self, folder: &str) -> Result<projects::ProjectView, Refusal> {
        self.call(READER, |host| projects::adopt(host, folder.to_owned()))
    }

    fn listed(&self) -> Vec<String> {
        self.call(READER, |host| projects::list(host, None, 32))
            .unwrap()
            .items
            .into_iter()
            .map(|item| item.name)
            .collect()
    }
}

fn rejected(code: &str) -> Refusal {
    Refusal::Rejected {
        code: code.to_owned(),
    }
}

fn fields() -> SetupFields {
    SetupFields {
        about: "A site\nwith two lines".to_owned(),
        tech_stack: vec!["Rust".to_owned()],
        platforms: vec![ProjectPlatform::Website, ProjectPlatform::Other],
        research: vec!["competitors".to_owned()],
        pool: Some("pool-1".to_owned()),
    }
}

#[test]
fn home_says_whether_the_projects_folder_is_set_and_found_lists_it() {
    let unset = Case::new();
    let status = unset.call(READER, |host| projects::home(host)).unwrap();
    assert!(!status.set && !status.readable);

    let case = Case::with_home();
    let status = case.call(READER, |host| projects::home(host)).unwrap();
    assert!(status.set && status.readable);
    let found = case
        .call(READER, |host| projects::found(host, None, 1))
        .unwrap();
    assert_eq!(found.folders, ["Beta App"]);
    assert!(found.more);
    let rest = case
        .call(READER, |host| {
            projects::found(host, Some("Beta App".to_owned()), 64)
        })
        .unwrap();
    assert_eq!(rest.folders, ["alpha"]);
    assert!(!rest.more);
}

#[test]
fn adopt_adds_a_listed_folder_once() {
    let case = Case::with_home();
    let first = case.adopt("Beta App").unwrap();
    assert_eq!(first.name, "Beta App");
    assert!(first.id.starts_with("beta-app-"));
    assert_eq!(case.adopt("Beta App").unwrap(), first);
    assert_eq!(case.listed(), ["Beta App"]);
}

#[test]
fn adopt_refuses_a_path_and_a_folder_the_home_does_not_list() {
    let case = Case::with_home();
    for path in ["../work", "/etc", "a/b", ".hidden", ""] {
        assert_eq!(case.adopt(path), Err(rejected("fs_scope")), "{path:?}");
    }
    assert_eq!(
        case.adopt("gamma"),
        Err(rejected("projects_folder_unknown"))
    );
    assert_eq!(case.store.put_calls.get(), 0);
}

#[test]
fn a_setup_round_trips_and_is_bounded() {
    let case = Case::with_home();
    let id = case.adopt("alpha").unwrap().id;
    let read = |case: &Case| {
        let id = id.clone();
        case.call(READER, |host| projects::setup(host, id))
    };
    assert_eq!(read(&case).unwrap().about, "");
    let save = |case: &Case, project: &str, setup: SetupFields| {
        let project = project.to_owned();
        case.call(READER, |host| projects::save_setup(host, project, setup))
    };
    save(&case, &id, fields()).unwrap();
    assert_eq!(read(&case).unwrap(), fields());
    assert_eq!(
        save(&case, "nobody", fields()),
        Err(rejected("projects_unknown"))
    );
    let mut long = fields();
    long.about = "bell\u{7}".to_owned();
    assert_eq!(
        save(&case, &id, long),
        Err(rejected("project_about_invalid"))
    );
    let mut twice = fields();
    twice.platforms = vec![ProjectPlatform::Cli, ProjectPlatform::Cli];
    assert_eq!(
        save(&case, &id, twice),
        Err(rejected("platforms_duplicate"))
    );
    assert_eq!(read(&case).unwrap(), fields());
}

#[test]
fn remove_forgets_the_project_and_keeps_its_folder() {
    let case = Case::with_home();
    let id = case.adopt("alpha").unwrap().id;
    let remove = |case: &Case| {
        let id = id.clone();
        case.call(READER, |host| projects::remove(host, id))
    };
    case.call(READER, |host| {
        projects::save_setup(host, id.clone(), fields())
    })
    .unwrap();
    assert_eq!(remove(&case), Ok(true));
    assert_eq!(remove(&case), Ok(false));
    assert!(case.listed().is_empty());
    assert!(case.home.join("alpha").is_dir());
    case.adopt("alpha").unwrap();
    let again = case.call(READER, |host| projects::setup(host, id.clone()));
    assert_eq!(again.unwrap().about, "");
}

#[test]
fn move_project_runs_only_the_move_the_kernel_holds() {
    let mut case = Case::with_home();
    let origin = case.root.join("work").join("app");
    disk::create_dir_all(&origin).unwrap();
    let target = case.home.join("app");
    let ask = |case: &Case| {
        case.call(READER, |host| {
            projects::move_project(host, "app".to_owned(), "app".to_owned())
        })
    };
    assert_eq!(ask(&case), Err(rejected("fs_scope")));
    let tx = case.state.transaction().unwrap();
    home::record_project_pending(
        &tx,
        &ProjectPending {
            request: "r1".to_owned(),
            exchange: 7,
            project: "app".to_owned(),
            origin: origin.clone(),
            target: target.clone(),
            mode: MoveMode::Move,
        },
    )
    .unwrap();
    tx.commit().unwrap();
    let _ticket = case.tickets.hold("app", &target);
    assert_eq!(ask(&case).unwrap().name, "app");
    assert!(target.is_dir() && !origin.exists());
}

#[test]
fn move_home_moves_only_to_the_picked_folder() {
    let mut case = Case::with_home();
    let next = case.root.join("next");
    disk::create_dir(&next).unwrap();
    let tx = case.state.transaction().unwrap();
    home::record_pending(
        &tx,
        &PendingHome {
            request: "r1".to_owned(),
            exchange: 9,
            origin: case.home.clone(),
            target: next.clone(),
            folders: vec!["alpha".to_owned()],
        },
    )
    .unwrap();
    tx.commit().unwrap();
    let ask = |case: &Case, id: u64| {
        case.call(READER, |host| {
            projects::move_home(host, HomePick::from_kernel(id))
        })
    };
    assert_eq!(ask(&case, 4_242), Err(rejected("fs_pick_refused")));
    let pick = case.picks.mint_home_target(&case.state, 9).unwrap();
    assert_eq!(ask(&case, pick.id()).unwrap().folders, 1);
    assert!(next.join("alpha").is_dir());
}

#[test]
fn a_plugin_holding_nothing_is_refused_every_write_and_touches_no_storage() {
    let case = Case::with_home();
    let refused = |capability: &'static str, needs: &'static str| {
        Err::<(), _>(Refusal::NotGranted { capability, needs })
    };
    assert_eq!(
        case.call(BARE, |host| projects::adopt(host, "alpha".to_owned())
            .map(drop)),
        refused("projects.adopt", "projects.write")
    );
    assert_eq!(
        case.call(BARE, |host| projects::remove(host, "a".to_owned())
            .map(drop)),
        refused("projects.remove", "projects.remove")
    );
    assert_eq!(
        case.call(BARE, |host| {
            projects::move_project(host, "a".to_owned(), "a".to_owned()).map(drop)
        }),
        refused("projects.move_project", "projects.move")
    );
    assert_eq!(
        case.store.put_calls.get() + case.store.remove_calls.get(),
        0
    );
}
