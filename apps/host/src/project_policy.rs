use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use kernel_sandbox::access::AccessHooks;
use kernel_sandbox::error::{SandboxError, invalid};
#[cfg(unix)]
use kernel_sandbox::policy::AgentFilesRule;
use kernel_sandbox::policy::{AgentAccess, AgentNetwork, AgentPolicy};
use kernel_sandbox::profile::ProjectSandbox;
use kernel_sandbox::profile::consts::HIDDEN_UNHELD;
#[cfg(unix)]
use kernel_sandbox::profile::readable::check_hidden;
use kernel_sandbox::python_tool::PythonTool;
use kernel_sandbox::shared_folders::SharedScope;
use kernel_sandbox::toolchains::{ToolHomes, Toolchains};
use kernel_sandbox::{extra_paths, hidden_paths, paths};
use kernel_storage::StorageError;
use kernel_storage::fs_home::add;
use kernel_storage::fs_home::home::{MoveMode, ProjectPending};
use kernel_storage::fs_home::{home, landing, watch};
use rusqlite::Connection;
use sdk::Refusal;
use sdk::generated::{project_policy, storage};
use serde::{Deserialize, Serialize};

#[cfg(all(test, target_os = "macos"))]
mod cache_tests;
pub(crate) mod caches;
mod choices;
#[cfg(all(test, target_os = "macos"))]
mod copies_tests;
mod files;
mod history;
#[cfg(all(test, target_os = "macos"))]
mod led_tests;
mod listing;
#[cfg(all(test, target_os = "macos"))]
mod reach_tests;
#[cfg(any(target_os = "linux", all(test, unix)))]
mod read_folders;
mod readme;
mod shared;
#[cfg(all(test, target_os = "macos"))]
mod shared_tests;
#[cfg(test)]
mod tests;

pub use self::files::{NAME_REFUSED, PROJECT_FILES};
pub(crate) use self::shared::{Reader, led_to, refusal, tracked, untracked};

/// Whether nothing new can be made beside a folder hidden from a project's shell, nor in any
/// folder above it, as on Linux, whose sandbox opens those folders entry by entry.
const HIDDEN_SHUTS_ITS_FOLDER: bool = cfg!(target_os = "linux");

/// The namespace of the saved policies. A plugin id cannot hold `_`, so no plugin's
/// `storage.*` calls reach it.
const OWNER: &str = "host_policy";

/// The failure for a saved policy the host cannot read, which refuses every launch.
pub const RECORD_INVALID: &str = "project_policy_record_invalid";

/// The refusal for an agent policy that does not parse or breaks its bounds.
pub const POLICY_INVALID: &str = "agent_policy_invalid";

/// The refusal for a save that names another version than the saved one.
pub const STALE: &str = "stale_revision";

/// The refusal for a project id the projects plugin keeps no project under.
pub const PROJECT_UNKNOWN: &str = "project_unknown";

/// The refusal for a project whose folder is gone, is a link or is no folder.
pub const FOLDER_MISSING: &str = "project_folder_missing";

/// The namespace the projects plugin keeps its records in.
const PROJECTS: &str = "projects";

/// One project's saved policy.
#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    policy: Option<String>,
    read_paths: Vec<String>,
    hidden_paths: Vec<String>,
    version: u64,
}

/// What a launch takes from a project's saved policy: the access level, the network choice,
/// the toolchain choices, the extra folders agents may read and the folders they are kept
/// out of. Every one is checked again when a sandbox is built. Outside tests
/// [`launch_paths`] is the one way to make it, so no launch can name an empty list in place
/// of the saved one.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(test, derive(Default))]
pub struct LaunchPaths {
    editor: bool,
    policy: AgentPolicy,
    reads: Vec<String>,
    hidden: Vec<String>,
    asking: Option<PathBuf>,
    tool: Option<PythonTool>,
    agent: Option<caches::Agent>,
}

impl LaunchPaths {
    /// The choices of a terminal the project's editor shows, which reaches no more than the
    /// editor's own server at that level: no network at Sandboxed, and the project's choice
    /// about agents' files. Input: the terminal's level. Output: the paths, none for a level
    /// above the project's.
    #[cfg(unix)]
    pub(crate) fn in_editor(mut self, level: AgentAccess) -> Option<Self> {
        if level.wider_than(self.policy.access) {
            return None;
        }
        self.policy.access = level;
        if level == AgentAccess::Sandboxed {
            self.policy.network = AgentNetwork::None;
        }
        self.editor = true;
        Some(self)
    }

