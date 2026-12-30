use std::path::Path;

use kernel_sandbox::policy::{AgentPolicy, HomeCaches, ToolCacheScope};
use kernel_sandbox::profile::ProjectSandbox;
use serde::Deserialize;

use super::LaunchPaths;
use crate::layout::Checkout;

/// Reads a saved policy, taking a cache choice this app does not know as the stricter
/// one. Input: the saved JSON. Output: the policy, or why it does not read.
pub(super) fn stored(text: &str) -> serde_json::Result<AgentPolicy> {
    let mut saved: serde_json::Value = serde_json::from_str(text)?;
    if let Some(fields) = saved.as_object_mut() {
        let odd = fields
            .get("tool_cache")
            .is_some_and(|value| ToolCacheScope::deserialize(value).is_err());
        if odd {
            fields.insert("tool_cache".into(), ToolCacheScope::PerAgent.id().into());
        }
        let odd = fields
            .get("home_caches")
            .is_some_and(|value| HomeCaches::deserialize(value).is_err());
        if odd {
            fields.insert(
                "home_caches".into(),
                HomeCaches::ClearEveryLaunch.id().into(),
            );
        }
    }
    serde_json::from_value(saved)
}

impl LaunchPaths {
    /// Lets the launch of one agent have a tool cache. Input: the agent's id.
    pub(crate) fn caching(mut self, agent: &str) -> Self {
        self.agent = Some(agent.to_owned());
        self
    }

    /// Gives an agent's sandbox its uv cache and pnpm store. An agent at Full access, and
    /// a launch of no agent, get none. A cache that cannot be made or checked is logged and
    /// left out, never replaced by another. Inputs: the sandbox with the shared folders
    /// applied, the host's state root, the project's folder, the agent's folder and its
    /// kind. Output: the sandbox.
    pub(crate) fn cached(
        &self,
        sandbox: ProjectSandbox,
        state_root: &Path,
        project: &Path,
        worktree: &Path,
        checkout: Checkout,
    ) -> ProjectSandbox {
        let Some(agent) = &self.agent else {
            return sandbox;
        };
        #[cfg(target_os = "macos")]
        {
            let writes_checkout = worktree == project || !sandbox.shared_writes().is_empty();
            macos::granted(
                self,
                agent,
                sandbox,
                state_root,
                project,
                (checkout, writes_checkout),
            )
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (agent, state_root, project, worktree, checkout);
            sandbox
        }
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use std::ffi::OsStr;
    use std::os::fd::BorrowedFd;
    use std::os::unix::process::CommandExt;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};

    use kernel_sandbox::profile::ProjectSandbox;
    use kernel_sandbox::profile::seatbelt::priming_profile;
    use kernel_sandbox::tool_cache::{self, CacheShape, PRIMING_ENV, ToolCacheHooks};

    use super::{Checkout, LaunchPaths};

    /// The program that enforces a Seatbelt profile.
    const SANDBOX_EXEC: &str = "/usr/bin/sandbox-exec";

    static HOOKS: ToolCacheHooks = ToolCacheHooks {
        unpin: keep_pinned,
        remove_agent_entry: crate::layout::remove_cache_entry,
        priming_command: priming,
    };

    /// Leaves a flagged entry as it is, since the host runs no unsafe code to clear a flag:
    /// a cache with such an entry in the way is refused.
    fn keep_pinned(_parent: BorrowedFd<'_>, _name: &str) {}

    /// uv listing its tools under the priming profile, which finds the folders of a new
    /// cache with no network and no file of the owner's. Inputs: the priming folder and
    /// the uv binary. Output: the unspawned command, leading its own process group.
    fn priming(folder: &Path, uv: &Path) -> Command {
        let values: [PathBuf; PRIMING_ENV.len()] = [
            folder.join("home"),
            folder.join("cache"),
            "1".into(),
            "1".into(),
            "/usr/bin:/bin".into(),
            "C".into(),
        ];
        let profile = priming_profile(folder, uv);
        let mut command = silent(SANDBOX_EXEC);
        command.args([OsStr::new("-p"), OsStr::new(&profile), uv.as_os_str()]);
        command.args(["tool", "list"]).current_dir(folder);
        command
            .env_clear()
            .envs(PRIMING_ENV.into_iter().zip(values));
        command
    }

    /// A command with nothing to read, nothing kept of what it says and a process group of
    /// its own, so it can be ended with all it started.
    fn silent(program: &str) -> Command {
        let mut command = Command::new(program);
        let [input, output, errors] = [(); 3].map(|()| Stdio::null());
        command.stdin(input).stdout(output).stderr(errors);
        command.process_group(0);
        command
    }

    /// The kind of tree an agent's tools write into. An agent that can write the owner's
    /// checkout counts as working there, whatever folder it starts in.
    fn shape(checkout: Checkout, writes_checkout: bool) -> CacheShape {
        match checkout {
            _ if writes_checkout => CacheShape::ProjectRoot,
            Checkout::Own => CacheShape::Clone,
            Checkout::Linked => CacheShape::Worktree,
        }
    }

    pub(super) fn granted(
        paths: &LaunchPaths,
        agent: &str,
        sandbox: ProjectSandbox,
        state_root: &Path,
        project: &Path,
        (checkout, writes_checkout): (Checkout, bool),
    ) -> ProjectSandbox {
        let policy = paths.policy();
        let owner = match writes_checkout {
            true => format!("{agent}+writes"),
            false => agent.to_owned(),
        };
        let shape = shape(checkout, writes_checkout);
        let Some(key) = tool_cache::key(policy.tool_cache, policy.access, shape, &owner) else {
            return sandbox;
        };
        let uv = sandbox.tool_program(tool_cache::UV);
        let cached = made(state_root, project, &key, uv.as_deref()).and_then(|(root, uv)| {
            sandbox
                .clone()
                .allow_tool_cache(&root, uv)
                .map_err(|_| "tool_cache_root_refused")
        });
        cached.unwrap_or_else(|code| {
            eprintln!("agents_tool_cache_unavailable code={code}");
            sandbox
        })
    }

    /// Makes or checks one cache under the canonical state root. Output: its folder and
    /// whether uv may use it, or the refusal's code.
    fn made(
        state_root: &Path,
        project: &Path,
        key: &str,
        uv: Option<&Path>,
    ) -> Result<(PathBuf, bool), &'static str> {
        let runtime =
            kernel_sandbox::paths::canonical(state_root).map_err(|_| "tool_cache_unmade")?;
        let project =
            kernel_sandbox::paths::canonical(project).map_err(|_| "tool_cache_project_name")?;
        let project = project.to_str().ok_or("tool_cache_project_name")?;
        let prepared = tool_cache::prepare(&HOOKS, &runtime, project, key, uv)?;
        Ok((prepared.root, prepared.uv))
    }
}
