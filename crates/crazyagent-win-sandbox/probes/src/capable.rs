use crate::case::{Case, bounded, short, system, text};
use crate::console::Screen;
use crate::entries::{Place, add, remove};
use crate::programs::{GIT, IN_POWERSHELL, PWSH, compare, on_path, places, variables, watched};
use crate::sys::{Launch, capability, exit_code, job, launch, wait};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

const NAME: &str = "crazyagent.probe.agent";
const LIMIT: Duration = Duration::from_secs(120);
const RUN: Duration = Duration::from_secs(90);

/// The programs one start runs in the project, each as a line of a command file.
fn work(node: &str) -> [(&'static str, String); 6] {
    let git = format!(r#""{GIT}\cmd\git.exe""#);
    [
        ("git-init", format!("{git} init -q .")),
        (
            "git-commit",
            format!("{git} commit -q --allow-empty -m first"),
        ),
        ("git-worktree", format!("{git} worktree add -q copy")),
        (
            "node-realpath",
            format!(r#""{node}" -p "require('fs').realpathSync('.')""#),
        ),
        (
            "node-native-realpath",
            format!(r#""{node}" -p "require('fs').realpathSync.native('.')""#),
        ),
        (
            "pwsh",
            format!(r#""{PWSH}\pwsh.exe" -NoProfile -NonInteractive -Command "{IN_POWERSHELL}""#),
        ),
    ]
}

/// Runs a command file in the container on a pseudo console, with the capability or without.
/// This process carries the variables the container gets.
pub fn run_one(words: &[&str]) {
    let [held, file, project, name] = words else {
        panic!("capable-run takes with or without, a file, a folder and a container");
    };
    let container = crazyagent_win_sandbox::container_sid(name).expect("a container SID");
    let own = capability(NAME).expect("a capability SID");
    let screen = Screen::new().expect("a pseudo console");
    let job = job().expect("a job");
    let start = Launch {
        program: &system("cmd.exe"),
        args: &["/d", "/c", file],
        folder: project,
        container: Some(&container),
        capability: (*held == "with").then_some(own.as_slice()),
        console: screen.console,
        empty_handles: true,
    };
    match launch(&start, &job) {
        Err((step, code)) => println!("{step}=error-{code} close={}", screen.close()),
        Ok((process, _)) => {
            let ended = wait(process.0, RUN);
            let code = exit_code(&process);
            drop(job);
            println!(
                "ended={ended} exit={code:?} close={} screen={}",
                screen.close(),
                short(&screen.text(), 200)
            );
        }
    }
}

/// Whether entries that name one capability of our own, and not every packaged app, are enough:
/// the same work in the same container with the capability and without it. Every entry is taken
/// back.
pub fn all(helper: &str) {
    let node = on_path("node.exe").expect("node.exe is on the search path");
    let read: Vec<String> = [Some(Path::new(GIT)), node.parent()]
        .into_iter()
        .flatten()
        .map(text)
        .collect();
    let case = Case::new("capable", &read);
    let own = capability(NAME).expect("a capability SID");
    let before = watched();
    println!("PROBE 7.box {}", case.warm(helper, LIMIT).line());
    let held: Vec<Place> = places(&case, &case.home, &own);
    for place in &held {
        println!("PROBE 7.add.{} {}", place.path, add(place));
    }
    for with in ["without", "with"] {
        let project = case.project.join(with);
        fs::create_dir_all(&project).expect("an empty project");
        let work = work(&text(&node));
        let file =
            |label: &str, end: &str| -> PathBuf { case.home.join(format!("{with}-{label}.{end}")) };
        let mut lines = String::from("@echo off\r\n");
        for (label, line) in &work {
            let (out, code) = (text(&file(label, "txt")), text(&file(label, "code")));
            lines.push_str(&format!(
                "{line} >\"{out}\" 2>&1\r\n>\"{code}\" echo %errorlevel%\r\n"
            ));
        }
        let script = file("work", "cmd");
        fs::write(&script, lines).expect("the command file");
        let mut command = Command::new(std::env::current_exe().expect("this program's path"));
        command
            .args(["capable-run", with])
            .args([&script, &project])
            .arg(&case.container)
            .env_clear()
            .envs(variables(&case, Path::new(GIT)));
        println!(
            "PROBE 7.{with}.run {}",
            short(&bounded(command, LIMIT).out, 400)
        );
        for (label, _) in &work {
            let read = |end| fs::read(file(label, end)).unwrap_or_default();
            println!(
                "PROBE 7.{with}.{label} exit={} said=\"{}\"",
                match short(&String::from_utf8_lossy(&read("code")), 20) {
                    code if code.is_empty() => "did-not-run".to_owned(),
                    code => code,
                },
                short(&String::from_utf8_lossy(&read("txt")), 300)
            );
        }
    }
    println!("PROBE 7.box-after {}", case.release());
    for place in &held {
        println!("PROBE 7.remove.{} {}", place.path, remove(place));
    }
    compare("7", &before);
}