    /// What a project's shell may change in agents' folders: the project's choice for the
    /// editor's terminals, everything for the owner's other shells.
    #[cfg(unix)]
    pub(crate) fn agent_files(&self) -> AgentFilesRule {
        match self.editor {
            true => AgentFilesRule {
                choice: self.policy.ide_agent_files,
                older_agents: false,
            },
            false => AgentFilesRule::default(),
        }
    }

    /// The paths of the sandbox a server is checked in: a new project's policy with no
    /// folder of the owner's added.
    #[cfg(unix)]
    pub(crate) fn for_check() -> Self {
        Self {
            editor: false,
            policy: new_project_policy(),
            reads: Vec::new(),
            hidden: Vec::new(),
            asking: None,
            tool: None,
            agent: None,
        }
    }

    /// Opens the launch's sandbox for one socket: the run's own way to ask the owner. Input:
    /// the socket. Output: the paths with it.
    #[cfg(unix)]
    pub(crate) fn reaching(mut self, socket: PathBuf) -> Self {
        self.asking = Some(socket);
        self
    }

    /// Adds the folder of each program the launch starts, read as an extra read folder:
    /// checked the same way, with credential names under it kept closed. A folder reached
    /// by a link or through `..`, or that holds the project or sits in it, is not added.
    /// Inputs: the programs and the project's folders. Output: the paths with them.
    #[cfg(unix)]
    pub(crate) fn starting<'a>(
        mut self,
        programs: impl Iterator<Item = &'a Path>,
        project: [&Path; 2],
    ) -> Self {
        for folder in programs.filter_map(Path::parent) {
            let written = folder
                .components()
                .all(|part| part != std::path::Component::ParentDir)
                && !folder.ancestors().any(Path::is_symlink);
            let apart = project
                .iter()
                .all(|root| !folder.starts_with(root) && !root.starts_with(folder));
            let Some(text) = folder.to_str().filter(|_| written && apart) else {
                continue;
            };
            if !self.reads.iter().any(|held| held == text) {
                self.reads.push(text.to_owned());
            }
        }
        self
    }

    /// Lets the launch run one Python tool of the app's own. Input: the tool, if there is one.
    /// Output: the paths with it.
    #[cfg(unix)]
    pub(crate) fn running(mut self, tool: Option<PythonTool>) -> Self {
        self.tool = tool;
        self
    }

    /// The one socket the launch may connect to, none without it.
    pub(crate) fn asking(&self) -> Option<&Path> {
        self.asking.as_deref()
    }

    /// Whether the launch starts an agent, not a plugin's run or a check. Output: the answer.
    pub(crate) fn starts_agent(&self) -> bool {
        self.agent.is_some()
    }

    /// The access level, network and toolchain choices of the launch.
    pub(crate) fn policy(&self) -> &AgentPolicy {
        &self.policy
    }

    /// The folders the launch's agents are kept out of, as saved.
    #[cfg(unix)]
    pub(crate) fn hidden_folders(&self) -> &[String] {
        &self.hidden
    }

    /// The extra folders the launch's agents may read, as saved.
    #[cfg(unix)]
    pub(crate) fn read_folders(&self) -> &[String] {
        &self.reads
    }

    /// Test helper: paths that carry one policy and no folder. Input: the policy.
    #[cfg(all(test, unix))]
    pub(crate) fn under(policy: AgentPolicy) -> Self {
        Self {
            policy,
            ..Self::default()
        }
    }

    /// Everything a launch runs under, as bytes a digest covers: the whole policy and the read
    /// and hidden folders. Output: the bytes, the same for the same choices.
    #[cfg(unix)]
    pub(crate) fn sealed(&self) -> Vec<u8> {
        serde_json::to_vec(&(&self.policy, &self.reads, &self.hidden))
            .expect("saved choices are plain JSON")
    }

    /// Test helper: paths that carry one policy, one read folder and one hidden folder, each
    /// left out when empty. Inputs: the policy and the folders.
    #[cfg(all(test, unix))]
    pub(crate) fn under_folders(policy: AgentPolicy, read: &str, hidden: &str) -> Self {
        let listed = |folder: &str| match folder {
            "" => Vec::new(),
            folder => vec![folder.to_owned()],
        };
        Self {
            editor: false,
            policy,
            reads: listed(read),
            hidden: listed(hidden),
            asking: None,
            tool: None,
            agent: None,
        }
    }

    /// Test helper: a policy that also keeps the agents out of one folder. Inputs: the
    /// policy and the folder.
    #[cfg(all(test, unix))]
    pub(crate) fn under_hiding(policy: AgentPolicy, folder: &str) -> Self {
        Self {
            policy,
            ..Self::hiding(folder)
        }
    }

    /// Test helper: paths that keep the agents out of one folder. Input: the folder.
    #[cfg(all(test, unix))]
    pub(crate) fn hiding(folder: &str) -> Self {
        Self {
            editor: false,
            policy: AgentPolicy::default(),
            reads: Vec::new(),
            hidden: vec![folder.to_owned()],
            asking: None,
            tool: None,
            agent: None,
        }
    }

    /// Puts the toolchains the project may use and the folders into a sandbox, then the shared
    /// folders choice. A read folder that no longer passes its checks is left out. A hidden folder that is gone, sits outside the project, holds tracked
    /// files or cannot be hidden refuses the launch. Hidden folders are added last, so no
    /// read folder reopens one. Inputs: the hooks, the sandbox, the project root, the
    /// host's state root and who it is for. Output: the sandbox, or the refusal.
    pub(crate) fn applied(
        &self,
        hooks: &AccessHooks,
        sandbox: ProjectSandbox,
        project_root: &Path,
        data_root: &Path,
        reader: Reader,
    ) -> Result<ProjectSandbox, SandboxError> {
        let reads: Vec<PathBuf> = self
            .reads
            .iter()
            .filter_map(|text| extra_paths::checked(hooks, text, data_root).ok())
            .collect();
        let homes = ToolHomes::owner()?;
        let tools = Toolchains::grant(&homes, &self.policy.allowed(project_root));
        let (sandbox, _) = sandbox.allow_tools(&tools)?.allow_extra_reads(&reads)?;
        let sandbox = match &self.tool {
            None => sandbox,
            Some(tool) => {
                let (sandbox, granted) = sandbox.allow_python_tool(tool)?;
                if !granted {
                    eprintln!("project_tool_not_granted");
                }
                sandbox
            }
        };
        let mut sandbox = self.shared(hooks, sandbox, project_root, reader)?;
        let hidden = hidden_paths::checked_all(&self.hidden, project_root).map_err(invalid)?;
        hidden_paths::none_tracked(hooks, project_root, &hidden).map_err(invalid)?;
        for folder in &hidden {
            sandbox = sandbox.hide(folder)?;
        }
        Ok(sandbox)
    }
}

