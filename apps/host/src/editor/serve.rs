use std::path::{Path, PathBuf};
use std::sync::Arc;

use kernel_sandbox::policy::AgentPolicy;
use sdk::Refusal;
use serde::Deserialize;
use serde_json::{Value, json};

use super::bridge::Agents;
use super::build::{self, Builds, Pin, State};
use super::git_shim::OwnGit;
use super::server::{Answer, Launch, Policy, Progress, Servers, Timing, said};
use super::workspace::Section;
use crate::agents::activity::{self, Leaver};
use crate::agents::{AgentCaps, now_ms};
use crate::layout::HOST_HOOKS;
use crate::project_policy::{self, LaunchPaths, PROJECT_UNKNOWN};
use crate::sdk_storage::{HostLog, StorageCaps};
use crate::store;

#[cfg(all(test, target_os = "macos"))]
pub(crate) mod tests;

/// The refusal while the project has no running editor.
const NOT_OPEN: &str = "editor_not_open";

/// One thing the owner does with a project's editor. The shell sends it over the owner's
/// own request; no capability and no plugin reaches it.
#[derive(Debug, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case", deny_unknown_fields)]
enum Action {
    State {
        project: String,
    },
    Fetch {},
    Open {
        project: String,
    },
    Progress {
        project: String,
    },
    Touch {
        project: String,
    },
    Stop {
        project: String,
    },
    Keeps {
        project: String,
        policy: Option<String>,
    },
    Seats {},
    Page {
        project: String,
        #[serde(default)]
        used: bool,
    },
    Push {
        project: String,
        id: String,
        approve: bool,
    },
    Reveal {
        project: String,
        agent: Option<String>,
        path: String,
        line: Option<u32>,
    },
}

/// The editor of one host: its build and its servers.
pub struct EditorHost {
    state: PathBuf,
    pin: Result<Pin, &'static str>,
    builds: Arc<Builds>,
    servers: Arc<Servers>,
}

impl EditorHost {
    /// The editor under one state root, which starts nothing until asked. Input: the root.
    pub fn new(state: &Path) -> Self {
        Self::with(
            state,
            pin_where(kernel_sandbox::editor::qualified()),
            Timing::default(),
        )
    }

    /// The editor whose servers are each given a bridge to these agents and to the host's half
    /// of git. Each launch gets a one-time capability, after the shipped extension alone was put
    /// in its place.
    pub(crate) fn bridged(state: &Path, agents: Arc<AgentCaps>, git: Arc<dyn OwnGit>) -> Self {
        let mut host = Self::new(state);
        let servers = Servers::new(state, &HOST_HOOKS, Timing::default());
        host.servers = Arc::new(servers.with_bridge(agents).with_git(git));
        host
    }

    fn with(state: &Path, pin: Result<Pin, &'static str>, timing: Timing) -> Self {
        Self {
            state: state.to_path_buf(),
            pin,
            builds: Arc::new(Builds::new(state)),
            servers: Arc::new(Servers::new(state, &HOST_HOOKS, timing)),
        }
    }

    /// Serves one action. Inputs: the host's agents, for the workspace's folders, and the
    /// action. Output: the reply.
    pub(crate) fn serve(&self, agents: Option<&AgentCaps>, action: Value) -> Vec<u8> {
        let reply = serde_json::from_value::<Action>(action)
            .map_err(|_| "editor_action_invalid".to_owned())
            .and_then(|action| self.act(agents, action));
        let reply = reply.unwrap_or_else(|code| json!({ "refused": code }));
        reply.to_string().into_bytes()
    }

