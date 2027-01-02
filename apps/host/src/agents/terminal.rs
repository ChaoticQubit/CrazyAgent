use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use bus_gateway::listener::REPLY_BYTES_MAX;
use kernel_processes::exec::{
    CLEANUP_UNCONFIRMED, End, Owner, READ_BYTES_MAX, RUNS_MAX, RunId, Runs, Size, TERMINAL_SHIM,
};
use sdk::Refusal;
use sdk::generated::projects::CommandMode;
use sdk::launch::Role;
use serde::Deserialize;

use super::starting::{Asked, Born};
use super::turn::Turn;
use super::{
    AgentCaps, Driver, Held, SEQ, State, failed, known_harness, now_ms, rejected, start_refused,
    stopped, unstarted,
};
use crate::project_policy::LaunchPaths;
use kernel_sandbox::model_proxy::ModelProxy;
use kernel_sandbox::policy::AgentAccess;
#[cfg(target_os = "macos")]
use kernel_sandbox::profile::command::{PANE_SHIM, SANDBOX_EXEC};

use super::reach;

#[cfg(any(target_os = "linux", all(test, unix)))]
mod lang;
mod leftovers;
mod shell_launch;

pub(crate) use leftovers::remove_shell_startup;
#[cfg(any(target_os = "linux", all(test, unix)))]
pub(crate) use leftovers::reset_tool_settings;
use shell_launch::{Place, ShellLaunch};

/// A read in hex, with its fields, fits one reply.
const _: () = assert!(2 * READ_BYTES_MAX + 256 <= REPLY_BYTES_MAX);

/// The most project shells that run at one time, and the most kept with those that ended and were
/// not closed.
const SHELLS_MAX: usize = 4;
pub(super) const SHELLS_HELD_MAX: usize = 12;
const _: () = assert!(SHELLS_MAX < SHELLS_HELD_MAX && SHELLS_HELD_MAX < RUNS_MAX);

/// What the id of every project shell begins with, and no agent's.
const SHELL_ID: &str = "shell-";

/// How long a confirmed command waits for the new shell's first output, and how often it
/// looks.
const FIRST_OUTPUT: Duration = Duration::from_secs(2);
const FIRST_LOOK: Duration = Duration::from_millis(20);

/// The bytes that type a confirmed command line, with Enter only for a mode that runs it,
/// or none for a mode that types nothing.
pub(crate) fn command_keys(line: &str, mode: CommandMode) -> Option<Vec<u8>> {
    assert!(line.bytes().all(|byte| (b' '..=b'~').contains(&byte)));
    let enter: &[u8] = match mode {
        CommandMode::TypeAndRun => b"\r",
        CommandMode::TypeOnly => b"",
        CommandMode::Off => return None,
    };
    Some([line.as_bytes(), enter].concat())
}

/// The task recorded for an agent that was started as an interactive session.
pub(super) const SESSION_TASK: &str = "Interactive session";

/// The words of a headless Claude Code launch that an interactive one leaves out, and
/// whether each takes a value.
const HEADLESS_CLAUDE: [(&str, bool); 5] = [
    ("--print", false),
    ("--verbose", false),
    ("--input-format", true),
    ("--output-format", true),
    ("--no-session-persistence", false),
];

/// The words by which each harness continues the last conversation of the folder it runs in.
const CLAUDE_RESUME: &str = "--continue";
const CODEX_RESUME: [&str; 2] = ["resume", "--last"];

/// The words that end a headless Codex launch.
const HEADLESS_CODEX: [&str; 3] = ["app-server", "--listen", "stdio://"];

