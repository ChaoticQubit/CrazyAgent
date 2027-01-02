use std::cell::Cell;
use std::fs;
use std::os::unix::fs::symlink;
use std::path::PathBuf;

use super::*;

const ID: &str = "ag-1";
const PIECE: u64 = files::PIECE_BYTES as u64;
const COMMIT: &str = "0123456789012345678901234567890123456789";

/// A project folder with one agent's copy, whose git folder is on a branch with no commit.
struct Project {
    _held: tempfile::TempDir,
    root: PathBuf,
    copy: PathBuf,
}

impl Project {
    fn new() -> Self {
        let held = tempfile::tempdir().expect("a folder");
        let root = held.path().join("project");
        let copy = root.join(".crazyagent/worktrees").join(ID);
        for folder in [
            root.join(".git/objects"),
            root.join(".git/worktrees").join(ID),
            copy.join(".git/objects"),
            copy.join(".git/refs/heads"),
        ] {
            fs::create_dir_all(folder).expect("a folder");
        }
        fs::write(copy.join(".git/HEAD"), "ref: refs/heads/main\n").expect("a head");
        Self {
            _held: held,
            root,
            copy,
        }
    }

    fn renewed(&self) -> Result<(), &'static str> {
        self.renewed_until(&|| false)
    }

    fn renewed_until(&self, over: &dyn Fn() -> bool) -> Result<(), &'static str> {
        Copy {
            root: &self.root,
            id: ID,
            base: COMMIT,
            over,
        }
        .renewed(&|folder| {
            let away = self.away();
            fs::create_dir_all(&away).expect("a folder");
            let name = folder.file_name().expect("a name");
            fs::rename(folder, away.join(name)).expect("put away");
        })
    }

    /// Where a row puts what a renewal takes out of the admin folder.
    fn away(&self) -> PathBuf {
        self.root.with_file_name("away")
    }

    fn outside(&self) -> PathBuf {
        let outside = self.root.with_file_name("outside");
        fs::create_dir_all(outside.join("refs")).expect("a folder");
        fs::create_dir_all(outside.join("objects")).expect("a folder");
        fs::write(outside.join("HEAD"), "ref: refs/heads/main\n").expect("a head");
        outside
    }
}

fn listed(folder: &Path) -> Vec<String> {
    let entries = fs::read_dir(folder).expect("a folder");
    let mut names: Vec<String> = entries
        .map(|entry| {
            let name = entry.expect("an entry").file_name();
            name.to_string_lossy().into_owned()
        })
        .collect();
    names.sort();
    names
}

#[test]
fn a_link_on_the_way_to_the_git_folder_is_refused_and_nothing_is_written_through_it() {
    for link in [".crazyagent/worktrees/ag-1/.git", ".crazyagent/worktrees"] {
        let project = Project::new();
        let outside = project.outside();
        fs::create_dir_all(outside.join(ID).join(".git")).expect("a folder");
        let before = listed(&outside);
        fs::remove_dir_all(project.root.join(link)).expect("removed");
        symlink(&outside, project.root.join(link)).expect("a link");
        assert_eq!(project.renewed(), Err(UNSAFE), "{link}");
        assert_eq!(listed(&outside), before, "{link}");
        assert!(listed(&outside.join(ID).join(".git")).is_empty(), "{link}");
    }
}

#[test]
fn a_git_folder_exchanged_for_a_link_meanwhile_is_put_back_and_refused() {
    let project = Project::new();
    let outside = project.outside();
    let before = listed(&outside);
    let place = project.root.join("place");
    fs::create_dir_all(place.join(GIT)).expect("a folder");
    let open = |path: &Path| files::folder(path).expect("a folder");
    let above = open(&project.root);
    let (at, copy) = (open(&place), open(&project.copy));
    let (new, old) = (open(&place.join(GIT)), open(&project.copy.join(GIT)));
    fs::rename(project.copy.join(GIT), project.copy.join("moved")).expect("moved");
    symlink(&outside, project.copy.join(GIT)).expect("a link");
    let done = swapped(&above, &at, &copy, &old, &new);
    assert_eq!(done, Err(UNSAFE));
    assert!(project.copy.join(GIT).is_symlink());
    assert!(!place.join(GIT).is_symlink());
    assert!(holds(&at, &new));
    assert!(!holds(&copy, &old));
    assert_eq!(listed(&outside), before);
}

