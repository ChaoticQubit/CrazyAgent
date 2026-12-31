use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};

use kernel_processes::exec::Said;
use sdk::generated::agents::{Agent, Provide};

use super::ignored::{ignored_since, unopened};
use super::large::tests::{NOT_KEPT, SOON, UNREAD, code};
use super::putback_tests::{Thing, commit, file, finished, on_disk, put};
use super::settle_tests::{activity, leftovers, stopped_at};
use super::steps::acting;
use crate::agents::AgentCaps;
use crate::agents::tests::{Case, PLUGIN, git};
use kernel_storage::folder::Below;

const IGNORES: &str = ".env\nlogs/\nnode_modules/\ntarget/\nlink\n*.bin\nwarning*\n";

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

fn without(case: &Case, agent: &Agent, tree: &str, files: &[String]) -> Result<(), String> {
    let (id, files) = (agent.id.clone(), files.to_vec());
    let done = case.caps.discard_without(PLUGIN, id, tree.into(), files);
    done.map_err(|refusal| format!("{refusal:?}"))
}

/// The lines of what the last refused discard does not keep.
fn unkept(case: &Case, agent: &Agent) -> Vec<String> {
    let unkept = case.caps.unkept(PLUGIN, agent.id.clone());
    unkept.expect("a list").files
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
fn the_largest_ignored_files_are_named_when_all_of_them_are_too_much() {
    let (case, agent, copy) = ignoring();
    let large = fs::File::create(copy.join("large.bin")).expect("made");
    large.set_len(65 * 1024 * 1024).expect("sized");
    put(&copy, "small.bin", "small\n");
    let tree = case.caps.diff(PLUGIN, agent.id.clone(), 0);
    let tree = tree.expect("a diff").tree;
    discard(&case, &agent).expect_err("refused");
    assert!(copy.join("large.bin").exists() && copy.join("small.bin").exists());
    let files = unkept(&case, &agent);
    let line = "large.bin (over the 64 MB or 4,096 files that are kept of what Git ignores)";
    assert_eq!(files, [line]);
    without(&case, &agent, &tree, &files).expect("discarded");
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

/// An agent with three ignored files, and what its copy holds.
fn with_ignored_files() -> (Case, Agent, PathBuf, BTreeMap<PathBuf, Thing>) {
    let (case, agent, copy) = ignoring();
    put(&copy, ".env", "KEY=mine\n");
    put(&copy, "logs/one.log", "a log\n");
    put(&copy, "logs/deep/two.log", "another\n");
    let had = on_disk(&copy);
    (case, agent, copy, had)
}

#[test]
fn a_restore_stopped_at_any_point_ends_with_every_file_in_the_copy() {
    let (mut case, agent, copy, had) = with_ignored_files();
    discard(&case, &agent).expect("discarded");
    let (points, _) = stopped_at(usize::MAX, || restore(&case, &agent));
    assert_eq!(
        points[..4],
        ["copy removed", "copy begun", "copy made", "restored"]
    );
    assert_eq!(points[4..], ["ignored file back"; 3]);
    for number in 1..=points.len() {
        discard(&case, &agent).expect("discarded");
        let (_, ended) = stopped_at(number, || restore(&case, &agent));
        assert!(ended.is_none(), "{number}");
        case.caps = case.restarted();
        if number <= 3 {
            restore(&case, &agent);
        }
        assert_eq!(on_disk(&copy), had, "{number}");
        assert_eq!(leftovers(&case), Vec::<PathBuf>::new(), "{number}");
    }
}

#[test]
fn a_restore_whose_record_cannot_be_saved_can_be_tried_again() {
    let (mut case, agent, copy, had) = with_ignored_files();
    discard(&case, &agent).expect("discarded");
    let records = case.records_folder();
    let rights = |folder: &Path, mode| {
        fs::set_permissions(folder, fs::Permissions::from_mode(mode)).expect("mode");
    };
    let shuts = {
        let records = records.clone();
        move |point: &str| {
            if point == "copy made" {
                rights(&records, 0o500);
            }
        }
    };
    let id = agent.id.clone();
    let refused = acting(shuts, || case.caps.restore(PLUGIN, id)).expect_err("refused");
    rights(&records, 0o700);
    let refused = format!("{refused:?}");
    assert!(refused.contains("agents_record_write_failed"), "{refused}");
    assert!(!copy.exists());
    case.caps = case.restarted();
    restore(&case, &agent);
    assert_eq!(on_disk(&copy), had);
    assert_eq!(leftovers(&case), Vec::<PathBuf>::new());
}

#[test]
fn a_restore_that_cannot_drop_its_ref_is_done_and_can_be_discarded_again() {
    let (case, agent, copy, had) = with_ignored_files();
    discard(&case, &agent).expect("discarded");
    let refs = case.project.join(".git/refs/landing/discarded");
    let mut held = fs::read_dir(refs).expect("refs");
    let held = held.next().expect("one").expect("a ref").path();
    let lock = held.with_extension("lock");
    fs::write(&lock, "").expect("held");
    restore(&case, &agent);
    assert_eq!(on_disk(&copy), had);
    assert!(held.exists());
    fs::remove_file(lock).expect("released");
    put(&copy, "kept.txt", "more of the agent's\n");
    let had = on_disk(&copy);
    discard(&case, &agent).expect("discarded again");
    restore(&case, &agent);
    assert_eq!(on_disk(&copy), had);
    assert!(!held.exists());
}

/// Gives a folder or file of a copy a mode.
fn give(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).expect("a mode");
}

fn mode_of(path: &Path) -> u32 {
    let found = fs::symlink_metadata(path).expect("there");
    found.permissions().mode() & 0o7777
}

/// The folders of a copy that are closed to their owner in one way or another, those further
/// in first.
const SHUT: [(&str, u32); 4] = [
    ("logs/deep/closed", 0o000),
    ("logs/deep", 0o500),
    ("logs", 0o555),
    ("private", 0o000),
];

/// An agent with ignored files in folders it closed, one of them not ignored, and what its
/// copy holds.
fn with_shut_folders() -> (Case, Agent, PathBuf, BTreeMap<PathBuf, Thing>) {
    let (case, agent, copy, _) = with_ignored_files();
    put(&copy, "logs/deep/closed/three.log", "closed\n");
    put(&copy, "private/notes", "closed too\n");
    let had = on_disk(&copy);
    for (folder, mode) in SHUT {
        give(&copy.join(folder), mode);
    }
    (case, agent, copy, had)
}

/// Checks that the closed folders are as they were, opens them and checks every file.
fn all_there(copy: &Path, had: &BTreeMap<PathBuf, Thing>, told: &str) {
    for (folder, mode) in SHUT.iter().rev() {
        let path = copy.join(folder);
        assert_eq!(mode_of(&path), *mode, "{told} {folder}");
        give(&path, 0o755);
    }
    assert_eq!(on_disk(copy), *had, "{told}");
    for (folder, mode) in SHUT {
        give(&copy.join(folder), mode);
    }
}

#[test]
fn ignored_files_in_closed_folders_come_back_with_the_folders_as_they_were() {
    let (case, agent, copy, had) = with_shut_folders();
    put(&copy, "node_modules/one/index.js", "made again\n");
    give(&copy.join("node_modules/one"), 0o500);
    discard(&case, &agent).expect("discarded");
    assert!(!copy.exists());
    restore(&case, &agent);
    all_there(&copy, &had, "restored");
    assert_eq!(leftovers(&case), Vec::<PathBuf>::new());
    for (folder, _) in SHUT.iter().rev() {
        give(&copy.join(folder), 0o755);
    }
}

#[test]
fn a_discard_of_closed_folders_stopped_at_any_point_leaves_them_as_they_were() {
    let (mut case, agent, copy, had) = with_shut_folders();
    let (points, _) = stopped_at(usize::MAX, || discard(&case, &agent));
    restore(&case, &agent);
    assert_eq!(points[..5], ["ignored file out"; 5]);
    assert_eq!(points[5..], ["copy removed"]);
    for number in 1..=5 {
        let (_, ended) = stopped_at(number, || discard(&case, &agent));
        assert!(ended.is_none(), "{number}");
        case.caps = case.restarted();
        all_there(&copy, &had, &number.to_string());
        assert_eq!(leftovers(&case), Vec::<PathBuf>::new(), "{number}");
    }
}

#[test]
fn a_file_left_aside_comes_back_into_folders_that_are_closed_inside_each_other() {
    let (mut case, agent, copy, had) = with_ignored_files();
    let (outer, inner) = (copy.join("logs"), copy.join("logs/deep"));
    give(&inner, 0o000);
    give(&outer, 0o000);
    discard(&case, &agent).expect("discarded");
    let taken = {
        let copy = copy.clone();
        move |point: &str| {
            if point == "copy made" {
                put(&copy, "logs/deep/two.log", "in the way\n");
            }
        }
    };
    acting(taken, || restore(&case, &agent));
    let modes = || {
        let outside = mode_of(&outer);
        give(&outer, 0o755);
        let inside = mode_of(&inner);
        give(&outer, outside);
        (outside, inside)
    };
    assert_eq!(modes(), (0o000, 0o000));
    give(&outer, 0o755);
    give(&inner, 0o755);
    fs::remove_file(inner.join("two.log")).expect("out of the way");
    give(&inner, 0o000);
    give(&outer, 0o000);
    case.caps = case.restarted();
    let after = modes();
    give(&outer, 0o755);
    give(&inner, 0o755);
    assert_eq!(on_disk(&copy), had);
    assert_eq!(after, (0o000, 0o000));
    assert_eq!(leftovers(&case), Vec::<PathBuf>::new());
}

#[test]
fn an_ignored_file_that_cannot_be_moved_is_named_and_the_copy_stays_whole() {
    let (case, agent, copy, had) = with_shut_folders();
    let place = format!(".git/crazyagent-ignored-{}/1", agent.id);
    let place = case.project.join(place);
    let shuts = {
        let place = place.clone();
        move |point: &str| {
            if point == "ignored file out" && !place.join("private").exists() {
                give(&place, 0o500);
            }
        }
    };
    let refused = acting(shuts, || discard(&case, &agent)).expect_err("refused");
    assert!(
        refused.contains("agents_ignored_files_not_kept"),
        "{refused}"
    );
    let lost = unkept(&case, &agent);
    assert!(!lost.is_empty());
    for line in lost {
        assert!(
            line.ends_with(" (no permission to open or move it)"),
            "{line}"
        );
    }
    if place.exists() {
        give(&place, 0o700);
    }
    let caps = case.restarted();
    drop(caps);
    all_there(&copy, &had, "refused");
    discard(&case, &agent).expect("the agent is still open");
    assert!(case.caps.held().unkept.is_empty());
}

#[test]
fn a_folder_with_too_many_files_to_look_through_is_named_once() {
    let (mut case, agent, copy) = ignoring();
    case.caps.git_limits.copy_within = SOON;
    for folder in 0..3 {
        let folder = copy.join(format!("logs/{folder}"));
        fs::create_dir_all(&folder).expect("a folder");
        for number in 0..7_000 {
            fs::write(folder.join(number.to_string()), "").expect("a file");
        }
    }
    let refused = discard(&case, &agent).expect_err("refused");
    assert!(
        refused.contains("agents_ignored_files_not_kept"),
        "{refused}"
    );
    let line = "logs/ (too many files to look through, so not all of them are kept)";
    assert_eq!(unkept(&case, &agent), [line]);
}

/// An agent whose discard was refused because one folder holds too many files to look through.
fn refused_for_too_many() -> (Case, Agent, PathBuf, String) {
    let (mut case, agent, copy) = ignoring();
    case.caps.git_limits.copy_within = SOON;
    put(&copy, ".env", "KEY=mine\n");
    fs::create_dir_all(copy.join("logs")).expect("a folder");
    for number in 0..20_001 {
        let file = copy.join(format!("logs/{number}"));
        fs::write(file, "a longer line than the key\n").expect("a file");
    }
    discard(&case, &agent).expect_err("refused");
    let tree = case.caps.diff(PLUGIN, agent.id.clone(), 0);
    (case, agent, copy, tree.expect("a diff").tree)
}

#[test]
fn a_discard_goes_on_without_the_files_the_owner_read_and_no_others() {
    let (case, agent, copy, tree) = refused_for_too_many();
    let without = |case: &Case, files: &[String]| without(case, &agent, &tree, files);
    let read = unkept(&case, &agent);
    assert_eq!(read.len(), 1, "{read:?}");
    assert!(read[0].starts_with("logs/ ("), "{read:?}");
    for other in [vec![], vec!["logs/other".to_owned()]] {
        let refused = without(&case, &other).expect_err("not what was read");
        assert!(
            refused.contains("agents_ignored_files_not_kept"),
            "{refused}"
        );
        assert!(copy.join(".env").exists());
    }
    without(&case, &read).expect("discarded");
    assert!(!copy.exists());
    assert_eq!(unkept(&case, &agent), Vec::<String>::new());
    restore(&case, &agent);
    assert_eq!(on_disk(&copy)[Path::new(".env")], file("KEY=mine\n"));
    assert!(copy.join("logs").exists());
}

#[test]
fn a_restarted_host_shows_what_cannot_be_kept_again_before_it_goes_on() {
    let (mut case, agent, copy, tree) = refused_for_too_many();
    let read = case.caps.unkept(PLUGIN, agent.id.clone()).expect("a list");
    assert_eq!(read.files.len(), 1, "{:?}", read.files);
    assert!(read.files[0].starts_with("logs/ ("), "{:?}", read.files);
    case.caps = case.restarted();
    case.caps.git_limits.copy_within = SOON;
    let without = |case: &Case, tree: &str| {
        let (id, files) = (agent.id.clone(), read.files.clone());
        case.caps
            .discard_without(PLUGIN, id, tree.to_owned(), files)
    };
    without(&case, &tree).expect_err("read before the restart");
    assert!(copy.join(".env").exists());
    without(&case, &tree).expect("read again");
    assert!(!copy.exists());
}

/// What git says first when it cannot open a folder of a copy.
const SAID: &str = "warning: could not open directory '";

#[test]
fn an_ignored_file_named_as_git_warns_hides_no_other() {
    for first in [SAID, "a\nb.bin"] {
        let (case, agent, copy) = ignoring();
        for name in [first, SAID, "z.bin"] {
            put(&copy, name, "named so\n");
        }
        let had = on_disk(&copy);
        let record = AgentCaps::record(&case.caps.held(), &agent.id).expect("a record");
        let later = crate::agents::now_ms() + 60_000;
        for (moment, changed) in [(0, true), (later, false)] {
            let git = case.caps.git(&case.project);
            assert_eq!(ignored_since(&git, &record, moment), changed, "{first:?}");
        }
        discard(&case, &agent).expect("discarded");
        restore(&case, &agent);
        assert_eq!(on_disk(&copy), had, "{first:?}");
    }
}

#[test]
fn a_listing_that_can_be_read_two_ways_keeps_the_copy() {
    let denied = "': Permission denied\n";
    let shut = |copy: &Path, folder: &str| {
        put(copy, &format!("{folder}/one.bin"), "closed\n");
        give(&copy.join(folder), 0o000);
        copy.join(folder)
    };
    let ends_early = format!("shut/{denied}logs");
    let as_two = format!("plain/{denied}{SAID}other");
    let cases: [&[&str]; 4] = [
        &["a\u{1b}b"],
        &["a\nb"],
        &[&ends_early],
        &[&as_two, "other"],
    ];
    for folders in cases {
        let (case, agent, copy) = ignoring();
        put(&copy, "logs/one.log", "a log\n");
        put(&copy, "z.bin", "after it\n");
        let shut: Vec<_> = folders.iter().map(|folder| shut(&copy, folder)).collect();
        let refused = discard(&case, &agent);
        assert!(copy.exists(), "{folders:?} the copy is gone");
        for folder in shut.iter().rev() {
            give(folder, 0o755);
        }
        let refused = refused.expect_err("refused");
        assert!(
            refused.contains("agents_ignored_files_not_kept"),
            "{folders:?} {refused}"
        );
        assert!(copy.join("z.bin").exists() && copy.join("logs/one.log").exists());
    }
}

#[test]
fn a_closed_folder_and_a_file_named_as_git_warns_of_it_are_both_kept() {
    let (case, agent, copy) = ignoring();
    let named = format!("{SAID}shut/': Permission denied\nlogs/one.bin");
    put(&copy, &named, "named so\n");
    put(&copy, "logs/one.log", "a log\n");
    put(&copy, "shut/one.bin", "closed\n");
    let had = on_disk(&copy);
    give(&copy.join("shut"), 0o000);
    discard(&case, &agent).expect("discarded");
    assert!(!copy.exists());
    restore(&case, &agent);
    give(&copy.join("shut"), 0o755);
    assert_eq!(on_disk(&copy), had);
}

/// Git warns of something else than a closed folder, or of more folders than are kept of what it
/// says, so the list may lack a file and the copy stays.
#[test]
fn a_warning_that_names_no_closed_folder_or_is_cut_short_keeps_the_copy() {
    let (case, agent, copy) = ignoring();
    put(&copy, ".env", "KEY=mine\n");
    let refused = |case: &Case| {
        let refused = discard(case, &agent).expect_err("refused");
        assert!(
            refused.contains("agents_ignored_files_not_kept"),
            "{refused}"
        );
        assert!(copy.join(".env").exists());
    };
    git(&case.project, &["config", "core.fsyncObjectFiles", "true"]);
    refused(&case);
    git(
        &case.project,
        &["config", "--unset", "core.fsyncObjectFiles"],
    );
    let long = "n".repeat(240);
    let shut: Vec<PathBuf> = (0..kernel_processes::exec::SAID_BYTES_MAX / long.len())
        .map(|at| copy.join(format!("{at}{long}")))
        .collect();
    for folder in &shut {
        fs::create_dir(folder).expect("a folder");
        give(folder, 0o000);
    }
    let id = || agent.id.clone();
    assert_eq!(code(case.caps.diff(PLUGIN, id(), 0)), UNREAD);
    let unread = case.caps.discard(PLUGIN, id(), String::new());
    assert_eq!(code(unread), NOT_KEPT);
    assert!(copy.join(".env").exists());
    for folder in &shut {
        give(folder, 0o755);
    }
    discard(&case, &agent).expect("discarded");
}

#[test]
fn closed_folders_are_told_only_when_nothing_git_said_is_lost() {
    let folder = tempfile::tempdir().expect("a folder");
    let shut = folder.path().join("shut");
    fs::create_dir(&shut).expect("a folder");
    give(&shut, 0o000);
    let copy = Below::open(folder.path()).expect("open");
    let said = |whole| Said {
        data: format!("{SAID}shut/': Permission denied\n").into_bytes(),
        whole,
    };
    let told = [true, false].map(|whole| unopened(&copy, &said(whole)));
    give(&shut, 0o755);
    assert_eq!(told, [Some(vec![b"shut/".to_vec()]), None]);
}
