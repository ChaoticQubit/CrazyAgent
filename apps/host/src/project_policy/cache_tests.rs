use super::choices::choices;
use super::reach_tests::{choice, git, prepared, reads, writes};
use super::tests::{Folders, build};
use super::{LaunchPaths, launch_policy};
use crate::layout::{Checkout, LayoutScope, agent_sandbox_running, remove_cache_entry};
use kernel_sandbox::net::SandboxNetwork;
use kernel_sandbox::policy::{
    AgentAccess, AgentNetwork, HomeCaches, ToolCacheScope, ToolchainChoice,
};
use kernel_sandbox::profile::installed::InstalledSandbox;
use kernel_sandbox::shared_folders::{SharedAccess, SharedScope};
use kernel_sandbox::toolchains::{ToolHomes, Toolchain};
use std::fs;
use std::os::fd::AsFd;
use std::os::unix::fs::{PermissionsExt as _, symlink};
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
    paths.caching(agent, 7, std::iter::empty())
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
        fs::write(kept_out.join("locks/probe"), "x").unwrap();
        for held in ["pnpm-store/probe", "locks/probe"] {
            let file = kept_out.join(held);
            assert!(file.is_file(), "{file:?}");
            assert!(!reads(&sandbox, &file), "{file:?}");
            assert!(!writes(&sandbox, &file), "{file:?}");
        }
    }
    assert!(reads(&sandbox, &narrow.join("pnpm-store/probe")));
}

/// Runs share a cache only on one account and with everything a launch gives the same, whatever
/// order the owner picked the folders in; under One per agent an agent's own cache follows the
/// same rule.
#[test]
fn a_cache_is_shared_only_on_one_account_and_with_the_same_reach() {
    let folders = prepared();
    let inside = |name: &str| folders.project.join(name).to_str().unwrap().to_owned();
    fs::write(folders.project.join("data/.env"), "value").unwrap();
    let beside = folders.project.with_file_name("beside");
    fs::create_dir(&beside).unwrap();
    let beside = beside.to_str().unwrap().to_owned();
    type Change = Box<dyn Fn(&mut LaunchPaths)>;
    let [data, models] = [inside("data"), inside("models")];
    let both = [data.clone(), models.clone()];
    let changes: [(&str, Change); 9] = [
        (
            "no network",
            Box::new(|to| to.policy.network = AgentNetwork::None),
        ),
        (
            "one port",
            Box::new(|to| to.policy.network = AgentNetwork::Https),
        ),
        (
            "a hidden folder",
            Box::new(move |to| to.hidden.push(data.clone())),
        ),
        (
            "two hidden folders",
            Box::new(move |to| to.hidden.extend(both.clone())),
        ),
        (
            "an extra read folder",
            Box::new(move |to| to.reads.push(beside.clone())),
        ),
        (
            "a toolchain",
            Box::new(|to| {
                to.policy.toolchains.push(ToolchainChoice {
                    toolchain: Toolchain::Rust,
                    allowed: true,
                });
            }),
        ),
        (
            "a secret shared back",
            Box::new(|to| to.policy.shared_folders.secrets.push("data/.env".into())),
        ),
        (
            "chosen folders",
            Box::new(|to| {
                to.policy.shared_folders.scope = SharedScope::Chosen;
                to.policy.shared_folders.chosen = vec!["data".into(), "models".into()];
            }),
        ),
        (
            "another account",
            Box::new(|to| *to = to.clone().caching("a1", 8, std::iter::empty())),
        ),
    ];
    for scope in [ToolCacheScope::Shared, ToolCacheScope::PerAgent] {
        let first = launch(AgentAccess::Sandboxed, scope, SharedAccess::ReadOnly, "a1");
        let mut found = vec![("nothing", cache(&folders, &first).expect("a cache"))];
        let mut same = Vec::new();
        for (what, change) in &changes {
            let mut paths = first.clone();
            change(&mut paths);
            let made = cache(&folders, &paths).expect(what);
            same.extend(
                found
                    .iter()
                    .filter(|(_, held)| *held == made)
                    .map(|(with, _)| (*what, *with)),
            );
            found.push((*what, made));
        }
        assert_eq!(same, [], "{scope:?}: these share a cache");
        for (_, change) in &changes {
            let mut paths = first.clone();
            change(&mut paths);
            let made = cache(&folders, &paths);
            paths.hidden.reverse();
            paths.policy.shared_folders.chosen.reverse();
            assert_eq!(cache(&folders, &paths), made, "{scope:?}: in another order");
        }
    }
}

#[test]
fn only_the_launch_of_an_agent_makes_an_agents_sandbox() {
    let folders = prepared();
    let agents = launch(
        AgentAccess::Sandboxed,
        ToolCacheScope::Shared,
        SharedAccess::ReadOnly,
        "a1",
    );
    let others = LaunchPaths {
        agent: None,
        ..agents.clone()
    };
    for (paths, expected) in [(agents, true), (others, false)] {
        let installed = build(&folders, &paths).unwrap();
        assert_eq!(installed.sandbox().is_agents(), expected);
    }
}

