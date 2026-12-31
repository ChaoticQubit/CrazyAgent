//! The editor's git as a whole: the program the editor starts and the built-in extension in the
//! editor's own sandbox, the bridge, and the host's half with a made-up owner and remote. On macOS
//! alone, since no editor starts confined elsewhere.

use std::fs;
use std::io::{BufRead as _, BufReader, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::super::editor::{index, reach};
use super::{Case, PROJECT};
use crate::editor::bridge::{Agents, Bridge, CAPABILITY_VARIABLE, SOCKET_VARIABLE};
use crate::editor::git_shim::tests::Desk;
use crate::editor::git_shim::{Hold, OwnGit, Reach, Reached};
use crate::poll_support::poll_until;

/// Starts the relay as the extension does and then runs each line it is given: a list of
/// commands that run at the same time, each with its words and its folder.
const RUNNER: &str = r#"
const { spawn } = require("node:child_process");
const { createInterface } = require("node:readline");
const { connectHost } = require("./out/session.js");
const { gitRelay } = require("./out/git-relay.js");
const call = connectHost(process.env, { get: async () => undefined, store: async () => {} }, () => {});
gitRelay(call, process.env);
const run = ({ words, folder, env }) => new Promise((done) => {
  const child = spawn(process.env.SHIM, words, { cwd: folder, env: { ...process.env, ...env }, stdio: ["ignore", "pipe", "pipe"] });
  const left = { out: "", err: "" };
  child.stdout.on("data", (text) => (left.out += text));
  child.stderr.on("data", (text) => (left.err += text));
  child.on("close", (code) => done({ code, ...left }));
});
createInterface({ input: process.stdin }).on("line", async (line) => {
  console.log(JSON.stringify(await Promise.all(JSON.parse(line).map(run))));
});
"#;

struct NoAgents;

impl Agents for NoAgents {
    fn listed(&self, _: &str) -> Result<Vec<sdk::generated::agents::Agent>, String> {
        Ok(Vec::new())
    }

    fn sent(&self, _: &str, _: String) -> Result<(), String> {
        Ok(())
    }
}

/// The host's half over the made-up owner of a case.
struct Owned(Arc<Case>);

struct Taken(Arc<Case>, index::Taken);

impl Hold for Taken {
    fn carry(self: Box<Self>, bytes: Vec<u8>) -> Result<(), String> {
        let Self(case, taken) = *self;
        case.with(|publish| index::carry(publish, taken, &bytes).map_err(str::to_owned))
    }
}

impl OwnGit for Owned {
    fn program(&self) -> Option<PathBuf> {
        None
    }

    fn hold(&self, project: &str) -> Result<Box<dyn Hold>, String> {
        let taken = self.0.with(|publish| index::take(publish, project))?;
        Ok(Box::new(Taken(Arc::clone(&self.0), taken)))
    }

    fn reach(&self, project: &str, asked: &Reach<'_>) -> Result<Reached, String> {
        self.0
            .with_stop(asked.stop, |publish| reach::reach(publish, project, asked))
    }
}

/// An open editor of a case's project.
struct Editor {
    case: Arc<Case>,
    bridge: Bridge,
    runner: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    _desk: Desk,
}

impl Drop for Editor {
    fn drop(&mut self) {
        let _ = self.runner.kill();
        let _ = self.runner.wait();
    }
}

fn node() -> PathBuf {
    let path = std::env::var_os("PATH").expect("a path");
    let found = std::env::split_paths(&path).map(|folder| folder.join("node"));
    let node = found.into_iter().find(|node| node.is_file());
    fs::canonicalize(node.expect("node is installed")).unwrap()
}

/// One command's exit code and what it said.
type Said = (i64, String);

impl Editor {
    fn open(case: Case) -> Self {
        let case = Arc::new(case);
        let held = tempfile::Builder::new()
            .prefix("ca-ew-")
            .tempdir_in(std::fs::canonicalize("/tmp").unwrap())
            .unwrap();
        let mut bridge = None;
        let desk = Desk::around(held, case.project.clone(), |folder, tmp| {
            let agents = Arc::new(NoAgents);
            let open = Bridge::open(folder, tmp, PROJECT, &case.project, agents).unwrap();
            open.serves_git(Arc::new(Owned(Arc::clone(&case))));
            let readable = vec![open.capability().to_path_buf()];
            bridge = Some(open);
            readable
        });
        let bridge = bridge.unwrap();
        let build = desk.build();
        fs::create_dir(build.join("out")).unwrap();
        let shipped = Path::new(env!("CARGO_MANIFEST_DIR")).join("../ide-extension/out");
        for file in fs::read_dir(shipped).unwrap().flatten() {
            fs::copy(file.path(), build.join("out").join(file.file_name())).unwrap();
        }
        fs::write(build.join("runner.js"), RUNNER).unwrap();
        let mut command = desk.command(
            &node(),
            &[
                (SOCKET_VARIABLE, bridge.socket().to_str().unwrap()),
                (CAPABILITY_VARIABLE, bridge.capability().to_str().unwrap()),
                ("SHIM", desk.shim().to_str().unwrap()),
            ],
        );
        command
            .arg(fs::canonicalize(build.join("runner.js")).unwrap())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());
        let mut runner = kernel_processes::spawn_gate::spawn(&mut command).unwrap();
        let input = runner.stdin.take().unwrap();
        let output = BufReader::new(runner.stdout.take().unwrap());
        Self {
            case,
            bridge,
            runner,
            input,
            output,
            _desk: desk,
        }
    }

    /// Starts commands at the same time, each with its folder and more variables.
    fn starts(&mut self, commands: &[(&[&str], &Path, Value)]) {
        let commands: Vec<Value> = commands
            .iter()
            .map(|(words, folder, env)| json!({ "words": words, "folder": folder, "env": env }))
            .collect();
        writeln!(self.input, "{}", json!(commands)).unwrap();
    }

    /// Waits for the commands started last.
    fn ended(&mut self) -> Vec<Said> {
        let mut line = String::new();
        self.output.read_line(&mut line).unwrap();
        let left: Vec<Value> = serde_json::from_str(&line).unwrap();
        let said = |one: &Value| {
            let words = one["err"].as_str().unwrap().to_owned();
            (one["code"].as_i64().unwrap(), words)
        };
        left.iter().map(said).collect()
    }

    /// Runs one command in the project.
    fn git(&mut self, words: &[&str]) -> Said {
        let project = self.case.project.clone();
        self.starts(&[(words, &project, json!({}))]);
        self.ended().remove(0)
    }

    fn goes(&mut self, words: &[&str]) {
        let (code, said) = self.git(words);
        assert_eq!(code, 0, "{words:?}: {said}");
    }

    /// Runs a push and answers the owner's question about it.
    fn pushes(&mut self, words: &[&str], approve: bool) -> Said {
        let project = self.case.project.clone();
        self.starts(&[(words, &project, json!({}))]);
        let served = self.bridge.served();
        let mut id = None;
        let until = Instant::now() + Duration::from_secs(60);
        assert!(poll_until(until, || {
            id = served.push_asked()["id"].as_str().map(str::to_owned);
            id.is_some()
        }));
        served.push_answered(&id.unwrap(), approve).unwrap();
        self.ended().remove(0)
    }

    /// What the owner's own git says the project is like.
    fn status(&self) -> String {
        self.case.git(&["status", "--porcelain"])
    }
}

