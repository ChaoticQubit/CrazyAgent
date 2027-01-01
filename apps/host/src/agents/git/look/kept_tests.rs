use std::collections::BTreeSet;
use std::fs::{self, File};
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, SystemTime};

use landing::Verb;
use sdk::generated::agents::{Agent, Provide as _};

use super::super::super::Git;
use super::super::taken_as::{Attributes, OLDER};
use super::super::{INDEX, Part, UNREAD};
use super::{BYTES_MAX, COPIES_MAX, Kept, Looks};
use crate::agents::AgentCaps;
use crate::agents::land::steps::listing_runs;
use crate::agents::records::Record;
use crate::agents::tests::{Case, PLUGIN, finished, git, repository_of_someone, shown};

/// How many new files a copy has.
const FILES: usize = 40;

/// Longer than the git runs of one look take on a busy machine.
const SOON: Duration = Duration::from_secs(60);

fn file(number: usize) -> String {
    format!("many/{number}.txt")
}

/// Writes a file with a time of its last write.
fn written(copy: &Path, name: &str, text: &str, at: SystemTime) {
    let path = copy.join(name);
    fs::create_dir_all(path.parent().expect("a folder")).expect("its folder");
    fs::write(&path, text).expect("a file");
    let file = File::options().write(true).open(&path).expect("the file");
    file.set_modified(at).expect("a time");
}

/// Gives every new file other bytes of the same number and the time it had, which a git that is told
/// not to look at any other time sees only when it reads the file.
fn swapped(copy: &Path, at: SystemTime) {
    for number in 0..FILES {
        written(copy, &file(number), "other\n", at);
    }
}

/// Waits until what was last put into a folder is older than a look that begins now.
fn aged(folder: &Path) {
    let changed = fs::metadata(folder).expect("a folder").modified();
    let until = changed.expect("a time") + 2 * OLDER;
    while SystemTime::now() < until {
        thread::yield_now();
    }
}

/// A running agent with new files in its copy, which were written a while ago, of a project that says
/// how git takes some files.
fn many() -> (Case, Agent, PathBuf, SystemTime) {
    let case = Case::new();
    fs::write(case.project.join(".gitattributes"), "*.bin -text\n").expect("a file");
    fs::write(case.project.join("same.txt"), "same\n").expect("a file");
    git(&case.project, &["add", "-A"]);
    git(&case.project, &["commit", "-qm", "test: attributes"]);
    git(&case.project, &["config", "core.trustctime", "false"]);
    let agent = finished(&case);
    let copy = case.worktree(&agent);
    let at = SystemTime::now() - Duration::from_secs(3600);
    for number in 0..FILES {
        written(&copy, &file(number), "first\n", at);
    }
    (case, agent, copy, at)
}

/// How many files of a tree are not as in another one.
fn apart(case: &Case, one: &str, other: &str) -> usize {
    let names = git(
        &case.project,
        &["diff-tree", "-r", "--name-only", one, other],
    );
    names.lines().count()
}

fn record(case: &Case, agent: &Agent) -> Record {
    AgentCaps::record(&case.caps.held(), &agent.id).expect("a record")
}

fn staged(git: &Git<'_>, record: &Record) -> String {
    AgentCaps::staged_copy(git, record).expect("a tree")
}

#[test]
fn a_look_reads_no_file_again_that_did_not_change_since_the_last_one() {
    for (split, inside) in [(false, false), (true, false), (false, true)] {
        let (case, agent, copy, at) = many();
        if split {
            git(&copy, &["update-index", "--split-index"]);
        }
        if inside {
            fs::create_dir(copy.join("empty")).expect("a folder");
            for at in ["many", "empty"] {
                git(&copy.join(at), &["init", "-q"]);
            }
        }
        aged(&copy);
        let first = shown(&case, &agent);
        swapped(&copy, at);
        let second = shown(&case, &agent);
        assert_eq!(
            apart(&case, &first, &second),
            0,
            "files read, {split} {inside}"
        );
        written(&copy, &file(3), "third\n", SystemTime::now());
        let third = shown(&case, &agent);
        assert_eq!(apart(&case, &second, &third), 1, "{split} {inside}");
        let git = case.caps.git(&case.project);
        assert_eq!(
            git.looks.expect("the looks").held().1,
            1,
            "{split} {inside}"
        );
    }
}

