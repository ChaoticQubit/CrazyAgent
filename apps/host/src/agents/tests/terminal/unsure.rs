use std::time::{Duration, Instant};

use kernel_processes::exec::{RunId, Size};
use kernel_sandbox::policy::AgentAccess;

use super::super::Case;
use super::super::unconfirmed::unconfirming;
use super::{Action, Answer, AtWork, opened, refused, typed};
use crate::poll_support::poll_until;

const LONG: Duration = Duration::from_secs(60);

/// A case where nothing confirms that what a shell started ended with it.
fn unsure() -> Case {
    let mut case = Case::new();
    case.spawning(unconfirming);
    case
}

fn shell(case: &Case) -> String {
    opened(
        case,
        Action::Shell {
            project: "p1".into(),
            rows: 24,
            cols: 80,
        },
    )
}

fn listed(case: &Case) -> Vec<String> {
    match case.caps.terminal(Action::Shells {}).expect("the shells") {
        Answer::Shells(open) => open.into_iter().map(|each| each.terminal).collect(),
        other => panic!("{other:?}"),
    }
}

/// Checks that a shell counts as open: it is listed, and its project stays where it is.
fn counts(case: &Case, id: &str) {
    assert_eq!(case.caps.at_work("p1"), Some(AtWork::Shell));
    let taken = case.caps.while_closed("p1", |_| ());
    assert_eq!(taken, Err(AtWork::Shell));
    assert_eq!(listed(case), [id]);
}

/// Closes a shell twice: the first says that its end is not confirmed and leaves it counted.
fn closed_twice(case: &Case, id: &str) {
    let close = || case.caps.terminal(Action::Close { id: id.to_owned() });
    refused(close(), "agents_stop_unconfirmed");
    counts(case, id);
    assert_eq!(close(), Ok(Answer::Done));
    assert_eq!(listed(case), [""; 0]);
    assert_eq!(case.caps.at_work("p1"), None);
    refused(close(), "terminal_unknown");
}

#[test]
fn a_shell_closed_without_its_end_confirmed_counts_as_open_until_it_is_closed_again() {
    let case = unsure();
    closed_twice(&case, &shell(&case));
}

#[test]
fn a_shell_that_ended_by_itself_without_that_confirmed_counts_as_open_until_it_is_closed_twice() {
    let case = unsure();
    let id = shell(&case);
    typed(&case, &id, "exit\r");
    let over = || case.caps.open_shells(&case.caps.held()) == 0;
    assert!(poll_until(Instant::now() + LONG, over), "it ends");
    counts(&case, &id);
    closed_twice(&case, &id);
}

/// What the editor was told of its shell the owner was not, so the owner is told too.
#[test]
fn an_editors_shell_whose_end_is_not_confirmed_is_listed_and_closed_as_any_other() {
    let case = unsure();
    let size = Size { rows: 24, cols: 80 };
    let id = case
        .caps
        .editor_shell("p1", AgentAccess::Sandboxed, None, size)
        .expect("an editor's shell");
    assert_eq!(listed(&case), [""; 0], "the editor shows it");
    let gone = case.caps.terminal(Action::Close { id: id.clone() });
    refused(gone, "agents_stop_unconfirmed");
    counts(&case, &id);
    closed_twice(&case, &id);
}

/// A shell the host itself closes, as it takes no bytes, tells the owner nothing of its end.
#[test]
fn a_shell_the_host_closed_counts_as_open_until_the_owner_closed_it_twice() {
    let case = unsure();
    let id = shell(&case);
    let (owner, _) = case.caps.held().shells[&id].run;
    let typed = case
        .caps
        .type_or_close(&id, (owner, RunId(u64::MAX)), b"echo");
    assert!(typed.is_err(), "another run takes no bytes of it");
    counts(&case, &id);
    closed_twice(&case, &id);
}

/// What a shell of an earlier host started is known by the file alone, and no shell is listed that a
/// close could take off.
#[test]
fn a_shell_an_earlier_host_could_not_confirm_ended_holds_its_project_back() {
    let case = unsure();
    let id = shell(&case);
    refused(
        case.caps.terminal(Action::Close { id }),
        "agents_stop_unconfirmed",
    );
    let caps = case.restarted();
    assert_eq!(caps.at_work("p1"), Some(AtWork::Unended));
    assert_eq!(caps.while_closed("p1", |_| ()), Err(AtWork::Unended));
    assert_eq!(caps.at_work("p2"), None);
    assert_eq!(caps.all_closed().err(), Some("projects_terminals_unended"));
}

/// However many were not confirmed ended, a new shell opens and the host stops when asked again.
#[test]
fn shells_whose_end_is_not_confirmed_take_no_place_and_hold_no_stop_for_ever() {
    let case = unsure();
    for _ in 0..6 {
        let id = shell(&case);
        refused(
            case.caps.terminal(Action::Close { id }),
            "agents_stop_unconfirmed",
        );
    }
    assert_eq!(listed(&case).len(), 4);
    shell(&case);
    assert!(case.caps.close(true).is_err(), "one was open");
    case.caps.close(true).expect("closed when asked again");
}
