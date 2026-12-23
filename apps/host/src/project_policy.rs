use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use kernel_sandbox::access::AccessHooks;
use kernel_sandbox::error::{SandboxError, invalid};
use kernel_sandbox::policy::AgentPolicy;
use kernel_sandbox::profile::ProjectSandbox;
use kernel_sandbox::{extra_paths, hidden_paths};
use sdk::Refusal;
use sdk::generated::{project_policy, storage};
use serde::{Deserialize, Serialize};

#[cfg(test)]
mod tests;

/// The namespace of the saved policies. A plugin id cannot hold `_`, so no plugin's
/// `storage.*` calls reach it.
const OWNER: &str = "host_policy";

/// The failure for a saved policy the host cannot read, which refuses every launch.
pub const RECORD_INVALID: &str = "project_policy_record_invalid";

/// The refusal for an agent policy that does not parse or breaks its bounds.
pub const POLICY_INVALID: &str = "agent_policy_invalid";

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

/// The extra folders a project's agents may read and the folders they are kept out of, as
/// saved. Every one is checked again when a sandbox is built.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LaunchPaths {
    pub reads: Vec<String>,
    pub hidden: Vec<String>,
}

impl LaunchPaths {
    /// Puts the folders into a sandbox. A read folder that no longer passes its checks is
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
        let (mut sandbox, _) = sandbox.allow_extra_reads(&reads)?;
        let hidden =
            hidden_paths::checked_all(&self.hidden, project_root).map_err(|code| invalid(code))?;
        hidden_paths::none_tracked(hooks, project_root, &hidden).map_err(|code| invalid(code))?;
        for folder in &hidden {
            sandbox = sandbox.hide(folder)?;
        }
        Ok(sandbox)
    }
}

/// The git that answers whether a hidden folder holds tracked files, run with no system,
/// user or repository setting that starts a program. Input: the project root. Output: the
/// command, none for a folder with no `.git`, or unanswerable.
pub(crate) fn tracked_git(root: &Path) -> Result<Option<Command>, ()> {
    match fs::symlink_metadata(root.join(".git")) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(()),
        Ok(_) => {}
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
        .env("HOME", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .args([
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.hooksPath=/dev/null",
        ])
        .current_dir(root)
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    Ok(Some(command))
}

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

/// The folders a launch of a project's agent takes into its sandbox. Inputs: the storage
/// and the project. Output: them, or the refusal, on which no agent starts.
pub fn launch_paths(storage: &dyn storage::Provide, project: &str) -> Result<LaunchPaths, Refusal> {
    let held = record(storage, project)?;
    Ok(LaunchPaths {
        reads: held.read_paths,
        hidden: held.hidden_paths,
    })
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
}

impl project_policy::Provide for PolicyCaps<'_> {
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