#[test]
fn staging_and_committing_in_the_editor_change_the_owners_own_index() {
    let case = Case::following();
    let ran = case.home().join("ran");
    let touch = format!("touch '{}'", ran.display());
    case.git(&["config", "filter.x.clean", &format!("{touch}; cat")]);
    case.git(&["config", "core.fsmonitor", &touch]);
    case.git(&["config", "alias.add", &format!("!{touch}")]);
    let mut editor = Editor::open(case);
    editor.case.write("b.txt", "two\n");
    editor.case.write("filtered.bin", "x\n");
    editor.case.write(".gitattributes", "*.bin filter=x\n");

    editor.goes(&["add", "-A", "--", "b.txt"]);
    let project = editor.case.project.clone();
    let staged = |editor: &Editor| {
        editor.case.git(&[
            "-c",
            "core.fsmonitor=false",
            "diff",
            "--cached",
            "--name-only",
        ])
    };
    assert_eq!(staged(&editor), "b.txt");
    editor.goes(&["reset", "-q", "--", "b.txt"]);
    assert_eq!(staged(&editor), "");
    editor.goes(&["add", "-A", "--", "."]);
    assert!(
        !ran.exists(),
        "a program of the project ran outside the sandbox"
    );
    editor.goes(&[
        "-c",
        "user.useConfigOnly=true",
        "commit",
        "--quiet",
        "-m",
        "second",
    ]);
    assert_eq!(editor.case.git(&["log", "--format=%s", "-1"]), "second");
    editor.case.git(&["config", "--unset", "core.fsmonitor"]);
    editor.case.git(&["config", "--unset", "filter.x.clean"]);
    assert_eq!(editor.status(), "");
    assert!(!project.join(".git/index.lock").exists());
    let (code, said) = editor.git(&["add", "-N", "a.txt"]);
    assert_eq!(
        (code, said.contains("without staging")),
        (128, true),
        "{said}"
    );
}

