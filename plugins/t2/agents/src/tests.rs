use super::check;
use alloc::string::String;
use sdk::Refusal;

fn code(result: Result<(), Refusal>) -> String {
    match result {
        Err(Refusal::Rejected { code }) => code,
        other => panic!("expected a rejection, got {other:?}"),
    }
}

#[test]
fn an_agent_id_is_the_providers_shape_and_never_a_path() {
    assert!(check::agent("ag-1700000000000-3").is_ok());
    for bad in ["", "ag-../x", "ag-a/b", "1700", "ag-a b", &"ag-".repeat(30)] {
        assert_eq!(code(check::agent(bad)), "agents_unknown", "{bad}");
    }
}

#[test]
fn a_project_id_holds_no_control_character_and_is_bounded() {
    assert!(check::project("p1").is_ok());
    for bad in ["", "a\nb", "a\0", &"p".repeat(129)] {
        assert_eq!(code(check::project(bad)), "agents_project_unknown");
    }
}

#[test]
fn a_harness_is_one_word() {
    assert!(check::harness("claude-code").is_ok());
    for bad in ["", "a b", "../x"] {
        assert_eq!(code(check::harness(bad)), "agents_harness_unserved");
    }
}

#[test]
fn a_task_and_a_message_are_bounded_text_with_something_in_it() {
    let longest = "a".repeat(8 * 1024);
    let over = "a".repeat(8 * 1024 + 1);
    assert!(check::task(&longest).is_ok());
    assert!(check::message("go on").is_ok());
    assert!(check::commit_message("wip").is_ok());
    for bad in ["", "  \n", "a\0b", &over] {
        assert_eq!(code(check::task(bad)), "agents_task_invalid");
        assert_eq!(code(check::message(bad)), "agents_message_invalid");
        assert_eq!(
            code(check::commit_message(bad)),
            "agents_commit_message_invalid"
        );
    }
}

#[test]
fn cleanup_days_run_from_one_to_a_year() {
    assert!(check::days(1).is_ok());
    assert!(check::days(365).is_ok());
    for bad in [0, 366, u16::MAX] {
        assert_eq!(code(check::days(bad)), "agents_cleanup_days_invalid");
    }
}

#[test]
fn a_tree_is_an_object_id() {
    assert!(check::tree(&"a1".repeat(20)).is_ok());
    assert!(check::tree(&"0".repeat(64)).is_ok());
    for bad in ["", "abc", &"g".repeat(40), &"a".repeat(65)] {
        assert_eq!(code(check::tree(bad)), "agents_changes_moved", "{bad}");
    }
}

#[test]
fn a_discard_names_a_tree_or_that_none_was_shown() {
    for good in ["", &"a1".repeat(20)] {
        assert!(check::tree_or_none(good).is_ok(), "{good}");
    }
    for bad in ["abc", " ", &"a".repeat(65)] {
        let refused = code(check::tree_or_none(bad));
        assert_eq!(refused, "agents_changes_moved", "{bad}");
    }
}
