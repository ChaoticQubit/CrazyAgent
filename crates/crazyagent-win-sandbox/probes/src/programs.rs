use crate::case::{Case, bounded, exit, short, system, text};
use crate::console::Screen;
use crate::entries::{Place, add, drive_roots, folder, mount_manager, null_device, remove, shown};
use crate::names::{Names, give_to_each, in_own_logon, lead_pipes};
use crate::sys::{Launch, job, launch, wait};
use crazyagent_win_sandbox::dacl::{ALL_APPLICATION_PACKAGES, DRIVE_ROOT_RIGHTS};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

const LIMIT: Duration = Duration::from_secs(30);
const GIT: &str = r"C:\Program Files\Git";
/// Every way a Node program starts another one, named by its first argument. It prints how the
/// way ended; a way that never ends is stopped from outside.
const WAYS_JS: &str = r#"
const { execFileSync, execFile, fork } = require('child_process');
const way = process.argv[2];
const git = ['git', ['--version']];
const say = (error, out) =>
  console.log(way, error ? 'failed ' + (error.code || error.message) : 'ended', String(out ?? '').trim());
const ways = {
  'pipes': () => say(null, execFileSync(...git)),
  'pipes-later': () => execFile(...git, say),
  'fork': () => fork(__filename, ['child']).on('message', (word) => say(null, word)),
  'child': () => process.send('word from the child', () => process.disconnect()),
};
ways[way]();
"#;
/// The same for Python: a run that reads the answer, a pool of processes, and asyncio.
const WAYS_PY: &str = r#"
import asyncio, multiprocessing, subprocess, sys

def double(number):
    return number * 2

async def later():
    git = await asyncio.create_subprocess_exec('git', '--version', stdout=subprocess.PIPE)
    out, _ = await git.communicate()
    return out.decode().strip()

if __name__ == '__main__':
    way = sys.argv[1]
    if way == 'run':
        print(way, subprocess.run(['git', '--version'], capture_output=True, text=True).stdout)
    elif way == 'pool':
        with multiprocessing.Pool(2) as pool:
            print(way, pool.map(double, [1, 2]))
    else:
        print(way, asyncio.run(later()))
"#;
/// The smallest server a harness can start and talk to over its input and output.
const SERVER_JS: &str = r#"
require('readline').createInterface({ input: process.stdin }).on('line', (line) => {
  const { id, method, params } = JSON.parse(line);
  if (id === undefined) return;
  const result = method === 'initialize'
    ? { protocolVersion: params.protocolVersion, capabilities: { tools: {} }, serverInfo: { name: 'probe', version: '1.0.0' } }
    : { tools: [] };
  console.log(JSON.stringify({ jsonrpc: '2.0', id, result }));
});
"#;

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
        ("MCP_TIMEOUT", "10000".into()),
    ]
    .into_iter()
    .map(|(name, value)| (name.to_owned(), value))
    .collect()
}

/// The programs the rows start, each where the workflow or the runner put it.
struct Tools {
    node: PathBuf,
    newer: PathBuf,
    python: PathBuf,
    rust: PathBuf,
    claude: PathBuf,
    sample: PathBuf,
}

impl Tools {
    fn find(folder: &Path) -> Self {
        let parent = |program: &str| {
            let program = on_path(program).expect("the program is on the search path");
            program.parent().expect("a folder of a program").to_owned()
        };
        Self {
            node: parent("node.exe"),
            newer: folder.join("newer"),
            python: parent("python.exe"),
            rust: PathBuf::from(std::env::var_os("RUST_BIN").expect("RUST_BIN is set")),
            claude: folder.join("harness"),
            sample: folder.join("sample"),
        }
    }

    /// The folders the box reads: each program's own, and all of the toolchain.
    fn read(&self) -> Vec<PathBuf> {
        let toolchain = self.rust.parent().expect("a folder of the toolchain");
        [&self.node, &self.newer, &self.python, &self.claude]
            .into_iter()
            .cloned()
            .chain([toolchain.to_owned()])
            .collect()
    }
}

/// The largest file of this name under a folder, since a package may also carry a small
/// stand-in for the real program.
fn largest(folder: &Path, name: &str, depth: usize) -> Option<(u64, PathBuf)> {
    let found = fs::read_dir(folder).ok()?.flatten().filter_map(|entry| {
        let kind = entry.file_type().ok()?;
        if kind.is_dir() && depth > 0 {
            return largest(&entry.path(), name, depth - 1);
        }
        let same = entry.file_name().eq_ignore_ascii_case(name);
        (kind.is_file() && same).then(|| (entry.metadata().map_or(0, |of| of.len()), entry.path()))
    });
    found.max()
}

fn copy(from: &Path, to: &Path) {
    fs::create_dir_all(to).expect("a folder of the copy");
    for entry in fs::read_dir(from).expect("a folder to copy").flatten() {
        let target = to.join(entry.file_name());
        if entry.path().is_dir() {
            copy(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).expect("a file of the copy");
        }
    }
}