/// The git that answers whether a hidden folder holds tracked files, run with no system or
/// user settings, the repository named outright and no setting that starts a program.
/// Input: the project root. Output: the command, none for a folder with no `.git`, or
/// unanswerable for a `.git` that is not a folder and on Windows.
pub(crate) fn tracked_git(root: &Path) -> Result<Option<Command>, ()> {
    let git_dir = root.join(".git");
    match fs::symlink_metadata(&git_dir) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Ok(found) if found.is_dir() => {}
        _ => return Err(()),
    }
    let program = if cfg!(target_os = "macos") {
        "/Library/Developer/CommandLineTools/usr/bin/git"
    } else if cfg!(unix) {
        "/usr/bin/git"
    } else {
        return Err(());
    };
    let mut command = Command::new(program);
    command
        .env_clear()
        .env("LC_ALL", "C")
        .env("PATH", "/usr/bin:/bin")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_ATTR_NOSYSTEM", "1")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_COMMON_DIR", &git_dir)
        .arg("--no-optional-locks");
    for setting in SAFE_GIT_SETTINGS {
        command.args(["-c", setting]);
    }
    command
        .arg("--git-dir")
        .arg(&git_dir)
        .arg("--work-tree")
        .arg(root)
        .current_dir(root)
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    Ok(Some(command))
}

