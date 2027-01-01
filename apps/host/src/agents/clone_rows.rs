use std::cell::Cell;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use landing::{Lease, Prefix, Verb, argv};

use super::clone_git::{Copy, UNSAFE};
use super::land::steps;

const ID: &str = "ag-1";
const COMMIT: &str = "0123456789012345678901234567890123456789";

/// A project with the copy of one agent, and a repository outside of both.
struct Project {
    _held: tempfile::TempDir,
    root: PathBuf,
    copy: PathBuf,
    outside: PathBuf,
}

impl Project {
    fn new() -> Self {
        let held = tempfile::tempdir().expect("a folder");
        let root = held.path().join("project");
        let copy = root.join(".crazyagent").join("worktrees").join(ID);
        let outside = held.path().join("outside");
        for folder in [
            root.join(".git").join("worktrees").join(ID),
            copy.join("src"),
            outside.join(".git"),
        ] {
            fs::create_dir_all(folder).expect("a folder");
        }
        fs::write(copy.join("src").join("main.rs"), "fn main() {}\n").expect("a file");
        fs::write(outside.join("far.txt"), "far\n").expect("a file");
        Self {
            _held: held,
            root,
            copy,
            outside,
        }
    }

    fn copy(&self) -> Copy<'_> {
        Copy {
            root: &self.root,
            id: ID,
            base: COMMIT,
            over: &|| false,
        }
    }
}

/// Runs a command of Windows' shell, or git. Output: what it printed.
fn ran(program: &str, words: &[&str], folder: &Path) -> String {
    let ran = Command::new(program)
        .args(words)
        .current_dir(folder)
        .output()
        .expect(program);
    let out = String::from_utf8_lossy(&ran.stdout).into_owned();
    let said = String::from_utf8_lossy(&ran.stderr);
    assert!(ran.status.success(), "{program} {words:?}: {out}{said}");
    out
}

fn text(path: &Path) -> &str {
    path.to_str().expect("text")
}

/// Makes a link by `mklink`. Inputs: what kind, none for a file's, where and what it leads to.
fn linked(kind: Option<&str>, link: &Path, to: &Path) {
    let mut words = vec!["/d", "/c", "mklink"];
    words.extend(kind);
    words.extend([text(link), text(to)]);
    ran("cmd", &words, to.parent().expect("a folder"));
}

#[test]
fn a_copy_with_a_repository_behind_a_link_to_a_folder_is_refused() {
    for kind in ["/J", "/D"] {
        let project = Project::new();
        let far = project.outside.join("far.txt");
        linked(None, &project.copy.join("src").join("far.txt"), &far);
        assert_eq!(project.copy().judged(), Ok(()), "a link to a file passes");
        let link = project.copy.join("src").join("sub");
        linked(Some(kind), &link, &project.outside);
        assert!(link.join(".git").is_dir(), "{kind} leads to the repository");
        assert_eq!(project.copy().judged(), Err(UNSAFE), "{kind}");
    }
}

#[test]
fn a_copy_with_a_disk_mounted_in_it_is_refused() {
    let project = Project::new();
    let place = project.copy.join("disk");
    fs::create_dir(&place).expect("a folder");
    let drive = std::env::var("SystemDrive").expect("a drive");
    let volume = ran("mountvol", &[&format!("{drive}\\"), "/L"], &project.root);
    ran("mountvol", &[text(&place), volume.trim()], &project.root);
    let seen = place.join("Windows").is_dir();
    let judged = project.copy().judged();
    ran("mountvol", &[text(&place), "/D"], &project.root);
    assert!(seen, "the disk is there");
    assert_eq!(judged, Err(UNSAFE));
}

#[test]
fn a_renewal_is_refused_before_anything_is_looked_at_or_made() {
    let project = Project::new();
    fs::create_dir_all(project.copy.join(".git")).expect("a folder");
    let put_away = Cell::new(0);
    let (done, calls) = steps::while_others_wait(|| {
        let _mark = steps::Mark::new();
        let count = |_: &Path| put_away.set(put_away.get() + 1);
        project.copy().renewed(&count)
    });
    assert_eq!(done, Err(UNSAFE));
    assert!(calls.is_empty(), "{calls:?}");
    assert_eq!(put_away.get(), 0);
    let admin = project.root.join(".git").join("worktrees").join(ID);
    assert_eq!(fs::read_dir(admin).expect("listed").count(), 0);
}

