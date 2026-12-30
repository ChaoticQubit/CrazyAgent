use std::fs;
use std::io::Write as _;
use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;
use std::process::Command;

use super::super::editor::index::{carry, shared, take};
use super::super::sweep_at_start;
use super::{Case, PROJECT};

/// A project with a commit of two files.
fn project() -> Case {
    let case = Case::repository();
    case.write("a.txt", "one\n");
    case.write("dir/b.txt", "one\n");
    case.git(&["add", "."]);
    case.git(&["commit", "-q", "-m", "first"]);
    case
}

impl Case {
    fn index(&self) -> PathBuf {
        self.project.join(".git/index")
    }

    fn lock(&self) -> PathBuf {
        self.project.join(".git/index.lock")
    }

    /// Runs git on a copy of the project's index, as the editor's own does. Output: the copy.
    fn privately(&self, commands: &[&[&str]]) -> Vec<u8> {
        let copy = self.folder.path().join("private-index");
        let _none_yet = fs::copy(self.index(), &copy);
        for args in commands {
            let out = Command::new("/usr/bin/git")
                .args(*args)
                .current_dir(&self.project)
                .env("GIT_INDEX_FILE", &copy)
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_AUTHOR_NAME", "o")
                .env("GIT_AUTHOR_EMAIL", "o@example.invalid")
                .env("GIT_COMMITTER_NAME", "o")
                .env("GIT_COMMITTER_EMAIL", "o@example.invalid")
                .output()
                .expect("git runs");
            assert!(out.status.success(), "git {args:?}: {out:?}");
        }
        fs::read(copy).expect("the private index")
    }

    fn carried(&self, private: &[u8]) -> Result<(), &'static str> {
        self.with(|publish| carry(publish, take(publish, PROJECT)?, private))
    }
}

#[test]
fn what_a_command_staged_reaches_the_projects_index_and_nothing_else_does() {
    let case = project();
    case.write("a.txt", "two\n");
    case.write("new file.txt", "new\n");
    fs::remove_file(case.project.join("dir/b.txt")).unwrap();
    fs::remove_dir(case.project.join("dir")).unwrap();
    case.write("dir", "a file now\n");
    fs::set_permissions(case.index(), fs::Permissions::from_mode(0o640)).unwrap();
    let private = case.privately(&[&["add", "-A"]]);

    case.carried(&private).unwrap();

    let mode = fs::metadata(case.index()).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o640);
    let staged = case.git(&["diff", "--cached", "--name-status"]);
    assert_eq!(staged, "M\ta.txt\nA\tdir\nD\tdir/b.txt\nA\tnew file.txt");
    assert_eq!(case.git(&["status", "--porcelain"]).lines().count(), 4);
    assert!(!case.lock().exists());
}

#[test]
fn what_is_staged_reaches_an_index_that_git_keeps_in_two_files() {
    for ours in ["true", "false"] {
        let case = project();
        case.git(&["config", "core.splitIndex", "true"]);
        case.write("own.txt", "staged by the owner\n");
        case.git(&["add", "own.txt"]);
        case.git(&["update-index", "--split-index"]);
        case.write("own.txt", "staged again\n");
        case.git(&["add", "own.txt"]);
        let split = || {
            let index = fs::read(case.index()).unwrap();
            index.windows(4).any(|part| part == b"link")
        };
        assert!(split());
        case.write("a.txt", "two\n");
        let setting = format!("core.splitIndex={ours}");
        let private = case.privately(&[&["-c", &setting, "add", "a.txt"]]);

        case.carried(&private).unwrap();

        assert!(!split());
        for file in fs::read_dir(case.project.join(".git")).unwrap().flatten() {
            if file
                .file_name()
                .to_string_lossy()
                .starts_with("sharedindex.")
            {
                fs::remove_file(file.path()).unwrap();
            }
        }
        let staged = case.git(&["diff", "--cached", "--name-status"]);
        assert_eq!(staged, "M\ta.txt\nA\town.txt");
        assert_eq!(case.git(&["show", ":own.txt"]), "staged again");
        assert_eq!(case.git(&["show", ":a.txt"]), "two");
    }
}