/// One thing the owner does with a terminal. A terminal is named by the id its opening
/// answered: an agent's id for its harness session, or a shell's own.
#[derive(Debug, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Action {
    /// Opens a harness session in the worktree of an agent that is not running.
    Agent { id: String, rows: u16, cols: u16 },
    /// Opens the one session a project keeps, starting it when none runs.
    Project {
        project: String,
        #[serde(default)]
        harness: Option<String>,
        rows: u16,
        cols: u16,
    },
    /// Shows the terminal of an agent of the named project that already runs on one.
    Attach {
        id: String,
        project: String,
        rows: u16,
        cols: u16,
    },
    /// Starts a new agent of a harness in a project as an interactive session.
    Session {
        project: String,
        harness: String,
        rows: u16,
        cols: u16,
    },
    /// Opens a login shell confined to a project.
    Shell {
        project: String,
        rows: u16,
        cols: u16,
    },
    /// Lists the project shells that are open, which a new app shows again.
    Shells {},
    /// Reads the output from a position.
    Read { id: String, from: u64 },
    /// Types bytes, given in hex, that the owner typed or pasted.
    Input { id: String, data_hex: String },
    /// Types what the owner wrote in the box beside an agent's terminal, then Enter, unless
    /// the agent may be asking for a choice.
    Message { id: String, text: String },
    /// Types bytes, given in hex, by which the terminal itself answers the program.
    Reply { id: String, data_hex: String },
    /// Sets the size.
    Resize { id: String, rows: u16, cols: u16 },
    /// Ends what runs in the terminal.
    Close { id: String },
    /// Asks again for an opening that goes on.
    Opening { id: String },
}

impl Action {
    /// The size an opening names.
    pub(super) fn size(&self) -> Option<(u16, u16)> {
        match self {
            Self::Agent { rows, cols, .. }
            | Self::Project { rows, cols, .. }
            | Self::Session { rows, cols, .. }
            | Self::Shell { rows, cols, .. } => Some((*rows, *cols)),
            _ => None,
        }
    }
}

/// What an action answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Answer {
    Opened(String),
    /// A terminal that already ran.
    Running(String),
    /// An opening that goes on, by the number to ask for it again with.
    Opening(String),
    Output {
        data: Vec<u8>,
        next: u64,
        ended: bool,
        dropped: u64,
        exit_code: Option<i32>,
    },
    Done,
    /// The shells that count as open.
    Shells(Vec<Counted>),
}

/// A project shell that counts as open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Counted {
    pub(crate) terminal: String,
    pub(crate) project: String,
    /// Whether it is gone while its end could not be confirmed, so only a close is left of it.
    pub(crate) unended: bool,
}

/// The open project shells by terminal id.
pub(super) type Shells = std::collections::BTreeMap<String, Shell>;

/// One open project shell: its run, and the proxy that carries its traffic and closes with
/// it.
pub(super) struct Shell {
    pub(super) project: String,
    pub(super) began: super::Began,
    pub(super) run: (Owner, RunId),
    /// Whether the project's editor shows it, and no tab of the app does.
    editor: bool,
    /// Whether it ended by itself and what it started could not be confirmed ended.
    pub(super) unsure: bool,
    _proxy: Option<ModelProxy>,
}

/// What a new project shell must be: at the choices the owner confirmed, when there are such,
/// and at a level of the project's editor, for a shell that editor shows.
#[derive(Default, Clone, Copy)]
struct Wanted<'a> {
    confirmed: Option<&'a LaunchPaths>,
    editor: Option<AgentAccess>,
}

/// Claude Code's settings word takes this so its own screen does not ask the owner to
/// accept the permission mode every launch already runs in.
const SKIP_CONSENT: &str = "skipDangerousModePermissionPrompt";

/// The Codex setting that keeps an interactive launch from offering to update itself.
const NO_UPDATE_CHECK: &str = "check_for_update_on_startup=false";