    fn act(&self, agents: Option<&AgentCaps>, action: Action) -> Result<Value, String> {
        match action {
            Action::State { project } => {
                let running = self.servers.running().contains(&project);
                self.state_reply(running)
            }
            Action::Fetch {} => {
                let pin = self.pin.clone()?;
                self.builds.ensure(pin);
                self.state_reply(false)
            }
            Action::Open { project } => {
                let pin = self.pin.clone()?;
                let (policy, root) = saved(&self.state, &project)?;
                let build = self.builds.root(&pin).ok_or("editor_build_missing")?;
                let launch = Launch {
                    agents: agents
                        .map_or_else(Vec::new, |agents| sections(agents, &project, &root)),
                    project,
                    root,
                    build,
                    policy,
                };
                let (state, project) = (self.state.clone(), launch.project.clone());
                let records = move || {
                    saved(&state, &project).map_err(|code| match code.as_str() {
                        PROJECT_UNKNOWN => PROJECT_UNKNOWN,
                        _ => "editor_project_unreadable",
                    })
                };
                Ok(match self.servers.begin(launch, records)? {
                    Answer::Listening(info) => json!({
                        "address": info.address,
                        "webview_port": info.port,
                        "token_file": info.token_file,
                        "workspace": info.workspace,
                        "network_open": info.network_open,
                    }),
                    Answer::Starting => json!({ "starting": true }),
                })
            }
            Action::Progress { project } => match self.servers.progress(&project) {
                Progress::Starting => Ok(json!({ "starting": true })),
                Progress::Running => Ok(json!({ "running": true })),
                Progress::Idle => Ok(json!({ "running": false })),
                Progress::Refused(code) => Err(code.to_owned()),
            },
            Action::Touch { project } => {
                let running = self.held(&project, true)?;
                Ok(json!({
                    "running": running,
                    "unsaved": self.servers.unsaved(&project),
                    "address": self.servers.address(&project),
                }))
            }
            Action::Seats {} => {
                let open = self.servers.running().into_iter().map(|project| {
                    let name = named(&self.state, &project).unwrap_or_else(|| project.clone());
                    json!({ "project": project, "name": name })
                });
                Ok(json!({ "open": open.collect::<Vec<_>>() }))
            }
            Action::Keeps { project, policy } => {
                let keeps = saved(&self.state, &project)
                    .ok()
                    .zip(editor_policy(policy.as_deref()))
                    .is_some_and(|((_, root), policy)| {
                        self.servers.would_keep(&project, policy, &root)
                    });
                Ok(json!({ "keeps": keeps }))
            }
            Action::Page { project, used } => {
                let bridge = self.servers.bridge(&project).ok_or(NOT_OPEN)?;
                let changes = used && bridge.page_wanted();
                Ok(json!({ "changes": changes, "push": bridge.push_asked() }))
            }
            Action::Push {
                project,
                id,
                approve,
            } => {
                let bridge = self.servers.bridge(&project).ok_or(NOT_OPEN)?;
                bridge.push_answered(&id, approve)?;
                Ok(json!({ "answered": true }))
            }
            Action::Reveal {
                project,
                agent,
                path,
                line,
            } => {
                let bridge = self.servers.bridge(&project).ok_or(NOT_OPEN)?;
                bridge.reveal(agent.as_deref(), &path, line)?;
                Ok(json!({ "shown": true }))
            }
            Action::Stop { project } => {
                self.servers.stop(&project)?;
                Ok(json!({ "running": false }))
            }
        }
    }

    /// Types a command the owner confirmed into a new terminal that the project's open editor
    /// shows, once it shows it. Inputs: the project, the choices confirmed and the bytes.
    /// Output: the terminal's id.
    ///
    /// # Errors
    ///
    /// `editor_not_open`, or a fixed code on which nothing was typed.
    pub(crate) fn run(
        &self,
        project: &str,
        confirmed: &LaunchPaths,
        keys: &[u8],
    ) -> Result<String, String> {
        let bridge = self.servers.bridge(project).ok_or(NOT_OPEN)?;
        bridge.run(confirmed, keys)
    }

    fn state_reply(&self, running: bool) -> Result<Value, String> {
        let state: State = self.builds.state(&self.pin.clone()?);
        let mut reply = serde_json::to_value(state).map_err(|_| "editor_state_unavailable")?;
        reply["running"] = json!(running);
        Ok(reply)
    }

    fn held(&self, project: &str, used: bool) -> Result<bool, &'static str> {
        let saved = saved(&self.state, project).ok();
        let saved = saved
            .as_ref()
            .map(|(policy, root)| (*policy, root.as_path()));
        self.servers.touch(project, saved, used)
    }

    /// Stops every running editor whose saved policy or folder changed, or whose project is
    /// gone, after a change to either. One that is starting follows the change by itself, and
    /// this does not wait for it. What an editor that ended left running under another policy or
    /// folder is ended too, and the project's activity tells of what is not known to have ended.
    pub(crate) fn enforce(&self) {
        for project in self.servers.running() {
            if let Err(code) = self.held(&project, false) {
                eprintln!("{code}");
            }
        }
        let now = |project: &str| {
            let saved = saved(&self.state, project);
            (saved.as_ref().err().map(String::as_str) != Some(PROJECT_UNKNOWN)).then_some(saved)
        };
        for (project, programs) in self.servers.asked_after_a_change(now) {
            let at = now_ms();
            activity::note_keeps_access(&self.state, &project, Leaver::Editor, &programs, at);
        }
    }

    /// [`Servers::keep_closed`].
    pub(crate) fn keep_closed(&self, project: Option<&str>) -> super::server::Kept {
        self.servers.keep_closed(project)
    }

    /// [`Servers::kept_closed`].
    #[cfg(all(test, target_os = "macos"))]
    pub(crate) fn kept_closed(&self, project: &str) -> bool {
        self.servers.kept_closed(project)
    }

    /// Stops a project's editor, or every one for none, before the folder it is in changes.
    ///
    /// # Errors
    ///
    /// What one of them started that may still run.
    pub(crate) fn leave(&self, project: Option<&str>) -> Result<(), super::server::Remaining> {
        self.servers.leave(project)
    }

    /// The host's start: ends what an earlier host left, what a confined editor left on a thread of
    /// its own, and fetches the build nobody has asked for yet, only for this account's default
    /// state root, so a host on any other never downloads, and not soon after a failure. Output:
    /// true when a fetch started.
    pub fn at_start(&self) -> bool {
        self.start_of(account_home().as_deref())
    }

    /// [`Self::at_start`] for the account whose home folder is given.
    fn start_of(&self, home: Option<&Path>) -> bool {
        self.servers.sweep_left();
        self.end_left();
        let Ok(pin) = self.pin.clone() else {
            return false;
        };
        home.is_some_and(|home| is_default_root(&self.state, home))
            && !self.builds.backing_off()
            && self.builds.ensure(pin)
    }

    /// Ends, on a thread of its own, what every editor that does not run left, and names in each
    /// project's activity the programs that could not be ended.
    fn end_left(&self) {
        let (servers, state) = (Arc::clone(&self.servers), self.state.clone());
        let asking = std::thread::Builder::new().name("editors-left".to_owned());
        let spawned = asking.spawn(move || {
            for (project, programs) in servers.asked_again() {
                let at = now_ms();
                activity::note_left(&state, &project, Leaver::Editor, &programs, at);
            }
        });
        if let Err(error) = spawned {
            eprintln!("editors_left_unasked {error}");
        }
    }

    /// Ends the running fetch and every editor, and refuses any later one.
    pub fn close(&self) {
        self.builds.stop();
        self.servers.close();
    }
}

