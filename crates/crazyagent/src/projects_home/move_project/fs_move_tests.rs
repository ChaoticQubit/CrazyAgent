use super::super::move_tests::Case;
use super::super::{AddMode, Asked, Finished, Registered, Tally, move_holds, pending, plan};
use crate::protocol::ProjectId;
use rusqlite::{Connection, Transaction, TransactionBehavior, params};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Barrier};
use std::time::Duration;

/// A project folder swapped for a link after the move was planned is never carried into
/// the home: the rename goes through the projects plugin and the kernel, which refuse a
/// link, so nothing lands at the target, the real folder is untouched and the stored root
/// stays the origin.
#[test]
fn a_project_folder_swapped_for_a_link_after_the_plan_is_never_moved() {
    let case = Case::new();
    let planned = case.plan(AddMode::Move, &[]).unwrap();
    let aside = case.repo.parent().unwrap().join("aside");
    std::fs::rename(&case.repo, &aside).unwrap();
    std::os::unix::fs::symlink(&aside, &case.repo).unwrap();
    let moved = planned.run_with(Duration::ZERO, &Tally::default());
    assert_eq!(moved.err().map(|e| e.0), Some("fs_link".to_owned()));
    assert!(std::fs::symlink_metadata(case.target()).is_err());
    assert!(aside.join("README").is_file());
    assert_eq!(case.finish(false), Some(Finished::Left));
    assert_eq!(case.stored_folder(), case.repo);
}

/// An engine that stopped after a swap moved the folder away and left a link at the
/// target settles the pending move with no repoint: a link at the target is not a landed
/// folder, so the stored root stays the origin.
#[test]
fn a_link_left_at_the_target_by_a_cut_short_move_is_not_taken_as_landed() {
    let case = Case::new();
    drop(case.plan(AddMode::Move, &[]).unwrap());
    let aside = case.repo.parent().unwrap().join("aside");
    std::fs::rename(&case.repo, &aside).unwrap();
    std::os::unix::fs::symlink(&aside, case.target()).unwrap();
    assert_eq!(case.finish(false), Some(Finished::Left));
    assert_eq!(case.stored_folder(), case.repo);
    assert!(
        std::fs::symlink_metadata(case.target())
            .unwrap()
            .file_type()
            .is_symlink()
    );
}

/// A project on another volume than the home falls from the plugin's rename to the
/// checked copy under the same pending move, and ends in the home with its root moved.
#[cfg(target_os = "linux")]
#[test]
fn a_project_on_another_volume_is_moved_by_the_copy_path() {
    let shm = tempfile::tempdir_in("/dev/shm").unwrap();
    let case = Case::at(|_| shm.path().to_path_buf());
    assert!(matches!(
        case.move_project(AddMode::Move, &[]),
        Ok(Finished::Moved { .. })
    ));
    assert!(case.target().join("README").is_file());
    assert!(std::fs::symlink_metadata(&case.repo).is_err());
    assert_eq!(case.stored_folder(), case.target());
}

/// Opens its own connection to the engine database, as the storage actor and a team launch
/// each hold one. Input: the database file. Output: the connection.
fn own(database: &Path) -> Connection {
    let connection = Connection::open(database).unwrap();
    connection.busy_timeout(Duration::from_secs(10)).unwrap();
    connection
}

/// Plans the move in one immediate write on its own connection. Inputs: the database, the
/// engine folder and the registered project. Output: whether the move was planned.
fn plan_alone(database: &Path, engine: &Path, registered: &[Registered]) -> bool {
    let connection = own(database);
    let tx = Transaction::new_unchecked(&connection, TransactionBehavior::Immediate).unwrap();
    let project = ProjectId::new("app").unwrap();
    let asked = Asked {
        project: &project,
        mode: AddMode::Move,
        overrides: &[],
        request: "request-race",
        exchange: 7,
    };
    let planned = plan(&tx, database, engine, registered, &asked).is_ok();
    tx.commit().unwrap();
    planned
}

/// Starts a team agent in the project folder in one immediate write, unless a move holds
/// it, as the team runtime does. Inputs: the database and the folder. Output: whether the
/// agent started.
fn launch(database: &Path, folder: &Path) -> bool {
    let connection = own(database);
    let tx = Transaction::new_unchecked(&connection, TransactionBehavior::Immediate).unwrap();
    if move_holds(&tx, folder).unwrap() {
        return false;
    }
    let worktree = folder.join(".crazyagent").join("worktrees").join("agent-4");
    let (folder, worktree) = (folder.to_str().unwrap(), worktree.to_str().unwrap());
    tx.execute(
        "INSERT INTO team_agents(id,project,role,harness,tools,worktree,status,created_ms,heartbeat_ms)
         VALUES (4,'app','team','codex',1,?1,'working',0,0)",
        [worktree],
    )
    .unwrap();
    tx.execute(
        "INSERT INTO team_worktrees(agent,project,repository,worktree,git_dir)
         VALUES (4,'app',?1,?2,?3)",
        params![folder, worktree, format!("{worktree}/.git")],
    )
    .unwrap();
    tx.commit().unwrap();
    true
}

/// A team launch and a move started at the same moment on their own connections never
/// both go ahead: across 50 rounds each round has exactly one winner, and the store shows
/// that winner only.
#[test]
fn a_launch_and_a_move_racing_on_one_project_have_exactly_one_winner() {
    let alone = Case::new();
    assert!(plan_alone(
        &alone.database,
        &alone.engine,
        &alone.registered()
    ));
    for round in 0..50 {
        let case = Case::new();
        let registered = case.registered();
        let (database, engine): (PathBuf, PathBuf) = (case.database.clone(), case.engine.clone());
        let folder = case.repo.clone();
        let start = Arc::new(Barrier::new(2));
        let moving = {
            let (start, database) = (start.clone(), database.clone());
            std::thread::spawn(move || {
                start.wait();
                plan_alone(&database, &engine, &registered)
            })
        };
        start.wait();
        let launched = launch(&database, &folder);
        let moved = moving.join().unwrap();
        assert!(
            moved != launched,
            "round {round}: moved {moved} launched {launched}"
        );
        assert_eq!(pending(&case.db).unwrap().is_some(), moved, "round {round}");
        let agents: i64 = case
            .db
            .query_row("SELECT COUNT(*) FROM team_agents", [], |row| row.get(0))
            .unwrap();
        assert_eq!(agents, i64::from(launched), "round {round}");
    }
}