/// Staging takes such a mark from a file, or gives it one, so the next look cannot go on from there.
#[test]
fn no_look_is_kept_of_a_copy_with_files_git_is_told_not_to_look_at() {
    for sparse in [false, true] {
        let (case, agent, copy, at) = many();
        if sparse {
            git(&copy, &["sparse-checkout", "set", "--no-cone", "/many/"]);
            assert!(!copy.join("same.txt").exists());
        } else {
            git(&copy, &["update-index", "--assume-unchanged", "same.txt"]);
        }
        aged(&copy);
        let first = shown(&case, &agent);
        assert_eq!(case.caps.reads.looks.held(), (0, 0), "{sparse}");
        swapped(&copy, at);
        let second = shown(&case, &agent);
        assert_eq!(apart(&case, &first, &second), FILES, "{sparse}");
    }
}

/// Git writes the index of a copy again with other times once it looked at a file that was written over
/// with what it held.
#[test]
fn a_look_goes_on_after_the_agents_git_looked_at_the_copy() {
    let (case, agent, copy, at) = many();
    let own = AgentCaps::lease(&record(&case, &agent))
        .gitdir
        .join("index");
    aged(&copy);
    let first = shown(&case, &agent);
    let had = fs::read(&own).expect("an index");
    written(&copy, "same.txt", "same\n", at);
    git(&copy, &["status", "--porcelain"]);
    assert_ne!(fs::read(&own).expect("an index"), had);
    swapped(&copy, at);
    let second = shown(&case, &agent);
    assert_eq!(apart(&case, &first, &second), 0, "files read");
}

/// A file that cannot be read for a while fails the looks of that while alone, each of which tries the
/// last look and the copy's own index.
#[test]
fn a_look_goes_on_from_the_last_one_that_did_not_fail() {
    let (case, agent, copy, at) = many();
    aged(&copy);
    let first = shown(&case, &agent);
    let closed = copy.join("many/closed.txt");
    fs::write(&closed, "closed\n").expect("a file");
    fs::set_permissions(&closed, fs::Permissions::from_mode(0o000)).expect("closed");
    let record = record(&case, &agent);
    let look = || AgentCaps::staged_copy(&case.caps.git(&case.project), &record);
    let (failed, runs) = listing_runs(look);
    assert_eq!(failed, Err(UNREAD));
    let staged = runs.iter().filter(|run| run.kind == "StageAll");
    assert_eq!(staged.count(), 4, "each of them once more");
    fs::remove_file(&closed).expect("removed");
    swapped(&copy, at);
    let second = shown(&case, &agent);
    assert_eq!(apart(&case, &first, &second), 0, "files read");
}

/// Git reads a file again that was written in the second its index is from, but not for ever.
#[test]
fn files_written_as_a_look_began_are_read_again_only_until_a_later_look_did() {
    let (case, agent, copy, _) = many();
    let at = SystemTime::now() + Duration::from_secs(2);
    swapped(&copy, at);
    let first = shown(&case, &agent);
    while SystemTime::now() < at + Duration::from_secs(1) {
        assert_eq!(shown(&case, &agent), first);
    }
    assert_eq!(shown(&case, &agent), first);
    for number in 0..FILES {
        written(&copy, &file(number), "third\n", at);
    }
    assert_eq!(apart(&case, &first, &shown(&case, &agent)), 0);
}

#[test]
fn an_accept_of_a_running_agent_reads_no_file_again_and_commits_what_was_shown() {
    let (case, agent, copy, at) = many();
    aged(&copy);
    let tree = shown(&case, &agent);
    swapped(&copy, at);
    let id = agent.id.clone();
    let accepted = case
        .caps
        .accept(PLUGIN, id, tree.clone(), "agent: work".into());
    let commit = accepted.expect("accepted").commit;
    assert_eq!(apart(&case, &tree, &commit), 0);
}