impl Drop for EditorHost {
    fn drop(&mut self) {
        self.close();
    }
}

/// The name of a project's folder, none when the records do not say it.
fn named(state: &Path, project: &str) -> Option<String> {
    let mut db = store::reader(state).ok()?;
    let tx = db.transaction().ok()?;
    let log = HostLog::reading(&tx);
    project_policy::project_name(&StorageCaps::new(&log, 0), project).ok()
}

/// A project's folder and editor policy as the host's records say them now.
fn saved(state: &Path, project: &str) -> Result<(Policy, PathBuf), String> {
    let code = |refusal: Refusal| match refusal {
        Refusal::Failed { code } | Refusal::Rejected { code } => code,
        _ => "editor_project_unreadable".to_owned(),
    };
    let mut db = store::reader(state).map_err(|_| "editor_project_unreadable")?;
    let tx = db.transaction().map_err(|_| "editor_project_unreadable")?;
    let log = HostLog::reading(&tx);
    let storage = StorageCaps::new(&log, 0);
    let paths = project_policy::launch_paths(&storage, project).map_err(code)?;
    let root = project_policy::project_folder(&storage, &tx, project).map_err(code)?;
    Ok((run_under(paths.policy()), root))
}

/// What an editor runs under, of a project's whole policy.
fn run_under(saved: &AgentPolicy) -> Policy {
    Policy {
        access: saved.access,
        network: saved.network,
        hooks: saved.ide_git_hooks,
        agent_files: saved.ide_agent_files,
    }
}

/// What an editor would run under if this text were saved, none for one that does not read.
fn editor_policy(text: Option<&str>) -> Option<Policy> {
    let saved = match text {
        None => AgentPolicy::default(),
        Some(text) => serde_json::from_str(text).ok()?,
    };
    Some(run_under(&saved))
}

/// The build this app ships for this computer, or why there is none. Input: whether an editor
/// can start here, without which nothing is fetched.
fn pin_where(qualified: bool) -> Result<Pin, &'static str> {
    match qualified {
        true => build::pinned(),
        false => Err("editor_platform_unqualified"),
    }
}

/// Whether a state root is the one this account's home gives when nothing moves it, whatever
/// the host's environment says.
fn is_default_root(state: &Path, home: &Path) -> bool {
    let account = |name: &str| (name == "HOME").then(|| home.as_os_str().to_owned());
    kernel_processes::host_root::host_data_root_from(account).is_some_and(|root| state == root)
}

/// The home folder this account's record names, which a changed `HOME` does not change.
fn account_home() -> Option<PathBuf> {
    let record = said("/usr/bin/id", &["-P"])?;
    let home = PathBuf::from(record.split(':').nth(8)?);
    home.is_absolute().then_some(home)
}

/// The project's agents as workspace folders: those that run, then the rest, newest first.
fn sections(agents: &dyn Agents, project: &str, root: &Path) -> Vec<Section> {
    let mut listed = agents.listed(project).unwrap_or_default();
    listed.sort_by_key(|agent| std::cmp::Reverse((agent.state == "running", agent.started_ms)));
    let worktrees = root
        .join(kernel_common::names::CRAZYAGENT_DIRECTORY)
        .join("worktrees");
    listed
        .into_iter()
        .map(|agent| Section {
            name: agent
                .task
                .lines()
                .next()
                .filter(|line| !line.trim().is_empty())
                .unwrap_or(&agent.id)
                .to_owned(),
            path: worktrees.join(&agent.id),
        })
        .collect()
}