/// Writes what the rows use into the box's home: the ways, this program, the library Node
/// loads, the server and the harness's note of it.
fn files(case: &Case, tools: &Tools) {
    let own = std::env::current_exe().expect("this program's path");
    fs::copy(
        own.with_file_name("pipes.dll"),
        case.home.join("pipes.node"),
    )
    .expect("the library");
    case.place_probe();
    let slashes = |path: PathBuf| text(&path).replace('\\', "/");
    let load = format!(
        "process.dlopen({{ exports: {{}} }}, '{}');\n",
        slashes(case.home.join("pipes.node"))
    );
    let servers = format!(
        r#"{{"hasCompletedOnboarding":true,"mcpServers":{{"probe":{{"type":"stdio","command":"{}","args":["{}"]}}}}}}"#,
        slashes(tools.node.join("node.exe")),
        slashes(case.home.join("server.js"))
    );
    for (name, content) in [
        ("ways.js", WAYS_JS),
        ("ways.py", WAYS_PY),
        ("server.js", SERVER_JS),
        ("load.js", &load),
        (".claude.json", &servers),
    ] {
        fs::write(case.home.join(name), content).expect("a file the rows use");
    }
}

/// The rows: each a line of a command file run in a copy of the sample project. `others` adds
/// those that do not depend on which Node runs.
fn rows(case: &Case, tools: &Tools, node: &Path, others: bool) -> Vec<(&'static str, String)> {
    let at = |folder: &Path, name: &str| format!("\"{}\"", text(&folder.join(name)));
    let home = |name: &str| at(&case.home, name);
    let (js, py) = (home("ways.js"), home("ways.py"));
    let node_program = at(node, "node.exe");
    let python = at(&tools.python, "python.exe");
    let mut all = vec![
        ("pipes", format!("{node_program} {js} pipes")),
        ("pipes-later", format!("{node_program} {js} pipes-later")),
        ("fork", format!("{node_program} {js} fork")),
        ("test-runner", format!("{node_program} --test")),
        ("npm-run", format!("call {} run hello", at(node, "npm.cmd"))),
        ("npm-test", format!("call {} test", at(node, "npm.cmd"))),
        (
            "npx-tsc",
            format!("call {} --no-install tsc --version", at(node, "npx.cmd")),
        ),
        (
            "esbuild",
            format!(
                "{node_program} -p \"require('esbuild').transformSync('let a:number=1',{{loader:'ts'}}).code\""
            ),
        ),
    ];
    if others {
        all.push(("python-run", format!("{python} {py} run")));
        all.push(("python-pool", format!("{python} {py} pool")));
        all.push(("python-asyncio", format!("{python} {py} asyncio")));
        all.push((
            "rust-output",
            format!("{} child-output", home("win-probes.exe")),
        ));
        let cargo = at(&tools.rust, "cargo.exe");
        all.push((
            "cargo-check",
            format!("{cargo} check --offline --manifest-path crate\\Cargo.toml"),
        ));
    }
    if let Some((_, claude)) = largest(&tools.claude, "claude.exe", 12) {
        all.push(("claude-mcp", format!("\"{}\" mcp list", text(&claude))));
    }
    all
}

fn users() -> PathBuf {
    let own = PathBuf::from(std::env::var("USERPROFILE").expect("USERPROFILE is set"));
    own.parent().expect("a folder of all users").to_owned()
}