/// The settings that keep a repository's own configuration from starting a program.
const SAFE_GIT_SETTINGS: [&str; 11] = [
    "core.hooksPath=/dev/null",
    "core.fsmonitor=false",
    "core.pager=cat",
    "submodule.recurse=false",
    "protocol.allow=never",
    "gpg.program=/dev/null",
    "gpg.x509.program=/dev/null",
    "gpg.ssh.program=/dev/null",
    "log.showSignature=false",
    "core.untrackedCache=false",
    "core.excludesFile=/dev/null",
];

/// A rejection with a code. Input: the code. Output: the refusal.
fn rejected(code: &str) -> Refusal {
    Refusal::Rejected {
        code: code.to_owned(),
    }
}

/// A failure with a code. Input: the code. Output: the refusal.
fn failed(code: &str) -> Refusal {
    Refusal::Failed {
        code: code.to_owned(),
    }
}

/// Reads one project's record. Inputs: the storage and the project. Output: the record,
/// empty at version 0 when never saved, or the refusal.
fn record(storage: &dyn storage::Provide, project: &str) -> Result<Record, Refusal> {
    crazyagent_plugin_context::project_id(project)?;
    match storage.get(OWNER, project.to_owned())? {
        None => Ok(Record::default()),
        Some(bytes) => serde_json::from_slice(&bytes).map_err(|_| failed(RECORD_INVALID)),
    }
}

/// The policy saved for a project as it is added, as 2.4.4 makes a new project: Own branch
/// where this system can run it, else Sandboxed, with the open network and the toolchains
/// the project uses. Output: the policy.
pub(crate) fn new_project_policy() -> AgentPolicy {
    let preferred = AgentAccess::NEW_PROJECT;
    let fallback = |_| AgentAccess::Sandboxed;
    AgentPolicy {
        network: AgentNetwork::Open,
        access: preferred.unavailable().map_or(preferred, fallback),
        ..Default::default()
    }
}

/// Whether a project's editor can run on this system.
fn editor_runs() -> bool {
    #[cfg(unix)]
    return kernel_sandbox::editor::qualified();
    #[cfg(not(unix))]
    false
}

/// The policy a record holds, checked again. Input: its JSON, none when nothing was saved,
/// which is the most limited level with every folder shared read-only. A saved shared folders
/// choice that names no scope shares none.
/// Output: the policy, or the refusal of one that does not read or that this system cannot
/// run.
fn launch_policy(saved: Option<&str>) -> Result<AgentPolicy, Refusal> {
    let policy = match saved {
        None => AgentPolicy::default(),
        Some(text) => {
            let mut policy = caches::stored(text).map_err(|_| failed(POLICY_INVALID))?;
            if unscoped(text) {
                policy.shared_folders.scope = SharedScope::None;
            }
            policy
        }
    };
    policy.validate().map_err(failed)?;
    if let Some((_, code)) = policy.access.refusal() {
        return Err(failed(code));
    }
    Ok(policy)
}

/// Whether a saved policy holds a shared folders choice with no scope. Input: its JSON.
/// Output: the answer.
fn unscoped(text: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(text).is_ok_and(|saved| {
        saved
            .get("shared_folders")
            .is_some_and(|shared| shared.get("scope").is_none())
    })
}

/// What a launch in a project takes into its sandbox. Inputs: the storage and the project.
/// Output: it, or the refusal, on which nothing starts.
pub fn launch_paths(storage: &dyn storage::Provide, project: &str) -> Result<LaunchPaths, Refusal> {
    let held = record(storage, project)?;
    Ok(LaunchPaths {
        editor: false,
        policy: launch_policy(held.policy.as_deref())?,
        reads: held.read_paths,
        hidden: held.hidden_paths,
        asking: None,
        tool: None,
        agent: None,
    })
}

/// Removes a removed project's saved policy, read folders and hidden folders, so a project
/// added again under the same id starts from none. The project's folder stays on disk.
/// Inputs: the storage and the `projects.remove` input envelope. Output: the project's id, or
/// the refusal, on which the removal is not committed.
pub(crate) fn forget(storage: &dyn storage::Provide, input: &[u8]) -> Result<String, Refusal> {
    #[derive(Deserialize)]
    struct Removed {
        project: String,
    }
    let removed: Removed =
        serde_json::from_slice(input).map_err(|_| failed("project_policy_forget_input"))?;
    storage.remove(OWNER, removed.project.clone())?;
    Ok(removed.project)
}

