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