/// The places that hold an entry: those only an administrator may change on every computer name
/// `everyone`; each folder above the box's own folders and above every folder it reads names
/// this one container.
pub fn places(case: &Case, read: &[PathBuf], everyone: &[u8]) -> Vec<Place> {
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
    let above: BTreeSet<&Path> = [&case.project, &case.home]
        .into_iter()
        .chain(read)
        .flat_map(|path| path.ancestors().skip(1))
        .filter(|path| path.parent().is_some() && *path != users)
        .collect();
    let (sid, _) = case.sid();
    all.extend(
        above
            .into_iter()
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

/// How one set of rows is run: outside the box or in it, and what is done about pipe names.
#[derive(Clone, Copy, PartialEq)]
enum Way {
    Outside,
    Plain,
    TableOnce,
    TableEach,
    OwnLogon,
    Library,
    Newer,
}

const EVERY: [(Way, &str); 7] = [
    (Way::Outside, "outside"),
    (Way::Plain, "plain"),
    (Way::TableOnce, "table-once"),
    (Way::TableEach, "table-each"),
    (Way::OwnLogon, "own-logon"),
    (Way::Library, "library"),
    (Way::Newer, "newer"),
];

/// Starts a command file in the container on a pseudo console, as `way` says, and writes how it
/// ended beside it. This process carries the variables the container gets.
pub fn run_one(words: &[&str]) {
    let [way, file, project, name] = words else {
        panic!("boxed-run takes a way, a file, a folder and a container");
    };
    let said = boxed(way, file, project, name).unwrap_or_else(|why| why);
    fs::write(format!("{file}.said"), said).expect("the note of the run");
}

fn boxed(way: &str, file: &str, project: &str, name: &str) -> Result<String, String> {
    if way == "own-logon" {
        lead_pipes()?;
    }
    let container = crazyagent_win_sandbox::container_sid(name).expect("a container SID");
    let screen = Screen::new()?;
    let job = job().map_err(|code| format!("job=error-{code}"))?;
    let table = way.starts_with("table").then(Names::new).transpose()?;
    let give = |process| match table.as_ref().map(|table| table.give(process)) {
        None | Some(0) => Ok(()),
        Some(status) => Err(status as u32),
    };
    if way == "table-each" {
        give_to_each(Names::new()?, &job)?;
    }
    let start = Launch {
        program: &system("cmd.exe"),
        args: &["/d", "/c", file],
        folder: project,
        container: Some(&container),
        capability: None,
        console: screen.console,
        empty_handles: true,
        before: Some(&give),
    };
    let (process, _) =
        launch(&start, &job).map_err(|(step, code)| format!("{step}=error-0x{code:08X}"))?;
    let ended = wait(process.0, LIMIT);
    drop(job);
    screen.close();
    Ok(if ended { "ended" } else { "stopped-at-limit" }.into())
}

/// Runs every row of one way and prints a line for each.
fn round(way: Way, name: &str, case: &Case, tools: &Tools) {
    let node = if way == Way::Newer {
        &tools.newer
    } else {
        &tools.node
    };
    let others = !matches!(way, Way::Library | Way::Newer);
    let project = case.project.join(name);
    copy(&tools.sample, &project);
    let mut variables = variables(case, Path::new(GIT));
    for (variable, value) in &mut variables {
        if variable == "PATH" {
            *value = format!("{};{value}", text(node));
        }
    }
    variables.push(("RUSTC".into(), text(&tools.rust.join("rustc.exe"))));
    if way == Way::Library {
        let load = text(&case.home.join("load.js")).replace('\\', "/");
        variables.push(("NODE_OPTIONS".into(), format!("--require \"{load}\"")));
    }
    for (label, line) in rows(case, tools, node, others) {
        let file = case.home.join(format!("{name}-{label}.cmd"));
        let (out, code) = (file.with_extension("txt"), file.with_extension("code"));
        let script = format!(
            "@echo off\r\n{line} >\"{}\" 2>&1\r\n>\"{}\" echo %errorlevel%\r\n",
            text(&out),
            text(&code)
        );
        fs::write(&file, script).expect("the command file");
        let words = [
            "boxed-run",
            name,
            &text(&file),
            &text(&project),
            &case.container,
        ]
        .map(str::to_owned);
        let started = Instant::now();
        let how = match way {
            Way::OwnLogon => in_own_logon(&words, &variables, LIMIT * 2),
            Way::Outside => {
                let mut command = Command::new(system("cmd.exe"));
                command
                    .args(["/d", "/c", &text(&file)])
                    .current_dir(&project);
                exit(bounded(command.env_clear().envs(variables.iter().cloned()), LIMIT).code)
            }
            _ => {
                let mut command = Command::new(std::env::current_exe().expect("this program"));
                command
                    .args(&words)
                    .env_clear()
                    .envs(variables.iter().cloned());
                exit(bounded(&mut command, LIMIT * 2).code)
            }
        };
        let took = started.elapsed().as_millis();
        let read = |path: &Path| {
            short(
                &String::from_utf8_lossy(&fs::read(path).unwrap_or_default()),
                260,
            )
        };
        println!(
            "PROBE 10.{name}.{label} exit={} ms={took} run=\"{how} {}\" said=\"{}\"",
            match read(&code) {
                code if code.is_empty() => "none".to_owned(),
                code => code,
            },
            read(&file.with_extension("cmd.said")),
            read(&out)
        );
    }
}

/// Which programs that start another one work in the box, and which of four ways round the
/// refused pipe name repairs those that do not, each beside the same rows outside the box.
/// Every entry is taken back.
pub fn all(helper: &str, tools: &str) {
    let tools = Tools::find(Path::new(tools));
    let read = tools.read();
    let mut roots: Vec<String> = read.iter().map(|path| text(path)).collect();
    roots.push(GIT.into());
    let case = Case::new("around", &roots);
    let before = watched();
    println!("PROBE 10.box {}", case.warm(helper, LIMIT * 5).line());
    files(&case, &tools);
    let held = places(&case, &read, &ALL_APPLICATION_PACKAGES);
    for place in &held {
        println!("PROBE 10.add.{} {}", place.path, add(place));
    }
    for (way, name) in EVERY {
        round(way, name, &case, &tools);
    }
    println!("PROBE 10.box-after {}", case.release());
    for place in &held {
        println!("PROBE 10.remove.{} {}", place.path, remove(place));
    }
    compare("10", &before);
}

/// Starts git and reads its answer through pipes, as Rust programs do.
pub fn child_output() {
    match Command::new("git").arg("--version").output() {
        Ok(ran) => println!("ended {}", String::from_utf8_lossy(&ran.stdout).trim()),
        Err(error) => println!("failed {error}"),
    }
}
