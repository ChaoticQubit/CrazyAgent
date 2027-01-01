use std::fs;
use std::io;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use kernel_sandbox::python_tool::PythonTool;
use kernel_storage::folder::Below;

use super::build::{self, Build, Built, Limits};
use super::marks;
use super::store::{self, Basis, Ended, Store, digest};
use crate::agents::tests::{Case, git, layout_of};
use crate::sdk_install::uv_tool;

/// A stand-in for graphify: it lists the files it was given, by name, as its graph.
pub(super) const LISTS: &str = "[ \"$1 $2\" = 'update .' ] || exit 2\n\
    mkdir graphify-out && : > names && find . -type f -o -type l | sort > names && mv names graphify-out/graph.json\n\
    printf 'report' > graphify-out/GRAPH_REPORT.md\n";

/// Installs a stand-in for graphify the way the app installs the real one. Inputs: the host's
/// folder and the shell lines it runs.
pub(super) fn install(state_root: &Path, script: &str) -> PathBuf {
    let environment = state_root.join("setup/uv/tools/graphifyy/env-1/venv");
    let program = environment.join("bin/graphify");
    fs::create_dir_all(program.parent().expect("a folder")).expect("an environment");
    fs::write(environment.join("pyvenv.cfg"), "home = /usr/bin\n").expect("its settings");
    fs::write(&program, format!("#!/bin/sh\n{script}")).expect("the stand-in");
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).expect("executable");
    let bin = state_root.join("setup/bin");
    fs::create_dir_all(&bin).expect("a folder");
    let _ = fs::remove_file(bin.join("graphify"));
    symlink(&program, bin.join("graphify")).expect("linked");
    environment
}

fn commit(project: &Path, files: &[(&str, &str)]) -> String {
    for (name, text) in files {
        let file = project.join(name);
        fs::create_dir_all(file.parent().expect("a folder")).expect("a folder");
        fs::write(file, text).expect("a file");
    }
    git(project, &["add", "-A", "-f"]);
    git(project, &["commit", "-qm", "files"]);
    git(project, &["rev-parse", "HEAD"])
}

struct Room {
    case: Case,
    tip: String,
    tool: PythonTool,
}

impl Room {
    fn new(script: &str, files: &[(&str, &str)]) -> Self {
        let case = Case::new();
        install(&case.state_root(), script);
        let tip = commit(&case.project, files);
        let layout = layout_of(&case.env);
        let tool = uv_tool::installed(&layout.setup(), "graphify").expect("installed");
        Self { case, tip, tool }
    }

    fn built_within(
        &self,
        limits: Limits,
        hidden: &[String],
        stopping: &dyn Fn() -> bool,
    ) -> Result<Built, &'static str> {
        Build {
            layout: &layout_of(&self.case.env),
            exec: &self.case.caps.exec,
            root: &self.case.project,
            tip: &self.tip,
            hidden,
            tool: &self.tool,
            limits,
            stopping,
        }
        .run()
    }

    fn graph(&self, hidden: &[String]) -> String {
        let built = self
            .built_within(Limits::USUAL, hidden, &|| false)
            .expect("built");
        fs::read_to_string(built.folder().join("graphify-out/graph.json")).expect("a graph")
    }

    /// Whether a build left any file, process folder or sandbox profile of its own.
    fn is_clean(&self) -> bool {
        let state = self.case.state_root();
        let empty = |name: &str| {
            fs::read_dir(state.join(name)).map_or(true, |mut entries| entries.next().is_none())
        };
        empty(build::SCRATCH) && empty("agents") && empty("sandbox-profiles")
    }
}

