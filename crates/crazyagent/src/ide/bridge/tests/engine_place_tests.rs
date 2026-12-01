use super::*;

/// The project's level picks the pane's words, not the terminal's: a Sandboxed terminal asked
/// for in a Full access project is not told to raise access.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn a_full_access_projects_narrower_terminal_is_prepared_without_raising_words() {
    let mut case = Case::start().await;
    let alpha = ProjectId::new("alpha").unwrap();
    let db = rusqlite::Connection::open(case.root.path().join("engine.db")).unwrap();
    let policy = kernel_sandbox::policy::AgentPolicy {
        access: AgentAccess::Full,
        ..kernel_sandbox::policy::AgentPolicy::default()
    };
    crate::sandbox::policy_store::save(&db, "alpha", &policy).unwrap();
    drop(db);
    let pane = terminal::prepare(
        &kernel_sandbox::engine_root::EngineRoot::of_database(&case.root.path().join("engine.db"))
            .unwrap(),
        &alpha,
        AgentAccess::Sandboxed,
        None,
    )
    .unwrap();
    assert!(
        pane.argv.iter().any(|argument| argument == "This terminal can't stage or commit. Use Source Control, or a Full access terminal."),
        "{:?}",
        pane.argv
    );
    case.stop().await;
}

/// A project recorded with its folder inside the engine root, a shape the projects home
/// never records, gets no IDE terminal: the engine guard refuses the pane before it starts.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn a_project_folder_inside_the_engine_root_gets_no_terminal() {
    let mut case = Case::start().await;
    let inside = case.root.path().join("projects").join("inside");
    std::fs::create_dir_all(&inside).unwrap();
    let db = rusqlite::Connection::open(case.root.path().join("engine.db")).unwrap();
    crate::ide::workspace::tests::add_project(&db, "inside", &inside);
    drop(db);
    let refused = terminal::prepare(
        &kernel_sandbox::engine_root::EngineRoot::of_database(&case.root.path().join("engine.db"))
            .unwrap(),
        &ProjectId::new("inside").unwrap(),
        AgentAccess::Sandboxed,
        None,
    )
    .err()
    .map(|problem| problem.0);
    assert_eq!(refused.as_deref(), Some("ide_terminal_refused"));
    case.stop().await;
}