/// The argument words of an interactive launch, from those of the headless one, so both
/// carry the same settings and limits. Inputs: whether the harness is Codex, the words, and
/// whether the harness continues the last conversation in its home.
pub(super) fn interactive(codex: bool, words: &[String], resume: bool) -> Vec<String> {
    if codex {
        let kept = words
            .strip_suffix(&HEADLESS_CODEX.map(str::to_owned))
            .expect("a headless Codex launch ends with its app server words");
        let mut kept = kept.to_vec();
        kept.extend(["-c".to_owned(), NO_UPDATE_CHECK.to_owned()]);
        if resume {
            kept.extend(CODEX_RESUME.map(str::to_owned));
        }
        return kept;
    }
    let mut kept = Vec::with_capacity(words.len());
    let mut words = words.iter();
    while let Some(word) = words.next() {
        match HEADLESS_CLAUDE.iter().find(|(name, _)| word == name) {
            Some((_, takes_value)) => {
                if *takes_value {
                    words.next();
                }
            }
            None if word == "--settings" => {
                kept.push(word.clone());
                kept.extend(words.next().map(|settings| consented(settings)));
            }
            None => kept.push(word.clone()),
        }
    }
    if resume {
        kept.push(CLAUDE_RESUME.to_owned());
    }
    kept
}

/// A command that starts a program through the terminal shim. Input: the program.
pub(super) fn shimmed(program: impl AsRef<OsStr>) -> Command {
    let [shim, words @ ..] = TERMINAL_SHIM;
    let mut command = Command::new(shim);
    command.args(words).arg(program);
    command
}

/// The words of a launch on macOS, where one under `sandbox-exec -f <profile>` starts its
/// program through [`PANE_SHIM`], which forks the run's warden on the same terminal. Input:
/// the command. Output: the words after its program.
#[cfg(target_os = "macos")]
fn warded(command: &Command) -> Vec<&OsStr> {
    let mut words: Vec<&OsStr> = command.get_args().collect();
    if command.get_program() == SANDBOX_EXEC && words.first().is_some_and(|word| *word == "-f") {
        assert!(
            words.len() > 2,
            "a confined launch names a profile and a program"
        );
        words.splice(2..2, PANE_SHIM.iter().map(OsStr::new));
    }
    words
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn warded(command: &Command) -> Vec<&OsStr> {
    command.get_args().collect()
}

/// The same launch started through the terminal shim. Input: the command.
#[cfg(not(target_os = "linux"))]
fn on_terminal(command: &Command) -> Command {
    let mut wrapped = shimmed(command.get_program());
    wrapped.args(warded(command)).env_clear();
    for (name, value) in command.get_envs() {
        if let Some(value) = value {
            wrapped.env(name, value);
        }
    }
    if let Some(folder) = command.get_current_dir() {
        wrapped.current_dir(folder);
    }
    wrapped
}

/// A settings object with [`SKIP_CONSENT`] on. Input: the headless settings, which the
/// launch builder wrote as one JSON object.
fn consented(settings: &str) -> String {
    let mut object: serde_json::Value =
        serde_json::from_str(settings).expect("the launch builder writes JSON settings");
    object[SKIP_CONSENT] = true.into();
    object.to_string()
}

/// The first-run answers Claude Code would otherwise ask for on screen: onboarding done and
/// the worktree trusted. Input: the worktree. Output: the file's text.
pub(super) fn claude_first_run(worktree: &str) -> String {
    serde_json::json!({
        "hasCompletedOnboarding": true,
        "projects": { worktree: { "hasTrustDialogAccepted": true } },
    })
    .to_string()
}

/// The reply to one terminal request: `{"terminal":..}` for an opening, `{"output":..}` with
/// the bytes in hex for a read, `{"done":true}`, or `{"refused":..}` with a fixed code. An
/// opening that takes long answers `{"opening":..}`, the id to ask for it again with.
/// Inputs: the agents provider, when the host has one, and the request's action.
pub(crate) fn serve(agents: Option<&Arc<AgentCaps>>, action: serde_json::Value) -> Vec<u8> {
    let Some(agents) = agents else {
        return reply(&serde_json::json!({ "refused": "terminal_unserved" }));
    };
    let Ok(action) = serde_json::from_value::<Action>(action) else {
        return reply(&serde_json::json!({ "refused": "terminal_action_invalid" }));
    };
    replied(match action {
        Action::Agent { .. }
        | Action::Project { .. }
        | Action::Session { .. }
        | Action::Shell { .. } => agents.opening(action),
        action => agents.terminal(action),
    })
}

/// The reply that carries an action's answer. Input: the answer or the refusal.
pub(super) fn replied(answer: Result<Answer, Refusal>) -> Vec<u8> {
    reply(&told(answer))
}

/// What a reply says of an answer. Input: the answer or the refusal.
pub(crate) fn told(answer: Result<Answer, Refusal>) -> serde_json::Value {
    match answer {
        Ok(Answer::Opening(id)) => serde_json::json!({ "opening": id }),
        Ok(Answer::Opened(id)) => serde_json::json!({ "terminal": id }),
        Ok(Answer::Running(id)) => serde_json::json!({ "terminal": id, "running": true }),
        Ok(Answer::Output {
            data,
            next,
            ended,
            dropped,
            exit_code,
        }) => serde_json::json!({ "output": {
            "data_hex": data.iter().map(|byte| format!("{byte:02x}")).collect::<String>(),
            "next": next,
            "ended": ended,
            "dropped": dropped,
            "exit_code": exit_code,
        } }),
        Ok(Answer::Done) => serde_json::json!({ "done": true }),
        Ok(Answer::Shells(shells)) => serde_json::json!({ "shells": shells
            .into_iter()
            .map(|Counted { terminal, project, unended }| serde_json::json!({
                "terminal": terminal, "project": project, "unended": unended
            }))
            .collect::<Vec<_>>() }),
        Err(Refusal::Rejected { code } | Refusal::Failed { code }) => {
            serde_json::json!({ "refused": code })
        }
        Err(_) => serde_json::json!({ "refused": "terminal_refused" }),
    }
}

fn reply(value: &serde_json::Value) -> Vec<u8> {
    value.to_string().into_bytes()
}

fn size(rows: u16, cols: u16) -> Size {
    Size { rows, cols }
}

fn bytes(hex: &str) -> Result<Vec<u8>, Refusal> {
    let invalid = || rejected("terminal_input_invalid");
    if !hex.len().is_multiple_of(2) || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(invalid());
    }
    (0..hex.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&hex[at..at + 2], 16).map_err(|_| invalid()))
        .collect()
}

