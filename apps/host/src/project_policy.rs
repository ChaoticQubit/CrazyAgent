use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use kernel_sandbox::access::AccessHooks;
use kernel_sandbox::error::{SandboxError, invalid};
use kernel_sandbox::policy::{AgentAccess, AgentNetwork, AgentPolicy};
use kernel_sandbox::profile::ProjectSandbox;
use kernel_sandbox::toolchains::{ToolHomes, Toolchains};
use kernel_sandbox::{extra_paths, hidden_paths};
use sdk::Refusal;
use sdk::generated::{project_policy, storage};
use serde::{Deserialize, Serialize};

mod choices;
#[cfg(test)]
mod tests;

/// The namespace of the saved policies. A plugin id cannot hold `_`, so no plugin's
/// `storage.*` calls reach it.
const OWNER: &str = "host_policy";

/// The failure for a saved policy the host cannot read, which refuses every launch.
pub const RECORD_INVALID: &str = "project_policy_record_invalid";

/// The refusal for an agent policy that does not parse or breaks its bounds.
pub const POLICY_INVALID: &str = "agent_policy_invalid";

/// The refusal for a launch at Full access, which this host cannot run yet: it has nothing
/// to stop the processes such a run leaves behind.
pub const FULL_UNSERVED: &str = "agents_full_access_unserved";

/// The refusal for a save that names another version than the saved one.
pub const STALE: &str = "stale_revision";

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
    policy: AgentPolicy,
    reads: Vec<String>,
    hidden: Vec<String>,
}

impl LaunchPaths {
    /// The access level, network and toolchain choices of the launch.
    pub(crate) fn policy(&self) -> &AgentPolicy {
        &self.policy
    }

    /// Test helper: paths that carry one policy and no folder. Input: the policy.
    #[cfg(test)]
    pub(crate) fn under(policy: AgentPolicy) -> Self {
        Self {
            policy,
            ..Self::default()
        }
    }

    /// Test helper: paths that keep the agents out of one folder. Input: the folder.
    #[cfg(test)]
    pub(crate) fn hiding(folder: &str) -> Self {
        Self {
            policy: AgentPolicy::default(),
            reads: Vec::new(),
            hidden: vec![folder.to_owned()],
        }
    }

