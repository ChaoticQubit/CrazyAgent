use super::choices::choices;
use super::reach_tests::{choice, prepared, writes};
use super::tests::{Folders, build};
use super::{LaunchPaths, launch_policy};
use kernel_sandbox::policy::{AgentAccess, HomeCaches, ToolCacheScope};
use kernel_sandbox::profile::installed::InstalledSandbox;
use kernel_sandbox::shared_folders::{SharedAccess, SharedScope};
use kernel_sandbox::toolchains::ToolHomes;
use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

fn launch(
    access: AgentAccess,
    scope: ToolCacheScope,
    shared: SharedAccess,
    agent: &str,
) -> LaunchPaths {
    let mut paths = choice(SharedScope::All, shared, &[]);
    paths.policy.access = access;
    paths.policy.tool_cache = scope;
    paths.caching(agent)
}

fn variable(installed: &InstalledSandbox, name: &str) -> Option<PathBuf> {
    installed
        .sandbox()
        .command(installed.profile(), Path::new("/usr/bin/true"))
        .get_envs()
        .find(|(known, _)| *known == name)
        .and_then(|(_, value)| value.map(PathBuf::from))
}

fn cache(folders: &Folders, paths: &LaunchPaths) -> Option<PathBuf> {
    let installed = build(folders, paths).unwrap();
    let store = variable(&installed, "pnpm_config_store_dir")?;
    assert!(writes(&installed, &store.join("probe")), "{store:?}");
    store.parent().map(Path::to_path_buf)
}

#[test]
fn agents_share_a_cache_only_with_the_same_access() {
    let folders = prepared();
    let under = |access, scope, shared, agent| {
        cache(&folders, &launch(access, scope, shared, agent)).expect("a cache")
    };
    use AgentAccess::{OwnBranch, Sandboxed};
    use SharedAccess::{ReadOnly, ReadWrite};
    use ToolCacheScope::{PerAgent, Shared};

    let narrow = under(Sandboxed, Shared, ReadOnly, "a1");
    assert_eq!(under(Sandboxed, Shared, ReadOnly, "a2"), narrow);
    let wider = under(OwnBranch, Shared, ReadOnly, "a1");
    let writer = under(Sandboxed, Shared, ReadWrite, "a1");
    let own = under(Sandboxed, PerAgent, ReadOnly, "a1");
    let other = under(Sandboxed, PerAgent, ReadOnly, "a2");
    let own_writer = under(Sandboxed, PerAgent, ReadWrite, "a1");
    let all = [&narrow, &wider, &writer, &own, &other, &own_writer];
    for (at, one) in all.iter().enumerate() {
        assert!(!all[at + 1..].contains(one), "{one:?} is used twice");
        assert!(one.starts_with(folders.layout.state_root()), "{one:?}");
    }

    let sandbox = build(&folders, &launch(Sandboxed, Shared, ReadOnly, "a1")).unwrap();
    for kept_out in &all[1..] {
        assert!(
            !writes(&sandbox, &kept_out.join("pnpm-store/probe")),
            "{kept_out:?}"
        );
    }
}

#[test]
fn full_access_and_a_launch_of_no_agent_get_no_cache() {
    let folders = prepared();
    let full = launch(
        AgentAccess::Full,
        ToolCacheScope::Shared,
        SharedAccess::ReadOnly,
        "a1",
    );
    let no_agent = choice(SharedScope::All, SharedAccess::ReadOnly, &[]);
    for paths in [full, no_agent] {
        let installed = build(&folders, &paths).unwrap();
        for name in ["pnpm_config_store_dir", "UV_CACHE_DIR"] {
            assert_eq!(variable(&installed, name), None, "{name}");
        }
    }
}

#[test]
fn a_cache_that_cannot_be_checked_starts_the_agent_without_one() {
    let folders = prepared();
    let outside = folders.project.parent().unwrap().join("outside");
    fs::create_dir(&outside).unwrap();
    symlink(&outside, folders.layout.state_root().join("tool-cache")).unwrap();
    let paths = launch(
        AgentAccess::Sandboxed,
        ToolCacheScope::Shared,
        SharedAccess::ReadOnly,
        "a1",
    );
    let installed = build(&folders, &paths).unwrap();
    for name in ["pnpm_config_store_dir", "UV_CACHE_DIR"] {
        assert_eq!(variable(&installed, name), None, "{name}");
    }
    assert!(!writes(&installed, &outside.join("probe")));
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
}

#[test]
fn a_stored_cache_choice_nobody_knows_reads_as_the_stricter_one() {
    let folder = tempfile::tempdir().unwrap();
    let homes = ToolHomes::at(folder.path());
    let shown = |saved: Option<&str>| {
        let shown = choices(saved, folder.path(), &homes).unwrap();
        (shown.tool_cache, shown.tool_cache_unavailable)
    };
    assert_eq!(shown(None), ("shared".into(), String::new()));
    let odd = r#"{"access":"sandboxed","toolchains":[],"tool_cache":"ours","home_caches":7}"#;
    assert_eq!(shown(Some(odd)).0, "per_agent");
    let launched = launch_policy(Some(odd)).unwrap();
    assert_eq!(launched.tool_cache, ToolCacheScope::PerAgent);
    assert_eq!(launched.home_caches, HomeCaches::ClearEveryLaunch);
}