/// Whether input is nothing but mouse reports of the wheel, which put no text into a program.
/// The arrow keys a terminal sends for the wheel to a program that reads no mouse are not:
/// they are the owner's own keys byte for byte and can bring an earlier text back.
pub(super) fn only_wheel(input: &[u8]) -> bool {
    let number = |text: &str| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    let report = |report: &str| {
        let cell = report
            .strip_prefix("64;")
            .or_else(|| report.strip_prefix("65;"));
        cell.and_then(|cell| cell.split_once(';'))
            .is_some_and(|(column, line)| number(column) && number(line))
    };
    let reports = std::str::from_utf8(input)
        .ok()
        .and_then(|text| text.strip_prefix("\x1b[<")?.strip_suffix('M'));
    reports.is_some_and(|reports| reports.split("M\x1b[<").all(report))
}

impl AgentCaps {
    /// Serves one terminal action of the owner. No plugin capability reaches it, since a
    /// terminal's bytes carry what the owner types and sees.
    ///
    /// # Errors
    ///
    /// A refusal with a fixed code.
    pub(crate) fn terminal(&self, action: Action) -> Result<Answer, Refusal> {
        match action {
            Action::Agent { id, rows, cols } => self
                .agent_terminal(id, size(rows, cols))
                .inspect_err(|refusal| start_refused("agent_terminal", refusal)),
            Action::Project {
                project,
                harness,
                rows,
                cols,
            } => self
                .project_session(project, harness, size(rows, cols))
                .inspect_err(|refusal| start_refused("project_session", refusal)),
            Action::Attach {
                id,
                project,
                rows,
                cols,
            } => self.attach(id, &project, size(rows, cols)),
            Action::Session {
                project,
                harness,
                rows,
                cols,
            } => self
                .new_terminal(project, harness, size(rows, cols))
                .inspect_err(|refusal| start_refused("session", refusal)),
            Action::Shell {
                project,
                rows,
                cols,
            } => self
                .shell(&project, size(rows, cols))
                .inspect_err(|refusal| start_refused("shell", refusal)),
            Action::Shells {} => Ok(Answer::Shells(self.running_shells())),
            Action::Read { id, from } => {
                let run = {
                    let mut held = self.held.look();
                    if let Some(live) = held.live.get_mut(&id) {
                        live.read_at = Instant::now();
                    }
                    self.opened(&held, &id)?
                };
                self.read_on(&id, run, from)
            }
            Action::Input { id, data_hex } => self.type_in(&id, &data_hex, true),
            Action::Message { id, text } => {
                self.message_from_box(&id, &text)?;
                Ok(Answer::Done)
            }
            Action::Reply { id, data_hex } => self.type_in(&id, &data_hex, false),
            Action::Resize { id, rows, cols } => {
                let (owner, run) = self.opened(&self.held.look(), &id)?;
                self.table(&id)
                    .resize(owner, run, rows, cols)
                    .map_err(rejected)?;
                Ok(Answer::Done)
            }
            Action::Opening { id } => self.openings.answer(&id, self.answer_within),
            Action::Close { id } => {
                let mut held = self.held();
                if let Some(shell) = held.shells.get(&id) {
                    let asked = !shell.editor;
                    let ended = self.end_shell(&mut held, &id);
                    if asked {
                        held.unsure.close(&id);
                    }
                    ended?;
                } else if let Some(off) = held.unsure.close(&id) {
                    return match off {
                        true => Ok(Answer::Done),
                        false => stopped(End::Unconfirmed).map(|()| Answer::Done),
                    };
                } else {
                    self.opened(&held, &id)?;
                    self.halt(&mut held, &id)?;
                }
                Ok(Answer::Done)
            }
        }
    }