#[test]
fn only_the_part_that_git_reads_names_the_rest_of_an_index() {
    for (format, version) in [
        ("sha1", "2"),
        ("sha1", "4"),
        ("sha256", "2"),
        ("sha256", "4"),
    ] {
        let case = Case::new();
        case.git(&["init", "-q", "--object-format", format]);
        for name in ["link", "a-link", "ab-link", "abc-link", "abcd-link", "z"] {
            case.write(name, "one\n");
        }
        case.git(&["add", "."]);
        case.git(&["update-index", "--index-version", version]);
        let named = |index: &[u8]| shared(index).into_iter().collect::<Vec<_>>();
        let whole = fs::read(case.index()).unwrap();
        assert_eq!(named(&whole), Vec::<String>::new(), "{format} {version}");

        case.git(&["update-index", "--split-index"]);
        for changed in [false, true] {
            if changed {
                case.write("z", "two\n");
                case.git(&["-c", "core.splitIndex=true", "add", "z"]);
            }
            let names = named(&fs::read(case.index()).unwrap());
            assert_eq!(names.len(), 1, "{format} {version}");
            assert!(case.project.join(".git").join(&names[0]).exists());
        }
    }
    let mut made_up = b"DIRC\0\0\0\x02\0\0\0\0".to_vec();
    made_up.extend(b"link\0\0\0\0".repeat(1 << 12));
    made_up.extend([0; 20]);
    assert!(shared(&made_up).into_iter().count() <= 1);
}

#[test]
fn a_file_that_is_left_out_of_the_folder_stays_left_out() {
    let case = project();
    case.git(&["update-index", "--skip-worktree", "dir/b.txt"]);
    fs::remove_dir_all(case.project.join("dir")).unwrap();
    case.write("a.txt", "two\n");
    case.git(&["add", "a.txt"]);
    let two = case.git(&["rev-parse", ":a.txt"]);
    let changed = format!("100644,{two},dir/b.txt");
    let private = case.privately(&[
        &["update-index", "--cacheinfo", &changed],
        &["update-index", "--skip-worktree", "dir/b.txt"],
    ]);
    case.carried(&private).unwrap();
    assert_eq!(case.git(&["ls-files", "-t"]), "H a.txt\nS dir/b.txt");
    assert_eq!(
        case.git(&["status", "--porcelain"]),
        "M  a.txt\nM  dir/b.txt"
    );

    let private = case.privately(&[&["update-index", "--no-skip-worktree", "dir/b.txt"]]);
    case.carried(&private).unwrap();
    assert_eq!(case.git(&["ls-files", "-t"]), "H a.txt\nH dir/b.txt");
}

#[test]
fn an_editor_is_told_of_a_disk_a_lock_cannot_be_known_again_on() {
    let case = project();
    case.write("a.txt", "two\n");
    let private = case.privately(&[&["add", "a.txt"]]);
    let before = fs::read(case.index()).unwrap();
    let told = crate::own_lock::disk::plain(|| case.carried(&private)).unwrap_err();
    assert!(told.contains("Move the project"), "{told}");
    assert_eq!(fs::read(case.index()).unwrap(), before);
    assert!(!case.lock().exists());
}

#[test]
fn a_commit_leaves_the_index_that_goes_with_it() {
    let case = project();
    case.write("a.txt", "two\n");
    let private = case.privately(&[&["commit", "-q", "-a", "-m", "second"]]);
    case.carried(&private).unwrap();
    assert_eq!(case.git(&["status", "--porcelain"]), "");
    assert_eq!(case.git(&["log", "--format=%s"]), "second\nfirst");
}

#[test]
fn a_first_file_is_staged_in_a_project_with_no_index_yet() {
    let case = Case::repository();
    case.write("a.txt", "one\n");
    let private = case.privately(&[&["add", "a.txt"]]);
    assert!(!case.index().exists());
    case.carried(&private).unwrap();
    assert_eq!(case.git(&["ls-files"]), "a.txt");
}

#[test]
fn the_sides_of_a_conflict_are_carried_and_so_is_its_end() {
    let case = project();
    case.git(&["checkout", "-q", "-b", "side"]);
    case.write("a.txt", "side\n");
    case.git(&["commit", "-q", "-a", "-m", "side"]);
    case.git(&["checkout", "-q", "main"]);
    case.write("a.txt", "main\n");
    case.git(&["commit", "-q", "-a", "-m", "main"]);
    let copy = case.folder.path().join("private-index");
    fs::copy(case.index(), &copy).unwrap();
    let merged = Command::new("/usr/bin/git")
        .args(["-c", "user.name=o", "-c", "user.email=o@example.invalid"])
        .args(["merge", "-q", "side"])
        .current_dir(&case.project)
        .env("GIT_INDEX_FILE", &copy)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert_eq!(merged.status.code(), Some(1));
    case.carried(&fs::read(&copy).unwrap()).unwrap();
    assert_eq!(case.git(&["ls-files", "-u"]).lines().count(), 3);

    case.write("a.txt", "both\n");
    let private = case.privately(&[&["add", "a.txt"]]);
    case.carried(&private).unwrap();
    assert_eq!(case.git(&["ls-files", "-u"]), "");
    assert_eq!(case.git(&["status", "--porcelain"]), "M  a.txt");
}

