use crate::case::{Case, bounded, text};
use crate::entries::{Place, add, drive_roots, folder, mount_manager, null_device, remove, shown};
use crazyagent_win_sandbox::dacl::{ALL_APPLICATION_PACKAGES, DRIVE_ROOT_RIGHTS};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

const LIMIT: Duration = Duration::from_secs(20);
const GIT: &str = r"C:\Program Files\Git";
/// Every way a Node program starts another one, named by its first argument, and the two names
/// a pipe may have. It prints how the way ended; a way that never ends is stopped from outside.
const WAYS: &str = r#"
const { execFileSync, execFile, spawnSync, fork } = require('child_process');
const { openSync, readFileSync } = require('fs');
const way = process.argv[2];
const git = ['git', ['--version']];
const say = (error, out) =>
  console.log(way, error ? 'failed ' + (error.code || error.message) : 'ended', String(out ?? '').trim());
const listen = (name) =>
  require('net').createServer().on('error', say).listen(name, function () {
    say(null, 'listening');
    this.close();
  });
const quiet = (stdio) => {
  const { error, status } = spawnSync(...git, { stdio });
  return say(error, 'status ' + status);
};
const ways = {
  'pipes': () => say(null, execFileSync(...git)),
  'pipes-later': () => execFile(...git, say),
  'inherit': () => quiet('inherit'),
  'ignore': () => quiet('ignore'),
  'files': () => {
    const file = openSync('said.txt', 'w');
    quiet(['ignore', file, file]);
    say(null, readFileSync('said.txt'));
  },
  'fork': () => fork(__filename, ['child']).on('message', (word) => say(null, word)),
  'child': () => process.send('word from the child', () => process.disconnect()),
  'plain-pipe-name': () => listen('\\\\.\\pipe\\crazyagent-probe'),
  'local-pipe-name': () => listen('\\\\.\\pipe\\LOCAL\\crazyagent-probe'),
};
ways[way]();
"#;

/// One program and what it is started with.
struct Start {
    label: &'static str,
    program: String,
    args: Vec<String>,
    extra: Vec<(&'static str, String)>,
}

fn start(label: &'static str, program: &str, args: &[&str]) -> Start {
    Start {
        label,
        program: program.to_owned(),
        args: args.iter().map(|arg| (*arg).to_owned()).collect(),
        extra: Vec::new(),
    }
}

/// The first program of this name on the search path.
fn on_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|folder| folder.join(name))
        .find(|program| program.is_file())
}

/// The variables the app gives a Windows agent, with git's and the harness's folders in front
/// of the system's on the search path, and both harnesses told to make no side traffic.
fn variables(case: &Case, git: &Path) -> Vec<(String, String)> {
    let home = text(&case.home);
    let tmp = text(&case.tmp);
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    let path = format!(
        r"{}\cmd;{root}\System32;{root};{root}\System32\Wbem;{root}\System32\WindowsPowerShell\v1.0",
        text(git)
    );
    [
        ("USERPROFILE", home.clone()),
        ("HOME", home.clone()),
        ("APPDATA", format!(r"{home}\AppData\Roaming")),
        ("LOCALAPPDATA", format!(r"{home}\AppData\Local")),
        ("CODEX_HOME", format!(r"{home}\.codex")),
        ("TEMP", tmp.clone()),
        ("TMP", tmp.clone()),
        ("TMPDIR", tmp),
        ("SystemRoot", root.clone()),
        ("SystemDrive", root[..2].to_owned()),
        ("windir", root.clone()),
        ("ComSpec", format!(r"{root}\System32\cmd.exe")),
        ("PATHEXT", ".COM;.EXE;.BAT;.CMD".into()),
        ("PATH", path),
        ("GIT_AUTHOR_NAME", "probe".into()),
        ("GIT_AUTHOR_EMAIL", "probe@example.invalid".into()),
        ("GIT_COMMITTER_NAME", "probe".into()),
        ("GIT_COMMITTER_EMAIL", "probe@example.invalid".into()),
        ("GIT_CONFIG_NOSYSTEM", "1".into()),
        ("GIT_TERMINAL_PROMPT", "0".into()),
        ("GIT_CONFIG_GLOBAL", "/dev/null".into()),
        ("GIT_CONFIG_COUNT", "2".into()),
        ("GIT_CONFIG_KEY_0", "credential.helper".into()),
        ("GIT_CONFIG_VALUE_0", String::new()),
        ("GIT_CONFIG_KEY_1", "safe.bareRepository".into()),
        ("GIT_CONFIG_VALUE_1", "explicit".into()),
        ("NPM_CONFIG_USERCONFIG", "/dev/null".into()),
        ("DISABLE_AUTOUPDATER", "1".into()),
        ("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1".into()),
    ]
    .into_iter()
    .map(|(name, value)| (name.to_owned(), value))
    .collect()
}

/// Writes the files the starts use: the ways, one test and one npm script. Output: the ways.
fn files(case: &Case) -> String {
    let ways = case.home.join("ways.js");
    let test = "import test from 'node:test';\ntest('one', () => {});\n";
    let package = r#"{"name":"probe","scripts":{"hello":"node -p 1+1"}}"#;
    for (file, content) in [
        (ways.clone(), WAYS),
        (case.project.join("one.test.mjs"), test),
        (case.project.join("package.json"), package),
    ] {
        fs::write(file, content).expect("a file the starts use");
    }
    text(&ways)
}