#[test]
fn what_git_would_not_have_written_is_refused_and_leaves_the_copy_as_it_was() {
    let commands = "the commit\ngpg.program = x\n";
    for (name, text, code) in [
        ("HEAD", "ref: ../../HEAD\n", UNSAFE),
        ("HEAD", commands, UNSAFE),
        ("refs/heads/x", "ref: refs/../../x\n", UNSAFE),
        ("packed-refs", commands, UNSAFE),
        ("MERGE_HEAD", commands, UNSAFE),
        ("commondir", "../inner\n", UNSAFE),
        ("BISECT_LOG", "git bisect start\n", UNSAFE),
        ("modules/x/config", "", NESTED),
        ("worktrees/x/gitdir", "/x\n", NESTED),
        ("rebase-merge/git-rebase-todo", "x ./evil\n", RUNS_PROGRAMS),
        (
            "rebase-merge/git-rebase-todo",
            " exec ./evil\n",
            RUNS_PROGRAMS,
        ),
        ("rebase-merge/strategy", "evil\n", RUNS_PROGRAMS),
        ("rebase-merge/gpg_sign_opt", "-Sx\n", RUNS_PROGRAMS),
        ("rebase-merge/autostash", "--index\n", RUNS_PROGRAMS),
        (
            "rebase-apply/apply-opt",
            "'--unsafe-paths'\n",
            RUNS_PROGRAMS,
        ),
        ("sequencer/todo", "exec ./evil\n", RUNS_PROGRAMS),
        (
            "sequencer/opts",
            "[options]\n\tstrategy = evil\n",
            RUNS_PROGRAMS,
        ),
        (
            "sequencer/opts",
            "[options]\n\tgpg-sign = x\n",
            RUNS_PROGRAMS,
        ),
        ("sequencer/opts", "[options]\n\tedit = a\\\n", RUNS_PROGRAMS),
    ] {
        let project = Project::new();
        let file = project.copy.join(GIT).join(name);
        fs::create_dir_all(file.parent().expect("a folder")).expect("a folder");
        fs::write(&file, text).expect("a file");
        assert_eq!(project.renewed(), Err(code), "{name} {text}");
        assert_eq!(fs::read_to_string(&file).expect("kept"), text, "{name}");
        let admin = project.root.join(".git/worktrees").join(ID);
        assert!(listed(&admin).is_empty(), "{name}");
    }
}

#[test]
fn a_plan_of_gits_own_steps_and_the_split_index_and_borrowed_files_are_kept() {
    let project = Project::new();
    let shared = format!("sharedindex.{COMMIT}");
    let content = format!("lfs/objects/01/23/{}", "01".repeat(32));
    let kept = [
        (
            "rebase-merge/git-rebase-todo",
            "pick 0123 one\n# exec x\n\nlabel y\n",
        ),
        ("rebase-merge/strategy", "ort\n"),
        ("rebase-apply/0001", "From 0123\n"),
        ("rebase-apply/apply-opt", "\n"),
        (
            "sequencer/opts",
            "[options]\n\tstrategy = ort\n\tsignoff = true\n",
        ),
        ("index", "DIRC"),
        (shared.as_str(), "DIRC"),
        (content.as_str(), "large"),
        ("shallow", COMMIT),
    ];
    for (name, text) in kept {
        let file = project.copy.join(GIT).join(name);
        fs::create_dir_all(file.parent().expect("a folder")).expect("a folder");
        fs::write(file, text).expect("a file");
    }
    fs::write(project.copy.join(GIT).join("index.lock"), "").expect("a lock");
    project.renewed().expect("made anew");
    for (name, text) in kept {
        let now = fs::read_to_string(project.copy.join(GIT).join(name)).expect(name);
        assert_eq!(now, text, "{name}");
    }
    assert!(!project.copy.join(GIT).join("index.lock").exists());
}

/// Every folder and file below a folder and itself, each after all that is in it.
fn bottom_up(folder: &Path) -> Vec<PathBuf> {
    let mut all = Vec::new();
    for name in listed(folder) {
        let path = folder.join(name);
        match path.is_dir() {
            true => all.extend(bottom_up(&path)),
            false => all.push(path),
        }
    }
    all.push(folder.to_path_buf());
    all
}

#[test]
fn the_new_git_folder_is_written_out_before_it_is_used_and_the_old_ones_place_before_it_is_told() {
    use std::os::unix::fs::MetadataExt as _;
    let project = Project::new();
    for name in [
        "refs/heads/agent/deep/x",
        "logs/refs/heads/agent/deep/x",
        "rebase-merge/onto",
    ] {
        let file = project.copy.join(GIT).join(name);
        fs::create_dir_all(file.parent().expect("a folder")).expect("a folder");
        fs::write(file, COMMIT).expect("a file");
    }
    files::STEPS.with_borrow_mut(Vec::clear);
    project.renewed().expect("made anew");
    let steps = files::STEPS.with_borrow(Clone::clone);
    let last = |step: files::Step| steps.iter().rposition(|done| *done == step);
    let settled = |path: &Path| {
        let number = fs::metadata(path).expect("an entry").ino();
        last(files::Step::Settled(number)).unwrap_or_else(|| panic!("{} is lost", path.display()))
    };
    let exchanged = last(files::Step::Exchanged).expect("exchanged");
    let git = project.copy.join(GIT);
    for path in bottom_up(&git) {
        assert!(settled(&path) < exchanged, "{} is late", path.display());
        if path != git {
            let above = path.parent().expect("a folder");
            assert!(settled(&path) < settled(above), "{}", path.display());
        }
    }
    let admin = project.root.join(".git/worktrees").join(ID);
    let place = admin.join(&listed(&admin)[0]);
    for path in [&project.copy, &place, &admin] {
        assert!(settled(path) > exchanged, "{} is early", path.display());
    }
}

