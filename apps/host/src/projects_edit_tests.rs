use bus_gateway::AllOn;
use kernel_storage::fs_home::home::{self, MoveMode, PendingHome, ProjectPending};
use kernel_storage::fs_home::pick::Picks;
use kernel_storage::fs_home::ticket::Tickets;
use rusqlite::Connection;
use sdk::Refusal;
use sdk::generated::projects::{
    self, ApplyWhen, CommandProblem, HomePick, OverviewTabId, ProjectPlatform, RefreshSettings,
    RefreshWhen, SetupFields,
};
use sdk_host::Providers;
use std::fs as disk;
use std::path::PathBuf;

use crate::projects_ns_tests::TestStorage;
use crate::projects_served_tests::{
    BARE, PLUGIN, READER, Recorded, served_call, served_owner_call,
};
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

    fn owner_call<T>(&self, capability: &str, call: impl FnOnce(&dyn sdk::Host) -> T) -> T {
        let fs = FsCaps::new(&self.state, None, &self.tickets)
            .with_home_move(&self.picks, &self.state_root);
        let providers = Providers {
            storage: &self.store,
            fs: &fs,
            ..Providers::NONE
        };
        served_owner_call(
            &providers,
            &AllOn,
            &Recorded::default(),
            READER,
            capability,
            call,
        )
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
fn only_the_settings_page_is_told_where_the_projects_folder_is() {
    let case = Case::with_home();
    let told = case
        .call("settings-ui", |host| projects::home(host))
        .unwrap();
    assert_eq!(told.path.as_deref(), case.home.to_str());
    let other = case.call(READER, |host| projects::home(host)).unwrap();
    assert!(other.set && other.path.is_none());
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
fn adopt_counts_a_folder_that_holds_a_repository() {
    let case = Case::with_home();
    disk::create_dir(case.home.join("Beta App").join(".git")).unwrap();
    assert_eq!(case.adopt("Beta App").unwrap().repository_count, 1);
    assert_eq!(case.adopt("alpha").unwrap().repository_count, 0);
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
        case.owner_call("projects.remove", |host| projects::remove(host, id))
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
        case.owner_call("projects.move_project", |host| {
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
        case.owner_call("projects.move_home", |host| {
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

#[test]
fn an_overview_tab_saves_over_the_version_read_and_round_trips() {
    let case = Case::with_home();
    let id = case.adopt("alpha").unwrap().id;
    let tab = OverviewTabId::Features;
    let save = |text: &[u8], version: u64| {
        let (id, text) = (id.clone(), text.to_vec());
        case.call(READER, |host| {
            projects::overview_save(host, id, tab, text, version)
        })
    };
    assert_eq!(save(b"first", 0), Ok(1));
    assert_eq!(save(b"stale", 0), Err(rejected("overview_tab_changed")));
    assert_eq!(save(b"  \n", 1), Err(rejected("overview_tab_empty")));
    assert_eq!(save(&[0xff], 1), Err(rejected("overview_tab_invalid")));
    assert_eq!(
        save(&vec![b'x'; 24_577], 1),
        Err(rejected("overview_tab_too_large"))
    );
    let long = vec![b'y'; 24_576];
    assert_eq!(save(&long, 1), Ok(2));
    let read = case
        .call(READER, |host| projects::overview(host, id.clone()))
        .unwrap();
    assert_eq!(read.tabs.len(), 4);
    assert_eq!(read.tabs[1].text, long);
    assert_eq!(read.tabs[1].version, 2);
    assert!(read.tabs[1].edited);
    assert!(read.tabs[0].text.is_empty() && read.tabs[0].version == 0);
}

#[test]
fn a_proposal_is_accepted_only_as_read_and_can_be_rejected() {
    let case = Case::with_home();
    let id = case.adopt("alpha").unwrap().id;
    let tab = OverviewTabId::QuickInfo;
    let propose = |version: u64, text: &str| {
        let mut record = vec![1];
        record.extend_from_slice(&version.to_le_bytes());
        record.push(0);
        record.extend_from_slice(&u16::try_from(text.len()).unwrap().to_le_bytes());
        record.extend_from_slice(text.as_bytes());
        case.store.put_record(&format!("n/{id}/0"), &record);
    };
    let accept = |version: u64, proposal: u64| {
        let id = id.clone();
        case.call(READER, |host| {
            projects::overview_accept(host, id, tab, version, proposal)
        })
    };
    let reject = || {
        let id = id.clone();
        case.call(READER, |host| projects::overview_reject(host, id, tab))
    };
    assert_eq!(accept(0, 1), Err(rejected("overview_no_proposal")));
    propose(2, "proposed");
    assert_eq!(accept(0, 1), Err(rejected("overview_proposal_changed")));
    assert_eq!(accept(5, 2), Err(rejected("overview_tab_changed")));
    assert_eq!(accept(0, 2), Ok(1));
    let read = case
        .call(READER, |host| projects::overview(host, id.clone()))
        .unwrap();
    assert_eq!(read.tabs[0].text, b"proposed");
    assert!(!read.tabs[0].edited && read.tabs[0].proposal.is_none());
    propose(3, "other");
    assert_eq!(reject(), Ok(()));
    assert_eq!(reject(), Err(rejected("overview_no_proposal")));
}

#[test]
fn commands_are_read_from_the_saved_install_and_use_tab_with_its_version() {
    let case = Case::with_home();
    let id = case.adopt("alpha").unwrap().id;
    let listed = || {
        let id = id.clone();
        case.call(READER, |host| projects::commands(host, id))
            .unwrap()
    };
    assert_eq!((listed().version, listed().items.len()), (0, 0));
    let text = b"```sh\nmake\na && b\n```\n".to_vec();
    let saved = case.call(READER, |host| {
        projects::overview_save(host, id.clone(), OverviewTabId::InstallAndUse, text, 0)
    });
    let read = listed();
    assert_eq!(Ok(read.version), saved);
    let lines = read
        .items
        .iter()
        .map(|item| (item.text.as_str(), item.problem));
    assert_eq!(
        lines.collect::<Vec<_>>(),
        [("make", None), ("a && b", Some(CommandProblem::Chaining))]
    );
}

#[test]
fn an_agents_text_waits_as_a_proposal_unless_unedited_texts_update_themselves() {
    let case = Case::with_home();
    let id = case.adopt("alpha").unwrap().id;
    let tab = OverviewTabId::QuickInfo;
    let project = || id.clone();
    let propose = |text: &str| {
        let text = text.to_owned();
        case.call(PLUGIN, |host| {
            crazyagent_plugin_projects::roadmap_propose(host, &id, text)
        })
        .unwrap();
    };
    let roadmap = || {
        case.call(READER, |host| projects::roadmap(host, project()))
            .unwrap()
    };
    propose("plan");
    let first = roadmap().proposal_version;
    propose("plan");
    assert_eq!(
        roadmap().proposal_version,
        first,
        "the same text waits once"
    );
    case.call(READER, |host| projects::roadmap_reject(host, project()))
        .unwrap();
    propose("plan two");
    assert!(roadmap().proposal_version > first, "a number is used once");
    let accept = |proposal: u64| {
        case.call(READER, |host| {
            projects::roadmap_accept(host, project(), 0, proposal)
        })
    };
    assert_eq!(accept(first), Err(rejected("overview_proposal_changed")));
    assert_eq!(accept(roadmap().proposal_version), Ok(1));
    assert_eq!(roadmap().text, b"plan two");
    case.call(READER, |host| {
        let choices = RefreshSettings {
            overview: RefreshWhen::Off,
            apply: ApplyWhen::WhenUnedited,
            roadmap: RefreshWhen::Off,
        };
        projects::save_refresh(host, project(), choices)
    })
    .unwrap();
    propose("plan three");
    let read = roadmap();
    assert_eq!((read.text, read.version), (b"plan three".to_vec(), 2));
    assert!(read.proposal.is_none());
    case.call(READER, |host| {
        projects::overview_save(host, project(), tab, b"mine".to_vec(), 0)
    })
    .unwrap();
    case.call(PLUGIN, |host| {
        crazyagent_plugin_projects::overview_propose(host, &id, tab, "theirs".to_owned())
    })
    .unwrap();
    let read = case
        .call(READER, |host| projects::overview(host, project()))
        .unwrap();
    assert_eq!(read.tabs[0].text, b"mine");
    assert_eq!(read.tabs[0].proposal.as_deref(), Some(&b"theirs"[..]));
}

#[test]
fn a_report_asks_for_the_overview_and_goes_with_the_project() {
    let case = Case::with_home();
    let id = case.adopt("alpha").unwrap().id;
    let wanted = || {
        case.call(PLUGIN, |host| {
            crazyagent_plugin_projects::refreshes_wanted(host)
        })
        .unwrap()
    };
    let report = || {
        case.call(PLUGIN, |host| {
            crazyagent_plugin_projects::report(host, &id, "market_research")
        })
        .unwrap()
    };
    assert!(wanted().is_empty());
    case.call(PLUGIN, |host| {
        crazyagent_plugin_projects::report_save(host, &id, "market_research", "found".to_owned())
    })
    .unwrap();
    assert_eq!(wanted(), std::slice::from_ref(&id));
    assert_eq!(report().as_deref(), Some("found"));
    let bad = case.call(PLUGIN, |host| {
        crazyagent_plugin_projects::report_save(host, &id, "../x", "found".to_owned())
    });
    assert_eq!(bad, Err(rejected("projects_research_kind_invalid")));
    let dropped = || {
        case.call(PLUGIN, |host| {
            crazyagent_plugin_projects::research_wish_dropped(host, &id)
        })
        .unwrap();
        wanted()
    };
    assert!(dropped().is_empty());
    let refresh = || {
        case.call(PLUGIN, |host| {
            crazyagent_plugin_projects::overview_refresh(host, id.clone())
        })
    };
    refresh().unwrap();
    assert_eq!(
        dropped(),
        std::slice::from_ref(&id),
        "the owner's wish stays"
    );
    for (overview, asked) in [
        (RefreshWhen::RefreshOnly, Ok(())),
        (RefreshWhen::Off, Err(rejected("overview_off"))),
    ] {
        let choices = RefreshSettings {
            overview,
            apply: ApplyWhen::AlwaysAsk,
            roadmap: overview,
        };
        case.call(READER, |host| {
            projects::save_refresh(host, id.clone(), choices)
        })
        .unwrap();
        case.call(PLUGIN, |host| {
            crazyagent_plugin_projects::refresh_started(host, &id)?;
            crazyagent_plugin_projects::report_save(host, &id, "market_research", "x".to_owned())
        })
        .unwrap();
        assert!(wanted().is_empty(), "{overview:?} starts nothing by itself");
        assert_eq!(refresh(), asked, "{overview:?}");
    }
    case.call(PLUGIN, |host| {
        crazyagent_plugin_projects::report_save(host, &id, "market_research", "found".to_owned())
    })
    .unwrap();
    case.owner_call("projects.remove", |host| projects::remove(host, id.clone()))
        .unwrap();
    assert!(wanted().is_empty());
    assert_eq!(report(), None);
}

#[test]
fn refresh_settings_default_and_round_trip_and_go_with_the_project() {
    let case = Case::with_home();
    let id = case.adopt("alpha").unwrap().id;
    let read = || {
        case.call(READER, |host| projects::overview(host, id.clone()))
            .map(|overview| overview.refresh)
    };
    let default = RefreshSettings {
        overview: RefreshWhen::AfterLanding,
        apply: ApplyWhen::AlwaysAsk,
        roadmap: RefreshWhen::AfterLanding,
    };
    assert_eq!(read(), Ok(default));
    let chosen = RefreshSettings {
        overview: RefreshWhen::Off,
        apply: ApplyWhen::WhenUnedited,
        roadmap: RefreshWhen::RefreshOnly,
    };
    case.call(READER, |host| {
        projects::save_refresh(host, id.clone(), chosen)
    })
    .unwrap();
    assert_eq!(read(), Ok(chosen));
    case.owner_call("projects.remove", |host| projects::remove(host, id.clone()))
        .unwrap();
    assert_eq!(read(), Err(rejected("projects_unknown")));
    case.adopt("alpha").unwrap();
    assert_eq!(read(), Ok(default));
}

#[test]
fn an_overview_full_in_every_tab_and_proposal_reads_whole() {
    let case = Case::with_home();
    let id = case.adopt("alpha").unwrap().id;
    let text = vec![b'z'; 24_576];
    for (number, tab) in [
        OverviewTabId::QuickInfo,
        OverviewTabId::Features,
        OverviewTabId::Competitors,
        OverviewTabId::InstallAndUse,
    ]
    .into_iter()
    .enumerate()
    {
        let (id_, text_) = (id.clone(), text.clone());
        case.call(READER, |host| {
            projects::overview_save(host, id_, tab, text_, 0)
        })
        .unwrap();
        let mut record = vec![1];
        record.extend_from_slice(&1_u64.to_le_bytes());
        record.push(0);
        record.extend_from_slice(&24_576_u16.to_le_bytes());
        record.extend_from_slice(&text);
        case.store.put_record(&format!("n/{id}/{number}"), &record);
    }
    let read = case
        .call(READER, |host| projects::overview(host, id.clone()))
        .unwrap();
    for tab in read.tabs {
        assert_eq!(tab.text, text);
        assert_eq!(tab.proposal.as_deref(), Some(text.as_slice()));
    }
}

#[test]
fn a_roadmap_check_is_wished_run_once_stored_and_goes_with_the_project() {
    use crazyagent_plugin_projects as plugin;
    use sdk::generated::projects::RoadmapItemStatus as Status;

    let case = Case::with_home();
    let id = case.adopt("alpha").unwrap().id;
    let write = |text: &str| {
        case.call(PLUGIN, |host| {
            plugin::roadmap_propose(host, &id, text.to_owned())
        })
        .unwrap();
        let held = case
            .call(READER, |host| projects::roadmap(host, id.clone()))
            .unwrap();
        case.call(READER, |host| {
            projects::roadmap_accept(host, id.clone(), held.version, held.proposal_version)
        })
        .unwrap();
    };
    let read = || {
        case.call(READER, |host| projects::roadmap_status(host, id.clone()))
            .unwrap()
    };
    let ask = || {
        case.owner_call("projects.roadmap_status_refresh", |host| {
            projects::roadmap_status_refresh(host, id.clone())
        })
    };
    let wanted = || case.call(PLUGIN, plugin::roadmap_statuses_wanted).unwrap();
    let start = |run: u64| {
        case.call(PLUGIN, |host| {
            plugin::roadmap_status_started(host, &id, run)
        })
        .unwrap()
    };
    let running = || case.call(PLUGIN, plugin::roadmap_statuses_running).unwrap();
    let choose = |roadmap| {
        let choices = RefreshSettings {
            overview: RefreshWhen::AfterLanding,
            apply: ApplyWhen::AlwaysAsk,
            roadmap,
        };
        case.call(READER, |host| {
            projects::save_refresh(host, id.clone(), choices)
        })
        .unwrap();
    };
    assert_eq!(
        case.call(READER, |host| projects::roadmap_status_refresh(
            host,
            id.clone()
        )),
        Err(Refusal::Failed {
            code: "capability_needs_owner".to_owned()
        })
    );
    let listed: String = (1..=200).map(|n| format!("- Item {n}\n")).collect();
    write(&listed);
    assert_eq!(start(1), None, "nothing is wished for");
    ask().unwrap();
    assert!(read().stale && read().pages.is_empty());
    assert_eq!(wanted(), std::slice::from_ref(&id));
    let mut states = start(1).unwrap();
    assert_eq!(states.len(), 200);
    assert_eq!(running(), [(id.clone(), 1)]);
    assert!(read().running && !read().stale && wanted().is_empty());
    assert_eq!(start(2), None, "one run at a time");
    case.call(PLUGIN, |host| plugin::roadmap_status_landed(host, &id))
        .unwrap();
    assert!(wanted().is_empty(), "a landing waits for the run to end");
    for state in &mut states {
        state.status = Status::Done;
        state.evidence = "a".repeat(400);
    }
    let finish = |run: u64, outcome: Result<(&[_], u64), &str>| {
        case.call(PLUGIN, |host| {
            plugin::roadmap_status_finish(host, &id, run, outcome)
        })
        .unwrap()
    };
    assert!(finish(1, Ok((&states, 7))));
    assert!(!finish(1, Err("late")), "a second finish stores nothing");
    assert_eq!(wanted(), std::slice::from_ref(&id));
    let done = read();
    assert_eq!(
        done.pages
            .iter()
            .map(|page| page.items.len())
            .collect::<Vec<_>>(),
        [50, 50, 50, 50]
    );
    assert_eq!((done.checked_ms, done.running), (Some(7), false));
    assert_eq!(done.pages[3].items[49].status, Status::Done);
    assert_eq!(done.pages[3].items[49].evidence.len(), 300);
    start(2).unwrap();
    assert!(finish(2, Err("no reply")));
    assert_eq!(read().problem.as_deref(), Some("no reply"));
    assert_eq!(read().checked_ms, Some(7));
    write("- Item 70\n- New\n");
    let changed = read();
    let shown: Vec<_> = changed.pages[0]
        .items
        .iter()
        .map(|item| (item.text.as_str(), item.status))
        .collect();
    assert_eq!(shown, [("Item 70", Status::Done), ("New", Status::Pending)]);
    ask().unwrap();
    choose(RefreshWhen::Off);
    assert!(!read().running && !read().stale);
    assert_eq!(ask(), Err(rejected("roadmap_status_off")));
    choose(RefreshWhen::RefreshOnly);
    assert!(wanted().is_empty(), "Off drops the wish");
    ask().unwrap();
    start(3).unwrap();
    choose(RefreshWhen::Off);
    choose(RefreshWhen::RefreshOnly);
    assert!(running().is_empty(), "Off drops the claim");
    ask().unwrap();
    start(4).unwrap();
    assert!(!finish(3, Err("late")), "a closed run ends nothing");
    assert!(finish(4, Ok((&states[..1], 9))));
    case.owner_call("projects.remove", |host| projects::remove(host, id.clone()))
        .unwrap();
    let keys = case
        .call(PLUGIN, |host| sdk::generated::storage::keys(host, None))
        .unwrap()
        .keys;
    assert!(
        !keys
            .iter()
            .any(|key| ["e/", "i/", "w/"].iter().any(|kept| key.starts_with(kept))),
        "{keys:?}"
    );
}

#[test]
fn a_rename_changes_the_listed_name_and_leaves_the_folder() {
    let case = Case::with_home();
    let added = case.adopt("alpha").unwrap();
    let rename = |name: &str| {
        let (id, name) = (added.id.clone(), name.to_owned());
        case.call(READER, |host| projects::rename(host, id, name))
    };
    rename("  Web shop  ").unwrap();
    let item = |case: &Case| {
        case.call(READER, |host| projects::list(host, None, 32))
            .unwrap()
            .items
            .into_iter()
            .find(|item| item.id == added.id)
            .unwrap()
    };
    assert_eq!(item(&case).name, "Web shop");
    let card = case
        .call(READER, |host| projects::cards(host, None, 32))
        .unwrap()
        .cards
        .remove(0);
    assert_eq!(
        (card.name.as_str(), card.folder.as_str()),
        ("Web shop", "alpha")
    );
    assert_eq!(
        crate::project_policy::project_folder(&case.store, &case.state, &added.id),
        Ok(kernel_sandbox::paths::canonical(&case.home.join("alpha")).unwrap())
    );
    assert_eq!(case.adopt("alpha").unwrap().name, "Web shop");
    assert!(case.home.join("alpha").is_dir());
}

#[test]
fn a_rename_is_bounded_and_goes_with_the_project() {
    let case = Case::with_home();
    let id = case.adopt("alpha").unwrap().id;
    let rename = |id: &str, name: String| {
        let id = id.to_owned();
        case.call(READER, |host| projects::rename(host, id, name))
    };
    let long = "a".repeat(101);
    for name in [
        "",
        "   ",
        "two\nlines",
        "tab\there",
        "back\u{202e}wards",
        "no\u{200b}ne",
        &long,
    ] {
        assert_eq!(
            rename(&id, name.to_owned()),
            Err(rejected("projects_name_invalid")),
            "{name:?}"
        );
    }
    rename(&id, "é".repeat(100)).unwrap();
    assert_eq!(
        rename("Nope", "x".into()),
        Err(rejected("projects_id_invalid"))
    );
    assert_eq!(
        rename("gone-1", "x".into()),
        Err(rejected("projects_unknown"))
    );
    case.owner_call("projects.remove", |host| projects::remove(host, id.clone()))
        .unwrap();
    case.adopt("alpha").unwrap();
    assert_eq!(case.listed(), ["alpha"]);
}
