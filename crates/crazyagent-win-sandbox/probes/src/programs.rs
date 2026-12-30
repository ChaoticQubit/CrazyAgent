use crate::case::{Case, bounded, short, system, text};
use crate::entries::{Place, add, drive_roots, folder, mount_manager, null_device, remove, shown};
use crazyagent_win_sandbox::dacl::{ALL_APPLICATION_PACKAGES, DRIVE_ROOT_RIGHTS};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

const LIMIT: Duration = Duration::from_secs(60);
pub const GIT: &str = r"C:\Program Files\Git";
const DEPTH: usize = 12;
pub const PWSH: &str = r"C:\Program Files\PowerShell\7";
pub const IN_POWERSHELL: &str = "echo shell-ok; git --version; Set-Content note.txt kept; Get-Content note.txt; (Get-ChildItem .).Count -gt 0";
/// The usual work of an agent in one line: the folder it stands in, a folder and files made,
/// listed and removed, git, Node, and Node starting git.
const WORK: &str = "$PWD.Path; New-Item -ItemType Directory made | Out-Null; Set-Content made/a.txt one; Get-ChildItem -Recurse -Name; git init -q .; git add -A; git status --porcelain; node -p 1+1; node -p 'String(require(`child_process`).execFileSync(`git`,[`--version`]))'; Remove-Item -Recurse made; Test-Path made";
/// Whether Windows PowerShell can load the two modules its everyday commands live in, and why
/// not. The commands used here are part of its engine.
const FACTS: &str = "'mode=' + $ExecutionContext.SessionState.LanguageMode; 'path=' + $env:PSModulePath; foreach ($n in 'Utility','Management') { try { Import-Module ($PSHOME + '\\Modules\\Microsoft.PowerShell.' + $n) -ErrorAction Stop; $n + '=loaded' } catch { $n + '=' + $_.FullyQualifiedErrorId + ' ' + $_.Exception.Message } }";
const LOAD_FIRST: &str = "foreach ($n in 'Utility','Management') { Import-Module ($PSHOME + '\\Modules\\Microsoft.PowerShell.' + $n) }; ";
/// Variables every Windows session has and the app does not pass on.
const USUAL: [&str; 12] = [
    "ProgramFiles",
    "ProgramFiles(x86)",
    "ProgramW6432",
    "CommonProgramFiles",
    "ProgramData",
    "ALLUSERSPROFILE",
    "PUBLIC",
    "USERNAME",
    "COMPUTERNAME",
    "OS",
    "PROCESSOR_ARCHITECTURE",
    "NUMBER_OF_PROCESSORS",
];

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

/// The first program of this name on the search path.
pub fn on_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|folder| folder.join(name))
        .find(|program| program.is_file())
}

