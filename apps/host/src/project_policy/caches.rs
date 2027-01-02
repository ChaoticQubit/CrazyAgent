use std::path::Path;
#[cfg(any(unix, windows_agents))]
use std::path::PathBuf;
#[cfg(any(unix, windows_agents))]
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(any(unix, windows_agents))]
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use kernel_sandbox::policy::{AgentPolicy, HomeCaches, ToolCacheScope};
use kernel_sandbox::profile::ProjectSandbox;
use sdk::launch::Server;
use serde::Deserialize;

use super::LaunchPaths;
use crate::layout::Checkout;
#[cfg(any(unix, windows_agents))]
use crate::layout::HostLayout;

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

/// Whose tool cache a launch gets: the agent, the number of the account it runs on and the
/// plugins' servers it may be given.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(not(unix), allow(dead_code))]
pub(super) struct Agent {
    id: String,
    account: u64,
    servers: Vec<Server>,
}

impl LaunchPaths {
    /// Names the agent the launch starts: its sandbox is an agent's and may have a tool cache.
    /// Inputs: the agent's id, the number of its account and the plugins' servers it is given,
    /// one that its sandbox cannot read included.
    #[cfg(any(unix, windows_agents))]
    pub(crate) fn caching<'a>(
        mut self,
        agent: &str,
        account: u64,
        servers: impl Iterator<Item = &'a Server>,
    ) -> Self {
        self.agent = Some(Agent {
            id: agent.to_owned(),
            account,
            servers: servers.cloned().collect(),
        });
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
                [project, worktree],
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

/// Whether a sandboxed launch reads a folder: one that resolves to a place under a system folder,
/// a folder its sandbox was given to read or to write, or the project. Inputs: the sandbox, the
/// project's folder and the agent's, and the folder.
#[cfg(any(unix, windows_agents))]
pub(crate) fn opens(sandbox: &ProjectSandbox, project: [&Path; 2], folder: &Path) -> bool {
    let Ok(real) = kernel_sandbox::paths::canonical(folder) else {
        return false;
    };
    let own = project.iter().any(|root| real.starts_with(root));
    own || sandbox.reads(&real) || sandbox.writes(&real)
}

/// The starts preparing a tool cache: each one's flag to give up, under the agent it starts
/// again, if any.
#[cfg(any(unix, windows_agents))]
#[derive(Default)]
pub(crate) struct Warming(Mutex<Vec<(Option<String>, Arc<AtomicBool>)>>);

#[cfg(any(unix, windows_agents))]
impl Warming {
    fn places(&self) -> MutexGuard<'_, Vec<(Option<String>, Arc<AtomicBool>)>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Adds a start. Input: the agent it starts again, if any. Output: its place, which leaves
    /// when dropped.
    pub(crate) fn enter(&self, agent: Option<&str>) -> Waiting<'_> {
        let given_up = Arc::new(AtomicBool::new(false));
        let place = (agent.map(str::to_owned), Arc::clone(&given_up));
        self.places().push(place);
        Waiting {
            all: self,
            given_up,
        }
    }

    /// Gives up the starts of one agent. Input: the agent, or none for every start.
    pub(crate) fn give_up(&self, agent: Option<&str>) {
        for (starting, given_up) in self.places().iter() {
            if agent.is_none() || starting.as_deref() == agent {
                given_up.store(true, Ordering::Relaxed);
            }
        }
    }
}

/// One start's place among the starts preparing a tool cache.
#[cfg(any(unix, windows_agents))]
pub(crate) struct Waiting<'a> {
    all: &'a Warming,
    given_up: Arc<AtomicBool>,
}

#[cfg(any(unix, windows_agents))]
impl Waiting<'_> {
    /// Whether the agent was stopped, or the host began to close, since this start entered.
    pub(crate) fn given_up(&self) -> bool {
        self.given_up.load(Ordering::Relaxed)
    }

    /// Does the slow part of a project's tool cache, which runs uv the first time, so that the
    /// launch itself starts no program for it. A failure is logged and the launch goes on
    /// without it. Inputs: the layout, the project's folder and its saved choices.
    pub(crate) fn prepare(&self, layout: &HostLayout, project: &Path, paths: &LaunchPaths) {
        #[cfg(target_os = "macos")]
        macos::warmed(layout, project, paths, &|| self.given_up());
        #[cfg(not(target_os = "macos"))]
        let _ = (layout, project, paths);
    }
}

#[cfg(any(unix, windows_agents))]
impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        let mut places = self.all.places();
        places.retain(|(_, given_up)| !Arc::ptr_eq(given_up, &self.given_up));
    }
}

