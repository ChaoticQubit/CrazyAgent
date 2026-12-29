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
    for at in 0..9_000 {
        fs::write(folder.join(format!("a-file-numbered-{at:05}.txt")), "x\n").expect("a file");
    }
    let first = page(&case, &agent, 0);
    assert_eq!(first.total, 9_003);
    assert_eq!(
        case.caps
            .changes(PLUGIN, agent.id.clone(), 0)
            .expect("changes")
            .total,
        9_003
    );
    accept(&case, &agent, first.tree).expect("accepted");
    assert_eq!(
        fs::read_dir(case.project.join("many-files-in-one-folder"))
            .expect("landed")
            .count(),
        9_000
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
