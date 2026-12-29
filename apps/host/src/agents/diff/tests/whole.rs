use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};

use sdk::Refusal;
use sdk::generated::agents::{Agent, Landing, LandingMode, Provide};

use super::super::super::tests::{Case, PLUGIN, git};
use super::{every_page, named, page, ready};

#[derive(Debug, PartialEq)]
enum Held {
    Link(PathBuf),
    File(u32, Vec<u8>),
}

/// Every file and link under `root` as the disk has it, git's and the host's folders aside.
fn on_disk(root: &Path) -> BTreeMap<OsString, Held> {
    let mut held = BTreeMap::new();
    let mut folders = vec![root.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(&folder).expect("a folder") {
            let entry = entry.expect("an entry");
            let name = entry.file_name();
            if folder == root && (name == ".git" || name == ".crazyagent") {
                continue;
            }
            let path = entry.path();
            let meta = fs::symlink_metadata(&path).expect("metadata");
            let key = path.strip_prefix(root).expect("inside").as_os_str().into();
            if meta.is_dir() {
                folders.push(path);
            } else if meta.is_symlink() {
                held.insert(key, Held::Link(fs::read_link(&path).expect("a link")));
            } else {
                let mode = meta.permissions().mode() & 0o111;
                held.insert(key, Held::File(mode, fs::read(&path).expect("a file")));
            }
        }
    }
    held
}

/// `bytes` of numbered lines.
fn text(bytes: usize) -> String {
    let mut text = String::with_capacity(bytes + 64);
    let mut at = 0;
    while text.len() < bytes {
        text.push_str(&format!("line {at} of a long file with words in it\n"));
        at += 1;
    }
    text
}

fn accept(case: &Case, agent: &Agent, tree: String) -> Result<String, Refusal> {
    case.caps
        .accept(PLUGIN, agent.id.clone(), tree, "agent: work".into())
        .map(|accepted| accepted.commit)
}

fn failed(code: &str) -> Refusal {
    Refusal::Failed { code: code.into() }
}

/// The added lines every page shows of one file, joined.
fn added(case: &Case, agent: &Agent, name: &str) -> String {
    let mut out = String::new();
    for page in every_page(case, agent) {
        assert!(!page.cut);
        if named(&page) != name {
            continue;
        }
        for row in String::from_utf8(page.lines).expect("text").split('\n') {
            if let Some(line) = row.strip_prefix("+.") {
                out.push_str(line);
                out.push('\n');
            }
        }
    }
    out
}

#[test]
fn a_two_mib_change_of_every_kind_is_listed_shown_and_landed_byte_for_byte() {
    let case = Case::new();
    let agent = ready(&case);
    let copy = case.worktree(&agent);
    let big = text(2 * 1024 * 1024);
    fs::write(copy.join("big.txt"), &big).expect("a big file");
    fs::write(
        copy.join("blob.bin"),
        [0u8, 159, 146, 150, 0, 255].repeat(4096),
    )
    .expect("binary");
    fs::write(copy.join("run.sh"), "#!/bin/sh\n").expect("a script");
    fs::set_permissions(copy.join("run.sh"), fs::Permissions::from_mode(0o755)).expect("mode");
    symlink("../nowhere/at all", copy.join("link")).expect("a link");
    fs::write(copy.join("bare.txt"), "no last newline").expect("a file");
    fs::write(copy.join("crlf.txt"), "one\r\ntwo\r\n").expect("a file");
    fs::create_dir_all(copy.join("deep/er")).expect("folders");
    let quoted = [
        "sp ace.txt",
        "ta\tb.txt",
        "qu\"ote.txt",
        "n\u{e9}.txt",
        "back\\slash.txt",
        "new\nline.txt",
        "deep/er/{a} [b] *.txt",
    ];
    for name in quoted {
        fs::write(copy.join(name), name).expect("a quoted name");
    }
    let tree = page(&case, &agent, 0).tree;
    assert_eq!(added(&case, &agent, "big.txt"), big);
    let mut listed = Vec::new();
    loop {
        let after = u32::try_from(listed.len()).expect("few");
        let list = case
            .caps
            .changes(PLUGIN, agent.id.clone(), after)
            .expect("changes");
        listed.extend(list.files.into_iter().map(|file| file.path));
        if listed.len() == list.total as usize {
            break;
        }
    }
    for name in quoted {
        assert!(
            listed.iter().any(|have| have == name),
            "{name:?} {listed:?}"
        );
    }
    let wanted = on_disk(&copy);
    accept(&case, &agent, tree).expect("accepted");
    assert_eq!(on_disk(&case.project), wanted);
}