/// Points the shared and hidden folders a project's policy names inside its old folder at
/// the same places inside its new one, so agents stay out of what was hidden. A second run
/// changes nothing. Inputs: the storage, the project and both folders.
///
/// # Errors
///
/// The storage's refusal, or `RECORD_INVALID` for a record that does not read.
#[cfg(unix)]
pub(crate) fn repoint(
    storage: &dyn storage::Provide,
    project: &str,
    from: &Path,
    to: &Path,
) -> Result<(), Refusal> {
    let Some(bytes) = storage.get(OWNER, project.to_owned())? else {
        return Ok(());
    };
    let mut held: Record = serde_json::from_slice(&bytes).map_err(|_| failed(RECORD_INVALID))?;
    let mut changed = false;
    for text in held.read_paths.iter_mut().chain(&mut held.hidden_paths) {
        let moved = Path::new(text.as_str())
            .strip_prefix(from)
            .ok()
            .and_then(|below| to.join(below).to_str().map(str::to_owned));
        if let Some(moved) = moved {
            *text = moved;
            changed = true;
        }
    }
    if !changed {
        return Ok(());
    }
    held.version = held
        .version
        .checked_add(1)
        .ok_or_else(|| failed(RECORD_INVALID))?;
    let bytes = serde_json::to_vec(&held).map_err(|_| failed(RECORD_INVALID))?;
    storage.put(OWNER, project.to_owned(), bytes)
}

/// Saves a new project's policy for a project that has no record. Inputs: the storage and
/// the output of the call that added it. Output: the project's id, or the refusal.
pub(crate) fn start(storage: &dyn storage::Provide, output: &[u8]) -> Result<String, Refusal> {
    #[derive(Deserialize)]
    struct Added {
        id: String,
    }
    let added: Added =
        serde_json::from_slice(output).map_err(|_| failed("project_policy_start_output"))?;
    if storage.get(OWNER, added.id.clone())?.is_some() {
        return Ok(added.id);
    }
    let policy =
        serde_json::to_string(&new_project_policy()).map_err(|_| failed(POLICY_INVALID))?;
    let held = Record {
        policy: Some(policy),
        version: 1,
        ..Record::default()
    };
    let bytes = serde_json::to_vec(&held).map_err(|_| failed(RECORD_INVALID))?;
    storage.put(OWNER, added.id.clone(), bytes)?;
    Ok(added.id)
}

/// Checks an agent policy a client sent. Input: its JSON. Output: the JSON the host keeps,
/// or the refusal.
fn checked_policy(text: &str) -> Result<String, Refusal> {
    let policy: AgentPolicy = serde_json::from_str(text).map_err(|_| rejected(POLICY_INVALID))?;
    policy.validate().map_err(rejected)?;
    let kept = serde_json::to_string(&policy).map_err(|_| rejected(POLICY_INVALID))?;
    match kept.len() <= sdk::TEXT_BYTES_MAX {
        true => Ok(kept),
        false => Err(rejected(POLICY_INVALID)),
    }
}

/// The name of a project's folder in the projects home, from the record the projects plugin
/// keeps. Inputs: the storage and the project. Output: the name, `PROJECT_UNKNOWN` for an id
/// with no record, or the refusal.
pub(crate) fn project_name(
    storage: &dyn storage::Provide,
    project: &str,
) -> Result<String, Refusal> {
    let key =
        crazyagent_plugin_projects::head_key(project).ok_or_else(|| rejected(PROJECT_UNKNOWN))?;
    let bytes = storage
        .get(PROJECTS, key)?
        .ok_or_else(|| rejected(PROJECT_UNKNOWN))?;
    crazyagent_plugin_projects::folder_name(project, &bytes)
}

