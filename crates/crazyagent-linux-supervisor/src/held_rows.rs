use crate::rules::{Held, HeldNodes, Node};
use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};

const HOME: Node = (1, 10);
const SKILLS: Node = (1, 11);
const SYSTEM: Node = (1, 12);
const OWNERS: Node = (1, 13);

/// An agent home whose `skills` folder is held whole but for `.system`.
fn skills() -> Held {
    Held {
        trees: vec![PathBuf::from("/h/skills")],
        openings: vec![PathBuf::from("/h/skills/.system")],
        ..Held::default()
    }
}

fn skill_nodes() -> HeldNodes {
    let map = [("/", (1, 2)), ("/h", HOME), ("/h/skills", SKILLS)];
    let stat = |path: &Path| {
        let found = map.iter().find(|(at, _)| Path::new(at) == path);
        Ok(found.map(|(_, node)| *node))
    };
    HeldNodes::taken(&skills(), stat).unwrap()
}

/// Whether the names and the nodes both let a target be changed. Inputs: its real path, its node
/// and the nodes of its folder and each one above, nearest first.
fn open(real: &str, target: Option<Node>, chain: &[Node]) -> [bool; 2] {
    let (held, nodes) = (skills(), skill_nodes());
    let real = Path::new(real);
    let chain = nodes.entered(chain, real);
    [!held.holds(real), !nodes.holds(target, &chain)]
}

#[test]
fn a_held_tree_leaves_its_one_opening_free_and_nothing_beside_it() {
    let top = [SKILLS, HOME, (1, 2)];
    let within = [SYSTEM, SKILLS, HOME, (1, 2)];
    for (real, target, chain) in [
        ("/h/skills/.system", None, &top[..]),
        ("/h/skills/.system", Some(SYSTEM), &top),
        ("/h/skills/.system/one", None, &within),
        ("/h/skills/.system/one", Some((1, 20)), &within),
        (
            "/h/skills/.system/one/SKILL.md",
            Some((1, 21)),
            &[(1, 20), SYSTEM, SKILLS, HOME, (1, 2)],
        ),
    ] {
        assert_eq!(open(real, target, chain), [true; 2], "{real}");
    }
    for (real, target, chain) in [
        ("/h/skills", Some(SKILLS), &top[1..]),
        ("/h/skills/mine", None, &top),
        ("/h/skills/.systems", None, &top),
        ("/h/skills/.SYSTEM", None, &top),
        (
            "/h/skills/owners/.system",
            None,
            &[OWNERS, SKILLS, HOME, (1, 2)],
        ),
        (
            "/h/skills/owners/SKILL.md",
            Some((1, 30)),
            &[OWNERS, SKILLS, HOME, (1, 2)],
        ),
    ] {
        assert_eq!(open(real, target, chain), [false; 2], "{real}");
    }
}

#[test]
fn an_opening_moves_away_and_the_tree_around_it_does_not() {
    let held = skills();
    assert!(!held.pins(Path::new("/h/skills/.system")));
    for path in ["/h/skills", "/h", "/h/skills/owners"] {
        assert!(held.pins(Path::new(path)), "{path}");
    }
}

/// A path another held name covers stays held inside an opening, and an opening outside every held
/// tree opens nothing.
#[test]
fn an_opening_frees_only_the_tree_it_lies_in() {
    let mut held = skills();
    held.entries.push("/h/skills/.system/kept".into());
    held.trees.push("/h/skills/.system/whole".into());
    held.trees.push("/h/rules".into());
    for path in [
        "/h/skills/.system/kept",
        "/h/skills/.system/whole/file",
        "/h/rules/.system",
    ] {
        assert!(held.holds(Path::new(path)), "{path}");
    }
    assert!(!held.holds(Path::new("/h/skills/.system/free")));
}

/// A held folder that is not there when the nodes are taken, on a filesystem of its own.
fn late() -> HeldNodes {
    let held = Held {
        entries: vec!["/h/settings.json".into(), "/h/.cargo".into()],
        trees: vec!["/h/agents".into()],
        ..Held::default()
    };
    let map = [("/", (1, 2)), ("/h", HOME)];
    let stat = |path: &Path| {
        let found = map.iter().find(|(at, _)| Path::new(at) == path);
        Ok(found.map(|(_, node)| *node))
    };
    HeldNodes::taken(&held, stat).unwrap()
}