    /// Puts the toolchains the project may use and the folders into a sandbox. A read folder that no longer passes its checks is
    /// left out. A hidden folder that is gone, sits outside the project, holds tracked
    /// files or cannot be hidden refuses the launch. Hidden folders are added last, so no
    /// read folder reopens one. Inputs: the hooks, the sandbox, the project root and the
    /// host's state root. Output: the sandbox, or the refusal.
    pub(crate) fn applied(
        &self,
        hooks: &AccessHooks,
        sandbox: ProjectSandbox,
        project_root: &Path,
        data_root: &Path,
    ) -> Result<ProjectSandbox, SandboxError> {
        let reads: Vec<PathBuf> = self
            .reads
            .iter()
            .filter_map(|text| extra_paths::checked(hooks, text, data_root).ok())
            .collect();
        let homes = ToolHomes::owner()?;
        let tools = Toolchains::grant(&homes, &self.policy.allowed(project_root));
        let (mut sandbox, _) = sandbox.allow_tools(&tools)?.allow_extra_reads(&reads)?;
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

/// The policy of a project nothing was saved for, as 2.4.4 makes a new project: Own branch
/// where this system can run it, else Sandboxed, with the open network and the toolchains
/// the project uses. Output: the policy.
pub(crate) fn new_project_policy() -> AgentPolicy {
    let access = match AgentAccess::NEW_PROJECT.unavailable() {
        None => AgentAccess::NEW_PROJECT,
        Some(_) => AgentAccess::Sandboxed,
    };
    AgentPolicy {
        access,
        network: AgentNetwork::Open,
        ..AgentPolicy::default()
    }
}

/// The policy a record holds, checked again. Input: its JSON, none when never saved.
/// Output: the policy, or the refusal of one that does not read or that this system cannot
/// run.
fn launch_policy(saved: Option<&str>) -> Result<AgentPolicy, Refusal> {
    let policy = match saved {
        None => new_project_policy(),
        Some(text) => {
            serde_json::from_str::<AgentPolicy>(text).map_err(|_| failed(POLICY_INVALID))?
        }
    };
    policy.validate().map_err(failed)?;
    if let Some((_, code)) = policy.access.refusal() {
        return Err(failed(code));
    }
    if policy.access == AgentAccess::Full {
        return Err(failed(FULL_UNSERVED));
    }
    Ok(policy)
}

/// What a launch in a project takes into its sandbox. Inputs: the storage and the project.
/// Output: it, or the refusal, on which nothing starts.
pub fn launch_paths(storage: &dyn storage::Provide, project: &str) -> Result<LaunchPaths, Refusal> {
    let held = record(storage, project)?;
    Ok(LaunchPaths {
        policy: launch_policy(held.policy.as_deref())?,
        reads: held.read_paths,
        hidden: held.hidden_paths,
    })
}

/// Removes a removed project's saved policy, read folders and hidden folders, so a project
/// added again under the same id starts from none. The project's folder stays on disk.
/// Inputs: the storage and the `projects.remove` input envelope. Output: nothing, or the
/// refusal, on which the removal is not committed.
pub(crate) fn forget(storage: &dyn storage::Provide, input: &[u8]) -> Result<(), Refusal> {
    #[derive(Deserialize)]
    struct Removed {
        project: String,
    }
    let removed: Removed =
        serde_json::from_slice(input).map_err(|_| failed("project_policy_forget_input"))?;
    storage.remove(OWNER, removed.project).map(drop)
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

/// Checks the folders to keep agents out of as far as a save can: absolute, plain, existing
/// folders. Whether each sits inside the project is checked against the launch's project.
/// Input: the typed paths. Output: the canonical paths, or the refusal.
fn checked_hidden(texts: &[String]) -> Result<Vec<String>, Refusal> {
    if texts.len() > hidden_paths::HIDDEN_PATHS_MAX {
        return Err(rejected("hidden_paths_too_many"));
    }
    let mut kept: Vec<String> = Vec::with_capacity(texts.len());
    for text in texts {
        let top = Path::new(text).ancestors().last().unwrap_or(Path::new(""));
        let real = hidden_paths::checked(text, top).map_err(rejected)?;
        let real = real
            .into_os_string()
            .into_string()
            .map_err(|_| rejected("hidden_path_not_plain"))?;
        if !kept.contains(&real) {
            kept.push(real);
        }
    }
    Ok(kept)
}

/// The `project_policy.*` provider of one request.
pub struct PolicyCaps<'r> {
    pub storage: &'r dyn storage::Provide,
    /// The host's state root, which no read folder may hold or sit in.
    pub state_root: &'r Path,
    /// The folder the owner's projects sit in, when one is chosen.
    pub home: Option<PathBuf>,
}

impl project_policy::Provide for PolicyCaps<'_> {
    fn choices(
        &self,
        _: &'static str,
        project: String,
    ) -> Result<project_policy::PolicyChoices, Refusal> {
        let saved = record(self.storage, &project)?.policy;
        let name = self
            .storage
            .get("projects", crazyagent_plugin_projects::head_key(&project))?
            .and_then(|bytes| crazyagent_plugin_projects::head_name(&project, &bytes).ok())
            .ok_or_else(|| rejected("project_unknown"))?;
        let root = self
            .home
            .as_ref()
            .ok_or_else(|| rejected("project_unknown"))?
            .join(name);
        let homes = ToolHomes::owner().map_err(|_| failed("tool_homes_unknown"))?;
        choices::choices(saved.as_deref(), &root, &homes)
    }

    fn get(
        &self,
        _: &'static str,
        project: String,
    ) -> Result<project_policy::StoredPolicy, Refusal> {
        let held = record(self.storage, &project)?;
        Ok(project_policy::StoredPolicy {
            policy: held.policy,
            read_paths: held.read_paths,
            hidden_paths: held.hidden_paths,
            version: held.version,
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
        let held = Record {
            policy,
            read_paths,
            hidden_paths: checked_hidden(&hidden_paths)?,
            version: next,
        };
        let bytes = serde_json::to_vec(&held).map_err(|_| failed(RECORD_INVALID))?;
        self.storage.put(OWNER, project, bytes)?;
        Ok(next)
    }
}
