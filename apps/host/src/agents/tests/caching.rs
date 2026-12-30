use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use kernel_sandbox::policy::{AgentPolicy, ToolCacheScope};
use sdk::generated::agents::Provide;

use super::policy::under;
use super::{Case, PLUGIN, layout_of};
use crate::layout::LayoutScope;
use crate::poll_support::poll_until;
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
