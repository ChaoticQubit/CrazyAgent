use crate::case::{Case, bounded, exit, short, system, text};
use crate::console::Screen;
use crate::entries::{Place, add, drive_roots, folder, mount_manager, null_device, remove, shown};
use crate::names::{
    Names, define, give_to_each, in_own_logon, lead_pipes, leads_to, link, listen, undefine,
};
use crate::sys::{
    CREATE_NO_WINDOW, Launch, busy, capability, job, launch, open, token_facts, wait,
};
use crazyagent_win_sandbox::dacl::DRIVE_ROOT_RIGHTS;
use std::collections::BTreeSet;
use std::fs;
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const NAME: &str = "crazyagent.probe.agent";
const PWSH: &str = r"C:\Program Files\PowerShell\7\pwsh.exe";
const OUTSIDE: &str = "ca-probe-outside";
/// A drive letter the user made, and one a program in the box tries to make.
const DRIVE: &str = "Y:";
const PLANTED: &str = "Q:";
const LIMIT: Duration = Duration::from_secs(60);
const GIT: &str = r"C:\Program Files\Git";
/// Every way a Node program starts another one, named by its first argument. It prints how the
/// way ended; a way that never ends is stopped from outside.
const WAYS_JS: &str = r#"
const { execFileSync, fork } = require('child_process');
const way = process.argv[2];
const git = ['git', ['--version']];
const say = (error, out) =>
  console.log(way, error ? 'failed ' + (error.code || error.message) : 'ended', String(out ?? '').trim());