/// A project's folder, found by the host from its own records so no client names it. Inputs:
/// the storage, the host's state and the project. Output: the canonical folder directly in
/// the saved projects home, `PROJECT_UNKNOWN`, `fs_home_unset`, `FOLDER_MISSING` for a
/// folder that is gone, a link or a file, or the refusal.
pub(crate) fn project_folder(
    storage: &dyn storage::Provide,
    state: &Connection,
    project: &str,
) -> Result<PathBuf, Refusal> {
    let name = project_name(storage, project)?;
    if home::project_pending_of(state, project)
        .map_err(|_| failed("fs_home_unreadable"))?
        .is_some()
    {
        return Err(rejected("projects_moving"));
    }
    if !watch::plain_name(&name) {
        return Err(failed(RECORD_INVALID));
    }
    if let Some(folder) = add::place(state, &name).map_err(|_| rejected(FOLDER_MISSING))? {
        return Ok(folder);
    }
    let folder = home::home(state)
        .map_err(|_| failed("fs_home_unreadable"))?
        .ok_or_else(|| rejected("fs_home_unset"))?
        .join(name);
    match fs::symlink_metadata(&folder) {
        Ok(found) if found.is_dir() => {
            paths::canonical(&folder).map_err(|_| rejected(FOLDER_MISSING))
        }
        _ => Err(rejected(FOLDER_MISSING)),
    }
}

/// How long a project's page says that its move is done.
const MOVED_MS: u64 = 60 * 60 * 1000;

/// How a move ended that is done, but for a git link of an agent's copy that names the old
/// folder and could not be changed.
pub(crate) const UNLINKED: &str = "projects_move_unlinked";

/// Why a move that cannot be seen to have ended cannot be settled yet. Input: the move.
/// Output: `projects_copy_disk_away` for a copy, `projects_move_disk_away` when the folder
/// around either place of a rename is gone too, else `projects_move_lost`.
pub(crate) fn unseen_code(pending: &ProjectPending) -> &'static str {
    if pending.mode == MoveMode::Copy {
        return "projects_copy_disk_away";
    }
    let there = |path: &Path| path.parent().is_some_and(Path::is_dir);
    if there(&pending.origin) && there(&pending.target) {
        "projects_move_lost"
    } else {
        "projects_move_disk_away"
    }
}

/// How a move of a project into the projects folder stands, for its page. Inputs: the host's
/// state, the project whose copy is running and the project. Output: `projects_move_copying`
/// while its copy runs, `projects_move_interrupted` for a copy on record that is not running,
/// `projects_copy_disk_away` for a copy whose projects folder is not there,
/// `projects_move_disk_away` or `projects_move_lost` for a folder that cannot be seen,
/// `projects_move_unfinished` for a folder that landed with steps left,
/// `projects_move_finished` for an hour after a move that went on by itself, [`UNLINKED`] as
/// long after any move it says so of, the code of why the last one that went on by itself did
/// not happen, or none.
fn move_state(
    state: &Connection,
    copying: Option<&str>,
    project: &str,
) -> Result<Option<String>, StorageError> {
    if let Some(pending) = home::project_pending_of(state, project)? {
        let code = match (landing::landed(state, &pending)?, pending.mode) {
            (true, _) => "projects_move_unfinished",
            (false, MoveMode::Copy) if copying == Some(project) => "projects_move_copying",
            (false, _) if landing::unseen(state, &pending)? => unseen_code(&pending),
            (false, MoveMode::Copy) => "projects_move_interrupted",
            (false, MoveMode::Move) => return Ok(None),
        };
        return Ok(Some(code.to_owned()));
    }
    let Some(end) = landing::end(state, project)? else {
        return Ok(None);
    };
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| u64::try_from(since.as_millis()).unwrap_or(0));
    let lately = now_ms.abs_diff(end.at_ms) <= MOVED_MS;
    let done = end.code.as_deref().is_none_or(|code| code == UNLINKED);
    let code = end.code.unwrap_or_else(|| "projects_move_finished".into());
    Ok((lately || !done).then_some(code))
}

/// Checks the folders to keep a project's agents out of: each an existing folder inside the
/// project once every link is followed, holding no tracked file. Inputs: the typed paths and
/// the project folder. Output: the canonical paths, or the refusal.
fn checked_hidden(texts: &[String], project: &Path) -> Result<Vec<String>, Refusal> {
    if HIDDEN_UNHELD && !texts.is_empty() {
        return Err(rejected("hidden_paths_need_macos"));
    }
    let checked = hidden_paths::checked_all(texts, project).map_err(rejected)?;
    hidden_paths::none_tracked(&crate::layout::HOST_ACCESS, project, &checked).map_err(rejected)?;
    checked
        .into_iter()
        .map(|path| path.into_os_string().into_string())
        .collect::<Result<_, _>>()
        .map_err(|_| rejected("hidden_path_not_plain"))
}

