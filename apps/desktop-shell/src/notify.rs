//! System notifications for a window in the background: a question waits, or an agent
//! finished. A notification names the project and nothing else. What the host has to say to its
//! owner is shown whether the window is in the background or not.

use crate::Host;
use crate::link::Sidecar;
use host_client::session::{Phase, Session};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::process::{Command, Stdio};
use std::sync::PoisonError;
use std::time::Duration;
use tauri::{AppHandle, Manager, Runtime};

/// How often the host is asked what changed.
const EVERY: Duration = Duration::from_secs(5);

/// The most projects followed.
const PROJECTS_MAX: usize = 64;

/// The projects one page of the host's list holds.
const PAGE: usize = 32;

/// The most characters of a project's name in a notification.
const NAME_CHARS_MAX: usize = 80;

/// The most characters of what the host says in a notification, as many as Windows shows.
const WORDS_CHARS_MAX: usize = 255;

const TITLE: &str = "CrazyAgent";

/// What the host holds now: per project its name, its waiting questions and its agents by id
/// with their state.
#[derive(Debug, Default)]
struct Snapshot {
    projects: BTreeMap<String, Project>,
}

#[derive(Debug, Default)]
struct Project {
    name: String,
    pending: u64,
    agents: BTreeMap<String, String>,
}

/// What the last look saw: the questions waiting and the agents still running.
#[derive(Debug, Default)]
struct Seen {
    started: bool,
    pending: BTreeMap<String, u64>,
    running: BTreeSet<String>,
}

#[derive(Clone, Copy, Debug)]
struct Choice {
    questions: bool,
    finished: bool,
}

/// The name as a notification shows it: one line, cut to a bound.
fn shown(name: &str) -> String {
    one_line(name, NAME_CHARS_MAX)
}