#[test]
fn a_hidden_folders_names_are_not_in_the_graph() {
    let room = Room::new(
        LISTS,
        &[
            ("src/main.rs", "fn main() {}"),
            ("src/password_reset.rs", "fn reset() {}"),
            ("Plans/budget.md", "x"),
            (".github/notes.md", "x"),
            ("graphify-out/graph.json", "planted"),
            ("deploy/server.key", "x"),
            ("deploy/passwords.txt", "x"),
            ("deploy/notes.txt", "-----BEGIN PRIVATE KEY-----"),
            (
                "deploy/credentials.py",
                "KEY = '-----BEGIN PRIVATE KEY-----'",
            ),
            ("Old", "a file where a hidden folder was"),
        ],
    );
    symlink("/etc/hosts", room.case.project.join("hosts")).expect("a link");
    git(&room.case.project, &["add", "-A", "-f"]);
    git(&room.case.project, &["commit", "-qm", "link"]);
    fs::write(room.case.project.join("not-committed.rs"), "x").expect("a file");
    let tip = git(&room.case.project, &["rev-parse", "HEAD"]);
    let room = Room { tip, ..room };
    let hidden = ["plans", "old"].map(|name| room.case.project.join(name).display().to_string());
    let graph = room.graph(&hidden);
    assert_eq!(
        graph.lines().collect::<Vec<_>>(),
        [
            "./kept.txt",
            "./names",
            "./src/main.rs",
            "./src/password_reset.rs"
        ]
    );
    assert!(room.is_clean());
}

#[test]
fn a_projects_settings_and_attributes_run_nothing_while_its_files_are_written() {
    let room = Room::new(
        LISTS,
        &[("a.rs", "fn a() {}"), (".gitattributes", "* filter=evil\n")],
    );
    let project = &room.case.project;
    let mark = project.join("ran");
    let run = format!("touch '{}'; cat", mark.display());
    git(project, &["config", "filter.evil.smudge", &run]);
    git(project, &["config", "filter.evil.process", &run]);
    git(project, &["config", "core.fsmonitor", &run]);
    let hook = project.join(".git/hooks/post-checkout");
    fs::write(&hook, format!("#!/bin/sh\n{run}\n")).expect("a hook");
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).expect("executable");
    assert!(room.graph(&[]).contains("./a.rs"));
    assert!(!mark.exists());
}

#[test]
fn a_build_reads_no_project_or_host_file_writes_only_its_folder_and_has_no_network() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a listener");
    let port = listener.local_addr().expect("its address").port();
    let room = Room::new("exit 1\n", &[("a.rs", "x")]);
    let state = room.case.state_root();
    let home = PathBuf::from(&room.case.env[0].1);
    fs::write(home.join("private.txt"), "mine").expect("a file");
    fs::create_dir_all(state.join("graphs/other")).expect("a folder");
    fs::write(state.join("graphs/other/graph.json"), "theirs").expect("a graph");
    let environment = state.join("setup/uv/tools/graphifyy/env-1/venv");
    let project = &room.case.project;
    let script = format!(
        "mkdir graphify-out; exec 2>/dev/null\n\
         reads() {{ cat \"$1\" >/dev/null && echo \"read $1\"; }}\n\
         writes() {{ (echo x > \"$1\") && echo \"wrote $1\"; }}\n\
         {{\n\
         reads '{project}/kept.txt'; reads '{project}/.git/HEAD'; reads '{home}/private.txt'\n\
         reads '{state}/graphs/other/graph.json'; reads '{state}/engine.db'\n\
         writes '{project}/new'; writes '{home}/new'; writes '{state}/new'\n\
         writes '{environment}/bin/graphify'; writes '{environment}/new'\n\
         /usr/bin/nc -z -w 2 127.0.0.1 {port} && echo connected\n\
         echo done\n\
         }} > graphify-out/graph.json\n",
        project = project.display(),
        home = home.display(),
        state = state.display(),
        environment = environment.display(),
    );
    install(&state, &script);
    assert_eq!(room.graph(&[]), "done\n");
    let reached = std::process::Command::new("/usr/bin/nc")
        .args(["-z", "-w", "2", "127.0.0.1", &port.to_string()])
        .status()
        .expect("nc runs");
    assert!(
        reached.success(),
        "the listener answers outside the sandbox"
    );
}