#[test]
fn a_change_past_four_mib_is_named_in_full_and_accept_leaves_the_project() {
    let case = Case::new();
    let agent = ready(&case);
    let copy = case.worktree(&agent);
    fs::write(copy.join("huge.txt"), text(5 * 1024 * 1024)).expect("a huge file");
    fs::remove_file(copy.join("kept.txt")).expect("removed");
    symlink("huge.txt", copy.join("link")).expect("a link");
    let before = on_disk(&case.project);
    let first = page(&case, &agent, 0);
    assert!(first.cut && first.lines.is_empty());
    let link = first
        .files
        .iter()
        .find(|file| file.new_path.as_deref() == Some("link"))
        .expect("the link");
    assert_eq!(link.new_mode, Some(0o120000));
    assert_eq!(
        case.caps
            .changes(PLUGIN, agent.id.clone(), 0)
            .expect("changes")
            .total,
        first.total
    );
    assert_eq!(
        accept(&case, &agent, first.tree),
        Err(failed("agents_changes_too_large"))
    );
    assert_eq!(on_disk(&case.project), before);
}

#[test]
fn a_patch_with_more_hunks_than_are_read_is_never_shown_in_part() {
    let case = Case::new();
    let block = |mark: &str| format!("{mark}\n\n\n\n\n\n\n\n").repeat(landing::diff::HUNKS_MAX + 1);
    fs::write(case.project.join("many.txt"), block("0")).expect("a file");
    git(&case.project, &["add", "-A"]);
    git(&case.project, &["commit", "-qm", "many"]);
    let agent = ready(&case);
    fs::write(case.worktree(&agent).join("many.txt"), block("1")).expect("changed");
    let first = page(&case, &agent, 0);
    assert!(first.cut, "{} pages", first.pages);
    assert_eq!(
        accept(&case, &agent, first.tree),
        Err(failed("agents_changes_too_large"))
    );
}

#[test]
fn a_change_of_more_files_than_one_run_keeps_is_listed_and_landed() {
    let case = Case::new();
    let agent = ready(&case);
    let folder = case.worktree(&agent).join("many-files-in-one-folder");
    fs::create_dir(&folder).expect("a folder");
    let long = "n".repeat(190);
    for at in 0..3_600 {
        fs::write(folder.join(format!("{at:05}-{long}")), "x\n").expect("a file");
    }
    let first = page(&case, &agent, 0);
    assert_eq!(first.total, 3_603);
    assert_eq!(
        case.caps
            .changes(PLUGIN, agent.id.clone(), 0)
            .expect("changes")
            .total,
        3_603
    );
    accept(&case, &agent, first.tree).expect("accepted");
    assert_eq!(
        fs::read_dir(case.project.join("many-files-in-one-folder"))
            .expect("landed")
            .count(),
        3_600
    );
}