/// What the owner reads in the confirmation before a project's agents get Full access.
const FULL_ACCESS_WARNING: &str = "Agents run with your user's permissions: they can read your keys and change any file. Processes an agent starts outside its terminal can keep running after it stops. They can also act as you in CrazyAgent, such as asking or answering questions in another agent's name.";

/// Whether a policy's JSON asks for Full access. Input: the JSON, none when nothing is
/// saved. Output: false for a text that does not read.
fn full(policy: Option<&str>) -> bool {
    policy
        .and_then(|text| serde_json::from_str::<AgentPolicy>(text).ok())
        .is_some_and(|policy| policy.access == AgentAccess::Full)
}

/// The `project_policy.*` provider of one request.
pub struct PolicyCaps<'r> {
    pub storage: &'r dyn storage::Provide,
    /// The host's state, which holds the projects home.
    pub state: &'r Connection,
    /// The host's state root, which no read folder may hold or sit in.
    pub state_root: &'r Path,
    /// The project whose folder is being copied now.
    pub copying: Option<String>,
}

impl PolicyCaps<'_> {
    /// Writes a project's record, each part checked. Inputs: as `project_policy.save`.
    /// Output: the new version, or the refusal.
    fn written(
        &self,
        project: String,
        policy: Option<String>,
        read_paths: Vec<String>,
        hidden_paths: Vec<String>,
        version: u64,
    ) -> Result<u64, Refusal> {
        project_name(self.storage, &project)?;
        if record(self.storage, &project)?.version != version {
            return Err(rejected(STALE));
        }
        let policy = policy.as_deref().map(checked_policy).transpose()?;
        let read_paths =
            extra_paths::checked_all(&crate::layout::HOST_ACCESS, &read_paths, self.state_root)
                .map_err(rejected)?
                .into_iter()
                .map(|path| path.into_os_string().into_string())
                .collect::<Result<Vec<_>, _>>()
                .map_err(|_| rejected("read_path_refused"))?;
        let next = version
            .checked_add(1)
            .ok_or_else(|| failed(RECORD_INVALID))?;
        let hidden_paths = match hidden_paths.is_empty() {
            true => Vec::new(),
            false => {
                let folder = project_folder(self.storage, self.state, &project)?;
                let hidden = checked_hidden(&hidden_paths, &folder)?;
                #[cfg(unix)]
                check_hidden(
                    &crate::layout::HOST_HOOKS,
                    &folder,
                    &hidden.iter().map(Path::new).collect::<Vec<_>>(),
                    self.state_root,
                )
                .map_err(|error| {
                    rejected(refusal(&error).unwrap_or("hidden_path_profile_unchecked"))
                })?;
                hidden
            }
        };
        let held = Record {
            policy,
            read_paths,
            hidden_paths,
            version: next,
        };
        let bytes = serde_json::to_vec(&held).map_err(|_| failed(RECORD_INVALID))?;
        self.storage.put(OWNER, project, bytes)?;
        Ok(next)
    }
}