#[test]
fn an_own_clone_never_shares_a_cache_with_a_linked_worktree() {
    let folders = prepared();
    let clone = folders.project.join(".crazyagent/worktrees/c");
    git(
        &folders.project,
        &["clone", "-q", ".", clone.to_str().unwrap()],
    );
    let paths = launch(
        AgentAccess::OwnBranch,
        ToolCacheScope::Shared,
        SharedAccess::ReadOnly,
        "a1",
    );
    let linked = cache(&folders, &paths).expect("a cache");

    let _scope = LayoutScope::enter(&folders.layout);
    let run = folders.layout.agents().join("run");
    let installed = agent_sandbox_running(
        &folders.layout,
        &folders.project,
        &clone,
        &run.join("home"),
        &run.join("tmp"),
        SandboxNetwork::Open,
        &folders.layout.profiles().join("agent.sb"),
        None,
        &paths,
        Checkout::Own,
        None,
        None,
    )
    .unwrap();
    let own = variable(&installed, "pnpm_config_store_dir").expect("a cache");
    assert_ne!(own.parent(), Some(linked.as_path()));
}

#[test]
fn a_link_left_in_place_of_a_store_is_replaced_and_never_followed() {
    let folders = prepared();
    let paths = launch(
        AgentAccess::Sandboxed,
        ToolCacheScope::Shared,
        SharedAccess::ReadOnly,
        "a1",
    );
    let store = cache(&folders, &paths).expect("a cache").join("pnpm-store");
    let outside = folders.project.parent().unwrap().join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("kept"), "value").unwrap();
    fs::remove_dir_all(&store).unwrap();
    symlink(&outside, &store).unwrap();

    assert!(cache(&folders, &paths).is_some());
    assert!(!store.is_symlink() && store.is_dir());
    assert_eq!(fs::read(outside.join("kept")).unwrap(), b"value");
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 1);
}

#[test]
fn removing_from_a_tool_cache_stays_in_it_and_follows_no_link() {
    let folders = prepared();
    let _scope = LayoutScope::enter(&folders.layout);
    let outside = folders.project.parent().unwrap().join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("kept"), "value").unwrap();
    let caches = folders.layout.state_root().join("tool-cache");
    fs::create_dir_all(caches.join("left/inner")).unwrap();
    symlink(&outside, caches.join("left/inner/away")).unwrap();

    let open = |folder: &Path| fs::File::open(folder).unwrap();
    let refused = remove_cache_entry(open(outside.parent().unwrap()).as_fd(), "outside", "no");
    assert_eq!(refused, Err("no"));
    remove_cache_entry(open(&caches).as_fd(), "left", "no").unwrap();
    assert!(!caches.join("left").exists());
    assert_eq!(fs::read(outside.join("kept")).unwrap(), b"value");
}

/// A cache nested deeper than the bounded walk goes is removed, and so is one that holds a shut
/// folder; what a link in either names stays.
#[test]
fn a_cache_an_agent_nested_or_shut_is_removed_and_no_link_followed() {
    let folders = prepared();
    let _scope = LayoutScope::enter(&folders.layout);
    let outside = folders.project.parent().unwrap().join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("kept"), "value").unwrap();
    let caches = folders.layout.state_root().join("tool-cache");
    for (inner, mode) in [(["d"; 100].join("/"), 0o700), ("shut".to_owned(), 0o500)] {
        let inner = caches.join("left").join(inner);
        fs::create_dir_all(&inner).unwrap();
        symlink(&outside, inner.join("away")).unwrap();
        fs::set_permissions(&inner, fs::Permissions::from_mode(mode)).unwrap();
        let open = fs::File::open(&caches).unwrap();
        let removed = remove_cache_entry(open.as_fd(), "left", "no");
        assert_eq!(removed, Ok(()), "{mode:o}");
        assert!(!caches.join("left").exists(), "{mode:o}");
    }
    symlink(&outside, caches.join("link")).unwrap();
    let open = fs::File::open(&caches).unwrap();
    remove_cache_entry(open.as_fd(), "link", "no").unwrap();
    assert!(!caches.join("link").is_symlink());
    assert_eq!(fs::read(outside.join("kept")).unwrap(), b"value");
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
        no_cache(&build(&folders, &paths).unwrap());
    }
}

fn no_cache(installed: &InstalledSandbox) {
    for name in ["UV_CACHE_DIR", "XDG_RUNTIME_DIR"] {
        assert_eq!(variable(installed, name), None, "{name}");
    }
    let home = variable(installed, "HOME").expect("a home");
    let store = variable(installed, "pnpm_config_store_dir").expect("a store");
    assert!(store.starts_with(home.join(".cache")), "{store:?}");
}

#[test]
fn a_cache_that_cannot_be_checked_starts_the_agent_without_one() {
    let paths = launch(
        AgentAccess::Sandboxed,
        ToolCacheScope::Shared,
        SharedAccess::ReadOnly,
        "a1",
    );
    assert!(cache(&prepared(), &paths).is_some(), "without the link");
    let folders = prepared();
    let outside = folders.project.parent().unwrap().join("outside");
    fs::create_dir(&outside).unwrap();
    symlink(&outside, folders.layout.state_root().join("tool-cache")).unwrap();
    let installed = build(&folders, &paths).unwrap();
    no_cache(&installed);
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

#[test]
fn the_page_reads_the_saved_clearing_choice() {
    let folder = tempfile::tempdir().unwrap();
    let homes = ToolHomes::at(folder.path());
    let shown = |saved: Option<&str>| {
        let shown = choices(saved, folder.path(), &homes).unwrap();
        (shown.home_caches, shown.home_caches_unavailable)
    };
    let kept = r#"{"access":"sandboxed","toolchains":[],"home_caches":"keep"}"#;
    let odd = r#"{"access":"sandboxed","toolchains":[],"home_caches":7}"#;
    for (saved, choice) in [
        (None, "clear_when_raised"),
        (Some(kept), "keep"),
        (Some(odd), "clear_every_launch"),
    ] {
        assert_eq!(shown(saved), (choice.into(), String::new()), "{saved:?}");
    }
}