#[test]
fn two_commits_at_once_never_lose_one_another() {
    let mut editor = Editor::open(Case::following());
    let project = editor.case.project.clone();
    editor.case.write("b.txt", "b");
    editor.case.write("c.txt", "c");
    editor.goes(&["add", "--", "b.txt", "c.txt"]);
    let one: &[&str] = &["commit", "-q", "-m", "one", "--", "b.txt"];
    let two: &[&str] = &["commit", "-q", "-m", "two", "--", "c.txt"];
    editor.starts(&[(one, &project, json!({})), (two, &project, json!({}))]);
    let ended = editor.ended();
    let done = ended.iter().filter(|(code, _)| *code == 0).count();
    assert!(done >= 1, "{ended:?}");
    for (_, said) in ended.iter().filter(|(code, _)| *code != 0) {
        assert!(
            said.contains("Another git process seems to be running"),
            "{said}"
        );
    }
    let count = editor.case.git(&["rev-list", "--count", "HEAD"]);
    assert_eq!(count, (1 + done).to_string());
    let left = editor
        .status()
        .lines()
        .filter(|line| line.starts_with("A "))
        .count();
    assert_eq!(left, 2 - done, "{}", editor.status());
}

#[test]
fn a_command_outside_the_projects_own_folder_changes_nothing() {
    let case = Case::following();
    case.git(&[
        "worktree",
        "add",
        "-q",
        ".crazyagent/worktrees/a1",
        "-b",
        "agent",
    ]);
    let agent = case.project.join(".crazyagent/worktrees/a1");
    let far = case.far().to_str().unwrap().to_owned();
    let allowed = ["-c", "protocol.file.allow=always"];
    case.git(&[&allowed[..], &["submodule", "add", "-q", &far, "sub"]].concat());
    case.git(&["commit", "-q", "-m", "sub"]);
    let sub = case.project.join("sub");
    let mut editor = Editor::open(case);
    for folder in [&agent, &sub] {
        let head = editor
            .case
            .git(&["-C", folder.to_str().unwrap(), "rev-parse", "HEAD"]);
        fs::write(folder.join("new.txt"), "x").unwrap();
        for words in [
            &["add", "new.txt"][..],
            &["commit", "-q", "--allow-empty", "-m", "x"],
            &["fetch"],
            &["push"],
        ] {
            editor.starts(&[(words, folder, json!({}))]);
            let (code, said) = editor.ended().remove(0);
            assert_eq!(code, 128, "{words:?}: {said}");
            let why = ["terminal", "error reading"];
            assert!(why.iter().any(|why| said.contains(why)), "{said}");
        }
        let status = editor
            .case
            .git(&["-C", folder.to_str().unwrap(), "status", "--porcelain"]);
        assert_eq!(status, "?? new.txt");
        let now = editor
            .case
            .git(&["-C", folder.to_str().unwrap(), "rev-parse", "HEAD"]);
        assert_eq!(now, head);
    }
    let project = editor.case.project.clone();
    let env = json!({ "GIT_DIR": agent.join(".git"), "GIT_INDEX_FILE": "/nowhere", "GIT_WORK_TREE": sub });
    editor.case.write("b.txt", "b");
    editor.starts(&[(&["add", "b.txt"], &project, env)]);
    assert_eq!(editor.ended().remove(0).0, 0);
    assert_eq!(
        editor.case.git(&["diff", "--cached", "--name-only"]),
        "b.txt"
    );
    assert!(!editor.case.went_out());
}