#[test]
fn a_build_over_its_time_memory_or_size_is_ended_and_leaves_nothing() {
    let room = Room::new(
        "exec /usr/bin/tail -f /dev/null\n",
        &[("a.rs", "x"), ("b.rs", "x")],
    );
    let usual = Limits::USUAL;
    let cases = [
        (
            Limits {
                time: Duration::from_secs(2),
                ..usual
            },
            build::TOO_LONG,
        ),
        (Limits { memory: 1, ..usual }, build::TOO_MUCH_MEMORY),
        (Limits { files: 2, ..usual }, build::TOO_LARGE),
        (Limits { bytes: 3, ..usual }, build::TOO_LARGE),
    ];
    for (limits, code) in cases {
        let since = Instant::now();
        let ended = room.built_within(limits, &[], &|| false);
        assert_eq!(ended.err(), Some(code), "{limits:?}");
        assert!(since.elapsed() < Duration::from_secs(30), "{code}");
        assert!(room.is_clean(), "{code}");
    }
    let since = Instant::now();
    let stopped = room.built_within(usual, &[], &|| since.elapsed() > Duration::from_secs(1));
    assert_eq!(stopped.err(), Some(build::STOPPED));
    assert!(room.is_clean());
}

#[test]
fn a_tool_that_fails_or_a_commit_that_is_gone_gives_no_graph() {
    let room = Room::new("exit 3\n", &[("a.rs", "x")]);
    let ended = room.built_within(Limits::USUAL, &[], &|| false);
    assert_eq!(ended.err(), Some(build::FAILED));
    let gone = Room {
        tip: "1".repeat(40),
        ..room
    };
    let ended = gone.built_within(Limits::USUAL, &[], &|| false);
    assert_eq!(ended.err(), Some(build::UNREADABLE));
    assert!(gone.is_clean());
}

fn ended(tip: &str) -> Ended {
    Ended {
        basis: Basis {
            tip: tip.into(),
            hidden: digest(&[]),
            tool: "tool".into(),
        },
        at_ms: 5,
        code: None,
    }
}

/// A folder as a build leaves it, with a graph of one text.
fn made(at: &Path, graph: &str) -> PathBuf {
    let folder = at.join(format!("made-{graph}"));
    fs::create_dir_all(folder.join("graphify-out")).expect("a folder");
    fs::write(folder.join("graphify-out/graph.json"), graph).expect("a graph");
    fs::write(folder.join("graphify-out/GRAPH_REPORT.md"), "report").expect("a report");
    folder
}

#[test]
fn a_kept_graph_is_replaced_whole_and_a_failure_leaves_the_last_one() {
    let root = tempfile::tempdir().expect("a folder");
    let store = Store::of(root.path(), "p1").expect("a store");
    assert!(store.is_on() && store.built().is_none());
    assert!(
        store
            .keep(&made(root.path(), "one"), &ended("1"))
            .expect("kept")
    );
    assert_eq!(store.built(), Some(ended("1")));
    let failed = Ended {
        code: Some(build::FAILED.into()),
        ..ended("2")
    };
    store.note_failure(&failed).expect("noted");
    assert_eq!(
        (store.built(), store.failed()),
        (Some(ended("1")), Some(failed))
    );
    assert!(
        store
            .keep(&made(root.path(), "three"), &ended("3"))
            .expect("kept")
    );
    assert_eq!((store.built(), store.failed()), (Some(ended("3")), None));
    let worktree = root.path().join("worktree");
    fs::create_dir(&worktree).expect("a worktree");
    assert!(store.place(&worktree, &digest(&[])).expect("placed"));
    let copy = worktree.join("graphify-out");
    assert_eq!(
        fs::read_to_string(copy.join("graph.json")).expect("a copy"),
        "three"
    );
    fs::write(copy.join("graph.json"), "changed by the agent").expect("written");
    let other = root.path().join("other");
    fs::create_dir(&other).expect("a worktree");
    assert!(store.place(&other, &digest(&[])).expect("placed"));
    let copy = fs::read_to_string(other.join("graphify-out/graph.json")).expect("a copy");
    assert_eq!(copy, "three");
    assert!(Store::of(root.path(), "../p1").is_none());
}