fn starts(node: &Path, ways: &str) -> Vec<Start> {
    let program = text(node);
    let folder = node.parent().expect("a folder of node.exe");
    let npm = text(&folder.join(r"node_modules\npm\bin\npm-cli.js"));
    let mut all: Vec<Start> = [
        "pipes",
        "pipes-later",
        "inherit",
        "ignore",
        "files",
        "fork",
        "plain-pipe-name",
        "local-pipe-name",
    ]
    .into_iter()
    .map(|way| start(way, &program, &[ways, way]))
    .collect();
    all.push(start("test-runner", &program, &["--test", "one.test.mjs"]));
    all.push(start("npm-run", &program, &[&npm, "run", "hello"]));
    for start in &mut all {
        start.extra = vec![("PATH", text(folder))];
    }
    all
}

fn users() -> PathBuf {
    let own = PathBuf::from(std::env::var("USERPROFILE").expect("USERPROFILE is set"));
    own.parent().expect("a folder of all users").to_owned()
}

/// The places that hold an entry: those only an administrator may change name `everyone`, the
/// user's own folders above the box's name this one container.
pub fn places(case: &Case, harness: &Path, everyone: &[u8]) -> Vec<Place> {
    let users = users();
    let mut all: Vec<Place> = drive_roots()
        .into_iter()
        .chain([
            null_device(),
            mount_manager(),
            folder(&text(&users), DRIVE_ROOT_RIGHTS, everyone),
        ])
        .map(|place| place.naming(everyone))
        .collect();
    let own: BTreeSet<&Path> = [case.project.as_path(), case.home.as_path(), harness]
        .into_iter()
        .flat_map(|path| path.ancestors().skip(1))
        .filter(|path| path.starts_with(&users) && *path != users)
        .collect();
    let (sid, _) = case.sid();
    all.extend(
        own.into_iter()
            .map(|path| folder(&text(path), DRIVE_ROOT_RIGHTS, &sid)),
    );
    all
}

/// The access lists the entries change, as Windows prints them now.
pub fn watched() -> Vec<(String, String)> {
    let own = users().join(std::env::var("USERNAME").unwrap_or_default());
    let paths = drive_roots()
        .into_iter()
        .chain([null_device(), mount_manager()])
        .map(|place| place.path)
        .chain([text(&users()), text(&own)]);
    paths.map(|path| (path.clone(), shown(&path))).collect()
}

/// Prints whether each list reads as it did before.
pub fn compare(number: &str, before: &[(String, String)]) {
    for (path, list) in before {
        println!(
            "PROBE {number}.entries.{path} as-before={}",
            shown(path) == *list
        );
    }
}

/// Starts every way once with one Node and prints a line for each. `helper` is none for the
/// comparison outside the box.
fn round(name: &str, helper: Option<&str>, node: &Path) {
    let git = Path::new(GIT);
    let folder = node.parent().expect("a folder of node.exe");
    let case = Case::new(&format!("node-{name}"), &[text(git), text(folder)]);
    let ways = files(&case);
    let variables = variables(&case, git);
    let held = helper.map_or_else(Vec::new, |_| {
        places(&case, folder, &ALL_APPLICATION_PACKAGES)
    });
    for place in &held {
        println!("PROBE 8.{name}.add.{} {}", place.path, add(place));
    }
    if let Some(helper) = helper {
        println!("PROBE 8.{name}.box {}", case.warm(helper, LIMIT * 5).line());
    }
    for start in starts(node, &ways) {
        let args: Vec<&str> = start.args.iter().map(String::as_str).collect();
        let mut command = match helper {
            Some(helper) => case.command(helper, &start.program, &args),
            None => {
                let mut command = Command::new(&start.program);
                command.args(&args).current_dir(&case.project);
                command
            }
        };
        command.env_clear().envs(variables.iter().cloned());
        for (variable, value) in &start.extra {
            let before = variables.iter().find(|(name, _)| name == "PATH");
            match (*variable, before) {
                ("PATH", Some((_, path))) => command.env("PATH", format!("{value};{path}")),
                _ => command.env(variable, value),
            };
        }
        let ran = bounded(command, LIMIT);
        println!("PROBE 8.{name}.{} {}", start.label, ran.said(300, 300));
    }
    if helper.is_some() {
        println!("PROBE 8.{name}.box-after {}", case.release());
    }
    for place in &held {
        println!("PROBE 8.{name}.remove.{} {}", place.path, remove(place));
    }
}

/// How a Node program may start another one in the box, with the Node on the search path and
/// with a newer one, each outside the box too. Every entry is taken back.
pub fn all(helper: &str, newer: &str) {
    let node = on_path("node.exe").expect("node.exe is on the search path");
    let newer = Path::new(newer).join("node.exe");
    let before = watched();
    for (name, node) in [("path", &node), ("newer", &newer)] {
        round(&format!("{name}-outside"), None, node);
        round(&format!("{name}-box"), Some(helper), node);
    }
    compare("8", &before);
}