/// A file is told from itself by its size and the second it was written in, unless the index is not
/// from after that second.
#[test]
fn a_file_changed_right_after_a_look_is_seen_by_the_next_one() {
    for split in [false, true] {
        let (case, agent, copy, _) = many();
        if split {
            git(&copy, &["update-index", "--split-index"]);
        }
        let at = SystemTime::now() + Duration::from_secs(5);
        swapped(&copy, at);
        let first = shown(&case, &agent);
        assert!(SystemTime::now() < at, "the look was over in time");
        for number in 0..FILES {
            written(&copy, &file(number), "third\n", at);
        }
        while SystemTime::now() < at + Duration::from_secs(1) {
            std::thread::yield_now();
        }
        let second = shown(&case, &agent);
        assert_eq!(apart(&case, &first, &second), FILES, "{split}");
    }
}

#[test]
fn a_kept_index_is_no_later_than_the_first_file_git_read_for_it() {
    let (case, agent, ..) = many();
    let record = record(&case, &agent);
    let packs = case.project.join(".git/objects/pack");
    let listed = || {
        let entries = fs::read_dir(&packs).into_iter().flatten().flatten();
        entries.map(|entry| entry.path()).collect::<Vec<_>>()
    };
    let before = listed();
    let host = case.caps.git(&record.root);
    staged(&host, &record);
    let made = listed().into_iter().filter(|pack| !before.contains(pack));
    let made = made.map(|pack| {
        fs::metadata(pack)
            .expect("a pack")
            .modified()
            .expect("a time")
    });
    let first = made.min().expect("the files are in a pack");
    let look = host.look.borrow();
    let mut index = look.iter().flat_map(|look| &look.parts);
    let index = index.find(|part| part.name == INDEX).expect("an index");
    assert!(index.at <= first);
}