/// Removes an agent's own caches, those of its read-only and of its read-write runs, once its
/// copy is gone. It returns once they are out of reach and deletes them on a thread of their
/// own. Inputs: the layout, the project's folder and the agent, which must not be running.
#[cfg(any(unix, windows_agents))]
pub(crate) fn discard_agent(layout: &HostLayout, project: &Path, agent: &str) {
    #[cfg(target_os = "macos")]
    macos::discard_agent(layout, project, agent);
    #[cfg(not(target_os = "macos"))]
    let _ = (layout, project, agent);
}

/// Removes the caches of every project but those kept, and finishes any removal cut short,
/// deleting on a thread of their own. Inputs: the layout and the folders of the projects to
/// keep, or none when they are not known, which removes no project's caches.
#[cfg(any(unix, windows_agents))]
pub(crate) fn discard_unlisted(layout: &HostLayout, kept: Option<&[PathBuf]>) {
    #[cfg(target_os = "macos")]
    macos::discard_unlisted(layout, kept);
    #[cfg(not(target_os = "macos"))]
    let _ = (layout, kept);
}

#[cfg(target_os = "macos")]
pub(crate) use macos::{Served, named, removing, served};

/// The uv a row runs in place of the host's, on the thread that sets it.
#[cfg(all(test, target_os = "macos"))]
pub(crate) mod stand_in {
    use std::cell::RefCell;
    use std::path::PathBuf;

    thread_local! {
        static UV: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
    }

    /// Sets the thread's stand-in. Input: its canonical path, or none.
    pub(crate) fn set(uv: Option<PathBuf>) {
        UV.with(|slot| *slot.borrow_mut() = uv);
    }

    pub(super) fn get() -> Option<PathBuf> {
        UV.with(|slot| slot.borrow().clone())
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use std::collections::{BTreeMap, BTreeSet};
    use std::ffi::OsStr;
    use std::os::fd::BorrowedFd;
    use std::os::unix::process::CommandExt;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};

    use kernel_sandbox::policy::AgentAccess;
    use kernel_sandbox::profile::ProjectSandbox;
    use kernel_sandbox::profile::seatbelt::priming_profile;
    use kernel_sandbox::tool_cache::{self, CacheShape, PRIMING_ENV, ToolCacheHooks};
    use sdk::launch::{Runs, Server};
    use serde::{Deserialize, Serialize};
    use sha2::{Digest as _, Sha256};

    use super::{Agent, Checkout, HostLayout, LaunchPaths, opens};
    use crate::agents::began::Began;

    /// The program that enforces a Seatbelt profile.
    const SANDBOX_EXEC: &str = "/usr/bin/sandbox-exec";

    static HOOKS: ToolCacheHooks = ToolCacheHooks {
        unpin: keep_pinned,
        remove_agent_entry: crate::layout::remove_cache_entry,
        priming_command: priming,
    };

    /// One tool server a run was given: a digest of its program and arguments or of its address,
    /// since an owner may write a password in either, and the names of its keys, never a value.
    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub(crate) struct Served {
        pub(crate) runs: String,
        pub(crate) keys: BTreeSet<String>,
    }