#[test]
fn the_owners_own_big_files_commit_and_a_merge_keeps_a_big_uncommitted_change() {
    let case = Case::new();
    let agent = ready(&case);
    fs::write(case.project.join("mine.txt"), text(2 * 1024 * 1024)).expect("an owner file");
    case.caps
        .commit_owner_files(PLUGIN, "p1".into(), "mine".into())
        .expect("committed");
    case.caps
        .save_landing(
            PLUGIN,
            "p1".into(),
            Landing {
                branch: None,
                mode: LandingMode::Merge,
            },
        )
        .expect("merge commits");
    let big = text(2 * 1024 * 1024);
    fs::write(case.worktree(&agent).join("big.txt"), &big).expect("a big file");
    let tree = page(&case, &agent, 0).tree;
    accept(&case, &agent, tree).expect("accepted");
    assert_eq!(
        fs::read_to_string(case.project.join("big.txt")).expect("big"),
        big
    );
    assert_eq!(git(&case.project, &["status", "--porcelain"]), "");
}

fn accept_unshown(case: &Case, agent: &Agent, tree: String) -> Result<String, Refusal> {
    case.caps
        .accept_unshown(PLUGIN, agent.id.clone(), tree, "agent: work".into())
        .map(|accepted| accepted.commit)
}

#[test]
fn a_change_too_large_to_show_is_accepted_on_its_own_and_lands_byte_for_byte() {
    let case = Case::new();
    let agent = ready(&case);
    let copy = case.worktree(&agent);
    fs::write(copy.join("huge.txt"), text(5 * 1024 * 1024)).expect("a huge file");
    fs::write(copy.join("blob.bin"), [0u8, 159, 0, 255].repeat(1024)).expect("binary");
    fs::write(copy.join("run.sh"), "#!/bin/sh\n").expect("a script");
    fs::set_permissions(copy.join("run.sh"), fs::Permissions::from_mode(0o755)).expect("mode");
    symlink("huge.txt", copy.join("link")).expect("a link");
    fs::write(copy.join("crlf.txt"), "one\r\nno last newline").expect("a file");
    let before = on_disk(&case.project);
    let first = page(&case, &agent, 0);
    assert!(first.cut);
    fs::write(copy.join("late.txt"), "late\n").expect("a late file");
    assert_eq!(
        accept_unshown(&case, &agent, first.tree.clone()),
        Err(failed("agents_changes_moved"))
    );
    assert_eq!(on_disk(&case.project), before);
    let again = page(&case, &agent, 0).tree;
    accept_unshown(&case, &agent, again).expect("accepted");
    assert_eq!(on_disk(&case.project), on_disk(&copy));
    assert_eq!(git(&case.project, &["status", "--porcelain"]), "");
}

#[test]
fn a_change_that_can_be_shown_whole_is_not_accepted_without_being_shown() {
    let case = Case::new();
    let agent = ready(&case);
    let before = on_disk(&case.project);
    let tree = page(&case, &agent, 0).tree;
    assert_eq!(
        accept_unshown(&case, &agent, tree),
        Err(failed("agents_changes_shown_whole"))
    );
    assert_eq!(on_disk(&case.project), before);
}

/// A project with a folder git cannot write into and an agent that changed a file before it,
/// added one inside it, turned a file into a folder and added a link.
fn half_writable() -> (Case, Agent) {
    let case = Case::new();
    fs::create_dir(case.project.join("locked")).expect("a folder");
    fs::write(case.project.join("locked/old.txt"), "old\n").expect("a file");
    fs::write(case.project.join("turns"), "a file\n").expect("a file");
    git(&case.project, &["add", "-A"]);
    git(&case.project, &["commit", "-qm", "folders"]);
    let agent = ready(&case);
    let copy = case.worktree(&agent);
    fs::write(copy.join("kept.txt"), "changed\n").expect("changed");
    fs::write(copy.join("locked/new.txt"), "new\n").expect("added");
    fs::remove_file(copy.join("turns")).expect("removed");
    fs::create_dir(copy.join("turns")).expect("a folder");
    fs::write(copy.join("turns/inner.txt"), "inner\n").expect("added");
    fs::create_dir(copy.join("fresh")).expect("a folder");
    fs::write(copy.join("fresh/file.txt"), "fresh\n").expect("added");
    symlink("kept.txt", copy.join("zz-link")).expect("a link");
    (case, agent)
}

