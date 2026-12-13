use super::*;

#[test]
fn launching_for_an_unknown_project_is_refused() {
    let (dir, mut connection) = database();
    let unknown = execute(
        &mut connection,
        dir.path(),
        Command::Launch {
            project: ProjectId::new("ghost").unwrap(),
        },
    );
    assert_eq!(
        unknown.err().map(|problem| problem.0),
        Some("plugin_project_unknown".into())
    );
}

/// A launch read on a store open on any file but the engine database, or in memory, names
/// no engine root and is refused with `plugin_store_unavailable`, never given a fallback.
#[test]
fn a_launch_off_the_engine_database_is_refused() {
    let (root, connection) = database();
    let other = root.path().join("other.db");
    connection
        .execute("VACUUM INTO ?1", [other.to_str().unwrap()])
        .unwrap();
    let memory = Connection::open_in_memory().unwrap();
    super::super::initialize_authority_schemas(&memory).unwrap();
    for mut store in [Connection::open(&other).unwrap(), memory] {
        let project = ProjectId::new("app").unwrap();
        let refused = execute(&mut store, root.path(), Command::Launch { project });
        assert_eq!(
            refused.err().map(|problem| problem.0),
            Some("plugin_store_unavailable".into())
        );
    }
}
