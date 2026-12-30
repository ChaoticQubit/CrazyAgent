use std::fs;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};

use bus_gateway::{Gateway, Grants, Switches};
use crazyagent_plugin_harnesses::spec::{self, harness};
use kernel_common::names::ENGINE_DATABASE;
use kernel_plugin_host::generated::permissions::PERMISSIONS;
use rusqlite::Connection;
use sdk::Tier;
use sdk::generated::agents::Provide;
use sdk::generated::harness as pages;
use sdk::generated::storage::Provide as _;
use sdk_host::{Bound, Providers};

use super::{Case, PLUGIN, layout_of};
use crate::generated_served::served::served;
use crate::projects_served_tests::{Recorded, as_owner};
use crate::sdk_emit::HostEmits;
use crate::sdk_storage::{HostLog, StorageCaps};

fn standin(file: &Path, says: &str) {
    fs::create_dir_all(file.parent().expect("a folder")).expect("folders");
    let script = format!(
        "#!/bin/sh\nread -r task\necho {says}\nwhile read -r line; do echo \"$line\"; done\n"
    );
    fs::write(file, script).expect("a stand-in");
    fs::set_permissions(file, fs::Permissions::from_mode(0o755)).expect("executable");
}

/// Stores a choice where the harnesses plugin keeps it.
fn choose(case: &Case, file: &Path) {
    let mut db = Connection::open(case.state_root().join(ENGINE_DATABASE)).expect("the database");
    let tx = db.transaction().expect("a write");
    let log = HostLog::writing(&tx, Box::new(|_| Ok(())), |revision| {
        Ok(format!(
            r#"{{"cursor":{revision},"request_id":"choice-{revision}","client_id":"row"}}"#
        ))
    });
    let claude = harness("claude-code").expect("known");
    let value = file.to_str().expect("text").as_bytes().to_vec();
    StorageCaps::new(&log, 1)
        .put(spec::PLUGIN, spec::path_key(claude), value)
        .expect("saved");
    log.healthy().expect("healthy");
    drop(log);
    tx.commit().expect("committed");
}

/// A case with two stand-ins: the one the search finds first and another it also finds.
fn two() -> (Case, PathBuf, PathBuf) {
    let case = Case::new();
    let first = layout_of(&case.env).setup().prefix.join("bin/claude");
    let second = case.bin.join("claude");
    standin(&first, "ran-first");
    standin(&second, "ran-second");
    (case, first, second)
}

fn runs(case: &Case, expected: &str) {
    let agent = case.start().expect("started");
    case.printed(&agent, expected);
    case.caps.stop(PLUGIN, agent.id).expect("stopped");
}

/// What the page shows, by its own rule over the same search and choice.
fn shown(case: &Case) -> (String, bool) {
    let claude = harness("claude-code").expect("known");
    let found = (case.caps.search)("claude").resolved("claude");
    let paths: Vec<&str> = found.iter().map(|(path, _)| path.as_str()).collect();
    let saved = super::super::host::chosen_file(&case.state_root(), claude).expect("read");
    let running = spec::running(claude, &paths, saved.as_deref()).expect("decided");
    (running.path.expect("a file").to_owned(), running.gone)
}

fn text(file: &Path) -> String {
    file.to_str().expect("text").to_owned()
}

#[test]
fn an_agent_runs_the_chosen_file_and_without_a_choice_the_first_found() {
    let (case, first, second) = two();
    assert_eq!(shown(&case), (text(&first), false));
    runs(&case, "ran-first");

    choose(&case, &second);

    assert_eq!(shown(&case), (text(&second), false));
    runs(&case, "ran-second");
}

#[test]
fn a_sign_in_runs_the_chosen_file() {
    let (case, _, second) = two();
    choose(&case, &second);

    let (_, cli) = case.caps.cli("claude-code", 7).expect("a command line");

    assert_eq!(
        cli.words.first(),
        Some(&fs::canonicalize(second).expect("resolves"))
    );
}