#[test]
fn an_index_that_was_made_up_changes_nothing() {
    let case = project();
    let before = fs::read(case.index()).unwrap();
    let entry = |path: &str| {
        let blob = case.git(&["rev-parse", "HEAD:a.txt"]);
        let id: Vec<u8> = (0..20)
            .map(|at| u8::from_str_radix(&blob[at * 2..at * 2 + 2], 16).unwrap())
            .collect();
        let mut body = b"DIRC\0\0\0\x02\0\0\0\x01".to_vec();
        body.extend([0_u8; 24]);
        body.extend(0o100_644_u32.to_be_bytes());
        body.extend([0_u8; 12]);
        body.extend(&id);
        body.extend(u16::try_from(path.len()).unwrap().to_be_bytes());
        body.extend(path.as_bytes());
        body.extend(vec![0_u8; 8 - (62 + path.len()) % 8]);
        body.extend([0_u8; 20]);
        body
    };
    let gone = {
        let copy = case.folder.path().join("gone");
        let out = Command::new("/usr/bin/git")
            .args(["update-index", "--add", "--cacheinfo"])
            .arg("100644,1234567890123456789012345678901234567890,x.txt")
            .current_dir(&case.project)
            .env("GIT_INDEX_FILE", &copy)
            .output()
            .unwrap();
        assert!(out.status.success());
        fs::read(copy).unwrap()
    };
    for (at, made_up) in [
        entry(".git/hooks/pre-commit"),
        entry("../outside.txt"),
        entry("/etc/outside"),
        gone,
        b"not an index".to_vec(),
        Vec::new(),
    ]
    .into_iter()
    .enumerate()
    {
        assert!(case.carried(&made_up).is_err(), "{at}");
        assert_eq!(fs::read(case.index()).unwrap(), before);
        assert!(!case.lock().exists());
    }
}

#[test]
fn while_the_index_is_held_no_other_git_changes_it() {
    let case = project();
    case.write("a.txt", "two\n");
    case.with(|publish| {
        let taken = take(publish, PROJECT).unwrap();
        let second = take(publish, PROJECT).map(|_| ()).unwrap_err();
        assert!(second.contains("Another git process seems to be running"));
        assert!(case.lock().exists());
        let other = Command::new("/usr/bin/git")
            .args(["add", "a.txt"])
            .current_dir(&case.project)
            .output()
            .unwrap();
        assert!(!other.status.success());
        drop(taken);
        assert!(!case.lock().exists());
    });
    case.git(&["add", "a.txt"]);
}

#[test]
fn a_lock_of_another_git_is_never_taken_away() {
    let case = project();
    fs::write(case.lock(), "theirs").unwrap();
    case.with(|publish| assert!(take(publish, PROJECT).is_err()));
    assert_eq!(fs::read(case.lock()).unwrap(), b"theirs");
    fs::remove_file(case.lock()).unwrap();
    case.with(|publish| {
        let taken = take(publish, PROJECT).unwrap();
        fs::remove_file(case.lock()).unwrap();
        fs::write(case.lock(), "theirs").unwrap();
        drop(taken);
    });
    assert_eq!(fs::read(case.lock()).unwrap(), b"theirs");
}

fn dated(file: &std::path::Path, at: std::time::SystemTime) {
    let file = fs::File::options().write(true).open(file).unwrap();
    file.set_modified(at).unwrap();
}

#[test]
fn a_file_changed_in_the_second_it_was_staged_in_still_shows_as_changed() {
    let case = project();
    case.git(&["config", "core.checkStat", "minimal"]);
    let then = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
    let file = case.project.join("a.txt");
    dated(&file, then);
    case.git(&["add", "--renormalize", "a.txt"]);
    case.git(&["update-index", "--refresh"]);
    dated(&case.index(), then);
    fs::remove_file(&file).unwrap();
    case.write("a.txt", "two\n");
    dated(&file, then);
    case.write("dir/b.txt", "changed\n");
    let private = case.privately(&[&["add", "dir/b.txt"]]);
    case.carried(&private).unwrap();
    assert_eq!(
        case.git(&["status", "--porcelain"]),
        " M a.txt\nM  dir/b.txt"
    );
}

