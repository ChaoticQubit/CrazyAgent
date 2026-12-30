use crate::case::{Case, Ran, bounded, short, system, text};
use crate::entries::{Place, add, drive_roots, folder, mount_manager, null_device, remove, shown};
use crazyagent_win_sandbox::dacl::{ALL_APPLICATION_PACKAGES, DRIVE_ROOT_RIGHTS};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

const LIMIT: Duration = Duration::from_secs(60);
const DEPTH: usize = 12;
/// Read attributes and synchronize, and with them the names a folder holds.
const NAMES_TOO: u32 = DRIVE_ROOT_RIGHTS | 1;
const PWSH: &str = r"C:\Program Files\PowerShell\7";
const IN_POWERSHELL: &str = "echo shell-ok; git --version; Set-Content note.txt kept; Get-Content note.txt; (Get-ChildItem .).Count -gt 0";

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

/// Gives Claude Code two start hooks that write which shell ran them, one leaving the shell to
/// Claude Code and one asking for PowerShell: bash fills the first two words, PowerShell the
/// third. Output: the two files they write.
fn hooks(case: &Case) -> [PathBuf; 2] {
    let told = ["hook-default.txt", "hook-powershell.txt"].map(|name| case.home.join(name));
    let line = |at: usize| {
        format!(
            "echo zero=$0 bash=$BASH_VERSION powershell=$($PSVersionTable.PSVersion) > {}",
            text(&told[at]).replace('\\', "/")
        )
    };
    let settings = format!(
        r#"{{"hooks":{{"SessionStart":[{{"hooks":[{{"type":"command","command":"{}"}},{{"type":"command","shell":"powershell","command":"{}"}}]}}]}}}}"#,
        line(0),
        line(1)
    );
    for folder in [".claude", ".codex", r"AppData\Roaming", r"AppData\Local"] {
        fs::create_dir_all(case.home.join(folder)).expect("a folder in the box's home");
    }
    fs::write(case.home.join(".claude").join("settings.json"), settings).expect("the hooks");
    told
}

