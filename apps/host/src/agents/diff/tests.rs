use std::fs;

use sdk::Refusal;
use sdk::generated::agents::{Agent, Diff, DiffStatus, Provide};

use super::super::tests::{Case, PLUGIN};

fn ready(case: &Case) -> Agent {
    let agent = case.start().expect("started");
    case.printed(&agent, "ready");
    agent
}

fn page(case: &Case, agent: &Agent, after: u32) -> Diff {
    case.caps
        .diff(PLUGIN, agent.id.clone(), after)
        .expect("a diff page")
}

fn every_page(case: &Case, agent: &Agent) -> Vec<Diff> {
    let first = page(case, agent, 0);
    let rest = (1..first.pages).map(|after| page(case, agent, after));
    std::iter::once(first.clone()).chain(rest).collect()
}

fn named(diff: &Diff) -> &str {
    let file = diff.files.first().expect("a page shows a file");
    file.new_path
        .as_deref()
        .or(file.old_path.as_deref())
        .expect("a path")
}

#[test]
fn the_diff_shows_uncommitted_files_and_accept_lands_what_it_showed() {
    let case = Case::new();
    let agent = ready(&case);
    let pages = every_page(&case, &agent);
    let mut names: Vec<&str> = pages.iter().map(named).collect();
    names.sort_unstable();
    assert_eq!(names, ["added.txt", "kept.txt", "task.json"]);
    let changed = pages.iter().find(|page| named(page) == "kept.txt");
    let text = String::from_utf8_lossy(&changed.expect("kept").lines).into_owned();
    assert!(text.starts_with("@.@@ -1,1 +1,1 @@\n"), "{text}");
    assert!(text.contains("-.first\n+.changed\n"), "{text}");
    assert!(pages.iter().all(|page| page.total == 3 && !page.cut));
    let past = case.caps.diff(PLUGIN, agent.id.clone(), pages[0].pages);
    assert_eq!(
        past,
        Err(Refusal::Rejected {
            code: "agents_after_invalid".into()
        })
    );
    case.caps
        .accept(
            PLUGIN,
            agent.id.clone(),
            pages[0].tree.clone(),
            "agent: work".into(),
        )
        .expect("accepted");
    assert_eq!(page(&case, &agent, 0).tree, "");
}

#[test]
fn accept_refuses_changes_made_after_the_diff_was_read() {
    let case = Case::new();
    let agent = ready(&case);
    let read = page(&case, &agent, 0).tree;
    fs::write(case.worktree(&agent).join("late.txt"), "late\n").expect("a late file");
    let refused = case
        .caps
        .accept(PLUGIN, agent.id.clone(), read.clone(), "agent: work".into());
    assert_eq!(
        refused,
        Err(Refusal::Failed {
            code: "agents_changes_moved".into()
        })
    );
    assert!(!case.project.join("late.txt").exists());
    assert!(!case.project.join("added.txt").exists());
    let again = page(&case, &agent, 0);
    assert_ne!(again.tree, read);
    case.caps
        .accept(PLUGIN, agent.id.clone(), again.tree, "agent: work".into())
        .expect("accepted");
    assert!(case.project.join("late.txt").exists());
}

#[test]
fn binary_renamed_and_long_files_are_named_as_such_and_a_huge_diff_is_not_accepted() {
    let case = Case::new();
    let agent = ready(&case);
    let copy = case.worktree(&agent);
    fs::write(copy.join("blob.bin"), [0u8, 1, 2, 0]).expect("a binary file");
    fs::rename(copy.join("kept.txt"), copy.join("moved.txt")).expect("renamed");
    fs::write(copy.join("moved.txt"), "first\n").expect("same text");
    let long: String = (0..2000).map(|at| format!("line {at}\n")).collect();
    fs::write(copy.join("long.txt"), long).expect("a long file");
    let pages = every_page(&case, &agent);
    let of = |name: &str| pages.iter().filter(|page| named(page) == name).count();
    let file = |name: &str| {
        let found = pages.iter().find(|page| named(page) == name);
        found.expect("listed").files[0].clone()
    };
    assert!(file("blob.bin").binary);
    assert_eq!(file("moved.txt").status, DiffStatus::Renamed);
    assert_eq!(file("moved.txt").old_path.as_deref(), Some("kept.txt"));
    assert!(of("long.txt") > 1);
    assert!(pages.iter().any(|page| page.continued));
    let huge = "x".repeat(100).repeat(50_000);
    let huge: String = huge
        .as_bytes()
        .chunks(100)
        .map(|chunk| format!("{}\n", String::from_utf8_lossy(chunk)))
        .collect();
    fs::write(copy.join("huge.txt"), huge).expect("a huge file");
    let first = page(&case, &agent, 0);
    assert!(first.cut && first.lines.is_empty());
    assert_eq!((first.total, first.pages), (7, 1));
    let names: Vec<&str> = first
        .files
        .iter()
        .filter_map(|file| file.new_path.as_deref().or(file.old_path.as_deref()))
        .collect();
    assert_eq!(
        names,
        [
            "added.txt",
            "blob.bin",
            "huge.txt",
            "kept.txt",
            "long.txt",
            "moved.txt",
            "task.json"
        ]
    );
    assert_eq!(
        case.caps
            .accept(PLUGIN, agent.id.clone(), first.tree, "agent: work".into()),
        Err(Refusal::Failed {
            code: "agents_changes_too_large".into()
        })
    );
}

#[test]
fn a_refused_start_leaves_no_agent_copy_or_branch() {
    let case = Case::new();
    let refused = case
        .caps
        .start(PLUGIN, "p1".into(), "codex".into(), "task".into());
    assert_eq!(
        refused,
        Err(Refusal::Failed {
            code: "exec_program_missing".into()
        })
    );
    let listed = case.caps.list(PLUGIN, "p1".into(), 0).expect("list");
    assert!(listed.items.is_empty());
    assert!(
        case.caps
            .leftovers(PLUGIN, "p1".into(), 0)
            .expect("leftovers")
            .items
            .is_empty()
    );
    assert_eq!(
        case.caps
            .branches(PLUGIN, "p1".into())
            .expect("branches")
            .items,
        ["main"]
    );
}

#[test]
fn a_list_stops_at_the_bus_bound_and_says_more_follow() {
    let (first, more) = super::super::page::paged((0..70).collect(), 0);
    assert_eq!((first.len(), more), (64, true));
    let (rest, more) = super::super::page::paged((0..70).collect(), 64);
    assert_eq!((rest.len(), more), (6, false));
}

mod whole;

#[test]
fn a_link_target_longer_than_a_path_is_left_out_and_the_next_one_is_read() {
    let long = "t".repeat(landing::PATH_BYTES_MAX + 1);
    let printed = format!("aa blob {}\n{long}\nbb blob 3\n../\n", long.len());
    let mut rest = printed.as_bytes();
    let read = ["aa", "bb"].map(|oid| super::blob(&mut rest, oid).map(<[u8]>::to_vec));
    assert_eq!(read, [None, Some(b"../".to_vec())]);
}
