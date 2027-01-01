use crate::rules::{Held, HeldNodes, Node};
use std::io;
use std::path::{Path, PathBuf};

const ROOT: Node = (1, 2);
const PROJECT: Node = (1, 10);
const GIT: Node = (1, 11);
const COPIES: Node = (1, 12);
const INNER: Node = (1, 13);
const DEEP: Node = (1, 14);

/// A git folder in which every name that begins as one of two does is held, but for `kept` in those
/// that begin as a third does, and a project whose folder of copies stays where it is.
fn held() -> Held {
    Held {
        begun: vec!["/p/.git/aside-".into(), "/p/.git/shared.".into()],
        freed: vec!["/p/.git/aside-kept-/kept".into()],
        fixed: vec!["/p/notes".into()],
        fixed_in: vec!["/p/copies".into()],
        ..Held::default()
    }
}

fn nodes() -> HeldNodes {
    let map = [("/", ROOT), ("/p", PROJECT), ("/p/.git", GIT)];
    let stat = |path: &Path| {
        let found = map.iter().find(|(at, _)| Path::new(at) == path);
        Ok(found.map(|(_, node)| *node))
    };
    HeldNodes::taken(&held(), stat).unwrap()
}

/// Whether an entry may be written, as its path tells and as the folders it is reached through tell
/// where its path is of another view of the same disk. Inputs: the real path and the nodes of its
/// folder and of each one above, nearest first.
fn written(real: &str, chain: &[Node]) -> [bool; 2] {
    let (held, nodes) = (held(), nodes());
    let elsewhere = format!("/view{}", real.strip_prefix("/p").unwrap());
    let other = [chain, &[ROOT]].concat();
    [
        !held.holds(Path::new(real)),
        !nodes.shaped(&held, &other, Path::new(&elsewhere), false),
    ]
}

#[test]
fn a_name_that_begins_as_a_held_one_is_held_before_anything_has_it_and_all_below_it() {
    let top = [GIT, PROJECT, ROOT];
    let within = [INNER, GIT, PROJECT, ROOT];
    for (real, chain) in [
        ("/p/.git/aside-", &top[..]),
        ("/p/.git/aside-1", &top),
        ("/p/.git/ASIDE-1", &top),
        ("/p/.git/shared.0a", &top),
        ("/p/.git/\u{17f}hared.0a", &top),
        ("/p/.git/aside-1/list", &within),
        ("/p/.git/aside-1/kept", &within),
        ("/p/.git/aside-kept-1/list", &within),
        ("/p/.git/aside-kept-1/KEPT", &within),
        (
            "/p/.git/aside-kept-1/other/kept",
            &[DEEP, INNER, GIT, PROJECT, ROOT],
        ),
    ] {
        assert_eq!(written(real, chain), [false; 2], "{real}");
    }
    for (real, chain) in [
        ("/p/.git/HEAD", &top[..]),
        ("/p/.git/shared", &top),
        ("/p/.git/sharedindex", &top),
        ("/p/.git/refs/aside-1", &within),
        ("/p/aside-1", &top[1..]),
        ("/p/.git/aside-kept-1/kept", &within),
        (
            "/p/.git/aside-kept-1/kept/a/b",
            &[DEEP, DEEP, INNER, GIT, PROJECT, ROOT],
        ),
    ] {
        assert_eq!(written(real, chain), [true; 2], "{real}");
    }
}

/// Whether an entry that is there may be moved, replaced or removed, as [`written`] tells it.
fn moved(real: &str, chain: &[Node], there: bool) -> [bool; 2] {
    let (held, nodes) = (held(), nodes());
    let elsewhere = format!("/view{}", real.strip_prefix("/p").unwrap());
    let other = [chain, &[ROOT]].concat();
    [
        !held.pins(Path::new(real)) && !nodes.shaped(&held, chain, Path::new(real), there),
        !nodes.shaped(&held, &other, Path::new(&elsewhere), there),
    ]
}

#[test]
fn a_fixed_place_and_each_entry_of_a_fixed_folder_stays_but_may_be_written_and_made() {
    let top = [PROJECT, ROOT];
    let within = [COPIES, PROJECT, ROOT];
    for (real, chain) in [
        ("/p/notes", &top[..]),
        ("/p/copies", &top),
        ("/p/Copies", &top),
        ("/p/copies/one", &within),
    ] {
        assert_eq!(moved(real, chain, true), [false; 2], "{real}");
        assert_eq!(
            moved(real, chain, false),
            [true; 2],
            "{real} made by a move"
        );
        assert_eq!(written(real, chain), [true; 2], "{real}");
    }
    for (real, chain) in [
        ("/p/notes/one", &within[..]),
        ("/p/copies/one/file", &[INNER, COPIES, PROJECT, ROOT]),
        ("/p/other", &top),
    ] {
        assert_eq!(moved(real, chain, true), [true; 2], "{real}");
    }
}

#[test]
fn a_folder_above_a_held_beginning_or_a_fixed_place_moves_nowhere() {
    let held = held();
    for path in ["/", "/p", "/p/.git"] {
        assert!(held.pins(Path::new(path)), "{path}");
    }
    let nodes = nodes();
    for node in [ROOT, PROJECT, GIT] {
        assert!(nodes.pins(Some(node), &[]), "{node:?}");
    }
    assert!(!held.pins(Path::new("/p/src")));
}

/// Held places whose folder is not there, or which are not in the form the guard compares, are
/// refused, as are a beginning no name could be told by and a freed name under no held beginning.
#[test]
fn held_shapes_that_could_hold_nothing_are_refused() {
    let map = [("/", ROOT), ("/p", PROJECT), ("/p/.git", GIT)];
    let stat = |path: &Path| -> io::Result<Option<Node>> {
        let found = map.iter().find(|(at, _)| Path::new(at) == path);
        Ok(found.map(|(_, node)| *node))
    };
    let shaped = |name: &str, path: &str| {
        let list = vec![PathBuf::from(path)];
        let mut held = Held::default();
        match name {
            "begun" => held.begun = list,
            "fixed" => held.fixed = list,
            "fixed_in" => held.fixed_in = list,
            _ => {
                held.begun = vec!["/p/.git/aside-".into()];
                held.freed = list;
            }
        }
        HeldNodes::taken(&held, stat).is_ok()
    };
    for (name, path, taken) in [
        ("begun", "/p/.git/aside-", true),
        ("begun", "/p/gone/aside-", false),
        ("begun", "p/.git/aside-", false),
        ("begun", "/p/.git/\u{e9}-", false),
        ("fixed", "/p/notes", true),
        ("fixed", "/p/gone/notes", false),
        ("fixed_in", "/", false),
        ("freed", "/p/.git/aside-kept-/kept", true),
        ("freed", "/p/.git/other-/kept", false),
        ("freed", "/p/other/aside-/kept", false),
        ("freed", "/kept", false),
    ] {
        assert_eq!(shaped(name, path), taken, "{name} {path}");
    }
}

#[test]
fn what_holds_by_shape_is_not_empty() {
    assert!(Held::default().is_empty());
    for held in [
        Held {
            begun: vec!["/p/a".into()],
            ..Held::default()
        },
        Held {
            fixed: vec!["/p/a".into()],
            ..Held::default()
        },
        Held {
            fixed_in: vec!["/p/a".into()],
            ..Held::default()
        },
    ] {
        assert!(!held.is_empty());
    }
}
