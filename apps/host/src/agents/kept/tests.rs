use super::*;

#[test]
fn a_shelf_is_three_places_under_one_folder_of_the_state() {
    let shelf = Shelf::of(Path::new("/state"), "ag-1F");
    assert_eq!(shelf.base, Path::new("/state/agent-conversations"));
    assert_eq!(shelf.kept, Path::new("/state/agent-conversations/ag-1F"));
    assert!(shelf.next.starts_with(&shelf.base) && shelf.next != shelf.kept);
}

#[test]
fn a_shelf_is_never_made_for_a_name_the_host_did_not_make() {
    for id in ["../x", "a/b", "a.b", "a_b", "a b", "\u{e9}"] {
        let made = std::panic::catch_unwind(|| Shelf::of(Path::new("/state"), id));
        assert!(made.is_err(), "{id}");
    }
}

#[test]
fn a_conversation_stays_while_its_agents_record_cannot_be_looked_at() {
    use std::os::unix::fs::PermissionsExt;
    let state = tempfile::tempdir().expect("a folder");
    let agents = state.path().join("agents");
    let records = Records::open(&agents).expect("records");
    let kept = Shelf::of(state.path(), "ag-1-1").kept;
    let other = kept.with_file_name("notes");
    for folder in [&kept, &other] {
        fs::create_dir_all(folder).expect("a folder");
    }
    let mode = |mode| fs::set_permissions(&agents, fs::Permissions::from_mode(mode)).expect("mode");
    mode(0o600);
    sweep(state.path(), &records);
    mode(0o700);
    assert!(kept.exists());
    sweep(state.path(), &records);
    assert!(!kept.exists());
    assert!(other.exists(), "a name the host gives no agent");
}
