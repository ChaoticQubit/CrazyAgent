use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use sdk::generated::agents::{Agent, Provide};

use super::putback_tests::{Thing, commit, file, finished, on_disk, put};
use super::settle_tests::{activity, leftovers, stopped_at};
use crate::agents::tests::{Case, PLUGIN};

const IGNORES: &str = ".env\nlogs/\nnode_modules/\ntarget/\nlink\n*.bin\n";

/// A project that ignores some files, and an agent that changed one git tracks.
fn ignoring() -> (Case, Agent, PathBuf) {
    let case = Case::new();
    put(&case.project, ".gitignore", IGNORES);
    commit(&case);
    let (agent, copy) = finished(&case);
    put(&copy, "kept.txt", "the agent's\n");
    (case, agent, copy)
}

fn discard(case: &Case, agent: &Agent) -> Result<(), String> {
    let shown = case.caps.diff(PLUGIN, agent.id.clone(), 0);
    let tree = shown.expect("a diff").tree;
    let done = case.caps.discard(PLUGIN, agent.id.clone(), tree);
    done.map_err(|refusal| format!("{refusal:?}"))
}

fn restore(case: &Case, agent: &Agent) {
    let restored = case.caps.restore(PLUGIN, agent.id.clone());
    restored.expect("restored");
}

fn without_made(mut all: BTreeMap<PathBuf, Thing>) -> BTreeMap<PathBuf, Thing> {
    all.retain(|path, _| {
        !["node_modules", "target"]
            .map(Path::new)
            .iter()
            .any(|made| path.ancestors().any(|folder| folder.ends_with(made)))
    });
    all
}

#[test]
fn a_restored_agent_has_the_files_git_ignores_again_but_not_what_tools_make() {
    let (case, agent, copy) = ignoring();
    put(&copy, ".env", "KEY=mine\n");
    put(&copy, "logs/deep/one.log", "a log\n");
    put(&copy, "logs/node_modules/made.js", "made\n");
    put(&copy, "node_modules/tool/index.js", "made\n");
    put(&copy, "app/target/debug/app", "made\n");
    symlink("kept.txt", copy.join("link")).expect("a link");
    for round in 0..2 {
        let had = without_made(on_disk(&copy));
        discard(&case, &agent).expect("discarded");
        assert!(!copy.exists(), "{round}");
        restore(&case, &agent);
        let now = on_disk(&copy);
        assert_eq!(now[Path::new(".env")], file("KEY=mine\n"));
        assert_eq!(without_made(now.clone()), now, "{round}");
        for (path, thing) in had {
            let made = !now.contains_key(&path);
            assert!(!made || thing == Thing::Folder, "{round} {path:?}");
            assert!(made || now[&path] == thing, "{round} {path:?}");
        }
        assert_eq!(leftovers(&case), Vec::<PathBuf>::new(), "{round}");
    }
}

#[test]
fn the_smallest_ignored_files_are_kept_when_all_of_them_are_too_much() {
    let (case, agent, copy) = ignoring();
    let large = fs::File::create(copy.join("large.bin")).expect("made");
    large.set_len(65 * 1024 * 1024).expect("sized");
    put(&copy, "small.bin", "small\n");
    discard(&case, &agent).expect("discarded");
    restore(&case, &agent);
    assert!(!copy.join("large.bin").exists());
    let small = fs::read_to_string(copy.join("small.bin"));
    assert_eq!(small.expect("kept"), "small\n");
}

#[test]
fn ignored_files_that_cannot_be_set_aside_stop_the_discard_with_the_copy_whole() {
    let (case, agent, copy) = ignoring();
    put(&copy, ".env", "KEY=mine\n");
    put(&copy, "logs/one.log", "a log\n");
    let had = on_disk(&copy);
    let place = case
        .project
        .join(format!(".git/crazyagent-ignored-{}", agent.id));
    fs::write(&place, "in the way").expect("in the way");
    let refused = discard(&case, &agent).expect_err("refused");
    assert!(
        refused.contains("agents_ignored_files_not_kept"),
        "{refused}"
    );
    assert_eq!(on_disk(&copy), had);
    fs::remove_file(place).expect("removed");
    discard(&case, &agent).expect("the agent is still open");
}

#[test]
fn an_ignored_file_whose_place_is_taken_at_a_restore_is_named() {
    let (case, agent, copy) = ignoring();
    put(&copy, "logs/one.log", "a log\n");
    discard(&case, &agent).expect("discarded");
    let place = format!(".git/crazyagent-ignored-{}", agent.id);
    put(
        &case.project.join(&place).join("1"),
        "kept.txt",
        "another\n",
    );
    restore(&case, &agent);
    assert_eq!(on_disk(&copy)[Path::new("kept.txt")], file("the agent's\n"));
    assert_eq!(on_disk(&copy)[Path::new("logs/one.log")], file("a log\n"));
    let other = fs::read_to_string(case.project.join(&place).join("1/kept.txt"));
    assert_eq!(other.expect("still there"), "another\n");
    let rows = activity(&case);
    let told = rows
        .iter()
        .any(|(kind, text)| kind == "files_left" && text.contains(&place));
    assert!(told, "{rows:?}");
}

#[test]
fn a_discard_stopped_part_way_leaves_the_agent_open_with_its_ignored_files() {
    let (mut case, agent, copy) = ignoring();
    put(&copy, ".env", "KEY=mine\n");
    put(&copy, "logs/one.log", "a log\n");
    let had = on_disk(&copy);
    let (_, ended) = stopped_at(1, || discard(&case, &agent));
    assert!(ended.is_none());
    assert_ne!(on_disk(&copy), had);
    case.caps = case.restarted();
    assert_eq!(on_disk(&copy), had);
    assert_eq!(leftovers(&case), Vec::<PathBuf>::new());
    discard(&case, &agent).expect("the agent is still open");
    restore(&case, &agent);
    assert_eq!(on_disk(&copy), had);
}