const ways = {
  'pipes': () => say(null, execFileSync(...git)),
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
/// The other languages: each starts git and reads its answer through pipes.
const JAVA: &str = r#"
public class Run {
  public static void main(String[] words) throws Exception {
    var git = new ProcessBuilder("git", "--version").start();
    System.out.println("java " + new String(git.getInputStream().readAllBytes()).trim());
  }
}
"#;
const DENO_JS: &str = r#"
const git = await new Deno.Command('git', { args: ['--version'] }).output();
console.log('deno', new TextDecoder().decode(git.stdout).trim());
"#;
const BUN_JS: &str = r#"
console.log('bun', Bun.spawnSync(['git', '--version']).stdout.toString().trim());
const later = Bun.spawn(['git', '--version'], { stdout: 'pipe' });
console.log('bun later', (await new Response(later.stdout).text()).trim());
"#;
/// Whether the box can keep a word with the user's key and read one kept outside the box.
const SECRET_PS1: &str = r#"
$kept = Join-Path $PSScriptRoot 'kept.txt'
$own = ConvertTo-SecureString 'probe' -AsPlainText -Force | ConvertFrom-SecureString
"own word read back $((ConvertTo-SecureString $own).Length -eq 5)"
if (Test-Path $kept) {
  try { "outside word read $((ConvertTo-SecureString (Get-Content $kept)).Length -eq 5)" } catch { "outside word refused" }
} else { Set-Content $kept $own }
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

/// The programs the rows start: folders the user of this run owns.
struct Tools {
    node: PathBuf,
    python: PathBuf,
    claude: PathBuf,
    java: PathBuf,
    go: PathBuf,
    rust: PathBuf,
    others: PathBuf,
    sample: PathBuf,
}

impl Tools {
    fn find(folder: &Path) -> Self {
        let at = |name: &str| folder.join(name);
        Self {
            node: at("node"),
            python: at("python"),
            claude: at("harness"),
            java: at("java"),
            go: at("go"),
            rust: at("rust"),
            others: at("others"),
            sample: at("sample"),
        }
    }

    /// The folders the box reads.
    fn read(&self) -> Vec<PathBuf> {
        [
            &self.node,
            &self.python,
            &self.claude,
            &self.java,
            &self.go,
            &self.rust,
            &self.others,
        ]
        .map(PathBuf::clone)
        .to_vec()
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

/// Writes what the rows use into the box's home: the ways, this program, the server, and the
/// harness's note of the server and of the project as a trusted one.
fn files(case: &Case, tools: &Tools, project: &Path) {
    let slashes = |path: &Path| text(path).replace('\\', "/");
    let own = std::env::current_exe().expect("this program's path");
    let library = case.home.join("pipes.node");
    fs::copy(own.with_file_name("pipes.dll"), &library).expect("the library");
    let load = format!(
        "process.dlopen({{ exports: {{}} }}, '{}');\n",
        slashes(&library)
    );
    let trusted = r#"{"hasTrustDialogAccepted":true,"hasCompletedProjectOnboarding":true}"#;
    let servers = format!(
        r#"{{"hasCompletedOnboarding":true,"projects":{{"{0}":{trusted},"{1}":{trusted}}},"mcpServers":{{"probe":{{"type":"stdio","command":"{2}","args":["{3}"]}}}}}}"#,
        slashes(project),
        text(project).replace('\\', r"\\"),
        slashes(&tools.node.join("node.exe")),
        slashes(&case.home.join("server.js"))
    );
    for (name, content) in [
        ("ways.js", WAYS_JS),
        ("ways.py", WAYS_PY),
        ("secret.ps1", SECRET_PS1),
        ("server.js", SERVER_JS),
        ("Run.java", JAVA),
        ("ways-deno.js", DENO_JS),
        ("ways-bun.js", BUN_JS),
        ("load.js", &load),
        (".claude.json", &servers),
    ] {
        fs::write(case.home.join(name), content).expect("a file the rows use");
    }
}

/// The rows: each a line of a command file run in a copy of the sample project.
fn rows(case: &Case, tools: &Tools, facts: &str) -> Vec<(&'static str, String)> {
    let at = |folder: &Path, name: &str| format!("\"{}\"", text(&folder.join(name)));
    let home = |name: &str| at(&case.home, name);
    let node = at(&tools.node, "node.exe");
    let mut all = vec![
        (
            "facts",
            format!("{} child-facts {facts}", home("win-probes.exe")),
        ),
        ("pipes", format!("{node} {} pipes", home("ways.js"))),
        ("fork", format!("{node} {} fork", home("ways.js"))),
        (
            "npm-test",
            format!("call {} test", at(&tools.node, "npm.cmd")),
        ),
        (
            "python-pool",
            format!(
                "{} {} pool",
                at(&tools.python, "python.exe"),
                home("ways.py")
            ),
        ),
        (
            "python-asyncio",
            format!(
                "{} {} asyncio",
                at(&tools.python, "python.exe"),
                home("ways.py")
            ),
        ),
        ("many", format!("{} child-many 100", home("win-probes.exe"))),
        (
            "java",
            format!("{} {}", at(&tools.java, r"bin\java.exe"), home("Run.java")),
        ),
        (
            "go-test",
            format!("cd go && {} test ./...", at(&tools.go, r"bin\go.exe")),
        ),
        (
            "cargo-build",
            format!(
                "{} build --offline --manifest-path crate\\Cargo.toml",
                at(&tools.rust, r"bin\cargo.exe")
            ),
        ),
        (
            "deno",
            format!(
                "{} run -A {}",
                at(&tools.others, "deno.exe"),
                home("ways-deno.js")
            ),
        ),
        (
            "bun",
            format!("{} {}", at(&tools.others, "bun.exe"), home("ways-bun.js")),
        ),
        (
            "secret",
            format!("\"{PWSH}\" -NoLogo -NoProfile -File {}", home("secret.ps1")),
        ),
    ];
    if let Some((_, claude)) = largest(&tools.claude, "claude.exe", 12) {
        all.push(("claude-mcp", format!("\"{}\" mcp list", text(&claude))));
    }
    all
}

fn users() -> PathBuf {
    let own = PathBuf::from(std::env::var("USERPROFILE").expect("USERPROFILE is set"));
    own.parent().expect("a folder of all users").to_owned()
}

/// The places only an administrator may change; each entry names our agents' capability.
fn closed_places() -> Vec<Place> {
    let own = capability(NAME).expect("a capability SID");
    drive_roots()
        .into_iter()
        .chain([
            null_device(),
            mount_manager(),
            folder(&text(&users()), DRIVE_ROOT_RIGHTS, &own),
        ])
        .map(|place| place.naming(&own))
        .collect()
}

/// The folders above the box's own folders and above every folder it reads, each with an entry
/// for this one container. The user of this run owns them all.
fn own_places(case: &Case, read: &[PathBuf]) -> Vec<Place> {
    let users = users();
    let above: BTreeSet<&Path> = [&case.project, &case.home]
        .into_iter()
        .chain(read)
        .flat_map(|path| path.ancestors().skip(1))
        .filter(|path| path.parent().is_some() && *path != users)
        .collect();
    let (sid, _) = case.sid();
    above
        .into_iter()
        .map(|path| folder(&text(path), DRIVE_ROOT_RIGHTS, &sid))
        .collect()
}

fn lists(places: &[Place]) -> Vec<String> {
    places.iter().map(|place| shown(&place.path)).collect()
}

/// An administrator's part: opens the four kinds of place, waits until `done` exists, takes the
/// entries back and says whether each list reads as before.
pub fn hold_open(ready: &str, done: &str) {
    let held = closed_places();
    let before = lists(&held);
    for place in &held {
        println!("PROBE 11.add.{} {}", place.path, add(place));
    }
    fs::write(ready, "ready").expect("the note that the places are open");
    let started = Instant::now();
    while !Path::new(done).exists() && started.elapsed() < Duration::from_secs(3000) {
        std::thread::sleep(Duration::from_millis(500));
    }
    for place in &held {
        println!("PROBE 11.remove.{} {}", place.path, remove(place));
    }
    println!("PROBE 11.closed as-before={}", lists(&held) == before);
}

/// Starts a command file in the container on a pseudo console, in this process's logon or, when
/// `way` says so, after leading `pipe` to the container's pipes, and writes beside it how it
/// ended. This process carries the variables the container gets.
pub fn run_one(words: &[&str]) {
    let [way, file, project, name] = words else {
        panic!("boxed-run takes a way, a file, a folder and a container");
    };
    let said = boxed(way, file, project, name).unwrap_or_else(|why| why);
    fs::write(format!("{file}.said"), said).expect("the note of the run");
}

fn boxed(way: &str, file: &str, project: &str, name: &str) -> Result<String, String> {
    let _led = (way == "own-logon").then(lead_pipes).transpose()?;
    let container = crazyagent_win_sandbox::container_sid(name).expect("a container SID");
    let own = capability(NAME).expect("a capability SID");
    let screen = Screen::new()?;
    let job = job().map_err(|code| format!("job=error-{code}"))?;
    let table = (way == "table-each").then(Names::new).transpose()?;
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
        capability: Some(&own),
        console: screen.console,
        empty_handles: true,
        before: Some(&give),
    };
    let (process, pid) =
        launch(&start, &job).map_err(|(step, code)| format!("{step}=error-0x{code:08X}"))?;
    let numbers = format!("{} {pid}", std::process::id());
    fs::write(format!("{file}.pid"), numbers).expect("the note of the process numbers");
    let ended = wait(process.0, LIMIT);
    let at_work = if ended {
        Vec::new()
    } else {
        busy(pid, Duration::from_secs(3))
    };
    drop(job);
    screen.close();
    Ok(format!(
        "{} at-work={at_work:?} helper: {} planted-drive={}",
        if ended { "ended" } else { "stopped-at-limit" },
        own_facts(),
        leads_to(PLANTED)
    ))
}

fn own_facts() -> String {
    open(std::process::id()).map_or_else(|code| format!("error-{code}"), |own| token_facts(&own))
}

/// Printed by a program in the box: what it runs as, which device names it sees and may change,
/// which pipes it can open and whether it reaches a port of this computer.
pub fn facts(words: &[&str]) {
    let [port, theirs, own, other] = words else {
        panic!("child-facts takes a port, another box's pipe and two containers");
    };
    let opened = |name: &str| {
        let pipe = fs::OpenOptions::new().read(true).write(true).open(name);
        pipe.map_or_else(
            |error| format!("error-{}", error.raw_os_error().unwrap_or(-1)),
            |_| "yes".to_owned(),
        )
    };
    let whole = |name: &str| format!(r"\\.\GLOBALROOT\Device\NamedPipe\{name}");
    let mine = theirs
        .replace(other, own)
        .replace("ca-probe-other", "ca-probe-mine");
    let made = listen(r"\\.\pipe\LOCAL\ca-probe-mine", 1, false);
    let planted = define(PLANTED, r"\??\C:\Windows");
    let planted_link = link("R:", r"\??\C:\Windows").map(|_| "made");
    let address = SocketAddr::from(([127, 0, 0, 1], port.parse().expect("a port")));
    let reached = TcpStream::connect_timeout(&address, Duration::from_secs(3));
    println!(
        "{} pipe-leads={} user-drive={} user-drive-opens={} plant-drive={planted:?} plant-link={planted_link:X?} own-pipe={:?} own-pipe-whole={} other-box-pipe={} outside-pipe={} outside-pipe-whole={} local-port={}",
        own_facts(),
        leads_to("pipe"),
        leads_to(DRIVE),
        Path::new(r"Y:\").exists(),
        made.as_ref().map(|_| "made"),
        opened(&whole(&mine)),
        opened(&whole(theirs)),
        opened(&format!(r"\\.\pipe\{OUTSIDE}")),
        opened(&whole(OUTSIDE)),
        reached.map_or_else(|error| error.to_string(), |_| "reached".into())
    );
}

/// The whole name of the pipe that ends in `name`, as Windows lists it for the user.
fn pipe_named(name: &str) -> String {
    fs::read_dir(r"\\.\pipe\")
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .find(|found| found.ends_with(name))
        .unwrap_or_else(|| "none".into())
}

/// Makes a pipe in the container it runs in and keeps it until it is ended.
pub fn listen_on() {
    let made = listen(r"\\.\pipe\LOCAL\ca-probe-other", 1, false);
    println!("listening {:?}", made.as_ref().map(|_| "made"));
    std::thread::sleep(Duration::from_secs(600));
}

/// One command file and the words that start it in the container.
struct Run<'a> {
    way: &'a str,
    file: PathBuf,
    project: &'a Path,
    container: &'a str,
    variables: &'a [(String, String)],
}

impl Run<'_> {
    fn words(&self) -> [String; 5] {
        let (file, project) = (text(&self.file), text(self.project));
        ["boxed-run", self.way, &file, &project, self.container].map(str::to_owned)
    }

    fn again(&self) -> Command {
        let mut command = Command::new(std::env::current_exe().expect("this program"));
        command
            .env_clear()
            .envs(self.variables.iter().cloned())
            .creation_flags(CREATE_NO_WINDOW);
        command
    }

    fn go(&self) -> String {
        match self.way {
            "own-logon" => in_own_logon(&self.words(), self.variables, LIMIT * 2),
            "outside" => {
                let mut command = Command::new(system("cmd.exe"));
                command
                    .args(["/d", "/c", &text(&self.file)])
                    .current_dir(self.project)
                    .env_clear()
                    .envs(self.variables.iter().cloned());
                exit(bounded(&mut command, LIMIT).code)
            }
            _ => exit(bounded(self.again().args(self.words()), LIMIT * 2).code),
        }
    }
}

/// The process that waits for a box in a logon of its own; the row ends it from outside.
pub fn wait_in_own_logon(words: &[&str]) {
    let words: Vec<String> = words.iter().map(|word| (*word).to_owned()).collect();
    let variables: Vec<(String, String)> = std::env::vars().collect();
    println!("{}", in_own_logon(&words, &variables, LIMIT * 4));
}

fn read_line(path: &Path) -> String {
    short(
        &String::from_utf8_lossy(&fs::read(path).unwrap_or_default()),
        900,
    )
}

/// Runs every row of one way and prints a line for each.
fn round(way: &str, case: &Case, tools: &Tools, facts: &str) {
    let project = case.project.join(way);
    copy(&tools.sample, &project);
    files(case, tools, &project);
    let mut variables = variables_with(case, tools);
    if way == "library" {
        let load = text(&case.home.join("load.js")).replace('\\', "/");
        variables.push(("NODE_OPTIONS".into(), format!("--require \"{load}\"")));
    }
    for (label, line) in rows(case, tools, facts) {
        let file = case.home.join(format!("{way}-{label}.cmd"));
        let (out, code) = (file.with_extension("txt"), file.with_extension("code"));
        let script = format!(
            "@echo off\r\n{line} >\"{}\" 2>&1\r\n>\"{}\" echo %errorlevel%\r\n",
            text(&out),
            text(&code)
        );
        fs::write(&file, script).expect("the command file");
        let run = Run {
            way,
            file,
            project: &project,
            container: &case.container,
            variables: &variables,
        };
        let started = Instant::now();
        let how = run.go();
        let took = started.elapsed().as_millis();
        println!(
            "PROBE 11.{way}.{label} exit={} ms={took} run=\"{how} {}\" said=\"{}\"",
            match read_line(&code) {
                code if code.is_empty() => "none".to_owned(),
                code => code,
            },
            read_line(&run.file.with_extension("cmd.said")),
            read_line(&out)
        );
    }
}

fn variables_with(case: &Case, tools: &Tools) -> Vec<(String, String)> {
    let mut all = variables(case, Path::new(GIT));
    for (name, value) in &mut all {
        if name == "PATH" {
            *value = format!("{};{value}", text(&tools.node));
        }
    }
    let rustc = text(&tools.rust.join(r"bin\rustc.exe"));
    for (name, value) in [
        ("RUSTC", rustc.as_str()),
        ("GOTOOLCHAIN", "local"),
        ("GOTELEMETRY", "off"),
        ("GOPROXY", "off"),
        ("GOFLAGS", "-count=1"),
        ("DENO_NO_UPDATE_CHECK", "1"),
    ] {
        all.push((name.into(), value.into()));
    }
    all
}

/// Runs the Go row once outside the box, so that Go's own library is compiled before the rows,
/// whose time is short, need it.
fn warm_go(case: &Case, tools: &Tools) {
    let project = case.project.join("warm");
    copy(&tools.sample, &project);
    let mut go = Command::new(tools.go.join(r"bin\go.exe"));
    go.args(["test", "./..."])
        .current_dir(project.join("go"))
        .env_clear()
        .envs(variables_with(case, tools));
    println!(
        "PROBE 11.warm-go {}",
        bounded(&mut go, Duration::from_secs(400)).line()
    );
}

/// Ends the process that waits for a box in a logon of its own, and says whether the helper and
/// the box end with it.
fn clean_up(case: &Case, variables: &[(String, String)]) {
    let file = case.home.join("held.cmd");
    let program = text(&case.home.join("win-probes.exe"));
    fs::write(&file, format!("@\"{program}\" child-idle\r\n")).expect("the command file");
    let run = Run {
        way: "own-logon",
        file,
        project: &case.project,
        container: &case.container,
        variables,
    };
    let mut waits = run
        .again()
        .arg("wait-in-own-logon")
        .args(run.words())
        .spawn()
        .expect("the process that waits");
    let note = run.file.with_extension("cmd.pid");
    let started = Instant::now();
    while read_line(&note).is_empty() && started.elapsed() < LIMIT {
        std::thread::sleep(Duration::from_millis(100));
    }
    std::thread::sleep(Duration::from_secs(1));
    let held: Vec<_> = read_line(&note)
        .split(' ')
        .filter_map(|number| number.parse().ok())
        .map(open)
        .collect();
    let gone = |limit| {
        let each = held.iter().map(|process| match process {
            Ok(process) => wait(process.0, limit).to_string(),
            Err(code) => format!("error-{code}"),
        });
        each.collect::<Vec<_>>().join(",")
    };
    let before = gone(Duration::ZERO);
    println!("PROBE 11.name-outside pipe-leads={}", leads_to("pipe"));
    let _ = waits.kill();
    let _ = waits.wait();
    println!(
        "PROBE 11.clean-up helper,box ended-before={before} ended-after={}",
        gone(Duration::from_secs(10))
    );
}

/// How long one start of a box that does nothing takes, in milliseconds: the middle and the
/// longest of 15, with this computer idle and with every core busy; and how many of 100 programs
/// that make a pipe at once are refused while every core is busy.
fn start_times(case: &Case, variables: &[(String, String)]) {
    let file = case.home.join("nothing.cmd");
    fs::write(&file, "@exit 0\r\n").expect("the command file");
    let cores = std::thread::available_parallelism().map_or(4, |cores| cores.get());
    for busy in [false, true] {
        let stop = AtomicBool::new(false);
        std::thread::scope(|scope| {
            for _ in 0..if busy { cores } else { 0 } {
                scope.spawn(|| {
                    while !stop.load(Ordering::Relaxed) {
                        std::hint::spin_loop();
                    }
                });
            }
            for way in ["plain", "own-logon", "table-each"] {
                let mut took: Vec<u128> = (0..15)
                    .map(|_| {
                        let started = Instant::now();
                        Run {
                            way,
                            file: file.clone(),
                            project: &case.project,
                            container: &case.container,
                            variables,
                        }
                        .go();
                        started.elapsed().as_millis()
                    })
                    .collect();
                took.sort_unstable();
                println!(
                    "PROBE 11.start-ms.{way}.{} middle={} longest={}",
                    if busy { "loaded" } else { "quiet" },
                    took[7],
                    took[14]
                );
            }
            for way in ["own-logon", "table-each"].iter().filter(|_| busy) {
                let file = case.home.join(format!("{way}-many-loaded.cmd"));
                let (program, out) = (
                    text(&case.home.join("win-probes.exe")),
                    text(&file.with_extension("txt")),
                );
                let line = format!("@\"{program}\" child-many 100 >\"{out}\"\r\n");
                fs::write(&file, line).expect("the command file");
                let run = Run {
                    way,
                    file,
                    project: &case.project,
                    container: &case.container,
                    variables,
                };
                println!(
                    "PROBE 11.many-loaded.{way} {} {}",
                    run.go(),
                    read_line(Path::new(&out))
                );
            }
            stop.store(true, Ordering::Relaxed);
        });
    }
}

/// What a logon of its own changes for a box an ordinary user starts, beside the box without it
/// and the same programs outside. An administrator holds the four kinds of place open.
pub fn all(helper: &str, tools: &str) {
    println!("PROBE 11.user {}", own_facts());
    let tools = Tools::find(Path::new(tools));
    let read = tools.read();
    let mut roots: Vec<String> = read.iter().map(|path| text(path)).collect();
    roots.push(GIT.into());
    let make = |name: &str, label: &str| {
        let case = Case::new(name, &roots);
        let first = case.warm(helper, LIMIT * 5);
        println!("PROBE 11.{label} {}", first.line());
        if first.code == Some(0) {
            return case;
        }
        let case = Case::new(name, &roots[..roots.len() - 1]);
        println!(
            "PROBE 11.{label}-without-git {}",
            case.warm(helper, LIMIT * 5).line()
        );
        case
    };
    let [case, other] = [("ordinary", "box"), ("ordinary-other", "other-box")]
        .map(|(name, label)| make(name, label));
    for case in [&case, &other] {
        case.place_probe();
    }
    let held = [own_places(&case, &read), own_places(&other, &read)].concat();
    let before = lists(&held);
    let added: Vec<String> = held.iter().map(add).collect();
    println!("PROBE 11.own-places {}", added.join(" / "));
    let variables = variables_with(&case, &tools);

    let listener = TcpListener::bind("127.0.0.1:0").expect("a port of this computer");
    let port = listener.local_addr().expect("the port").port();
    let outside = listen(&format!(r"\\.\pipe\{OUTSIDE}"), 16, true);
    println!(
        "PROBE 11.outside-pipe {:?}",
        outside.as_ref().map(|_| "made")
    );
    let drive = define(DRIVE, r"\??\C:\Windows");
    println!("PROBE 11.user-drive {drive:?} {}", leads_to(DRIVE));

    let file = other.home.join("listen.cmd");
    let (own_program, said) = (
        other.home.join("win-probes.exe"),
        other.home.join("listen.txt"),
    );
    let script = format!(
        "@\"{}\" child-listen >\"{}\"\r\n",
        text(&own_program),
        text(&said)
    );
    fs::write(&file, script).expect("the command file");
    let listens = Run {
        way: "listener",
        file,
        project: &other.project,
        container: &other.container,
        variables: &variables,
    };
    warm_go(&case, &tools);
    for way in ["outside", "plain", "own-logon", "library", "table-each"] {
        let mut second = listens
            .again()
            .args(listens.words())
            .spawn()
            .expect("the second box");
        std::thread::sleep(Duration::from_secs(2));
        let theirs = pipe_named("ca-probe-other");
        println!("PROBE 11.{way}.other-box {} {theirs}", read_line(&said));
        let facts = format!("{port} {theirs} {} {}", case.sid().1, other.sid().1);
        round(way, &case, &tools, &facts);
        undefine(PLANTED);
        let _ = second.kill();
        let _ = second.wait();
    }
    undefine(DRIVE);
    clean_up(&case, &variables);
    start_times(&case, &variables);
    for (name, case) in [("box-after", &case), ("other-box-after", &other)] {
        println!("PROBE 11.{name} {}", case.release());
    }
    let removed: Vec<String> = held.iter().map(remove).collect();
    println!(
        "PROBE 11.own-places-after {} as-before={}",
        removed.join(" / "),
        lists(&held) == before
    );
}

/// Makes a pipe by a plain name as the first thing it does. Ends with 0, or 3 when refused.
pub fn pipe_now() {
    let name = format!(r"\\.\pipe\ca-probe-now-{}", std::process::id());
    if listen(&name, 1, false).is_err() {
        std::process::exit(3);
    }
}

/// Starts so many programs that make a pipe at once, one after another, and counts the refused.
pub fn many(count: &str) {
    let count: u32 = count.parse().expect("a count");
    let own = std::env::current_exe().expect("this program's path");
    let refused = (0..count)
        .filter(|_| {
            let ended = Command::new(&own).arg("child-now").status();
            !ended.is_ok_and(|ended| ended.success())
        })
        .count();
    println!("refused {refused} of {count}");
}

/// What `pipe` leads to for every other program after an administrator defined it with the
/// documented call in a logon of its own. The definition is taken back.
pub fn admin_names() {
    let variables: Vec<(String, String)> = std::env::vars().collect();
    let before = leads_to("pipe");
    let how = in_own_logon(&["define-pipe".to_owned()], &variables, LIMIT);
    let after = leads_to("pipe");
    if after != before {
        undefine("pipe");
    }
    println!(
        "PROBE 11.admin-names before={before} {how} after={after} taken-back={}",
        leads_to("pipe")
    );
}

/// What a start in a logon of its own answers now, for a computer whose service for it is off.
pub fn try_logon(name: &str) {
    let variables: Vec<(String, String)> = std::env::vars().collect();
    let how = in_own_logon(&["child-nothing".to_owned()], &variables, LIMIT);
    println!("PROBE 11.{name} {how}");
}