#[test]
fn the_editor_fetches_pulls_and_pushes_through_the_host() {
    let case = Case::following();
    let side = case.elsewhere("side", "side.txt");
    let theirs = case.elsewhere("main", "theirs.txt");
    case.git(&["update-ref", "refs/remotes/origin/gone", "main"]);
    let mut editor = Editor::open(case);
    editor.goes(&["fetch"]);
    assert_eq!(editor.case.git(&["rev-parse", "origin/side"]), side);
    assert_eq!(
        editor.case.git(&["branch", "-r", "--list", "origin/gone"]),
        "  origin/gone"
    );
    editor.goes(&["fetch", "--all", "--prune"]);
    assert_eq!(
        editor.case.git(&["branch", "-r", "--list", "origin/gone"]),
        ""
    );

    editor.goes(&["pull", "--tags", "origin", "main"]);
    assert_eq!(editor.case.git(&["rev-parse", "HEAD"]), theirs);
    assert_eq!(editor.status(), "");

    editor.case.write("mine.txt", "mine");
    editor.goes(&["add", "mine.txt"]);
    editor.goes(&["commit", "-q", "-m", "mine"]);
    editor.case.elsewhere("main", "more.txt");
    let (code, said) = editor.git(&["push", "origin", "main:main"]);
    assert_eq!(code, 1, "{said}");
    assert!(
        said.contains("error: failed to push some refs to"),
        "{said}"
    );
    let (code, said) = editor.git(&["pull", "-r", "origin", "main"]);
    assert_eq!(
        (code, said.contains("cannot rebase")),
        (128, true),
        "{said}"
    );
    editor.goes(&["pull", "origin", "main"]);
    assert!(editor.case.project.join("more.txt").exists());
    assert_eq!(editor.status(), "");

    let before = editor.case.git(&["rev-parse", "origin/main"]);
    let (code, said) = editor.pushes(&["push", "origin", "main:main"], false);
    assert_eq!(
        (code, said.contains("not confirmed")),
        (128, true),
        "{said}"
    );
    assert_eq!(editor.case.git(&["rev-parse", "origin/main"]), before);
    let (code, said) = editor.pushes(&["push", "origin", "main:main"], true);
    assert_eq!(code, 0, "{said}");
    let head = editor.case.git(&["rev-parse", "HEAD"]);
    assert_eq!(editor.case.git(&["rev-parse", "origin/main"]), head);
    assert_eq!(editor.case.there("main"), head);
}

#[test]
fn a_merge_that_conflicts_stays_open_for_the_owner() {
    let mut editor = Editor::open(Case::following());
    editor.case.elsewhere("main", "a.txt");
    editor.case.write("a.txt", "mine");
    editor.goes(&["commit", "-q", "-a", "-m", "mine"]);
    let (code, _) = editor.git(&["pull", "origin", "main"]);
    assert_eq!(code, 1);
    assert_eq!(editor.status(), "UU a.txt");
    editor.case.write("a.txt", "both");
    editor.goes(&["add", "a.txt"]);
    editor.goes(&["commit", "-q", "-m", "merged"]);
    assert_eq!(editor.status(), "");
    assert_eq!(
        editor
            .case
            .git(&["rev-list", "--count", "--merges", "HEAD"]),
        "1"
    );
}