/// A text without what would break its line or turn its direction. Inputs: the text and the most
/// characters of it that are shown.
fn one_line(text: &str, most: usize) -> String {
    text.chars()
        .filter(|mark| {
            !mark.is_control() && !matches!(mark, '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        .take(most)
        .collect()
}

/// The lines to notify of since the last look, which this look replaces. The first look only
/// remembers.
fn news(seen: &mut Seen, now: &Snapshot, choice: Choice) -> Vec<String> {
    let mut lines = Vec::new();
    let mut running = BTreeSet::new();
    let mut pending = BTreeMap::new();
    for (id, project) in &now.projects {
        let name = shown(&project.name);
        let before = seen.pending.get(id).copied().unwrap_or(0);
        if choice.questions && project.pending > before {
            lines.push(format!("{name}: a question is waiting"));
        }
        pending.insert(id.clone(), project.pending);
        let mut finished = false;
        for (agent, state) in &project.agents {
            if state == "running" {
                running.insert(agent.clone());
            } else if state == "finished" && seen.running.contains(agent) {
                finished = true;
            }
        }
        if choice.finished && finished {
            lines.push(format!("{name}: an agent finished"));
        }
    }
    let first = !seen.started;
    *seen = Seen {
        started: true,
        pending,
        running,
    };
    if first { Vec::new() } else { lines }
}

/// The system's own way to show one notification. The text is passed as an argument or an
/// environment value, never written into a script.
#[cfg(target_os = "macos")]
fn command(body: &str) -> Option<Command> {
    let mut command = Command::new("/usr/bin/osascript");
    command.args([
        "-e",
        "on run argv",
        "-e",
        "display notification (item 2 of argv) with title (item 1 of argv)",
        "-e",
        "end run",
        "--",
        TITLE,
        body,
    ]);
    Some(command)
}

#[cfg(target_os = "linux")]
fn command(body: &str) -> Option<Command> {
    let program = ["/usr/bin", "/usr/local/bin", "/run/current-system/sw/bin"]
        .iter()
        .map(|folder| std::path::Path::new(folder).join("notify-send"))
        .find(|program| program.is_file())?;
    let body = body
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    let mut command = Command::new(program);
    command.args(["--app-name", TITLE, "--", TITLE, body.as_str()]);
    Some(command)
}

#[cfg(windows)]
fn command(body: &str) -> Option<Command> {
    use std::os::windows::process::CommandExt;
    const NO_WINDOW: u32 = 0x0800_0000;
    const SCRIPT: &str = "Add-Type -AssemblyName System.Windows.Forms; \
        Add-Type -AssemblyName System.Drawing; \
        $n = New-Object System.Windows.Forms.NotifyIcon; \
        $n.Icon = [System.Drawing.SystemIcons]::Information; $n.Visible = $true; \
        $n.ShowBalloonTip(5000, $env:CRAZYAGENT_NOTE_TITLE, $env:CRAZYAGENT_NOTE_BODY, 'Info'); \
        Start-Sleep -Seconds 6; $n.Dispose()";
    let root = std::env::var_os("SystemRoot")?;
    let program =
        std::path::Path::new(&root).join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    let mut command = Command::new(program);
    command
        .args(["-NoProfile", "-NonInteractive", "-Command", SCRIPT])
        .env("CRAZYAGENT_NOTE_TITLE", TITLE)
        .env("CRAZYAGENT_NOTE_BODY", body)
        .creation_flags(NO_WINDOW);
    Some(command)
}

fn send(body: &str) {
    let Some(mut command) = command(body) else {
        eprintln!("notification_unavailable");
        return;
    };
    command.stdin(Stdio::null()).stdout(Stdio::null());
    match command.spawn() {
        Ok(mut child) => {
            std::thread::spawn(move || {
                if !child.wait().is_ok_and(|status| status.success()) {
                    eprintln!("notification_failed");
                }
            });
        }
        Err(_) => eprintln!("notification_failed"),
    }
}

async fn read(session: &Session, plugin: &str, capability: &str, input: Value) -> Option<Value> {
    let answer = session
        .call(plugin, Phase::Render, capability, &input)
        .await;
    answer["reply"].get("ok").cloned()
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

async fn snapshot(session: &Session) -> Option<Snapshot> {
    let mut now = Snapshot::default();
    let mut after = Value::Null;
    for _ in 0..PROJECTS_MAX / PAGE {
        let input = json!({ "after": after, "limit": PAGE });
        let listed = read(session, "projects-ui", "projects.list", input).await?;
        for item in listed["items"].as_array()? {
            let project = Project {
                name: text(&item["name"]),
                ..Project::default()
            };
            after = item["id"].clone();
            now.projects.insert(text(&item["id"]), project);
        }
        if listed["more"] != true {
            break;
        }
    }
    let counts = read(
        session,
        "questions-ui",
        "questions.counts",
        json!({ "after": null }),
    )
    .await?;
    for count in counts["counts"].as_array()? {
        if let Some(project) = now.projects.get_mut(&text(&count["project"])) {
            project.pending = count["pending"].as_u64().unwrap_or(0);
        }
    }
    for (id, project) in &mut now.projects {
        let input = json!({ "project": id, "after": 0 });
        let Some(agents) = read(session, "agents-ui", "agent_desk.list", input).await else {
            continue;
        };
        for agent in agents["items"].as_array().into_iter().flatten() {
            project
                .agents
                .insert(text(&agent["id"]), text(&agent["state"]));
        }
    }
    Some(now)
}

async fn choice(session: &Session) -> Option<Choice> {
    let saved = read(session, "settings-ui", "settings.notify", json!({})).await?;
    Some(Choice {
        questions: saved["questions"].as_bool()?,
        finished: saved["finished"].as_bool()?,
    })
}

/// Whether the main window has the focus; none when there is none or it does not say.
pub(crate) fn focused<R: Runtime>(app: &AppHandle<R>) -> Option<bool> {
    #[cfg(target_os = "macos")]
    let window = app.get_window("main");
    #[cfg(not(target_os = "macos"))]
    let window = app.get_webview_window("main");
    window?.is_focused().ok()
}

/// What the host this app started has said to its owner since the last look, as notifications show
/// it. Input: the host, none while there is none.
fn said(host: Option<&Sidecar>) -> Vec<String> {
    let words = host.map(Sidecar::words).unwrap_or_default();
    let lines = words.iter().map(|line| one_line(line, WORDS_CHARS_MAX));
    lines.collect()
}

/// Follows the host from a thread of its own for as long as the app runs, and notifies of what it
/// says and, while the main window is not focused, of what is new. Input: the app. Output: none.
pub fn follow(app: AppHandle) {
    std::thread::spawn(move || {
        let mut seen = Seen::default();
        loop {
            std::thread::sleep(EVERY);
            let host = app.state::<Host>();
            let words = said(
                host.0
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .as_ref(),
            );
            words.iter().for_each(|line| send(line));
            let session = app.state::<Session>();
            let looked = tauri::async_runtime::block_on(async {
                Some((choice(&session).await?, snapshot(&session).await?))
            });
            let Some((choice, now)) = looked else {
                continue;
            };
            let lines = news(&mut seen, &now, choice);
            if !focused(&app).unwrap_or(true) {
                lines.iter().for_each(|line| send(line));
            }
        }
    });
}

#[cfg(test)]
mod tests;
