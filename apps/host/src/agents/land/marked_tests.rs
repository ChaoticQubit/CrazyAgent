use std::fs;

use super::large::tests::read;
use super::putback_tests::{accept, put};
use super::unborn_tests::{names, restart, stopped};
use crate::agents::tests::{git, shown};

/// What the host knows of a copy as it looks at it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Knows {
    Nothing,
    LastLook,
    /// It looked before and was started again.
    Restarted,
}

/// A file outside a sparse checkout that the agent wrote and then took back is the project's still,
/// whatever the host saw in between.
#[test]
fn a_file_outside_a_sparse_checkout_that_is_taken_back_stays_in_the_project() {
    for (knows, split, by_git) in [
        (Knows::LastLook, false, true),
        (Knows::LastLook, false, false),
        (Knows::LastLook, true, true),
        (Knows::Nothing, false, true),
        (Knows::Restarted, false, true),
    ] {
        let label = format!("{knows:?} {split} {by_git}");
        let (mut case, agent, copy) = stopped();
        git(&copy, &["sparse-checkout", "set", "--no-cone", "/new.txt"]);
        if split {
            git(&copy, &["update-index", "--split-index"]);
        }
        let outside = copy.join("old/o.txt");
        assert!(!outside.exists(), "{label}");
        if knows != Knows::Nothing {
            shown(&case, &agent);
        }
        put(&copy, "old/o.txt", "changed\n");
        if knows != Knows::Nothing {
            shown(&case, &agent);
            let changed = ["new.txt", "old/o.txt", "zoo.txt"];
            assert_eq!(names(&case, &agent), changed, "{label}");
        }
        if by_git {
            git(&copy, &["checkout", "--", "old/o.txt"]);
            git(&copy, &["sparse-checkout", "reapply"]);
        } else {
            fs::remove_file(&outside).expect("removed");
        }
        assert!(!outside.exists(), "{label}");
        if knows == Knows::Restarted {
            restart(&mut case);
        }
        shown(&case, &agent);
        let listed = names(&case, &agent);
        accept(&case, &agent).expect("accepted");
        let left = fs::read_to_string(case.project.join("old/o.txt")).ok();
        assert_eq!(left.as_deref(), Some("old\n"), "{label} {listed:?}");
        assert_eq!(listed, ["new.txt", "zoo.txt"], "{label}");
        assert_eq!(read(&case.project.join("zoo.txt")), "zoo\n", "{label}");
    }
}