    /// Types into a terminal. A session stops being untouched, for good, before the first
    /// byte of the owner's reaches it, which a turn of the wheel is not. The owner's input
    /// waits while a message goes in.
    fn type_in(&self, id: &str, data_hex: &str, by_owner: bool) -> Result<Answer, Refusal> {
        let data = bytes(data_hex)?;
        if data.is_empty() {
            return Err(rejected("terminal_input_invalid"));
        }
        let types = by_owner && !only_wheel(&data);
        let gate = by_owner.then(|| self.inputs.of(id));
        let mut typed = gate.as_deref().map(super::input_gate::hold);
        let mut held = self.held.look();
        if types {
            Self::typed_in(&mut held, id)?;
        }
        if held.live.contains_key(id) {
            self.renewed(&mut held, id)?;
        }
        let (owner, run) = self.opened(&held, id)?;
        self.table(id).write(owner, run, &data).map_err(failed)?;
        if let Some(typed) = typed.as_mut().filter(|_| types) {
            typed.owner(run, Instant::now());
        }
        Ok(Answer::Done)
    }

    /// The project shells whose process has not ended, each with its project, save those an
    /// editor shows, which end with it, and every one whose end could not be confirmed since this
    /// host started.
    fn running_shells(&self) -> Vec<Counted> {
        let held = self.held.look();
        let open = held
            .shells
            .iter()
            .filter(|(_, shell)| shell.unsure || !shell.editor && self.shell_runs(shell));
        let gone = held.unsure.all();
        open.map(|(id, shell)| (id.as_str(), shell.project.as_str(), false))
            .chain(
                gone.filter(|(_, project)| !self.projects.removed(project))
                    .map(|(id, project)| (id, project, true)),
            )
            .map(|(id, project, unended)| Counted {
                terminal: id.to_owned(),
                project: project.to_owned(),
                unended,
            })
            .collect()
    }

