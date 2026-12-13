use super::super::*;
use super::{keyless_endpoint, listed_runtime};
use crate::projects_home::{AddMode, Asked, Finished, Registered, Tally, finish, pending, plan};

/// Moves the fixture's project folder out of the engine data folder into `outside`, where an
/// owner's projects live, and points its stored setup there, since a move refuses a folder
/// inside the engine data folder. Inputs: the fixture and a folder outside its data folder.
/// Output: the canonical folder the project now has.
fn outside_engine_root(fixture: &Fixture, outside: &Path) -> PathBuf {
    let origin = outside.join("project");
    std::fs::rename(fixture.setup.project_folder(), &origin).unwrap();
    let body: String = fixture
        .connection
        .query_row(
            "SELECT body FROM project_setups WHERE project=?1",
            [PROJECT],
            |row| row.get(0),
        )
        .unwrap();
    let mut setup: StoredSetup = serde_json::from_str(&body).unwrap();
    setup.folder = origin.to_str().unwrap().into();
    let body = serde_json::to_string(&setup).unwrap();
    let changed = fixture
        .connection
        .execute(
            "UPDATE project_setups SET body=?2 WHERE project=?1",
            [PROJECT, body.as_str()],
        )
        .unwrap();
    assert_eq!(changed, 1);
    let origin = origin.canonicalize().unwrap();
    assert!(!origin.starts_with(&fixture.base));
    origin
}

/// Moves the fixture's project into a saved projects home the way the engine does: the
/// plan in its own write, the disk work, then the record. Inputs: the fixture, its
/// canonical folder and the home, both outside the engine data folder. Output: the
/// canonical folder the project now has.
fn moved_into_home(fixture: &Fixture, origin: &Path, home: &Path) -> PathBuf {
    let home = home.to_path_buf();
    std::fs::create_dir(&home).unwrap();
    crate::team::cleanup::initialize(&fixture.connection).unwrap();
    drop(crate::landing::open(&fixture.base).unwrap());
    drop(crate::recovery::open(&fixture.base).unwrap());
    crate::projects_home::save(&fixture.connection, &home).unwrap();
    let project = ProjectId::new(PROJECT).unwrap();
    let registered = [Registered {
        project_id: project.clone(),
        name: fixture.setup.name.clone(),
        folder: origin.to_path_buf(),
        repositories: vec![],
        onboarding: false,
    }];
    let asked = Asked {
        project: &project,
        mode: AddMode::Move,
        overrides: &[],
        request: "request-moved-profile",
        exchange: 7,
    };
    let tx = fixture.connection.unchecked_transaction().unwrap();
    let database = fixture.base.join("engine.db");
    let planned = plan(&tx, &database, &fixture.base, &registered, &asked).unwrap();
    tx.commit().unwrap();
    let target = pending(&fixture.connection).unwrap().unwrap().target;
    let moved = planned.run_with(Duration::ZERO, &Tally::default()).unwrap();
    let tx = fixture.connection.unchecked_transaction().unwrap();
    let finished = finish(&tx, |pending| pending.exchange == 7, true).unwrap();
    tx.commit().unwrap();
    drop(moved);
    assert!(matches!(finished, Some(Finished::Moved { .. })));
    target.canonicalize().unwrap()
}

/// After a project is moved into the projects home, the next agent turn's Seatbelt profile,
/// built by the real launch builder from the stored setup, names the new folder and has no
/// line that names the old folder or anything under it, in either spelling of the data
/// volume, though the project kept a read-only folder and a hidden folder under its root.
#[test]
fn the_next_agent_profile_after_a_move_names_only_the_new_project_folder() {
    let fixture = Fixture::new(1);
    let outside = tempfile::Builder::new()
        .prefix("ca-moved-profile-")
        .tempdir_in(std::fs::canonicalize("/tmp").unwrap())
        .unwrap();
    let outside_path = outside.path().canonicalize().unwrap();
    let origin = outside_engine_root(&fixture, &outside_path);
    std::fs::create_dir(origin.join("docs")).unwrap();
    std::fs::create_dir(origin.join("secret")).unwrap();
    crate::sandbox::access_store::read::save(&fixture.connection, PROJECT, &[origin.join("docs")])
        .unwrap();
    crate::sandbox::access_store::hidden::save(
        &fixture.connection,
        PROJECT,
        &[origin.join("secret")],
    )
    .unwrap();
    let root = moved_into_home(&fixture, &origin, &outside_path.join("home"));
    assert!(!root.starts_with(&origin) && !origin.starts_with(&root));
    let body: String = fixture
        .connection
        .query_row(
            "SELECT body FROM project_setups WHERE project=?1",
            [PROJECT],
            |row| row.get(0),
        )
        .unwrap();
    let stored: StoredSetup = serde_json::from_str(&body).unwrap();
    let runtime = listed_runtime(&fixture);
    let id = fixture.agent(AgentRole::Sub, "standin-acp", AgentStatus::Starting);
    let prepared = runtime.prepare(
        &stored,
        id,
        AgentRole::Sub,
        "standin-acp",
        false,
        &keyless_endpoint(),
        false,
        crate::agent_git::Layout::Linked,
        false,
    );
    assert!(prepared.is_ok(), "{:?}", prepared.as_ref().err());
    let rules = std::fs::read_to_string(agent_profile(&fixture.base.join("team"), id)).unwrap();
    let new = root.to_str().unwrap();
    assert!(rules.contains(new), "{rules}");
    let old = origin.to_str().unwrap();
    let twin = format!("/System/Volumes/Data{old}");
    for line in rules.lines() {
        assert!(!line.contains(old) && !line.contains(&twin), "{line}");
    }
}