#[test]
fn a_graph_replaced_only_in_part_is_not_taken_for_the_last_one() {
    let root = tempfile::tempdir().expect("a folder");
    let store = Store::of(root.path(), "p1").expect("a store");
    let first = made(&root.path().join("first"), "one");
    assert!(store.keep(&first, &ended("aaa")).expect("kept"));
    let report = root.path().join("graphs/p1/GRAPH_REPORT.md");
    let _ = fs::remove_file(&report);
    fs::create_dir(&report).expect("in the way");
    let second = made(&root.path().join("second"), "two");
    fs::write(second.join("graphify-out/GRAPH_REPORT.md"), "report").expect("a report");
    assert!(store.keep(&second, &ended("bbb")).is_err());
    assert_eq!(store.built(), None);
}

#[test]
fn a_link_in_a_builds_folder_is_not_followed_out_of_it() {
    let root = tempfile::tempdir().expect("a folder");
    let store = Store::of(root.path(), "p1").expect("a store");
    let secret = root.path().join("secret");
    fs::write(&secret, "mine").expect("a file");
    let linked = made(root.path(), "linked");
    fs::remove_file(linked.join("graphify-out/graph.json")).expect("removed");
    symlink(&secret, linked.join("graphify-out/graph.json")).expect("a link");
    assert!(!store.keep(&linked, &ended("1")).expect("judged"));
    let folder = made(root.path(), "folder");
    let elsewhere = made(root.path(), "elsewhere");
    fs::remove_dir_all(folder.join("graphify-out")).expect("removed");
    symlink(elsewhere.join("graphify-out"), folder.join("graphify-out")).expect("a link");
    assert!(!store.keep(&folder, &ended("1")).expect("judged"));
    let empty = made(root.path(), "");
    assert!(!store.keep(&empty, &ended("1")).expect("judged"));
    assert!(store.built().is_none());
}

#[test]
fn a_copy_never_goes_through_or_over_what_the_project_has_at_its_name() {
    let root = tempfile::tempdir().expect("a folder");
    let store = Store::of(root.path(), "p1").expect("a store");
    assert!(
        store
            .keep(&made(root.path(), "one"), &ended("1"))
            .expect("kept")
    );
    let outside = root.path().join("outside");
    fs::create_dir(&outside).expect("a folder");
    let hidden = digest(&[]);
    let worktree = |name: &str| {
        let folder = root.path().join(name);
        fs::create_dir(&folder).expect("a worktree");
        folder
    };
    let linked = worktree("linked");
    symlink(&outside, linked.join("graphify-out")).expect("a link");
    let own = worktree("own");
    fs::create_dir(own.join("graphify-out")).expect("a folder");
    symlink(outside.join("new"), own.join("graphify-out/graph.json")).expect("a link");
    let file = worktree("file");
    fs::write(file.join("graphify-out"), "theirs").expect("a file");
    for folder in [&linked, &own, &file] {
        assert!(!store.place(folder, &hidden).expect("judged"));
    }
    assert_eq!(fs::read_dir(&outside).expect("read").count(), 0);
    assert_eq!(
        fs::read_to_string(file.join("graphify-out")).expect("read"),
        "theirs"
    );
    let whole = root.path().join("whole");
    symlink(&outside, &whole).expect("a link");
    assert!(store.place(&whole, &hidden).is_err());
    let plain = worktree("plain");
    assert!(
        !store
            .place(&plain, &digest(&["plans".into()]))
            .expect("judged")
    );
    store.turn(false).expect("off");
    assert!(!store.is_on() && store.built().is_none());
    assert!(!store.place(&plain, &hidden).expect("judged"));
    store.turn(true).expect("on");
    assert!(store.is_on() && !store.place(&plain, &hidden).expect("judged"));
    assert_eq!(fs::read_dir(&plain).expect("read").count(), 0);
}