    /// The table that holds the run behind a terminal. Input: the terminal's id.
    fn table(&self, id: &str) -> &Runs {
        match id.starts_with(SHELL_ID) {
            true => &self.shell_table,
            false => &self.runs,
        }
    }

    /// Reads a terminal from a position on. One the host took off since its run was looked up is
    /// unknown once all it printed is read, and never one that ended by itself: that is how its
    /// owner is told why. Inputs: the id, the run behind it and the position.
    pub(super) fn read_on(
        &self,
        id: &str,
        run: (Owner, RunId),
        from: u64,
    ) -> Result<Answer, Refusal> {
        let read = self.table(id).follow(run.0, run.1, from);
        let gone = self.opened(&self.held.look(), id) != Ok(run);
        if gone && read.as_ref().map_or(true, |read| read.data.is_empty()) {
            return Err(rejected("terminal_unknown"));
        }
        let read = read.map_err(failed)?;
        Ok(Answer::Output {
            data: read.data,
            next: read.next,
            ended: read.ended && !gone,
            dropped: read.dropped,
            exit_code: read.exit_code,
        })
    }

    /// The run behind a terminal id. A headless agent's run is no terminal: its input is its
    /// harness's protocol.
    fn opened(&self, held: &Held, id: &str) -> Result<(Owner, RunId), Refusal> {
        held.shells
            .get(id)
            .map(|shell| shell.run)
            .or_else(|| {
                held.live
                    .get(id)
                    .filter(|live| matches!(live.driver, Driver::Terminal))
                    .map(|live| (live.leaves.owner, live.run))
            })
            .ok_or_else(|| rejected("terminal_unknown"))
    }

    fn agent_terminal(&self, id: String, size: Size) -> Result<Answer, Refusal> {
        let project = Self::record(&self.held.look(), &id)?.project;
        let waiting = self.warmed(&project, Some(&id));
        let mut held = self.held_to_start()?;
        if waiting.given_up() {
            return Err(rejected("agents_not_running"));
        }
        self.reap(&mut held)?;
        let record = Self::record(&held, &id)?;
        if matches!(record.state, State::Accepted | State::Discarded) {
            return Err(rejected("agents_already_closed"));
        }
        if record.state == State::Running {
            return Err(rejected("agents_already_running"));
        }
        if !super::session::has_folder(&record) {
            return Err(rejected("agents_copy_missing"));
        }
        self.reopen(&mut held, &id, size)?;
        Ok(Answer::Opened(id))
    }

    /// Starts an agent's harness on a terminal again, in its worktree. Inputs: what is
    /// held, the id of an agent that is not running, and the size.
    pub(super) fn reopen(&self, held: &mut Turn<'_>, id: &str, size: Size) -> Result<(), Refusal> {
        let record = Self::record(held, id)?;
        held.apart(|| self.holds_agents(&record.project, &record.root))?;
        self.halt(held, id)?;
        let record = Self::record(held, id)?;
        let picked = held
            .apart(|| {
                self.accounts
                    .pick(&record.harness, &record.project, &record.task)
            })
            .map_err(failed)?;
        let mut record = Self::record(held, id)?;
        record.account = picked.id;
        record.terminal = true;
        record.started_ms = now_ms();
        if let Err(refusal) = self.launch(held, &mut record, &picked, Some(size)) {
            self.accounts.release(picked.id);
            return Err(refusal);
        }
        record.state = State::Running;
        self.keep_run(held, record)
            .inspect_err(|_| self.accounts.release(picked.id))?;
        held.starts.launched(id);
        Ok(())
    }

