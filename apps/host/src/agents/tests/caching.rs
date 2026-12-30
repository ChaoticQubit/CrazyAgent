use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use kernel_sandbox::policy::{AgentAccess, AgentPolicy, ToolCacheScope};
use kernel_sandbox::tool_cache::{self, CacheShape};
use sdk::Refusal;
use sdk::generated::agents::Provide;

use super::policy::under;
use super::{Case, PLUGIN, layout_of};
use crate::agents::Projects;
use crate::layout::LayoutScope;
use crate::poll_support::poll_until;
use crate::project_policy::LaunchPaths;
use crate::project_policy::caches::stand_in;

const WAIT: Duration = Duration::from_secs(60);

/// A uv that makes one bucket at once.
const QUICK_UV: &str = "#!/bin/sh\n\
    /bin/mkdir -p \"$UV_CACHE_DIR/built-v1\" && : > \"$UV_CACHE_DIR/built-v1/.git\"\n";

/// A uv that says it started and makes its bucket only once `go` is beside its home.
const HELD_UV: &str = "#!/bin/sh\n\
    : > \"$HOME/../started\"\n\
    while [ ! -e \"$HOME/../go\" ]; do /bin/sleep 0.02; done\n\
    /bin/mkdir -p \"$UV_CACHE_DIR/built-v1\" && : > \"$UV_CACHE_DIR/built-v1/.git\"\n";

fn uv(case: &Case, name: &str, script: &str) -> PathBuf {
    let path = case.state_root().with_file_name(name);
    fs::write(&path, script).expect("a stand-in uv");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).expect("executable");
    kernel_sandbox::paths::canonical(&path).expect("resolves")
}

/// The names of the caches the host's one project has.
fn caches(tools: &Path) -> Vec<String> {
    let folders = |folder: &Path| {
        fs::read_dir(folder)
            .expect("a folder")
            .map(|entry| entry.expect("an entry"))
            .filter(|entry| entry.path().is_dir())
            .collect::<Vec<_>>()
    };
    folders(tools)
        .iter()
        .filter(|entry| !entry.file_name().to_string_lossy().starts_with('.'))
        .flat_map(|project| folders(&project.path()))
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect()
}

/// The folder of a priming whose uv has started, if there is one.
fn priming(tools: &Path) -> Option<PathBuf> {
    fs::read_dir(tools)
        .ok()?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .find(|folder| folder.join("started").exists())
}

#[test]
fn a_stop_answers_while_a_new_tool_cache_is_prepared() {
    let (case, saved) = under(AgentPolicy::default());
    stand_in::set(Some(uv(&case, "quick-uv", QUICK_UV)));
    let first = case.start().expect("started");
    stand_in::set(Some(uv(&case, "held-uv", HELD_UV)));
    let tools = case.state_root().join("tool-cache");
    let layout = layout_of(&case.env);
    let caps = &case.caps;
    let made = tools.clone();
    std::thread::scope(|scope| {
        let stopper = scope.spawn(move || {
            let _scope = LayoutScope::enter(&layout);
            let mut folder = None;
            assert!(poll_until(Instant::now() + WAIT, || {
                folder = priming(&tools);
                folder.is_some()
            }));
            let folder = folder.expect("a priming");
            let asked = Instant::now();
            caps.stop(PLUGIN, first.id).expect("stopped");
            let waited = asked.elapsed();
            let held = folder.exists();
            if held {
                saved.lock().expect("policy").tool_cache = ToolCacheScope::PerAgent;
                fs::write(folder.join("go"), "").expect("released");
            }
            (held, waited)
        });
        case.start().expect("the second start");
        let (held, waited) = stopper.join().expect("the stopper");
        assert!(held, "the stop waited {waited:?}, until uv was given up");
        eprintln!("stop_answered_in={waited:?}");
    });
    let own = caches(&made)
        .into_iter()
        .filter(|name| name.contains("-agent-"))
        .count();
    assert_eq!(
        own, 1,
        "the second launch took the choice saved while uv ran"
    );
    stand_in::set(None);
}