/// Every step of a hold on the index and of what is put into it.
const STEPS: [&str; 4] = ["noted", "made", "held", "filled"];

/// Leaves the disk as it is when the host dies at a step of a carry, then starts the host
/// again. `meanwhile` runs at that step.
fn stopped_at(point: &str, meanwhile: &dyn Fn(&Case)) -> Case {
    let case = project();
    case.write("a.txt", "two\n");
    let private = case.privately(&[&["add", "a.txt"]]);
    let before = fs::read(case.index()).unwrap();
    let records = case.layout.state_root().join(super::super::SCRATCH);
    let aside = tempfile::tempdir_in(case.folder.path()).unwrap();
    let left = std::cell::RefCell::new(Vec::new());
    let at = |now: &str| {
        if now != point {
            return;
        }
        meanwhile(&case);
        let git = fs::read_dir(case.project.join(".git")).unwrap().flatten();
        let ours = git.filter(|entry| entry.file_name().to_string_lossy().starts_with("index."));
        let noted = fs::read_dir(&records).unwrap().flatten();
        let noted = noted.filter(|entry| entry.file_type().unwrap().is_file());
        for (number, entry) in ours.chain(noted).enumerate() {
            let copy = aside.path().join(number.to_string());
            fs::rename(entry.path(), &copy).unwrap();
            left.borrow_mut().push((copy, entry.path()));
        }
        std::panic::resume_unwind(Box::new("stopped"));
    };
    let stopped = std::panic::AssertUnwindSafe(|| {
        case.with_steps(&|| false, &at, |publish| {
            carry(publish, take(publish, PROJECT)?, &private)
        })
    });
    assert!(std::panic::catch_unwind(stopped).is_err(), "{point}");
    fs::write(case.index(), &before).unwrap();
    for (copy, place) in left.into_inner() {
        fs::rename(copy, place).unwrap();
    }
    sweep_at_start(case.layout.state_root());
    assert_eq!(fs::read(case.index()).unwrap(), before, "{point}");
    case
}

/// A second command that wants the index while the first is at some step, and what it is told.
fn wants_it_too(case: &Case) {
    let told = case.with(|publish| take(publish, PROJECT).map(drop));
    if case.lock().exists() {
        assert!(
            told.unwrap_err()
                .contains("Another git process seems to be running")
        );
    }
}

/// Another program that writes into the lock and gives it a second name.
fn writes_into_it(case: &Case) {
    if let Ok(mut lock) = fs::File::options().append(true).open(case.lock()) {
        lock.write_all(b"more").unwrap();
        fs::hard_link(case.lock(), case.folder.path().join("second-name")).unwrap();
    }
}

#[test]
fn a_stop_at_any_step_leaves_the_index_whole_and_unlocked() {
    let alone = |_: &Case| ();
    for point in STEPS {
        for meanwhile in [&alone as &dyn Fn(&Case), &wants_it_too, &writes_into_it] {
            let case = stopped_at(point, meanwhile);
            let git = fs::read_dir(case.project.join(".git")).unwrap().flatten();
            let locks = git.filter(|entry| entry.file_name().to_string_lossy().contains("lock"));
            assert_eq!(locks.count(), 0, "{point}");
            case.write("a.txt", "three\n");
            case.git(&["add", "a.txt"]);
            assert_eq!(case.git(&["status", "--porcelain"]), "M  a.txt");
            let private = case.privately(&[&["reset", "-q"]]);
            case.carried(&private).unwrap();
            assert_eq!(case.git(&["diff", "--cached", "--name-only"]), "");
        }
    }
}

#[test]
fn a_stop_before_the_lock_is_made_leaves_the_lock_another_git_makes() {
    let theirs = |case: &Case| fs::write(case.lock(), "").unwrap();
    let case = stopped_at("noted", &theirs);
    assert!(case.lock().exists());
}

#[test]
fn commands_at_once_take_turns_and_leave_no_lock() {
    for point in STEPS {
        let case = project();
        case.write("a.txt", "two\n");
        let private = case.privately(&[&["add", "a.txt"]]);
        let at = |now: &str| {
            if now == point {
                wants_it_too(&case);
            }
        };
        case.with_steps(&|| false, &at, |publish| {
            carry(publish, take(publish, PROJECT)?, &private)
        })
        .unwrap();
        assert!(!case.lock().exists(), "{point}");
        case.with(|publish| take(publish, PROJECT).map(drop))
            .unwrap();
        assert_eq!(case.git(&["diff", "--cached", "--name-only"]), "a.txt");
    }
}

