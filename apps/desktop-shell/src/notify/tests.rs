use super::{Choice, Project, Seen, Snapshot, WORDS_CHARS_MAX, command, news, one_line, said};

const BOTH: Choice = Choice {
    questions: true,
    finished: true,
};

fn now(pending: u64, agents: &[(&str, &str)]) -> Snapshot {
    let project = Project {
        name: "Led\nger".to_owned(),
        pending,
        agents: agents
            .iter()
            .map(|(id, state)| ((*id).to_owned(), (*state).to_owned()))
            .collect(),
    };
    Snapshot {
        projects: [("p1".to_owned(), project)].into(),
    }
}

#[test]
fn only_what_is_new_since_the_last_look_is_said() {
    let mut seen = Seen::default();
    assert!(news(&mut seen, &now(1, &[("a", "running")]), BOTH).is_empty());
    assert!(news(&mut seen, &now(1, &[("a", "running")]), BOTH).is_empty());
    assert_eq!(
        news(&mut seen, &now(2, &[("a", "finished")]), BOTH),
        ["Ledger: a question is waiting", "Ledger: an agent finished"]
    );
    assert!(news(&mut seen, &now(2, &[("a", "finished")]), BOTH).is_empty());
    assert!(news(&mut seen, &now(0, &[("b", "finished")]), BOTH).is_empty());
}

#[test]
fn a_choice_that_is_off_says_nothing_of_its_kind() {
    for (choice, said) in [
        (
            Choice {
                questions: false,
                finished: true,
            },
            "Ledger: an agent finished",
        ),
        (
            Choice {
                questions: true,
                finished: false,
            },
            "Ledger: a question is waiting",
        ),
    ] {
        let mut seen = Seen::default();
        news(&mut seen, &now(0, &[("a", "running")]), choice);
        assert_eq!(
            news(&mut seen, &now(1, &[("a", "finished")]), choice),
            [said]
        );
    }
}

#[test]
fn a_name_reaches_the_system_only_as_a_value() {
    let body = "x\" & do shell script \"id\" $(id)";
    let built = command(body).expect("this system can notify");
    let args: Vec<_> = built.get_args().map(|arg| arg.to_string_lossy()).collect();
    if cfg!(target_os = "macos") {
        assert_eq!(args.last().map(AsRef::as_ref), Some(body));
        assert!(
            args[..args.len() - 1]
                .iter()
                .all(|arg| !arg.contains("shell script"))
        );
    }
}

#[test]
fn what_the_host_says_is_shown_as_one_bounded_line() {
    assert!(said(None).is_empty());
    assert_eq!(
        one_line("gone\n\u{202e}from D:", WORDS_CHARS_MAX),
        "gonefrom D:"
    );
    let long = one_line(&"\u{e9}".repeat(300), WORDS_CHARS_MAX);
    assert_eq!(long.chars().count(), 255);
}