    fn new_terminal(
        &self,
        project: String,
        harness: String,
        size: Size,
    ) -> Result<Answer, Refusal> {
        let spec = known_harness(&harness).map_err(rejected)?;
        let _waiting = self.warmed(&project, None);
        let root = self.project_root(&project)?;
        let mut held = self.held_to_start()?;
        self.reap(&mut held)?;
        let task = SESSION_TASK.to_owned();
        let picked = held
            .apart(|| self.accounts.pick(spec.id, &project, &task))
            .map_err(failed)?;
        let started = self.started(
            &mut held,
            Asked {
                born: Born::now(),
                project,
                root,
                harness,
                task,
                role: Role::Agent,
                session: true,
            },
            &picked,
            Some(size),
        );
        match started {
            Ok(agent) => Ok(Answer::Opened(agent.id)),
            Err(refusal) => {
                self.accounts.release(picked.id);
                Err(refusal)
            }
        }
    }

    fn shell(&self, project: &str, size: Size) -> Result<Answer, Refusal> {
        let root = self.project_root(project)?;
        self.shell_at(project, &root, Wanted::default(), size)
            .map(Answer::Opened)
    }

    /// Opens a new shell in a project's folder for its editor to show. Inputs: the project,
    /// the level, the choices the owner confirmed for a command, if there is one, and the size.
    /// Output: the terminal's id.
    ///
    /// # Errors
    ///
    /// `terminal_level_above` for a level above the project's saved one,
    /// `terminal_command_changed` when the choices are no longer the confirmed ones, or the
    /// refusals of opening a shell.
    pub(crate) fn editor_shell(
        &self,
        project: &str,
        level: AgentAccess,
        confirmed: Option<&LaunchPaths>,
        size: Size,
    ) -> Result<String, Refusal> {
        let root = self.project_root(project)?;
        let wanted = Wanted {
            confirmed,
            editor: Some(level),
        };
        self.shell_at(project, &root, wanted, size)
            .inspect_err(|refusal| start_refused("editor_shell", refusal))
    }

    /// The folder and the saved choices a shell of a project opens with now.
    pub(crate) fn shell_place(&self, project: &str) -> Result<(PathBuf, LaunchPaths), Refusal> {
        let root = self.project_root(project)?;
        Ok((root, self.projects.launch_paths(project)?))
    }

    /// Opens a new shell in a project's folder and types bytes into it after its first
    /// output, or after two seconds. A shell that takes no bytes is closed.
    ///
    /// # Errors
    ///
    /// `terminal_command_changed` when the project's choices are no longer the confirmed
    /// ones, the refusals of opening a shell, or the run's refusal of the bytes.
    pub(crate) fn typed_shell(
        &self,
        project: &str,
        root: &Path,
        confirmed: &LaunchPaths,
        size: Size,
        keys: &[u8],
    ) -> Result<String, Refusal> {
        let wanted = Wanted {
            confirmed: Some(confirmed),
            editor: None,
        };
        let id = self
            .shell_at(project, root, wanted, size)
            .inspect_err(|refusal| start_refused("command", refusal))?;
        self.type_first(&id, keys)?;
        Ok(id)
    }

    /// Types bytes into a shell just opened after its first output, or after two seconds. A
    /// shell that takes no bytes is closed.
    ///
    /// # Errors
    ///
    /// The run's refusal of the bytes.
    pub(crate) fn type_first(&self, id: &str, keys: &[u8]) -> Result<(), Refusal> {
        let (owner, run) = self.opened(&self.held.look(), id)?;
        let deadline = Instant::now() + FIRST_OUTPUT;
        while self
            .table(id)
            .read(owner, run, 0)
            .is_ok_and(|read| read.data.is_empty() && !read.ended)
            && Instant::now() < deadline
        {
            thread::sleep(FIRST_LOOK);
        }
        self.type_or_close(id, (owner, run), keys)
    }

    /// Types bytes into a shell just opened and closes one that does not take them, which tells the
    /// owner nothing of its end.
    ///
    /// # Errors
    ///
    /// The run's refusal of the bytes, whether or not the shell could be closed.
    pub(super) fn type_or_close(
        &self,
        id: &str,
        (owner, run): (Owner, RunId),
        keys: &[u8],
    ) -> Result<(), Refusal> {
        self.table(id).write(owner, run, keys).map_err(|code| {
            let mut held = self.held();
            if held.shells.contains_key(id)
                && let Err(refusal) = self.end_shell(&mut held, id)
            {
                eprintln!("terminal_unclosed id={id} {refusal:?}");
            }
            failed(code)
        })
    }

