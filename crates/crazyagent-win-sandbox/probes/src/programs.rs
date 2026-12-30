use crate::case::{Case, Ran, bounded, short, system, text};
use crate::entries::{Place, add, drive_roots, mount_manager, null_device, remove, shown};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

const LIMIT: Duration = Duration::from_secs(30);
const DEPTH: usize = 12;

/// One program and what it is started with.
struct Start {
    label: &'static str,
    program: String,
    args: Vec<String>,
}

fn start(label: &'static str, program: &str, args: &[&str]) -> Start {
    Start {
        label,
        program: program.to_owned(),
        args: args.iter().map(|arg| (*arg).to_owned()).collect(),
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

/// Gives Claude Code one start hook that writes which shell ran it: bash fills the first two
/// words, PowerShell the third.
fn hook(case: &Case) -> PathBuf {
    let told = case.home.join("hook.txt");
    let line = format!(
        "echo zero=$0 bash=$BASH_VERSION powershell=$($PSVersionTable.PSVersion) > {}",
        text(&told).replace('\\', "/")
    );
    let settings = format!(
        r#"{{"hooks":{{"SessionStart":[{{"hooks":[{{"type":"command","command":"{line}"}}]}}]}}}}"#
    );
    for folder in [".claude", ".codex", r"AppData\Roaming", r"AppData\Local"] {
        fs::create_dir_all(case.home.join(folder)).expect("a folder in the box's home");
    }
    fs::write(case.home.join(".claude").join("settings.json"), settings).expect("the hook");
    told
}

fn starts(
    git: &Path,
    node: Option<&Path>,
    claude: Option<&Path>,
    codex: Option<&Path>,
) -> Vec<Start> {
    let git_program = text(&git.join("cmd").join("git.exe"));
    let mut all = vec![
        start("cmd", &system("cmd.exe"), &["/C", "echo", "shell-ok"]),
        start("git-version", &git_program, &["--version"]),
        start("git-init", &git_program, &["init", "-q", "."]),
        start(
            "git-status",
            &git_program,
            &["status", "--porcelain=v2", "--branch"],
        ),
        start(
            "git-runs-sh",
            &git_program,
            &["-c", "alias.say=!echo shell-ok $BASH_VERSION", "say"],
        ),
        start(
            "bash",
            &text(&git.join("bin").join("bash.exe")),
            &["-c", "echo shell-ok $BASH_VERSION; uname -s"],
        ),
        start(
            "powershell",
            &system(r"WindowsPowerShell\v1.0\powershell.exe"),
            &[
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "echo shell-ok; Get-ChildItem . | Out-Null; $?",
            ],
        ),
        start(
            "pwsh",
            r"C:\Program Files\PowerShell\7\pwsh.exe",
            &[
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "echo shell-ok; Get-ChildItem . | Out-Null; $?",
            ],
        ),
    ];
    for name in ["git", "bash", "pwsh", "powershell"] {
        let label = match name {
            "git" => "finds-git",
            "bash" => "finds-bash",
            "pwsh" => "finds-pwsh",
            _ => "finds-powershell",
        };
        all.push(start(label, &system("where.exe"), &[name]));
    }
    if let Some(node) = node.map(text) {
        all.push(start("node-version", &node, &["--version"]));
        for (label, call) in [
            ("node-realpath", "require('fs').realpathSync('.')"),
            (
                "node-native-realpath",
                "require('fs').realpathSync.native('.')",
            ),
        ] {
            all.push(start(label, &node, &["-p", call]));
        }
    }
    if let Some(claude) = claude.map(text) {
        all.push(start("claude-version", &claude, &["--version"]));
        all.push(start("claude-help", &claude, &["--help"]));
        all.push(start("claude-shell", &claude, &["--init-only"]));
    }
    if let Some(codex) = codex.map(text) {
        all.push(start("codex-version", &codex, &["--version"]));
        all.push(start("codex-help", &codex, &["--help"]));
        all.push(start(
            "codex-shell",
            &codex,
            &["debug", "prompt-input", "hello"],
        ));
    }
    all
}

/// The shell Codex names in what it would tell a model, read out of its own dry print.
fn codex_shell(ran: &Ran) -> String {
    let named = ran
        .out
        .split_once("<shell>")
        .and_then(|(_, rest)| rest.split_once("</shell>"));
    match named {
        Some((shell, _)) => format!("names={} exit={:?}", short(shell, 60), ran.code),
        None => format!(
            "names=nothing exit={:?} ms={} err=\"{}\"",
            ran.code,
            ran.took.as_millis(),
            short(&ran.err, 240)
        ),
    }
}

/// Starts every program once in one state and prints a line for each. `helper` is none for
/// the comparison outside the box.
fn round(state: &str, helper: Option<&str>, git: &Path, harness: &Path) {
    let node = on_path("node.exe");
    let claude = largest(harness, "claude.exe", DEPTH).map(|(_, path)| path);
    let codex = largest(harness, "codex.exe", DEPTH).map(|(_, path)| path);
    let mut read = vec![text(git), text(harness)];
    read.extend(node.as_deref().and_then(Path::parent).map(text));
    let case = Case::new(&format!("start-{state}"), &read);
    let told = hook(&case);
    let variables = variables(&case, git);
    if let Some(helper) = helper {
        println!(
            "PROBE 2.{state}.box {}",
            case.warm(helper, LIMIT * 5).line()
        );
    }
    for start in starts(git, node.as_deref(), claude.as_deref(), codex.as_deref()) {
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
        let ran = bounded(command, LIMIT);
        let number = format!("2.{state}.{}", start.label);
        match start.label {
            "codex-shell" => println!("PROBE {number} {}", codex_shell(&ran)),
            "claude-shell" => {
                let said = fs::read(&told).map_or_else(
                    |_| "hook-did-not-run".to_owned(),
                    |bytes| short(&String::from_utf8_lossy(&bytes), 160),
                );
                println!("PROBE {number} hook=\"{said}\" {}", ran.line());
            }
            _ => println!("PROBE {number} {}", ran.line()),
        }
    }
    if helper.is_some() {
        println!("PROBE 2.{state}.box-after {}", case.release());
    }
}

/// Question 2: the real programs outside the box, then in it with no administrator entry, with
/// each one alone, with both, and with the mount manager's too. Every entry is taken back.
pub fn all(helper: &str, harness: &str) {
    let git = PathBuf::from(r"C:\Program Files\Git");
    let harness = PathBuf::from(harness);
    for name in ["claude.exe", "codex.exe"] {
        println!("PROBE 2.found.{name} {:?}", largest(&harness, name, DEPTH));
    }
    println!("PROBE 2.found.node {:?}", on_path("node.exe"));
    let roots = drive_roots();
    let states: [(&str, Vec<Place>); 5] = [
        ("none", Vec::new()),
        ("root", roots.clone()),
        ("null", vec![null_device()]),
        (
            "both",
            roots.iter().cloned().chain([null_device()]).collect(),
        ),
        (
            "both-and-mounts",
            roots
                .iter()
                .cloned()
                .chain([null_device(), mount_manager()])
                .collect(),
        ),
    ];
    let places = states[4].1.clone();
    let before: Vec<String> = places.iter().map(|place| shown(&place.path)).collect();
    for (place, list) in places.iter().zip(&before) {
        println!("PROBE 2.entries.{} before {list}", place.path);
    }
    round("outside", None, &git, &harness);
    for (state, wanted) in states {
        for place in &wanted {
            println!("PROBE 2.{state}.add.{} {}", place.path, add(place));
            println!("PROBE 2.{state}.with.{} {}", place.path, shown(&place.path));
        }
        round(state, Some(helper), &git, &harness);
        for place in &wanted {
            println!("PROBE 2.{state}.remove.{} {}", place.path, remove(place));
        }
    }
    for (place, list) in places.iter().zip(&before) {
        let after = shown(&place.path);
        println!(
            "PROBE 2.entries.{} as-before={} {after}",
            place.path,
            after == *list
        );
    }
}