/// What somebody does to a copy or its project between two looks.
type Change = (&'static str, fn(&Path, &Path));

const CHANGES: [Change; 13] = [
    ("nothing", |_, _| {}),
    ("ignores a new file", |copy, _| {
        fs::write(copy.join(".gitignore"), "/many/1.txt\n").expect("a file");
    }),
    ("ignores a folder of new files", |copy, _| {
        fs::write(copy.join(".gitignore"), "many/\n").expect("a file");
    }),
    ("ignores a new file for the project alone", |_, project| {
        fs::write(project.join(".git/info/exclude"), "2.txt\n.crazyagent\n").expect("a file");
    }),
    ("adds a file that is ignored", |copy, _| {
        fs::write(copy.join(".gitignore"), "/many/1.txt\n").expect("a file");
        git(copy, &["add", "-f", "many/1.txt"]);
    }),
    ("commits what it has", |copy, _| {
        git(copy, &["add", "-A"]);
        git(copy, &["commit", "-qm", "test: more"]);
    }),
    ("writes a new file with another letter case", |copy, _| {
        fs::rename(copy.join("many/1.txt"), copy.join("many/ONE")).expect("renamed");
        fs::rename(copy.join("many/ONE"), copy.join("many/1.TXT")).expect("renamed");
    }),
    ("makes a repository of a folder", |copy, _| {
        let many = copy.join("many");
        repository_of_someone(&many);
        git(&many, &["add", "1.txt"]);
        git(&many, &["commit", "-qm", "test: its own"]);
    }),
    ("begins a repository in a folder", |copy, _| {
        git(&copy.join("many"), &["init", "-q"]);
    }),
    ("has a sparse checkout", |copy, _| {
        let set = ["sparse-checkout", "set", "--no-cone", "/many/1.txt"];
        git(copy, &set);
    }),
    ("takes new files away", |copy, _| {
        fs::remove_file(copy.join("many/1.txt")).expect("removed");
        fs::remove_file(copy.join("many/2.txt")).expect("removed");
    }),
    (
        "writes a file again that it had deleted and that is ignored",
        |copy, _| {
            fs::write(copy.join("gone.log"), "again\n").expect("a file");
        },
    ),
    ("puts a folder in the place of a file", |copy, _| {
        fs::remove_file(copy.join("many/1.txt")).expect("removed");
        fs::create_dir(copy.join("many/1.txt")).expect("a folder");
        fs::write(copy.join("many/1.txt/deep"), "deep\n").expect("a file");
    }),
];

/// What has git take line ends in another way, by its name, and what does it in a copy and its project.
const ENDS: [Change; 9] = [
    ("attributes at the top", |copy, _| {
        fs::write(copy.join(".gitattributes"), "* text=auto\n").expect("a file");
    }),
    ("attributes in a folder", |copy, _| {
        fs::write(copy.join("many/.gitattributes"), "* text\n").expect("a file");
    }),
    ("attributes git ignores", |copy, project| {
        fs::write(project.join(".git/info/exclude"), "many/.gitattributes\n").expect("a file");
        fs::write(copy.join("many/.gitattributes"), "* text\n").expect("a file");
    }),
    ("attributes that go", |copy, _| {
        fs::remove_file(copy.join("bare/.gitattributes")).expect("removed");
    }),
    ("attributes that change", |copy, _| {
        fs::write(copy.join("bare/.gitattributes"), "* text\n").expect("a file");
    }),
    ("attributes of the project alone", |_, project| {
        let at = project.join(".git/info/attributes");
        fs::write(at, "* text\n").expect("a file");
    }),
    ("a setting", |_, project| {
        git(project, &["config", "core.autocrlf", "input"]);
    }),
    ("a setting of the copy", |copy, _| {
        git(copy, &["config", "extensions.worktreeConfig", "true"]);
        git(copy, &["config", "--worktree", "core.autocrlf", "input"]);
    }),
    ("a setting that refuses", |_, project| {
        git(project, &["config", "core.autocrlf", "input"]);
        git(project, &["config", "core.safecrlf", "true"]);
    }),
];

/// The next look and one that knows of no other take line ends alike, whatever says how, and refuse
/// alike.
#[test]
fn a_look_that_goes_on_takes_line_ends_as_one_that_begins_anew_does() {
    for (what, change) in ENDS {
        let case = Case::new();
        git(&case.project, &["config", "core.autocrlf", "true"]);
        let agent = finished(&case);
        let copy = case.worktree(&agent);
        let at = SystemTime::now() - Duration::from_secs(3600);
        for name in ["many/a.txt", "bare/b.txt"] {
            written(&copy, name, "one\r\ntwo\r\n", at);
        }
        git(&case.project, &["config", "core.autocrlf", "false"]);
        fs::write(copy.join("bare/.gitattributes"), "* -text\n").expect("a file");
        aged(&copy.join("bare/.gitattributes"));
        let first = shown(&case, &agent);
        assert_eq!(case.caps.reads.looks.held().1, 1, "{what}");
        change(&copy, &case.project);
        let record = record(&case, &agent);
        let on = case.caps.git(&record.root);
        let mut anew = case.caps.git(&record.root);
        anew.looks = None;
        let of = |git: &Git<'_>| AgentCaps::staged_copy(git, &record);
        let tree = of(&on);
        assert_eq!(tree, of(&anew), "{what}");
        assert_eq!(tree.is_err(), what.contains("refuses"), "{what}");
        assert_ne!(tree, Ok(first), "{what}");
    }
}

/// The next look and one that knows of no other give the same tree, whatever changed.
#[test]
fn a_look_that_goes_on_shows_what_one_that_begins_anew_does() {
    for (what, change) in CHANGES {
        let case = Case::new();
        fs::write(case.project.join("gone.log"), "log\n").expect("a file");
        git(&case.project, &["add", "-f", "gone.log"]);
        git(&case.project, &["commit", "-qm", "test: a log"]);
        fs::write(case.project.join(".git/info/exclude"), "*.log\n").expect("a file");
        let agent = finished(&case);
        let copy = case.worktree(&agent);
        let at = SystemTime::now() - Duration::from_secs(3600);
        (0..5).for_each(|number| written(&copy, &file(number), "first\n", at));
        fs::remove_file(copy.join("gone.log")).expect("removed");
        let first = shown(&case, &agent);
        assert_eq!(case.caps.reads.looks.held().1, 1, "{what}");
        change(&copy, &case.project);
        let record = record(&case, &agent);
        let on = case.caps.git(&record.root);
        let mut anew = case.caps.git(&record.root);
        anew.looks = None;
        let tree = staged(&on, &record);
        assert_eq!(tree, staged(&anew, &record), "{what}");
        let same = [
            "nothing",
            "commits what it has",
            "begins a repository in a folder",
        ]
        .contains(&what);
        assert_eq!(tree == first, same, "{what}");
    }
}

/// What has git look at a file of a copy in another way than at the others, what somebody then does,
/// and what they do after one more look.
type Marked = (&'static str, fn(&Path, &Path), fn(&Path), fn(&Path));

/// Puts a folder with a file in the place of a file.
fn folder_for_file(copy: &Path) {
    fs::remove_file(copy.join("same.txt")).expect("removed");
    fs::create_dir(copy.join("same.txt")).expect("a folder");
    fs::write(copy.join("same.txt/deep"), "deep\n").expect("a file");
}

fn folder_gone(copy: &Path) {
    fs::remove_dir_all(copy.join("same.txt")).expect("removed");
}

fn second(copy: &Path) {
    fs::write(copy.join("same.txt"), "second\n").expect("a file");
}

fn third(copy: &Path) {
    fs::write(copy.join("same.txt"), "the third\n").expect("a file");
}

fn back(copy: &Path) {
    fs::write(copy.join("same.txt"), "same\n").expect("a file");
}

fn gone(copy: &Path) {
    fs::remove_file(copy.join("same.txt")).expect("removed");
}

fn monitored(copy: &Path, project: &Path) {
    let program = project.with_file_name("monitor");
    fs::write(&program, "#!/bin/sh\nprintf 'token\\0'\n").expect("a program");
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).expect("rights");
    let set = format!("core.fsmonitor={}", program.display());
    git(copy, &["-c", &set, "update-index", "--fsmonitor"]);
    git(copy, &["-c", &set, "status", "--porcelain"]);
    let listed = git(copy, &["-c", &set, "ls-files", "-f", "same.txt"]);
    assert_eq!(listed, "h same.txt");
}

const MARKED: [Marked; 11] = [
    (
        "skip-worktree",
        |copy, _| drop(git(copy, &["update-index", "--skip-worktree", "same.txt"])),
        second,
        gone,
    ),
    (
        "skip-worktree, a folder",
        |copy, _| drop(git(copy, &["update-index", "--skip-worktree", "same.txt"])),
        folder_for_file,
        folder_gone,
    ),
    (
        "assume-unchanged",
        |copy, _| {
            drop(git(
                copy,
                &["update-index", "--assume-unchanged", "same.txt"],
            ))
        },
        second,
        gone,
    ),
    (
        "assume-unchanged, a folder",
        |copy, _| {
            drop(git(
                copy,
                &["update-index", "--assume-unchanged", "same.txt"],
            ))
        },
        folder_for_file,
        folder_gone,
    ),
    (
        "assume-unchanged by a setting",
        |_, project| drop(git(project, &["config", "core.ignoreStat", "true"])),
        second,
        third,
    ),
    (
        "intent-to-add",
        |copy, _| {
            fs::write(copy.join("later.txt"), "later\n").expect("a file");
            git(copy, &["add", "-N", "later.txt"]);
        },
        |copy| fs::write(copy.join("later.txt"), "").expect("a file"),
        |copy| fs::remove_file(copy.join("later.txt")).expect("removed"),
    ),
    ("fsmonitor-valid", monitored, second, gone),
    ("fsmonitor-valid, taken back", monitored, second, back),
    (
        "a split index",
        |copy, _| drop(git(copy, &["update-index", "--split-index"])),
        second,
        gone,
    ),
    (
        "a split index with a mark",
        |copy, _| {
            git(copy, &["config", "splitIndex.maxPercentChange", "100"]);
            git(copy, &["update-index", "--split-index"]);
            git(copy, &["update-index", "--skip-worktree", "same.txt"]);
        },
        second,
        gone,
    ),
    (
        "a sparse index",
        |copy, _| {
            let set = ["sparse-checkout", "set", "--cone", "--sparse-index", "many"];
            git(copy, &set);
        },
        |copy| {
            fs::create_dir_all(copy.join("old")).expect("a folder");
            fs::write(copy.join("old/o.txt"), "changed\n").expect("a file");
        },
        |copy| fs::remove_dir_all(copy.join("old")).expect("removed"),
    ),
];

/// The next look and one that knows of no other give the same tree, in whatever way the copy's own
/// index has git look at a file.
#[test]
fn a_look_that_goes_on_heeds_what_git_is_told_not_to_look_at() {
    let mut unlike = Vec::new();
    for (what, mark, first, then) in MARKED {
        let case = Case::new();
        fs::write(case.project.join("same.txt"), "same\n").expect("a file");
        fs::create_dir(case.project.join("old")).expect("a folder");
        fs::write(case.project.join("old/o.txt"), "old\n").expect("a file");
        git(&case.project, &["add", "-A"]);
        git(&case.project, &["commit", "-qm", "test: files"]);
        let agent = finished(&case);
        let copy = case.worktree(&agent);
        let record = record(&case, &agent);
        mark(&copy, &case.project);
        shown(&case, &agent);
        let goes_on = ["intent-to-add", "fsmonitor-valid", "a split index"];
        let goes_on = goes_on.contains(&what.split(',').next().expect("a name"));
        let held = case.caps.reads.looks.held().1;
        assert_eq!(held, usize::from(goes_on), "{what}");
        for (when, change) in [("first", first), ("then", then)] {
            change(&copy);
            let on = case.caps.git(&record.root);
            let mut anew = case.caps.git(&record.root);
            anew.looks = None;
            let tree = staged(&on, &record);
            let other = staged(&anew, &record);
            if tree != other {
                unlike.push((what, when, apart(&case, &tree, &other)));
            }
        }
    }
    assert_eq!(unlike, [], "looks that went on and showed something else");
}

/// Makes a repository with a commit in the place of what is at a path of a copy.
fn repository(copy: &Path, at: &str) {
    let inner = copy.join(at);
    emptied(copy, at);
    git(&inner, &["init", "-q"]);
    git(&inner, &["config", "user.name", "a"]);
    git(&inner, &["config", "user.email", "a@b"]);
    fs::write(inner.join("z.txt"), at).expect("a file");
    git(&inner, &["add", "-A"]);
    git(&inner, &["commit", "-qm", "test: its own"]);
}

/// Puts an empty folder in the place of what is at a path of a copy.
fn emptied(copy: &Path, at: &str) {
    let inner = copy.join(at);
    if fs::symlink_metadata(&inner).is_ok_and(|found| found.is_dir()) {
        fs::remove_dir_all(&inner).expect("removed");
    } else if inner.exists() {
        fs::remove_file(&inner).expect("removed");
    }
    fs::create_dir(&inner).expect("a folder");
}

/// What an agent does in its copy before each look, the path it does it at, and the names and kinds
/// the project holds there once the last look is accepted.
type Linked = (
    &'static str,
    &'static str,
    &'static [fn(&Path)],
    &'static str,
);

const LINKED: [Linked; 6] = [
    (
        "a submodule at another commit, emptied",
        "mod",
        &[|copy| repository(copy, "mod"), |copy| emptied(copy, "mod")],
        "commit mod",
    ),
    (
        "a submodule at another commit, made anew and emptied",
        "mod",
        &[
            |copy| repository(copy, "mod"),
            |copy| {
                fs::remove_dir_all(copy.join("mod/.git")).expect("gone");
                git(&copy.join("mod"), &["init", "-q"]);
            },
            |copy| emptied(copy, "mod"),
        ],
        "commit mod",
    ),
    (
        "a submodule that was a file, emptied",
        "mod",
        &[
            |copy| {
                fs::remove_dir_all(copy.join("mod")).expect("removed");
                fs::write(copy.join("mod"), "file\n").expect("a file");
            },
            |copy| emptied(copy, "mod"),
        ],
        "commit mod",
    ),
    (
        "a file that was a repository, emptied",
        "same.txt",
        &[
            |copy| repository(copy, "same.txt"),
            |copy| emptied(copy, "same.txt"),
        ],
        "",
    ),
    (
        "a new repository that loses its commit and has packed refs",
        "inner",
        &[
            |copy| repository(copy, "inner"),
            |copy| {
                let inner = copy.join("inner");
                fs::remove_dir_all(inner.join(".git")).expect("gone");
                git(&inner, &["init", "-q"]);
                fs::write(inner.join(".git/packed-refs"), "").expect("a file");
            },
        ],
        "blob inner/z.txt",
    ),
    (
        "a new repository that loses its commit and has its git folder elsewhere",
        "inner",
        &[
            |copy| repository(copy, "inner"),
            |copy| {
                let inner = copy.join("inner");
                fs::remove_dir_all(inner.join(".git")).expect("gone");
                let aside = copy.with_extension("git");
                let set = format!("--separate-git-dir={}", aside.display());
                git(&inner, &["init", "-q", &set]);
            },
        ],
        "blob inner/z.txt",
    ),
];

/// The names and kinds a commit of the project holds at a path.
fn landed(case: &Case, commit: &str, at: &str) -> String {
    let form = "--format=%(objecttype) %(path)";
    git(&case.project, &["ls-tree", "-r", form, commit, "--", at])
}

/// Looks at a copy after each step of every row, and accepts the last look. Input: whether the copy has
/// a split index. Output: the rows where a look was not as one that knows of no other, or where the
/// project then held something else.
fn unlike(split: bool) -> Vec<(&'static str, &'static str)> {
    let mut unlike = Vec::new();
    for (what, at, steps, holds) in LINKED {
        let mut case = Case::new();
        case.caps.git_limits.copy_within = SOON;
        fs::write(case.project.join("same.txt"), "same\n").expect("a file");
        fs::create_dir(case.project.join("mod")).expect("a folder");
        repository(&case.project, "mod");
        git(&case.project, &["add", "-A"]);
        git(&case.project, &["commit", "-qm", "test: files"]);
        let link = ["rev-parse", "HEAD:mod"];
        let was = git(&case.project, &link);
        let agent = finished(&case);
        let copy = case.worktree(&agent);
        if split {
            git(&copy, &["config", "splitIndex.maxPercentChange", "100"]);
            git(&copy, &["update-index", "--split-index"]);
        }
        let record = record(&case, &agent);
        shown(&case, &agent);
        let mut tree = String::new();
        for act in steps {
            act(&copy);
            tree = staged(&case.caps.git(&record.root), &record);
            let mut anew = case.caps.git(&record.root);
            anew.looks = None;
            if tree != staged(&anew, &record) {
                unlike.push((what, "shown"));
            }
        }
        let id = agent.id.clone();
        let accepted = case.caps.accept(PLUGIN, id, tree, "agent: work".into());
        let lands = accepted.is_ok_and(|done| landed(&case, &done.commit, at) == holds);
        if !lands || git(&case.project, &link) != was {
            unlike.push((what, "accepted"));
        }
    }
    unlike
}

/// A link to a commit that only the copy had is not shown, nor accepted, once that commit is gone.
#[test]
fn a_repository_that_is_gone_since_the_last_look_leaves_no_link_to_it() {
    assert_eq!(unlike(false), []);
}

#[test]
fn a_repository_that_is_gone_leaves_no_link_to_it_in_a_split_index() {
    assert_eq!(unlike(true), []);
}

/// A file the last look took, and that git would not take now or cannot, keeps no later look or
/// discard from the rest.
#[test]
fn a_file_of_the_last_look_that_cannot_be_read_now_fails_no_look_that_can_do_without() {
    for pipe in [false, true] {
        let (case, agent, copy, _) = many();
        case.caps.stop(PLUGIN, agent.id.clone()).expect("stopped");
        let file = copy.join("x.pid");
        fs::write(&file, "1\n").expect("a file");
        let first = shown(&case, &agent);
        if pipe {
            fs::remove_file(&file).expect("removed");
            let made = std::process::Command::new("mkfifo").arg(&file).status();
            assert!(made.expect("mkfifo").success());
        } else {
            fs::write(copy.join(".gitignore"), "x.pid\n").expect("a file");
            fs::set_permissions(&file, fs::Permissions::from_mode(0o000)).expect("closed");
        }
        let record = record(&case, &agent);
        let look = |git: &Git<'_>| AgentCaps::staged_copy(git, &record);
        let tree = look(&case.caps.git(&record.root)).expect("a look");
        let mut anew = case.caps.git(&record.root);
        anew.looks = None;
        assert_eq!(look(&anew).as_ref(), Ok(&tree), "{pipe}");
        assert_ne!(tree, first, "{pipe}");
        assert_eq!(shown(&case, &agent), tree, "{pipe}");
        let done = case.caps.discard(PLUGIN, agent.id.clone(), tree);
        done.expect("discarded");
    }
}

#[test]
fn a_look_begins_anew_once_git_has_dropped_what_the_last_one_staged() {
    let (case, agent, ..) = many();
    let tree = shown(&case, &agent);
    git(&case.project, &["gc", "-q", "--prune=now"]);
    let there = || {
        let mut asked = std::process::Command::new("git");
        asked.args(["cat-file", "-e", &tree]);
        let asked = asked.current_dir(&case.project).output().expect("git");
        asked.status.success()
    };
    assert!(!there(), "nothing holds it");
    assert_eq!(shown(&case, &agent), tree);
    assert!(there());
    let blob = git(
        &case.project,
        &["cat-file", "-p", &format!("{tree}:many/1.txt")],
    );
    assert_eq!(blob, "first");
}

#[test]
fn a_look_that_is_cut_off_is_not_kept_and_leaves_the_last_one() {
    let (case, agent, copy, _) = many();
    aged(&copy);
    let record = record(&case, &agent);
    let looks = &case.caps.reads.looks;
    let cut = || {
        let mut host = case.caps.git(&record.root);
        host.quit = Some(&|| true);
        AgentCaps::staged_copy(&host, &record).expect_err("cut off");
    };
    cut();
    assert_eq!(looks.held().1, 0);
    let tree = shown(&case, &agent);
    let kept = looks.held();
    assert_eq!(kept.1, 1);
    written(&copy, &file(1), "later\n", SystemTime::now());
    cut();
    assert_eq!(looks.held(), kept);
    let next = shown(&case, &agent);
    assert_eq!(apart(&case, &tree, &next), 1);
}

#[test]
fn two_looks_at_one_copy_each_go_on_with_their_own_index() {
    let (case, agent, copy, _) = many();
    let record = record(&case, &agent);
    let write = |git: &Git<'_>| {
        let lease = AgentCaps::lease(&record);
        git.id(&Verb::WriteTree { lease }).expect("a tree")
    };
    let (one, other) = (case.caps.git(&record.root), case.caps.git(&record.root));
    let first = staged(&one, &record);
    written(&copy, &file(1), "later\n", SystemTime::now());
    let second = staged(&other, &record);
    assert_eq!(
        (write(&one), write(&other)),
        (first.clone(), second.clone())
    );
    assert_eq!(apart(&case, &first, &second), 1);
    assert_eq!(shown(&case, &agent), second);
    assert_eq!(staged(&one, &record), second);
}