fn lock(case: &Case, mode: u32) {
    fs::set_permissions(
        case.project.join("locked"),
        fs::Permissions::from_mode(mode),
    )
    .expect("mode");
}

#[test]
fn a_write_that_fails_part_way_leaves_the_project_as_it_was() {
    let (case, agent) = half_writable();
    let head = git(&case.project, &["rev-parse", "HEAD"]);
    let before = on_disk(&case.project);
    let tree = page(&case, &agent, 0).tree;
    lock(&case, 0o555);
    let refused = accept(&case, &agent, tree.clone());
    lock(&case, 0o755);
    assert_eq!(refused, Err(failed("agents_landing_write_failed")));
    assert_eq!(on_disk(&case.project), before);
    assert!(!case.project.join("fresh").exists());
    assert_eq!(git(&case.project, &["rev-parse", "HEAD"]), head);
    assert_eq!(git(&case.project, &["status", "--porcelain"]), "");
    accept(&case, &agent, tree).expect("accepted once it can be written");
    assert_eq!(on_disk(&case.project), on_disk(&case.worktree(&agent)));
}

#[test]
fn a_branch_that_cannot_move_after_the_files_did_leaves_the_project_as_it_was() {
    let (case, agent) = half_writable();
    let before = on_disk(&case.project);
    let tree = page(&case, &agent, 0).tree;
    let held = case.project.join(".git/refs/heads/main.lock");
    fs::write(&held, "").expect("a held branch");
    assert_eq!(
        accept(&case, &agent, tree),
        Err(failed("agents_branch_moved"))
    );
    fs::remove_file(held).expect("released");
    assert_eq!(on_disk(&case.project), before);
    assert_eq!(git(&case.project, &["status", "--porcelain"]), "");
}

#[test]
fn a_change_too_large_to_show_names_its_links_programs_submodules_and_branch() {
    let case = Case::new();
    let agent = ready(&case);
    let copy = case.worktree(&agent);
    fs::write(copy.join("big.txt"), text(5 * 1024 * 1024)).expect("a big file");
    symlink("../../outside/keys", copy.join("a-link")).expect("a link");
    for at in 0..9 {
        let name = format!("link-{at}");
        symlink(format!("to-{at}"), copy.join(name)).expect("a link");
    }
    fs::write(copy.join("run.sh"), "#!/bin/sh\n").expect("a program");
    let mode = fs::Permissions::from_mode(0o755);
    fs::set_permissions(copy.join("run.sh"), mode).expect("mode");
    let head = git(&copy, &["rev-parse", "HEAD"]);
    let entry = format!("160000,{head},module");
    git(&copy, &["update-index", "--add", "--cacheinfo", &entry]);
    fs::create_dir(copy.join("module")).expect("its folder");
    let first = page(&case, &agent, 0);
    assert!(first.cut);
    let leads = |path: &str| {
        let mut files = first.files.iter();
        let file = files.find(|file| file.new_path.as_deref() == Some(path));
        file.expect("the file").leads_to.clone()
    };
    assert_eq!(leads("a-link").as_deref(), Some("../../outside/keys"));
    assert_eq!(leads("link-8").as_deref(), Some("to-8"));
    assert_eq!(leads("run.sh"), None);
    let large = first.large.expect("what a large change holds");
    assert_eq!(large.branch, agent.target);
    assert_eq!(large.links, 10);
    assert_eq!(large.first_links.len(), 8);
    assert_eq!(large.first_links[0].path, "a-link");
    assert_eq!(
        large.first_links[0].leads_to.as_deref(),
        Some("../../outside/keys")
    );
    assert_eq!(
        (large.programs, large.first_programs),
        (1, vec!["run.sh".to_owned()])
    );
    assert_eq!(
        (large.submodules, large.first_submodules),
        (1, vec!["module".to_owned()])
    );
}