#[test]
fn a_chosen_file_that_is_gone_or_does_not_run_gives_way_to_the_first_found() {
    let breaks: [fn(&Path, &Case); 5] = [
        |file, _| fs::remove_file(file).expect("gone"),
        |file, _| {
            fs::set_permissions(file, fs::Permissions::from_mode(0o777)).expect("open to others");
        },
        |file, _| {
            let folder = file.parent().expect("a folder");
            fs::set_permissions(folder, fs::Permissions::from_mode(0o777)).expect("open to others");
        },
        |file, _| {
            fs::set_permissions(file, fs::Permissions::from_mode(0o644)).expect("not runnable");
        },
        |file, case| {
            let planted = case.project.join(".crazyagent/claude");
            standin(&planted, "ran-planted");
            fs::remove_file(file).expect("gone");
            symlink(planted, file).expect("swapped for a link");
        },
    ];
    for broken in breaks {
        let (case, first, second) = two();
        choose(&case, &second);
        broken(&second, &case);

        assert_eq!(shown(&case), (text(&first), true));
        runs(&case, "ran-first");
    }
}

#[test]
fn a_chosen_file_the_search_does_not_find_never_runs() {
    let (case, first, _) = two();
    let inside = case.project.join("claude");
    let elsewhere = case
        .bin
        .parent()
        .expect("a folder")
        .join("elsewhere/claude");
    for file in [inside, elsewhere] {
        standin(&file, "ran-elsewhere");
        choose(&case, &file);

        assert_eq!(shown(&case), (text(&first), true));
        runs(&case, "ran-first");
    }
}

#[test]
fn a_chosen_link_to_a_file_agents_cannot_write_runs_its_target() {
    let (case, _, second) = two();
    let kept = case.bin.parent().expect("a folder").join("kept/claude");
    standin(&kept, "ran-linked");
    fs::remove_file(&second).expect("gone");
    symlink(&kept, &second).expect("linked");

    choose(&case, &second);

    assert_eq!(shown(&case), (text(&second), false));
    runs(&case, "ran-linked");
}

/// Switches with every plugin on.
struct AllOn;

impl Switches for AllOn {
    fn is_on(&self, _: &str) -> bool {
        true
    }
}

#[test]
fn what_the_harness_plugin_saves_and_lists_is_what_an_agent_runs() {
    let (case, first, second) = two();
    let grants = Grants::new_serving(
        &[
            (
                spec::PLUGIN,
                Tier::T2,
                &[
                    "agents.manage",
                    "programs.find",
                    "storage.read",
                    "storage.write",
                ],
            ),
            ("viewer", Tier::T3, &["harness.read", "harness.write"]),
        ],
        &[("harness", spec::PLUGIN)],
        &PERMISSIONS,
    )
    .expect("grants");
    let programs = (case.caps.search)("claude");
    let chosen = second.to_str().expect("text");
    let mut db = Connection::open(case.state_root().join(ENGINE_DATABASE)).expect("the database");
    let tx = db.transaction().expect("a write");
    let listed = {
        let log = HostLog::writing(&tx, Box::new(|_| Ok(())), |revision| {
            Ok(format!(
                r#"{{"cursor":{revision},"request_id":"page-{revision}","client_id":"row"}}"#
            ))
        });
        let storage = StorageCaps::new(&log, 1);
        let providers = Providers {
            storage: &storage,
            programs: &programs,
            ..Providers::NONE
        };
        let refusals = Recorded::default();
        let served = served();
        let emits = HostEmits::bundled(&log, 1);
        let gateway = as_owner(
            Gateway::new(&grants, &refusals, &AllOn).with_emits(&emits),
            "harness.choose_path",
        );
        let host = Bound::serving(gateway.bind("viewer"), &providers, &served);
        pages::choose_path(&host, "claude-code".into(), Some(chosen.to_owned())).expect("chosen");
        let listed = pages::list(&host).expect("listed");
        log.healthy().expect("healthy");
        listed
    };
    tx.commit().expect("committed");
    let row = listed
        .iter()
        .find(|row| row.id == "claude-code")
        .expect("a row");

    assert_ne!(chosen, first.to_str().expect("text"));
    assert_eq!(row.path.as_deref(), Some(chosen));
    assert!(row.chosen && !row.gone);
    runs(&case, "ran-second");
}