#[test]
fn a_stop_of_the_agent_that_is_starting_ends_the_preparation() {
    let (case, _) = under(AgentPolicy::default());
    stand_in::set(Some(uv(&case, "quick-uv", QUICK_UV)));
    let agent = case.start().expect("started");
    case.caps
        .stop(PLUGIN, agent.id.clone())
        .expect("stopped once");
    stand_in::set(Some(uv(&case, "held-uv", HELD_UV)));
    let tools = case.state_root().join("tool-cache");
    let layout = layout_of(&case.env);
    let caps = &case.caps;
    std::thread::scope(|scope| {
        let id = agent.id.clone();
        let watched = tools.clone();
        let stopper = scope.spawn(move || {
            let _scope = LayoutScope::enter(&layout);
            assert!(poll_until(Instant::now() + WAIT, || {
                priming(&watched).is_some()
            }));
            caps.stop(PLUGIN, id).expect("stopped");
        });
        let asked = Instant::now();
        case.caps
            .restart(PLUGIN, agent.id.clone())
            .expect("given up quietly");
        assert!(asked.elapsed() < Duration::from_secs(25));
        stopper.join().expect("the stopper");
    });
    stand_in::set(None);
    assert!(priming(&tools).is_none(), "the priming folder is gone");
    let listed = case.caps.list(PLUGIN, "p1".into(), 0).expect("listed");
    let state = &listed.items[0].state;
    assert_eq!(state, "stopped");
}

/// Waits until the host has deleted what it set aside and the check holds.
fn settles(tools: &Path, check: impl Fn(&[String]) -> bool) {
    let aside = || {
        fs::read_dir(tools)
            .expect("the tool cache")
            .filter_map(Result::ok)
            .any(|entry| entry.file_name().to_string_lossy().starts_with(".removed-"))
    };
    assert!(
        poll_until(Instant::now() + WAIT, || !aside() && check(&caches(tools))),
        "{:?}",
        caches(tools)
    );
}

fn per_agent(agent: &str, given: &str) -> String {
    let scope = ToolCacheScope::PerAgent;
    let shape = CacheShape::Worktree;
    tool_cache::key(scope, AgentAccess::Sandboxed, shape, agent, given).expect("a key")
}

#[test]
fn a_removed_agents_own_caches_go_and_the_others_stay() {
    let policy = AgentPolicy {
        tool_cache: ToolCacheScope::PerAgent,
        ..AgentPolicy::default()
    };
    let (case, _) = under(policy);
    let agent = case.start().expect("started");
    case.caps.stop(PLUGIN, agent.id.clone()).expect("stopped");
    let tools = case.state_root().join("tool-cache");
    let mine = caches(&tools).pop().expect("a cache");
    let named = per_agent(&agent.id, "");
    let (own, _) = named.rsplit_once('-').expect("a digest");
    assert!(mine.starts_with(own), "{mine}");
    let project = fs::read_dir(&tools)
        .expect("the tool cache")
        .filter_map(Result::ok)
        .find(|entry| entry.path().join(&mine).is_dir())
        .expect("its project")
        .path();
    let writing = per_agent(&format!("{}+writes", agent.id), "");
    let served = per_agent(&agent.id, "a server");
    let others = [
        per_agent("another", ""),
        per_agent("another", "a server"),
        "sandboxed-root".to_owned(),
    ];
    for name in others.iter().chain([&writing, &served]) {
        fs::create_dir(project.join(name)).expect("a cache");
    }
    let tree = super::shown(&case, &agent);
    case.caps
        .discard(PLUGIN, agent.id, tree)
        .expect("discarded");
    settles(&tools, |left| {
        left.len() == others.len() && others.iter().all(|name| left.contains(name))
    });
}

/// One project the owner can remove.
struct Removable(PathBuf, Arc<AtomicBool>);

impl Projects for Removable {
    fn root(&self, _: &str) -> Option<PathBuf> {
        (!self.1.load(Ordering::Relaxed)).then(|| self.0.clone())
    }

    fn launch_paths(&self, _: &str) -> Result<LaunchPaths, Refusal> {
        Ok(LaunchPaths::default())
    }

    fn all(&self) -> Option<Vec<String>> {
        Some(
            self.root("p1")
                .map(|_| "p1".to_owned())
                .into_iter()
                .collect(),
        )
    }
}

#[test]
fn a_removed_projects_caches_go() {
    let mut case = Case::new();
    let gone = Arc::new(AtomicBool::new(false));
    case.caps.projects = Box::new(Removable(case.project.clone(), Arc::clone(&gone)));
    let agent = case.start().expect("started");
    case.caps.stop(PLUGIN, agent.id).expect("stopped");
    let tools = case.state_root().join("tool-cache");
    case.caps.discard_removed_caches();
    assert_eq!(caches(&tools).len(), 1, "a listed project keeps its cache");
    gone.store(true, Ordering::Relaxed);
    case.caps.discard_removed_caches();
    settles(&tools, |left| left.is_empty());
}

#[test]
fn the_next_start_finishes_a_removal_that_was_cut_short() {
    let case = Case::new();
    case.start().expect("started");
    let tools = case.state_root().join("tool-cache");
    let left = tools.join(".removed-1-1-1");
    fs::create_dir_all(left.join("uv")).expect("a cut removal");
    fs::write(left.join("uv/kept"), "x").expect("a file");
    let restarted = case.restarted();
    settles(&tools, |_| !left.exists());
    drop(restarted);
}