#[test]
fn an_earlier_git_folder_is_put_away_and_nothing_else_of_the_admin_folder_is() {
    let project = Project::new();
    let admin = project.root.join(".git/worktrees").join(ID);
    let earlier = "raise-0123456789abcdef";
    let others = ["raise-1", "raise-0123456789abcdeX", "mine"];
    for name in others.into_iter().chain([earlier]) {
        fs::create_dir(admin.join(name)).expect("a folder");
    }
    project.renewed().expect("made anew");
    let left = listed(&admin);
    assert!(!left.contains(&earlier.to_owned()), "{left:?}");
    assert!(others.iter().all(|name| left.contains(&(*name).to_owned())));
    assert_eq!(left.len(), others.len() + 1, "{left:?}");
    assert_eq!(listed(&project.away()), [earlier]);
}

#[test]
fn a_large_file_is_copied_in_pieces_and_no_further_than_there_is_time() {
    let held = tempfile::tempdir().expect("a folder");
    let (from, to) = (held.path().join("from"), held.path().join("to"));
    for folder in [&from, &to] {
        fs::create_dir(folder).expect("a folder");
    }
    let pieces = 40;
    let file = fs::File::create(from.join("large")).expect("a file");
    file.set_len(pieces * PIECE).expect("a size");
    let folders = [&from, &to].map(|folder| files::folder(folder).expect("open"));
    let asked = Cell::new(0);
    let copied = |allowed: u64| {
        let over = || {
            asked.set(asked.get() + 1);
            asked.get() > allowed
        };
        files::copy(&folders[0], &folders[1], b"large", &over)
    };
    assert_eq!(copied(3), Err(TOOK_LONG));
    let size = || fs::metadata(to.join("large")).expect("the copy").len();
    assert_eq!((asked.get(), size()), (4, 3 * PIECE));
    fs::remove_file(to.join("large")).expect("removed");
    assert_eq!(copied(u64::MAX), Ok(()));
    assert_eq!(size(), pieces * PIECE);
}

#[test]
fn a_git_folder_with_a_file_no_work_makes_that_large_is_refused_unread() {
    for name in ["index", "MERGE_MSG", "logs/HEAD"] {
        let case = Project::new();
        let at = case.copy.join(".git").join(name);
        fs::create_dir_all(at.parent().expect("a folder")).expect("a folder");
        let file = fs::File::create(&at).expect("a file");
        file.set_len(files::KEPT_BYTES_MAX + 1).expect("a size");
        let asked = Cell::new(0);
        let over = || asked.replace(asked.get() + 1) == u64::MAX;
        assert_eq!(case.renewed_until(&over), Err(UNSAFE), "{name}");
        let pieces = files::KEPT_BYTES_MAX / PIECE;
        assert!(asked.get() < pieces, "{name} was read: {}", asked.get());
        assert_eq!(
            fs::metadata(&at).expect("there").len(),
            files::KEPT_BYTES_MAX + 1
        );
    }
}

#[test]
fn a_link_in_a_copy_passes_and_a_folder_of_many_entries_is_left_once_the_time_is_over() {
    let project = Project::new();
    let outside = project.outside();
    fs::create_dir(outside.join(".git")).expect("a repository");
    fs::remove_dir_all(project.copy.join(".git")).expect("no git folder of its own");
    symlink(&outside, project.copy.join("sub")).expect("a link");
    let many = project.copy.join("many");
    fs::create_dir(&many).expect("a folder");
    for n in 0..3000 {
        fs::write(many.join(n.to_string()), "").expect("a file");
    }
    let asked = Cell::new(0);
    let judged = |allowed: usize| {
        asked.set(0);
        let over = || asked.replace(asked.get() + 1) >= allowed;
        let (root, id, base) = (&project.root, ID, COMMIT);
        let over = &over;
        Copy {
            root,
            id,
            base,
            over,
        }
        .judged()
    };
    assert_eq!(judged(usize::MAX), Ok(()));
    assert_eq!(
        judged(2),
        Err(TOOK_LONG),
        "within the folder of many entries"
    );
    assert_eq!(asked.get(), 3);
}