impl project_policy::Provide for PolicyCaps<'_> {
    fn choices(
        &self,
        _: &'static str,
        project: String,
    ) -> Result<project_policy::PolicyChoices, Refusal> {
        let saved = record(self.storage, &project)?.policy;
        let root = project_folder(self.storage, self.state, &project)?;
        let homes = ToolHomes::owner().map_err(|_| failed("tool_homes_unknown"))?;
        choices::choices(saved.as_deref(), &root, &homes)
    }

    fn folder_history(
        &self,
        _: &'static str,
        project: String,
        folder: String,
    ) -> Result<Option<bool>, Refusal> {
        let root = project_folder(self.storage, self.state, &project)?;
        history::tracked(&root, &folder)
    }

    fn instruction_file(
        &self,
        _: &'static str,
        project: String,
        name: String,
    ) -> Result<project_policy::InstructionFile, Refusal> {
        files::read(&project_folder(self.storage, self.state, &project)?, &name)
    }

    fn files(
        &self,
        _: &'static str,
        project: String,
        query: String,
    ) -> Result<project_policy::FileList, Refusal> {
        let hidden = record(self.storage, &project)?.hidden_paths;
        let folder = project_folder(self.storage, self.state, &project)?;
        listing::list(&folder, &hidden, &query)
    }

    fn readme(
        &self,
        _: &'static str,
        project: String,
    ) -> Result<Option<project_policy::Readme>, Refusal> {
        Ok(readme::read(&project_folder(
            self.storage,
            self.state,
            &project,
        )?))
    }

    fn read_folders(
        &self,
        _: &'static str,
        project: String,
    ) -> Result<Vec<project_policy::ReadFolder>, Refusal> {
        let held = record(self.storage, &project)?;
        let root = project_folder(self.storage, self.state, &project)?;
        if held.read_paths.is_empty() || full(held.policy.as_deref()) {
            return Ok(Vec::new());
        }
        #[cfg(target_os = "linux")]
        return Ok(read_folders::told(
            &held.read_paths,
            &root,
            self.state_root,
            kernel_sandbox::linux::launch::host::grants_by_file(),
        ));
        #[cfg(not(target_os = "linux"))]
        {
            let _ = root;
            Ok(Vec::new())
        }
    }

    fn placed_outside(&self, _: &'static str, project: String) -> Result<bool, Refusal> {
        let folder = project_folder(self.storage, self.state, &project)?;
        let home = home::home(self.state)
            .map_err(|_| failed("fs_home_unreadable"))?
            .ok_or_else(|| rejected("fs_home_unset"))?;
        let home = paths::canonical(&home).map_err(|_| rejected("fs_home_unset"))?;
        Ok(!folder.starts_with(home))
    }

    fn move_state(&self, _: &'static str, project: String) -> Result<Option<String>, Refusal> {
        project_name(self.storage, &project)?;
        move_state(self.state, self.copying.as_deref(), &project)
            .map_err(|_| failed("fs_home_unreadable"))
    }

    fn shell(
        &self,
        _: &'static str,
        project: String,
    ) -> Result<project_policy::ProjectShell, Refusal> {
        project_folder(self.storage, self.state, &project)?;
        let held = record(self.storage, &project)?;
        let hides = !held.hidden_paths.is_empty();
        let full = launch_policy(held.policy.as_deref())
            .is_ok_and(|policy| policy.access == AgentAccess::Full);
        Ok(project_policy::ProjectShell {
            unserved: crate::layout::shell_unserved().map(str::to_owned),
            hidden_shuts_folder: hides && HIDDEN_SHUTS_ITS_FOLDER,
            git_reads_only: !full,
            editor_runs: editor_runs(),
        })
    }

    fn get(
        &self,
        _: &'static str,
        project: String,
    ) -> Result<project_policy::StoredPolicy, Refusal> {
        project_name(self.storage, &project)?;
        let held = record(self.storage, &project)?;
        Ok(project_policy::StoredPolicy {
            policy: held.policy,
            read_paths: held.read_paths,
            hidden_paths: held.hidden_paths,
            version: held.version,
            hidden_unheld: HIDDEN_UNHELD,
        })
    }

    fn save(
        &self,
        _: &'static str,
        project: String,
        policy: Option<String>,
        read_paths: Vec<String>,
        hidden_paths: Vec<String>,
        version: u64,
    ) -> Result<u64, Refusal> {
        let saved = record(self.storage, &project)?.policy;
        if full(policy.as_deref()) && !full(saved.as_deref()) {
            return Err(rejected("project_policy_full_needs_warning"));
        }
        self.written(project, policy, read_paths, hidden_paths, version)
    }

    fn save_full_access(
        &self,
        _: &'static str,
        access_warning: String,
        project: String,
        policy: String,
        read_paths: Vec<String>,
        hidden_paths: Vec<String>,
        version: u64,
    ) -> Result<u64, Refusal> {
        if access_warning != FULL_ACCESS_WARNING {
            return Err(rejected("project_policy_warning_missing"));
        }
        if !full(Some(&policy)) {
            return Err(rejected("project_policy_not_full"));
        }
        if let Some((_, code)) = AgentAccess::Full.refusal() {
            return Err(rejected(code));
        }
        self.written(project, Some(policy), read_paths, hidden_paths, version)
    }
}