fn starts(
    git: &Path,
    node: Option<&Path>,
    claude: Option<&Path>,
    codex: Option<&Path>,
) -> Vec<Start> {
    let git_program = text(&git.join("cmd").join("git.exe"));
    let powershell = system(r"WindowsPowerShell\v1.0\powershell.exe");
    let say = ["-NoProfile", "-NonInteractive", "-Command", IN_POWERSHELL];
    let mut all = vec![
        start("git-version", &git_program, &["--version"]),
        start("git-init", &git_program, &["init", "-q", "."]),
        start(
            "git-commit",
            &git_program,
            &["commit", "-q", "--allow-empty", "-m", "first"],
        ),
        start(
            "git-status",
            &git_program,
            &["status", "--porcelain=v2", "--branch"],
        ),
        start(
            "git-worktree",
            &git_program,
            &["worktree", "add", "-q", "copy"],
        ),
        start(
            "git-runs-sh",
            &git_program,
            &["-c", "alias.say=!echo shell-ok $BASH_VERSION", "say"],
        ),
        start(
            "bash",
            &text(&git.join("bin").join("bash.exe")),
            &["-c", "echo shell-ok"],
        ),
        start("powershell", &powershell, &say),
        start("powershell-again", &powershell, &say),
        start("pwsh", &format!(r"{PWSH}\pwsh.exe"), &say),
    ];
    if let Some(node) = node.map(text) {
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
        all.push(start("claude-shell", &claude, &["--init-only"]));
        let mut told = start("claude-shell-told-powershell", &claude, &["--init-only"]);
        told.extra = vec![("CLAUDE_CODE_USE_POWERSHELL_TOOL", "1".into())];
        all.push(told);
    }
    if let Some(codex) = codex.map(text) {
        let args = ["debug", "prompt-input", "hello"];
        all.push(start("codex-shell", &codex, &args));
        let mut found = start("codex-shell-with-pwsh", &codex, &args);
        found.extra = vec![("PATH", PWSH.into())];
        all.push(found);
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

/// One set of entries: which of the four administrator's places hold one, whether the user's
/// own folders above the box's do, and what rights the folders give.
struct State {
    name: &'static str,
    root: bool,
    null: bool,
    mounts: bool,
    users: bool,
    above: bool,
    rights: u32,
}

const ALL: State = State {
    name: "all",
    root: true,
    null: true,
    mounts: true,
    users: true,
    above: true,
    rights: DRIVE_ROOT_RIGHTS,
};

/// Every entry, then every set with one left out, then every folder giving its names too.
const STATES: [State; 7] = [
    ALL,
    State {
        name: "no-root",
        root: false,
        ..ALL
    },
    State {
        name: "no-null",
        null: false,
        ..ALL
    },
    State {
        name: "no-mounts",
        mounts: false,
        ..ALL
    },
    State {
        name: "no-users",
        users: false,
        ..ALL
    },
    State {
        name: "no-above",
        above: false,
        ..ALL
    },
    State {
        name: "all-with-names",
        rights: NAMES_TOO,
        ..ALL
    },
];

fn users() -> PathBuf {
    let own = PathBuf::from(std::env::var("USERPROFILE").expect("USERPROFILE is set"));
    own.parent().expect("a folder of all users").to_owned()
}

/// The places one state gives an entry. Those of the user's own folders name this box alone,
/// since the user may change them without an administrator.
fn places(state: &State, case: &Case, harness: &Path) -> Vec<Place> {
    let users = users();
    let mut all = Vec::new();
    if state.root {
        all.extend(drive_roots(state.rights));
    }
    if state.null {
        all.push(null_device());
    }
    if state.mounts {
        all.push(mount_manager());
    }
    if state.users {
        all.push(folder(
            &text(&users),
            state.rights,
            &ALL_APPLICATION_PACKAGES,
        ));
    }
    if state.above {
        let own: BTreeSet<&Path> = [case.project.as_path(), case.home.as_path(), harness]
            .into_iter()
            .flat_map(|path| path.ancestors().skip(1))
            .filter(|path| path.starts_with(&users) && *path != users)
            .collect();
        let (sid, _) = case.sid();
        all.extend(
            own.into_iter()
                .map(|path| folder(&text(path), state.rights, &sid)),
        );
    }
    all
}

/// Starts every program once in one state and prints a line for each. `boxed` is none for the
/// comparison outside the box.
fn round(name: &str, boxed: Option<(&str, &State)>, git: &Path, harness: &Path) {
    let node = on_path("node.exe");
    let claude = largest(harness, "claude.exe", DEPTH).map(|(_, path)| path);
    let codex = largest(harness, "codex.exe", DEPTH).map(|(_, path)| path);
    let mut read = vec![text(git), text(harness)];
    read.extend(node.as_deref().and_then(Path::parent).map(text));
    let case = Case::new(&format!("start-{name}"), &read);
    let told = hooks(&case);
    let variables = variables(&case, git);
    let held = boxed.map_or_else(Vec::new, |(_, state)| places(state, &case, harness));
    for place in &held {
        println!("PROBE 2.{name}.add.{} {}", place.path, add(place));
    }
    if let Some((helper, _)) = boxed {
        println!("PROBE 2.{name}.box {}", case.warm(helper, LIMIT * 5).line());
    }
    for start in starts(git, node.as_deref(), claude.as_deref(), codex.as_deref()) {
        let args: Vec<&str> = start.args.iter().map(String::as_str).collect();
        let mut command = match boxed {
            Some((helper, _)) => case.command(helper, &start.program, &args),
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
        for file in &told {
            let _ = fs::remove_file(file);
        }
        let ran = bounded(command, LIMIT);
        let number = format!("2.{name}.{}", start.label);
        if start.label.starts_with("codex-shell") {
            println!("PROBE {number} {}", codex_shell(&ran));
        } else if start.label.starts_with("claude-shell") {
            let said = told.each_ref().map(|file| {
                fs::read(file).map_or_else(
                    |_| "did-not-run".to_owned(),
                    |bytes| short(&String::from_utf8_lossy(&bytes), 120),
                )
            });
            println!(
                "PROBE {number} default-hook=\"{}\" powershell-hook=\"{}\" {}",
                said[0],
                said[1],
                ran.line()
            );
        } else {
            println!("PROBE {number} {}", ran.line());
        }
    }
    if boxed.is_some() {
        println!("PROBE 2.{name}.box-after {}", case.release());
    }
    for place in &held {
        println!("PROBE 2.{name}.remove.{} {}", place.path, remove(place));
    }
}

/// Question 2 again: the real programs outside the box, then in it with every entry and with
/// each one left out, which gives the smallest set. Every entry is taken back.
pub fn all(helper: &str, harness: &str) {
    let git = PathBuf::from(r"C:\Program Files\Git");
    let harness = PathBuf::from(harness);
    let own = users().join(std::env::var("USERNAME").unwrap_or_default());
    let mut watched: Vec<String> = drive_roots(DRIVE_ROOT_RIGHTS)
        .into_iter()
        .chain([null_device(), mount_manager()])
        .map(|place| place.path)
        .collect();
    watched.extend([text(&users()), text(&own)]);
    let before: Vec<String> = watched.iter().map(|path| shown(path)).collect();
    for (path, list) in watched.iter().zip(&before) {
        println!("PROBE 2.entries.{path} before {list}");
    }
    round("outside", None, &git, &harness);
    for state in &STATES {
        round(state.name, Some((helper, state)), &git, &harness);
    }
    for (path, list) in watched.iter().zip(&before) {
        let after = shown(path);
        println!(
            "PROBE 2.entries.{path} as-before={} {after}",
            after == *list
        );
    }
}