    /// The tool servers a run is given, by name.
    pub(crate) fn served<'a>(
        servers: impl IntoIterator<Item = &'a Server>,
    ) -> BTreeMap<String, Served> {
        let of = |server: &Server| {
            let words = match &server.runs {
                Runs::Command { program, args } => serde_json::json!({ program: args }),
                Runs::Url(url) => serde_json::json!(url),
            };
            Served {
                runs: format!("{:x}", Sha256::digest(words.to_string())),
                keys: server.secrets.iter().map(|key| key.name.clone()).collect(),
            }
        };
        let servers = servers.into_iter();
        servers
            .map(|server| (server.name.clone(), of(server)))
            .collect()
    }

    /// What sets the tool cache of a launch apart: its account, everything the launch gives it
    /// and the servers its sandbox lets it have. A run that uses a cache also fills it, so only
    /// runs for which all of that is the same have one together. Inputs: the launch, the agent,
    /// the sandbox, the project's folder and the agent's. Output: it as text, or the code of a
    /// folder with a name that cannot be written down.
    fn given(
        paths: &LaunchPaths,
        agent: &Agent,
        sandbox: &ProjectSandbox,
        folders: [&Path; 2],
    ) -> Result<String, &'static str> {
        let servers = served(agent.servers.iter().filter(|server| {
            match &server.runs {
                Runs::Url(_) => true,
                Runs::Command { program, .. } => Path::new(program)
                    .parent()
                    .is_some_and(|folder| opens(sandbox, folders, folder)),
            }
        }));
        let had = Began::under(paths, folders[0]).had;
        serde_json::to_string(&(agent.account, had, servers)).map_err(|_| "tool_cache_unnamed")
    }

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
        agent: &Agent,
        sandbox: ProjectSandbox,
        state_root: &Path,
        folders: [&Path; 2],
        (checkout, writes_checkout): (Checkout, bool),
    ) -> ProjectSandbox {
        let policy = paths.policy();
        let owner = match writes_checkout {
            true => format!("{}+writes", agent.id),
            false => agent.id.clone(),
        };
        let shape = shape(checkout, writes_checkout);
        let scope = policy.tool_cache;
        let cached = given(paths, agent, &sandbox, folders).and_then(|given| {
            let key = tool_cache::key(scope, policy.access, shape, &owner, &given);
            let Some(key) = key else {
                return Ok(sandbox.clone());
            };
            let uv = uv(&sandbox);
            let (root, uv) = made(state_root, folders[0], &key, uv.as_deref())?;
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

    /// Primes the project's uv where its agents get a tool cache and no record matches it.
    /// Inputs: the layout, the project's folder, its saved choices and whether the start gave
    /// up.
    pub(super) fn warmed(
        layout: &HostLayout,
        project: &Path,
        paths: &LaunchPaths,
        stopped: &dyn Fn() -> bool,
    ) {
        if paths.policy().access == AgentAccess::Full {
            return;
        }
        let warmed = crate::layout::agent_program(layout, project, paths, uv)
            .map_err(|_| "tool_cache_project_refused")
            .and_then(|uv| match uv {
                None => Ok(()),
                Some(uv) => {
                    let runtime = kernel_sandbox::paths::canonical(layout.state_root())
                        .map_err(|_| "tool_cache_unmade")?;
                    tool_cache::warm(&HOOKS, &runtime, &uv, stopped)
                }
            });
        if let Err(code) = warmed {
            eprintln!("agents_tool_cache_unprimed code={code}");
        }
    }

    /// The canonical spelling of a project's folder that its caches are named by, else the one
    /// given, for a folder no longer there.
    pub(crate) fn named(project: &Path) -> Option<String> {
        let canonical = kernel_sandbox::paths::canonical(project);
        let project = canonical.as_deref().unwrap_or(project);
        project.to_str().map(str::to_owned)
    }

    pub(super) fn discard_agent(layout: &HostLayout, project: &Path, agent: &str) {
        let writing = format!("{agent}+writes");
        removing(layout, |runtime| {
            let project = named(project).ok_or("tool_cache_project_name")?;
            tool_cache::set_aside_agents(runtime, &project, &[agent, &writing])
        });
    }

    pub(super) fn discard_unlisted(layout: &HostLayout, kept: Option<&[PathBuf]>) {
        removing(layout, |runtime| {
            let Some(kept) = kept else {
                return Ok(());
            };
            let kept: Vec<String> = kept.iter().filter_map(|folder| named(folder)).collect();
            tool_cache::set_aside_projects(runtime, &kept)
        });
    }

    /// Sets caches aside, then deletes all that is set aside on a thread of its own, so the
    /// caller never waits for a large cache. What fails is logged: what could not be set aside
    /// is tried again by the next removal, what could not be deleted by the next start.
    pub(crate) fn removing(
        layout: &HostLayout,
        aside: impl FnOnce(&Path) -> Result<(), &'static str>,
    ) {
        let Ok(runtime) = kernel_sandbox::paths::canonical(layout.state_root()) else {
            return;
        };
        let logged = |code| eprintln!("agents_tool_cache_left code={code}");
        if let Err(code) = aside(&runtime) {
            logged(code);
        }
        #[cfg(test)]
        let layout = layout.clone();
        let started = std::thread::Builder::new()
            .name("tool-cache-removal".into())
            .spawn(move || {
                #[cfg(test)]
                let _scope = crate::layout::LayoutScope::enter(&layout);
                if let Err(code) = tool_cache::sweep_removed(&HOOKS, &runtime) {
                    logged(code);
                }
            });
        if started.is_err() {
            logged("tool_cache_removal_unstarted");
        }
    }

    /// The uv the host may run for this sandbox. Input: the sandbox. Output: its canonical
    /// path, or none.
    fn uv(sandbox: &ProjectSandbox) -> Option<PathBuf> {
        #[cfg(test)]
        if let Some(uv) = super::stand_in::get() {
            return Some(uv);
        }
        sandbox.tool_program(tool_cache::UV)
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
        if !prepared.root.ends_with(key) {
            eprintln!("agents_tool_cache_fresh code=tool_cache_entry_refused");
        }
        if uv.is_some() && !prepared.uv {
            eprintln!("agents_tool_cache_unprimed code=tool_cache_record_absent");
        }
        Ok((prepared.root, prepared.uv))
    }
}