#[test]
fn a_held_name_made_after_the_start_is_kept_under_every_spelling() {
    let nodes = late();
    let made: [(&str, Node); 3] = [
        ("settings.json", (1, 40)),
        ("agents", (1, 41)),
        (".cargo", (1, 42)),
    ];
    let now = |at: usize, name: &OsStr| -> io::Result<Option<Node>> {
        let here = |named: &&(&str, Node)| at < 2 && OsStr::new(named.0) == name;
        Ok(made.iter().find(here).map(|(_, node)| *node))
    };
    let top = [HOME, (1, 2)];
    assert!(nodes.late(Some((1, 40)), &top, now), "the file");
    assert!(nodes.late(Some((1, 41)), &top, now), "the folder");
    let inside = [(1, 41), HOME, (1, 2)];
    assert!(nodes.late(None, &inside, now), "a new name in the folder");
    assert!(nodes.late(Some((1, 50)), &inside, now), "a file in it");
    let cargo = [(1, 42), HOME, (1, 2)];
    assert!(!nodes.late(None, &cargo, now), "a held entry is no tree");
    assert!(!nodes.late(Some((1, 60)), &top, now), "a neighbour");
    assert!(!nodes.late(None, &top, now), "a name that is not there");
    let unread = |_: usize, _: &OsStr| -> io::Result<Option<Node>> {
        Err(io::ErrorKind::PermissionDenied.into())
    };
    assert!(nodes.late(Some((1, 60)), &top, unread), "a failed read");
}

#[test]
fn a_held_tree_known_from_the_start_keeps_its_opening_when_names_are_read_again() {
    let nodes = skill_nodes();
    let now = |at: usize, name: &OsStr| -> io::Result<Option<Node>> {
        assert_eq!((at, name), (1, OsStr::new("skills")));
        Ok(Some(SKILLS))
    };
    let within = [SKILLS, HOME, (1, 2)];
    assert!(!nodes.late(None, &within, now));
}

/// The rule over a real folder that folds case, as macOS makes them: every spelling the folder
/// reads as the held name is kept, one that names another file is not.
#[cfg(target_os = "macos")]
#[test]
fn a_real_folder_that_folds_case_reads_no_spelling_past_the_rule() {
    use std::fs;
    use std::os::unix::fs::MetadataExt;

    let folder = std::env::temp_dir().canonicalize().unwrap();
    let folder = folder.join(format!("held-rows-{}", std::process::id()));
    fs::create_dir(&folder).unwrap();
    let node = |path: &Path| match fs::symlink_metadata(path) {
        Ok(stat) => Ok(Some((stat.dev(), stat.ino()))),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    };
    let held = Held {
        entries: vec![folder.join("settings.json")],
        ..Held::default()
    };
    let nodes = HeldNodes::taken(&held, node).unwrap();
    fs::write(folder.join("settings.json"), "x").unwrap();
    fs::write(folder.join("other.json"), "x").unwrap();
    let chain = [node(&folder).unwrap().unwrap()];
    let now = |at: usize, name: &OsStr| {
        assert_eq!(at, 0);
        node(&folder.join(name))
    };
    let kept = ["settings.json", "SETTINGS.json", "\u{17f}ettings.json"].map(|spelled| {
        let target = node(&folder.join(spelled)).unwrap();
        (target.is_some(), nodes.late(target, &chain, now))
    });
    let other = node(&folder.join("other.json")).unwrap();
    let free = nodes.late(other, &chain, now);
    fs::remove_dir_all(&folder).unwrap();
    assert_eq!(kept, [(true, true); 3]);
    assert!(other.is_some() && !free);
}

/// A held name is known by its folder and its spelling before anything has the name, in any letter
/// case, and the same name in another folder is free.
#[test]
fn a_held_name_nothing_has_yet_is_known_by_its_folder_whatever_path_reached_it() {
    let nodes = late();
    for name in [
        "settings.json",
        "SETTINGS.json",
        "settings.json. ",
        "agents",
    ] {
        assert!(nodes.named(HOME, OsStr::new(name)), "{name}");
        assert!(!nodes.named((1, 11), OsStr::new(name)), "{name} elsewhere");
        assert!(
            !nodes.named((2, 10), OsStr::new(name)),
            "{name} on another disk"
        );
    }
    for free in ["settings", "notes", "agents2"] {
        assert!(!nodes.named(HOME, OsStr::new(free)), "{free}");
    }
    assert!(
        !skill_nodes().named(SKILLS, OsStr::new(".system")),
        "an opening"
    );
}

#[test]
fn a_folder_leads_up_only_when_its_chain_ends_at_the_root() {
    let nodes = skill_nodes();
    assert_eq!(nodes.root, (1, 2));
    assert!(nodes.leads_up(&[SYSTEM, SKILLS, HOME, (1, 2)]));
    assert!(nodes.leads_up(&[(1, 2)]));
    for chain in [&[OWNERS][..], &[OWNERS, SKILLS], &[OWNERS, (2, 2)], &[]] {
        assert!(!nodes.leads_up(chain), "{chain:?}");
    }
}

/// A file that a held name came to be after the start is held under each other name it has.
#[test]
fn a_file_a_held_name_is_now_is_held_by_its_other_names() {
    let mut held = skills();
    held.entries.push("/h/settings.json".into());
    let now = |path: &Path| -> io::Result<Option<Node>> {
        Ok((path == Path::new("/h/settings.json")).then_some((1, 40)))
    };
    assert!(held.linked((1, 40), now));
    assert!(!held.linked((1, 41), now), "a file no held name is");
    let unread =
        |_: &Path| -> io::Result<Option<Node>> { Err(io::ErrorKind::PermissionDenied.into()) };
    assert!(held.linked((1, 41), unread), "a failed read");
    assert!(!Held::default().linked((1, 40), unread));
}
