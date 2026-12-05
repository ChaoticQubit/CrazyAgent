use super::*;

/// Settling a home move sweeps the staging folders a stopped copy of that move left in its
/// new home: only real folders named with its exchange go, while a link of that name, a New
/// Project staging folder and the owner's own folder stay, and nothing is removed through
/// the link.
#[test]
fn settling_a_home_move_sweeps_only_its_copy_staging_from_the_new_home() {
    let root = tempfile::tempdir().unwrap();
    let base = root.path().canonicalize().unwrap();
    let (home, next, elsewhere) = (base.join("home"), base.join("next"), base.join("elsewhere"));
    for folder in [&home, &next, &elsewhere, &home.join("demo")] {
        std::fs::create_dir(folder).unwrap();
    }
    let staging = next.join(".crazyagent-adding-h0000000000000007-0011223344556677");
    std::fs::create_dir_all(staging.join("demo")).unwrap();
    std::fs::write(staging.join("demo").join("file"), "copied").unwrap();
    std::fs::write(elsewhere.join("kept"), "kept").unwrap();
    let link = ".crazyagent-adding-h0000000000000007-link";
    std::os::unix::fs::symlink(&elsewhere, next.join(link)).unwrap();
    let new_project = format!(".crazyagent-new-{}", "a".repeat(64));
    std::fs::create_dir(next.join(&new_project)).unwrap();
    std::fs::create_dir(next.join("owner-folder")).unwrap();
    let database = base.join("engine.db");
    let mut connection = Connection::open(&database).unwrap();
    crate::storage::initialize_authority_schemas(&connection).unwrap();
    crate::projects_home::save(&connection, &home).unwrap();
    connection
        .execute(
            "INSERT INTO projects_home_move VALUES (1,'request-7',7,?1,?2,'[\"demo\"]')",
            rusqlite::params![home.to_str().unwrap(), next.to_str().unwrap()],
        )
        .unwrap();
    assert!(settle_pending(&mut connection, &database, None, true).unwrap());
    let mut left: Vec<String> = std::fs::read_dir(&next)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    left.sort();
    let mut kept = vec![link.to_owned(), new_project, "owner-folder".to_owned()];
    kept.sort();
    assert_eq!(left, kept, "only the real copy staging folder went");
    assert_eq!(
        std::fs::read_to_string(elsewhere.join("kept")).unwrap(),
        "kept"
    );
}

/// Settling a home move removes only the staging folder that move's own copy made, named
/// with its exchange; an owner folder whose name also starts `.crazyagent-adding-` stays
/// with what it holds.
#[test]
fn settling_a_home_move_keeps_an_owner_folder_named_like_staging() {
    let root = tempfile::tempdir().unwrap();
    let base = root.path().canonicalize().unwrap();
    let (home, next) = (base.join("home"), base.join("next"));
    for folder in [&home, &next, &home.join("demo")] {
        std::fs::create_dir(folder).unwrap();
    }
    let own = next.join(".crazyagent-adding-h0000000000000007-0011223344556677");
    std::fs::create_dir_all(own.join("demo")).unwrap();
    let owner = next.join(".crazyagent-adding-x");
    std::fs::create_dir(&owner).unwrap();
    std::fs::write(owner.join("notes"), "mine").unwrap();
    let database = base.join("engine.db");
    let mut connection = Connection::open(&database).unwrap();
    crate::storage::initialize_authority_schemas(&connection).unwrap();
    crate::projects_home::save(&connection, &home).unwrap();
    connection
        .execute(
            "INSERT INTO projects_home_move VALUES (1,'request-7',7,?1,?2,'[\"demo\"]')",
            rusqlite::params![home.to_str().unwrap(), next.to_str().unwrap()],
        )
        .unwrap();
    assert!(settle_pending(&mut connection, &database, None, true).unwrap());
    assert_eq!(
        std::fs::read_to_string(owner.join("notes")).ok().as_deref(),
        Some("mine"),
        "the owner's folder stays with its file"
    );
    assert!(
        std::fs::symlink_metadata(&own).is_err(),
        "the move's own staging folder went"
    );
}