#[test]
fn an_alias_is_the_command_it_stands_for_and_a_remote_one_asks_the_owner() {
    let case = Case::following();
    for (name, value) in [
        ("st", "status --short"),
        ("keep", "!git status"),
        ("save", "commit -q -m 'by an alias'"),
        ("send", "out main"),
        ("out", "push origin"),
        ("again", "again"),
        ("up", "remote update"),
        ("base", "rebase"),
    ] {
        case.git(&["config", &format!("alias.{name}"), value]);
    }
    case.write("b.txt", "two\n");
    case.git(&["add", "b.txt"]);
    let mut editor = Editor::open(case);
    editor.goes(&["st"]);
    editor.goes(&["save"]);
    let said = editor.case.git(&["log", "--format=%s", "-1"]);
    assert_eq!(said, "by an alias");
    let was = editor.case.there("main");
    let (code, _) = editor.pushes(&["send"], false);
    assert_ne!(code, 0);
    assert_eq!(editor.case.there("main"), was);
    let (code, said) = editor.pushes(&["send"], true);
    assert_eq!(code, 0, "{said}");
    let tip = editor.case.git(&["rev-parse", "HEAD"]);
    assert_eq!(editor.case.there("main"), tip);

    for (words, why) in [
        (&["keep"][..], "an alias that starts a program"),
        (&["again"], "so many others"),
        (&["base"], "rebase files"),
        (&["-c", "alias.p=push", "p", "origin", "main"], "with `-c`"),
        (&["--attr-source", "status", "push"], "--attr-source"),
        (&["up"], "transport 'ssh' not allowed"),
        (&["remote", "show", "origin"], "transport 'ssh' not allowed"),
        (
            &["archive", "--remote=origin", "HEAD"],
            "transport 'ssh' not allowed",
        ),
    ] {
        let (code, said) = editor.git(words);
        assert_ne!(code, 0, "{words:?}");
        assert!(said.contains(why), "{words:?}: {said}");
    }
}

#[test]
fn staging_works_in_a_project_whose_index_is_in_two_files() {
    let case = Case::following();
    case.git(&["config", "core.splitIndex", "true"]);
    case.write("b.txt", "by the owner\n");
    case.git(&["add", "b.txt"]);
    let mut editor = Editor::open(case);
    editor.case.write("c.txt", "in the editor\n");
    editor.goes(&["add", "c.txt"]);
    assert_eq!(editor.status(), "A  b.txt\nA  c.txt");
    editor.goes(&["commit", "-q", "-m", "both"]);
    assert_eq!(editor.status(), "");
}

#[test]
fn a_network_command_with_other_words_is_refused_and_nothing_goes_out() {
    let mut editor = Editor::open(Case::following());
    for words in [
        &["-c", "core.sshCommand=touch ran", "fetch"][..],
        &["-c", "remote.origin.url=ext::touch ran", "push"],
        &["--exec-path=/tmp", "fetch"],
        &["--git-dir=/tmp", "fetch"],
        &["fetch", "--upload-pack=touch ran", "origin"],
        &["fetch", "--upload-pack", "touch ran", "origin"],
        &["fetch", "ext::sh -c touch% ran", "main"],
        &["fetch", "../other", "main"],
        &["fetch", "--recurse-submodules"],
        &["push", "--receive-pack=touch ran", "origin", "main"],
        &["push", "--force", "origin", "main"],
        &["push", "--mirror", "origin"],
        &["push", "origin", "+main:main"],
        &["push", "origin", ":main"],
        &["pull", "--exec=touch ran"],
        &["ls-remote", "origin"],
        &["clone", "ssh://git@far.invalid/repo.git", "x"],
        &["submodule", "update", "--init"],
    ] {
        let (code, said) = editor.git(words);
        assert_eq!(code, 128, "{words:?}: {said}");
        assert!(
            said.starts_with("fatal: ") && said.contains("Use your own terminal"),
            "{said}"
        );
    }
    assert!(!editor.case.went_out());
    assert!(!editor.case.project.join("ran").exists());
}