#[test]
fn a_kept_look_goes_with_its_copy() {
    let (case, agent, copy, _) = many();
    aged(&copy);
    case.caps.stop(PLUGIN, agent.id.clone()).expect("stopped");
    let tree = shown(&case, &agent);
    assert_eq!(case.caps.reads.looks.held().1, 1);
    let done = case.caps.discard(PLUGIN, agent.id.clone(), tree.clone());
    done.expect("discarded");
    assert_eq!(case.caps.reads.looks.held(), (0, 0));
    let restored = case.caps.restore(PLUGIN, agent.id.clone());
    restored.expect("restored");
    assert_eq!(shown(&case, &agent), tree);
}

#[test]
fn the_oldest_looks_go_first_past_the_bounds() {
    let look = |number: usize, bytes: usize| {
        let bytes = Arc::new(vec![0; bytes]);
        let at = SystemTime::UNIX_EPOCH;
        let name = INDEX.to_vec();
        Arc::new(Kept {
            id: number.to_string(),
            own: 0,
            index: vec![Part { name, bytes, at }],
            more: Vec::new(),
            less: Vec::new(),
            unborn: BTreeSet::new(),
            folders: Arc::default(),
            attributes: Attributes::default(),
        })
    };
    let ids = |looks: &Looks| {
        let kept = looks.kept();
        kept.iter().map(|kept| kept.id.clone()).collect::<Vec<_>>()
    };
    let looks = Looks::default();
    let third = BYTES_MAX / 3;
    (0..3).for_each(|number| looks.keep(look(number, third)));
    looks.keep(look(0, third));
    looks.keep(look(3, third));
    assert_eq!(ids(&looks), ["2", "0", "3"]);
    looks.keep(look(4, BYTES_MAX + 1));
    assert_eq!(ids(&looks), ["2", "0", "3"]);
    (0..=COPIES_MAX).for_each(|number| looks.keep(look(number, 1)));
    assert_eq!(looks.held().1, COPIES_MAX);
    assert_eq!(ids(&looks).last(), Some(&COPIES_MAX.to_string()));
}