/// The variables the app gives a Windows agent, with git's and the harness's folders in front
/// of the system's on the search path, and both harnesses told to make no side traffic.
pub fn variables(case: &Case, git: &Path) -> Vec<(String, String)> {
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

/// Gives Claude Code two start hooks that write which shell ran them: one leaves the shell to
/// Claude Code and is written for bash, one asks for PowerShell and writes without any command
/// of a module, with its folder and what git answers. Output: the two files they write.
fn hooks(case: &Case) -> [PathBuf; 2] {
    let told = ["hook-default.txt", "hook-powershell.txt"].map(|name| case.home.join(name));
    let [by_default, by_powershell] = told.each_ref().map(|file| text(file).replace('\\', "/"));
    let settings = format!(
        r#"{{"hooks":{{"SessionStart":[{{"hooks":[{{"type":"command","command":"echo bash=$BASH_VERSION > {by_default}"}},{{"type":"command","shell":"powershell","command":"[IO.File]::WriteAllText('{by_powershell}', 'version=' + $PSVersionTable.PSVersion + ' folder=' + $PWD.Path + ' git=' + (git --version))"}}]}}]}}}}"#
    );
    for folder in [".claude", ".codex", r"AppData\Roaming", r"AppData\Local"] {
        fs::create_dir_all(case.home.join(folder)).expect("a folder in the box's home");
    }
    fs::write(case.home.join(".claude").join("settings.json"), settings).expect("the hooks");
    told
}

fn starts(node: Option<&Path>, claude: Option<&Path>) -> Vec<Start> {
    let powershell = system(r"WindowsPowerShell\v1.0\powershell.exe");
    let pwsh = format!(r"{PWSH}\pwsh.exe");
    let say = |label, program: &str, line: &str, extra: Vec<(&'static str, String)>| Start {
        extra,
        ..start(
            label,
            program,
            &["-NoProfile", "-NonInteractive", "-Command", line],
        )
    };
    let modules = || {
        let folder = system(r"WindowsPowerShell\v1.0\Modules");
        vec![("PSModulePath", folder)]
    };
    let usual = || {
        let set = USUAL
            .iter()
            .filter_map(|name| Some((*name, std::env::var(name).ok()?)));
        set.collect::<Vec<_>>()
    };
    let with_node = node.and_then(Path::parent).map(text).unwrap_or_default();
    let loaded = format!("{LOAD_FIRST}{IN_POWERSHELL}");
    let mut all = vec![
        say("ps51-nothing", &powershell, "exit 0", Vec::new()),
        say("ps51-facts", &powershell, FACTS, Vec::new()),
        say("ps51-plain", &powershell, IN_POWERSHELL, Vec::new()),
        say("ps51-loaded", &powershell, &loaded, Vec::new()),
        say("ps51-modules", &powershell, IN_POWERSHELL, modules()),
        say("ps51-usual", &powershell, IN_POWERSHELL, usual()),
        say(
            "ps51-both",
            &powershell,
            IN_POWERSHELL,
            [modules(), usual()].concat(),
        ),
        say(
            "ps51-both-facts",
            &powershell,
            FACTS,
            [modules(), usual()].concat(),
        ),
        say("pwsh-work", &pwsh, WORK, vec![("PATH", with_node)]),
    ];
    if let Some(claude) = claude.map(text) {
        let claude = |label, extra| Start {
            extra,
            ..start(label, &claude, &["--init-only"])
        };
        all.push(claude("claude-plain", Vec::new()));
        all.push(claude("claude-with-pwsh", vec![("PATH", PWSH.into())]));
        all.push(claude("claude-both", [modules(), usual()].concat()));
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

/// Starts every program once and prints a line for each. `helper` is none for the comparison
/// outside the box.
fn round(name: &str, helper: Option<&str>, git: &Path, harness: &Path) {
    let node = on_path("node.exe");
    let claude = largest(harness, "claude.exe", DEPTH).map(|(_, path)| path);
    let mut read = vec![text(git), text(harness)];
    read.extend(node.as_deref().and_then(Path::parent).map(text));
    let case = Case::new(&format!("start-{name}"), &read);
    let told = hooks(&case);
    let variables = variables(&case, git);
    let held = helper.map_or_else(Vec::new, |_| {
        places(&case, harness, &ALL_APPLICATION_PACKAGES)
    });
    for place in &held {
        println!("PROBE 6.{name}.add.{} {}", place.path, add(place));
    }
    if let Some(helper) = helper {
        println!("PROBE 6.{name}.box {}", case.warm(helper, LIMIT * 5).line());
    }
    for start in starts(node.as_deref(), claude.as_deref()) {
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
        for file in &told {
            let _ = fs::remove_file(file);
        }
        let ran = bounded(command, LIMIT);
        let number = format!("6.{name}.{}", start.label);
        if start.label.starts_with("claude") {
            let said = told.each_ref().map(|file| {
                fs::read(file).map_or_else(
                    |_| "wrote-nothing".to_owned(),
                    |bytes| short(&String::from_utf8_lossy(&bytes), 200),
                )
            });
            println!(
                "PROBE {number} default-hook=\"{}\" powershell-hook=\"{}\" {}",
                said[0],
                said[1],
                ran.line()
            );
        } else {
            println!("PROBE {number} {}", ran.said(700, 400));
        }
    }
    if helper.is_some() {
        println!("PROBE 6.{name}.box-after {}", case.release());
    }
    for place in &held {
        println!("PROBE 6.{name}.remove.{} {}", place.path, remove(place));
    }
}

/// Which PowerShell works in the box and what Windows PowerShell lacks there, outside the box
/// and in it with every entry. Every entry is taken back.
pub fn all(helper: &str, harness: &str) {
    let git = PathBuf::from(GIT);
    let harness = PathBuf::from(harness);
    let before = watched();
    round("outside", None, &git, &harness);
    round("box", Some(helper), &git, &harness);
    compare("6", &before);
}