/// Says what git does with a junction in a copy as it stages it with the words of the app: whether it
/// takes the files behind one, holds a repository behind one as a link, reads a folder it tracks through
/// one, and starts the program that the repository behind one names.
#[test]
#[ignore = "a probe that only prints; the hosted windows run reads what it says"]
fn probe_git_and_a_junction() {
    let project = Project::new();
    let (root, copy) = (&project.root, project.copy.parent().expect("a folder"));
    let copy = copy.join("real");
    let who = ["-c", "user.name=Row", "-c", "user.email=row@localhost"];
    let git = |folder: &Path, words: &[&str]| {
        let words: Vec<&str> = who.iter().chain(words).copied().collect();
        ran("git", &words, folder)
    };
    println!("PROBE {}", git(root, &["--version"]).trim());
    fs::remove_dir_all(root.join(".git")).expect("made anew");
    git(root, &["init", "-q"]);
    fs::create_dir(root.join("tracked")).expect("a folder");
    fs::write(root.join("tracked").join("far.txt"), "near\n").expect("a file");
    git(root, &["add", "tracked"]);
    git(root, &["commit", "-qm", "one"]);
    git(root, &["worktree", "add", "-q", "--detach", text(&copy)]);

    let marker = root.with_file_name("started");
    let program = root.with_file_name("monitor.sh");
    let line = format!(
        "#!/bin/sh\necho x > '{}'\n",
        text(&marker).replace('\\', "/")
    );
    fs::write(&program, line).expect("a program");
    let repository = root.with_file_name("repository");
    fs::create_dir(&repository).expect("a folder");
    git(&repository, &["init", "-q"]);
    fs::write(repository.join("theirs.txt"), "theirs\n").expect("a file");
    git(&repository, &["add", "theirs.txt"]);
    git(&repository, &["commit", "-qm", "theirs"]);
    let program = text(&program).replace('\\', "/");
    git(&repository, &["config", "core.fsmonitor", &program]);
    let plain = root.with_file_name("plain");
    fs::create_dir(&plain).expect("a folder");
    fs::write(plain.join("far.txt"), "far\n").expect("a file");

    fs::remove_dir_all(copy.join("tracked")).expect("taken away");
    for (link, to) in [("tracked", &plain), ("files", &plain), ("sub", &repository)] {
        linked(Some("/J"), &copy.join(link), to);
    }
    let lease = Lease {
        gitdir: root.join(".git").join("worktrees").join("real"),
        path: copy.clone(),
    };
    let prefix = Prefix {
        repo: root.clone(),
        none: "/dev/null".to_owned(),
        hooks: Vec::new(),
    };
    let staging = Verb::StageAll {
        lease: lease.clone(),
        packed: true,
        eol: false,
        whole: true,
    };
    for verb in [
        Verb::Untracked {
            lease: lease.clone(),
        },
        Verb::Ignored { lease },
        staging,
    ] {
        let words = argv(&prefix, &verb).expect("words");
        let ran = Command::new("git").args(words).current_dir(&copy).output();
        let ran = ran.expect("git");
        let out = String::from_utf8_lossy(&ran.stdout).replace('\0', " | ");
        let said = String::from_utf8_lossy(&ran.stderr).into_owned();
        println!(
            "PROBE {} ended with {:?}: {out} {said}",
            verb_name(&verb),
            ran.status.code()
        );
    }
    let staged = git(&copy, &["ls-files", "-s"]);
    println!("PROBE the index:\n{staged}");
    let holds = |what: &str| if staged.contains(what) { "yes" } else { "no" };
    println!(
        "VERDICT files behind a junction are staged: {}",
        holds("files/far.txt")
    );
    println!(
        "VERDICT a tracked folder is read through a junction: {}",
        holds("tracked/far.txt")
    );
    println!(
        "VERDICT a repository behind a junction is held as a link: {}",
        holds("160000 ")
    );
    println!("VERDICT its files are staged: {}", holds("sub/theirs.txt"));
    println!(
        "VERDICT the program of that repository ran: {}",
        marker.exists()
    );
}

fn verb_name(verb: &Verb) -> String {
    let told = format!("{verb:?}");
    told.split([' ', '{']).next().unwrap_or_default().to_owned()
}