/// What is done to a lock, and how.
type Change<'c> = (&'c str, &'c dyn Fn(&Case));

#[test]
fn what_is_written_into_the_lock_or_linked_to_it_never_becomes_the_index() {
    let changes: [Change; 3] = [
        ("more bytes", &|case| {
            let lock = fs::File::options().append(true).open(case.lock());
            lock.unwrap().write_all(b"more").unwrap();
        }),
        ("another name", &|case| {
            fs::hard_link(case.lock(), case.project.join("name")).unwrap();
        }),
        ("another file", &|case| {
            fs::remove_file(case.lock()).unwrap();
            fs::write(case.lock(), "theirs").unwrap();
        }),
    ];
    for (what, change) in changes {
        let case = project();
        case.write("a.txt", "two\n");
        let private = case.privately(&[&["add", "a.txt"]]);
        let before = fs::read(case.index()).unwrap();
        let at = |now: &str| {
            if now == "filled" {
                change(&case);
            }
        };
        let done = case.with_steps(&|| false, &at, |publish| {
            carry(publish, take(publish, PROJECT)?, &private)
        });
        assert!(done.is_err(), "{what}");
        assert_eq!(fs::read(case.index()).unwrap(), before, "{what}");
        assert_eq!(case.lock().exists(), what == "another file");
    }
}

/// A program in the editor's sandbox that, whenever it is told to, keeps each new file of the
/// git folder open and gives it one more name, and that at the end writes into what it kept.
#[cfg(target_os = "macos")]
const KEEPER: &str = r#"
$| = 1;
mkdir "kept";
my @held;
sub keep { open(my $each, ">>", $_[0]) or return; push(@held, $each); }
my %seen = map { $_ => 1 } glob(".git/*");
while (my $word = <STDIN>) {
  if ($word eq "write\n") {
    for my $name (glob("kept/*")) {
      keep($name);
    }
    for my $each (@held) { syswrite($each, "more"); }
    print scalar(@held), "\n";
    exit;
  }
  for my $name (grep { !$seen{$_} } glob(".git/*")) {
    link($name, "kept/" . rand());
    keep($name);
  }
  print "done\n";
}
"#;

#[cfg(target_os = "macos")]
#[test]
fn a_program_of_the_editor_never_holds_the_file_that_becomes_the_index() {
    use std::io::{BufRead as _, BufReader};
    use std::process::Stdio;

    let case = project();
    case.write("a.txt", "two\n");
    let private = case.privately(&[&["add", "a.txt"]]);
    let held = tempfile::Builder::new()
        .prefix("ca-ei-")
        .tempdir_in(std::fs::canonicalize("/tmp").unwrap())
        .unwrap();
    let project = case.project.clone();
    let desk = crate::editor::git_shim::tests::Desk::around(held, project, |_, _| Vec::new());
    let mut command = desk.command(std::path::Path::new("/usr/bin/perl"), &[]);
    command.args(["-e", KEEPER]);
    command.stdin(Stdio::piped()).stdout(Stdio::piped());
    let mut keeper = command.spawn().unwrap();
    let mut answers = BufReader::new(keeper.stdout.take().unwrap()).lines();
    let input = keeper.stdin.take().unwrap();
    let mut tell = |word: &str| {
        writeln!(&input, "{word}").unwrap();
        answers.next().unwrap().unwrap()
    };
    assert_eq!(tell("look"), "done");
    let tell = std::cell::RefCell::new(tell);
    let steps = std::cell::Cell::new(0);
    let at = |_: &str| {
        steps.set(steps.get() + 1);
        assert_eq!(tell.borrow_mut()("look"), "done");
    };
    case.with_steps(&|| false, &at, |publish| {
        carry(publish, take(publish, PROJECT).unwrap(), &private).unwrap();
    });
    assert!(steps.get() >= 3);
    let whole = fs::read(case.index()).unwrap();
    fs::write(case.project.join(".git/plain"), "").unwrap();
    assert_eq!(tell.borrow_mut()("look"), "done");
    assert_eq!(
        tell.borrow_mut()("write"),
        "2",
        "only the plain file and its other name"
    );
    assert!(keeper.wait().unwrap().success());
    assert_ne!(fs::read(case.project.join(".git/plain")).unwrap(), b"");
    assert_eq!(fs::read(case.index()).unwrap(), whole);
    assert_eq!(case.git(&["status", "--porcelain"]), "M  a.txt\n?? kept/");
}