    /// Makes room for one more shell. Those that ended and were not closed take no open one's
    /// place; past [`SHELLS_HELD_MAX`] the oldest of them is taken off. Input: the turn.
    ///
    /// # Errors
    ///
    /// `terminal_shells_full` while [`SHELLS_MAX`] of them run.
    fn room_for_shell(&self, held: &mut super::turn::Turn<'_>) -> Result<(), Refusal> {
        let ended: Vec<(u64, String)> = held
            .shells
            .iter()
            .filter(|(_, shell)| !self.shell_runs(shell))
            .map(|(id, shell)| (shell.run.0.0, id.clone()))
            .collect();
        if held.shells.len() - ended.len() >= SHELLS_MAX {
            return Err(rejected("terminal_shells_full"));
        }
        if held.shells.len() < SHELLS_HELD_MAX {
            return Ok(());
        }
        let (_, oldest) = ended.into_iter().min().expect("more than run have ended");
        if let Err(refusal) = self.end_shell(held, &oldest) {
            eprintln!("terminal_unclosed id={oldest} {refusal:?}");
        }
        Ok(())
    }

    fn shell_at(
        &self,
        project: &str,
        root: &Path,
        wanted: Wanted<'_>,
        size: Size,
    ) -> Result<String, Refusal> {
        let mut held = self.held_to_start()?;
        self.stays(project)?;
        let saved = self.projects.launch_paths(project)?;
        let paths = match wanted.editor {
            None => saved,
            Some(level) => saved
                .in_editor(level)
                .ok_or_else(|| rejected("terminal_level_above"))?,
        };
        if wanted
            .confirmed
            .is_some_and(|confirmed| *confirmed != paths)
        {
            return Err(rejected("terminal_command_changed"));
        }
        self.room_for_shell(&mut held)?;
        held.owners += 1;
        let owner = Owner(held.owners);
        let choice = paths.policy().network;
        let run = i64::try_from(owner.0).unwrap_or(i64::MAX);
        let access = paths.policy().access;
        let began = super::Began::shell(&paths, root);
        let reach = match access {
            AgentAccess::Full => reach::unbounded(),
            AgentAccess::Sandboxed | AgentAccess::OwnBranch => {
                reach::reach(choice, run, &[]).map_err(failed)?
            }
        };
        let place = Place {
            layout: &self.layout,
            project,
            root,
            paths: &paths,
        };
        let proxy = reach.proxy.as_ref().map(ModelProxy::port);
        let launch = held
            .apart(|| ShellLaunch::prepared(&place, reach.network, proxy))
            .map_err(failed)?;
        let id = format!("{SHELL_ID}{}", SEQ.fetch_add(1, super::Ordering::Relaxed));
        if began.confined() {
            held.unended
                .begun(&id, project)
                .map_err(|_| failed("agents_record_write_failed"))?;
        }
        let started = held.apart(|| {
            super::openings::hold_a_start();
            launch.start(&self.shell_table, owner, size)
        });
        let run = started.map_err(|code| {
            held.unended.ended(&id, code != CLEANUP_UNCONFIRMED);
            if code == CLEANUP_UNCONFIRMED {
                held.unsure.add(&id, project);
            }
            unstarted(code)
        })?;
        if self.projects.removed(project) {
            let end = Self::end_run(&self.shell_table, owner, run);
            held.unended.ended(&id, end == End::Whole);
            return Err(rejected("agents_project_unknown"));
        }
        let shell = Shell {
            project: project.to_owned(),
            began,
            run: (owner, run),
            editor: wanted.editor.is_some(),
            unsure: false,
            _proxy: reach.proxy,
        };
        held.shells.insert(id.clone(), shell);
        Ok(id)
    }
}