/// A disk that cannot share blocks makes the copy a real one inside an agent's start, so only
/// a small graph is copied there.
#[test]
fn a_graph_too_large_to_copy_quickly_is_left_out() {
    let root = tempfile::tempdir().expect("a folder");
    let folder = Below::open(root.path()).expect("the folder");
    let from = root.path().join("from");
    fs::write(&from, "graph").expect("a graph");
    store::written(
        &fs::File::open(&from).expect("open"),
        &folder,
        "small",
        &mut Vec::new(),
    )
    .expect("copied");
    assert_eq!(fs::read(root.path().join("small")).expect("read"), b"graph");
    let large = fs::OpenOptions::new()
        .write(true)
        .open(&from)
        .expect("open");
    large.set_len(store::WRITTEN_BYTES_MAX + 1).expect("larger");
    let refused = store::written(
        &fs::File::open(&from).expect("open"),
        &folder,
        "large",
        &mut Vec::new(),
    );
    assert_eq!(
        refused.expect_err("too large").kind(),
        io::ErrorKind::FileTooLarge
    );
    assert!(!root.path().join("large").exists());
}

#[test]
fn a_branch_whose_files_cannot_be_looked_at_is_never_told_as_unchanged() {
    let root = tempfile::tempdir().expect("a folder");
    let heads = root.path().join(".git/refs/heads");
    fs::create_dir_all(&heads).expect("a git folder");
    fs::write(heads.join("main"), "0123\n").expect("a branch");
    let of = |branch: &str| marks(root.path(), branch);
    let readable = of("main").expect("all looked at");
    assert!(readable.iter().any(Option::is_some));
    let absent = of("none").expect("one that is not there can be told");
    assert!(absent.iter().all(Option::is_none));
    assert_eq!(of(""), Some(absent), "a HEAD on no branch");
    let rights = |mode| {
        let mode = fs::Permissions::from_mode(mode);
        fs::set_permissions(&heads, mode).expect("its rights");
    };
    rights(0o000);
    let shut = of("main");
    rights(0o755);
    assert_eq!(shut, None);
    assert_eq!(of("main"), Some(readable));
}

/// The graph file that somebody else makes after the look for room stays, and only what the
/// placing made is removed, a copy that failed half way included.
#[test]
fn a_failed_placing_removes_only_the_files_it_made() {
    let root = tempfile::tempdir().expect("a folder");
    let store = Store::of(root.path(), "p1").expect("a store");
    let first = made(root.path(), "one");
    assert!(store.keep(&first, &ended("1")).expect("kept"));
    let kept = root.path().join("graphs/p1");
    let below = Below::open(&kept).expect("the kept folder");
    let write_only = fs::OpenOptions::new()
        .write(true)
        .open(kept.join("graph.json"))
        .expect("open");
    let read = fs::File::open(kept.join("graph.json")).expect("open");
    for (theirs, graph) in [
        (Some("graph.json"), &read),
        (Some("GRAPH_REPORT.md"), &read),
        (None, &write_only),
    ] {
        let worktree = root.path().join(theirs.unwrap_or("half"));
        let copy = worktree.join("graphify-out");
        fs::create_dir_all(&copy).expect("a worktree");
        if let Some(name) = theirs {
            fs::write(copy.join(name), "theirs").expect("made after the look");
        }
        let open = Below::open(&worktree).expect("the worktree");
        let unplaced = store
            .put(&below, graph, &open, store.built())
            .expect_err("not placed");
        assert!(!unplaced.stays, "{theirs:?}");
        let held: Vec<_> = fs::read_dir(&copy)
            .into_iter()
            .flatten()
            .map(|entry| entry.expect("an entry").file_name())
            .collect();
        assert_eq!(
            held,
            theirs
                .map(std::ffi::OsString::from)
                .into_iter()
                .collect::<Vec<_>>()
        );
        if let Some(name) = theirs {
            assert_eq!(fs::read(copy.join(name)).expect("read"), b"theirs");
        }
    }
}
