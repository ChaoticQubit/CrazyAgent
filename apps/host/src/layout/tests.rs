use std::collections::HashMap;
use std::ffi::OsString;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::OnceLock;

use kernel_processes::finding::{self, Places};
use kernel_sandbox::error::SandboxError;
use kernel_sandbox::net::SandboxNetwork;
#[cfg(unix)]
use kernel_sandbox::profile::ProfileHooks;
use kernel_sandbox::profile::installed::InstalledSandbox;

use super::HOST_FINDING_HOOKS;
use super::HOST_HOOKS;
use super::HostLayout;
use super::LayoutScope;
use super::NoHookFolder;
use super::agent_sandbox;
#[cfg(windows)]
use super::grants_folder_in;
use super::host_finding_seed;
use super::in_agent_tmp;
use super::in_agent_tmp_in;
use super::record_in;
use super::remove_agent_tree;
use super::remove_agent_tree_in;
#[cfg(unix)]
use super::remove_below;
#[cfg(unix)]
use super::remove_home_entry;
#[cfg(unix)]
use super::remove_home_entry_in;
use super::shell_unserved;
#[cfg(windows)]
use super::write_hooks;
use super::{INSTANCE_LOCK, instance_held};
#[cfg(unix)]
use kernel_sandbox::toolchains::tmp_path;

/// The variable that names the folder the state root is built under on this platform.
const BASE: &str = if cfg!(windows) {
    "LOCALAPPDATA"
} else {
    "HOME"
};

/// A private scratch folder in its canonical form, removed when dropped.
struct Fixture {
    _temp: tempfile::TempDir,
    root: PathBuf,
}

/// Makes a scratch folder for one row. Output: the fixture.
fn fixture() -> Fixture {
    let temp = tempfile::tempdir().unwrap();
    let root = kernel_sandbox::paths::canonical(temp.path()).unwrap();
    Fixture { _temp: temp, root }
}

/// An environment lookup over the given variables only. Input: the pairs. Output: the lookup.
fn env(pairs: &[(&'static str, OsString)]) -> impl Fn(&str) -> Option<OsString> + use<> {
    let map: HashMap<String, OsString> = pairs
        .iter()
        .map(|(name, value)| ((*name).to_owned(), value.clone()))
        .collect();
    move |name| map.get(name).cloned()
}

/// A path as an environment value. Input: the path. Output: the value.
fn os(path: &Path) -> OsString {
    path.as_os_str().to_owned()
}

/// The layout whose base variable alone names a folder. Input: the folder. Output: the
/// layout.
fn layout_at(base: &Path) -> HostLayout {
    HostLayout::from_env(env(&[(BASE, os(base))])).unwrap()
}

/// The vendor folder the 2.5 state root and the 2.4.4 root share on macOS.
#[cfg(target_os = "macos")]
fn vendor(base: &Path) -> PathBuf {
    base.join("Library")
        .join("Application Support")
        .join("CrazyAgent")
}

/// The vendor folder the 2.5 state root and the 2.4.4 root share on Windows.
#[cfg(windows)]
fn vendor(base: &Path) -> PathBuf {
    base.join("CrazyAgent")
}

/// The vendor folder the 2.5 state root and the 2.4.4 root share on Linux without XDG.
#[cfg(all(unix, not(target_os = "macos")))]
fn vendor(base: &Path) -> PathBuf {
    base.join(".local").join("share").join("crazyagent")
}

/// Whether a path is a root or lies below it, part by part, ignoring case on Windows.
/// Inputs: the path and the root. Output: the answer.
fn within(path: &Path, root: &Path) -> bool {
    let parts = |path: &Path| -> Vec<String> {
        path.components()
            .map(|part| {
                let text = part.as_os_str().to_string_lossy().into_owned();
                if cfg!(windows) {
                    text.to_lowercase()
                } else {
                    text
                }
            })
            .collect()
    };
    let (path, root) = (parts(path), parts(root));
    path.len() >= root.len() && path[..root.len()] == root[..]
}

/// Each path the host hooks name for a project, an agent home and temp folder and the
/// state root, each checked to hold no `..` part. Inputs: the layout, the project, the
/// home and the temp folder. Output: the paths.
fn named(layout: &HostLayout, project: &Path, home: &Path, tmp: &Path) -> Vec<PathBuf> {
    let hooks = &HOST_HOOKS;
    let state = layout.state_root();
    let mut paths = vec![
        project.join(hooks.teammates_folder),
        project.join(hooks.crazyagent_directory),
        (hooks.access.state_folder)(project).join(hooks.project_file),
        home.join(hooks.claude_instruction_file),
        home.join(hooks.codex_instruction_file),
        home.join(hooks.launch_state),
        home.join(hooks.launch_lock),
        home.join(hooks.toolchain.launch_state),
        home.join(".codex").join(hooks.codex_system_skills),
        tmp.join(hooks.relay_lead_part),
        tmp.join(hooks.relay_plugin_folder),
        tmp.join(hooks.relay_roster_file),
        tmp.join(hooks.mailbox_folder),
        state.join(hooks.configured_sdk_homes_folder),
        state.join(hooks.native_profiles_folder),
        (hooks.toolchain.mates_home)(home),
    ];
    paths.extend(
        hooks
            .zsh_startup
            .iter()
            .chain(hooks.sh_startup)
            .map(|name| home.join(name)),
    );
    paths.extend((hooks.pinned_entries)().iter().map(|name| home.join(name)));
    paths.extend((hooks.kept_entries)().iter().map(|name| home.join(name)));
    paths.extend(
        hooks
            .key_folders
            .iter()
            .chain(hooks.engine_secret_folders)
            .chain(hooks.plain_record_folders)
            .map(|name| state.join(name)),
    );
    #[cfg(unix)]
    {
        paths.extend(
            hooks
                .claude_bash_preludes
                .iter()
                .map(|name| home.join(".claude").join(name)),
        );
        paths.push((hooks.binding_path)(&tmp.join("socket")));
    }
    for path in &paths {
        assert!(
            path.components()
                .all(|part| !matches!(part, Component::ParentDir | Component::CurDir)),
            "{path:?}"
        );
    }
    paths
}

/// The agent's profile, home and temp folder a valid launch of a layout names.
/// Input: the layout. Output: the three paths.
fn launch(layout: &HostLayout) -> (PathBuf, PathBuf, PathBuf) {
    let run = layout.agents().join("run");
    (
        layout.profiles().join("agent.sb"),
        run.join("home"),
        run.join("tmp"),
    )
}

/// Calls the entry point with a project under the fixture and the given launch paths.
/// Inputs: the layout, the profile, the home, the temp folder and the project. Output: its
/// answer.
fn call(
    layout: &HostLayout,
    profile: &Path,
    home: &Path,
    tmp: &Path,
    project: &Path,
) -> Result<InstalledSandbox, SandboxError> {
    let worktree = project.join(".crazyagent").join("worktrees").join("w");
    agent_sandbox(
        layout,
        project,
        &worktree,
        home,
        tmp,
        SandboxNetwork::Open,
        profile,
        &Default::default(),
    )
}

/// Asserts an answer is the bare refusal code given. Inputs: the answer and the code.
fn refused(result: Result<InstalledSandbox, SandboxError>, code: &str) {
    let error = result.err();
    assert!(
        matches!(&error, Some(SandboxError::Invalid(reason)) if reason == code),
        "{error:?}"
    );
}

/// Makes a link to a folder, a symlink on Unix and a directory symlink on Windows.
/// Inputs: the target and the link path.
fn link(target: &Path, at: &Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, at).unwrap();
    #[cfg(windows)]
    std::os::windows::fs::symlink_dir(target, at).unwrap();
}

/// No folder the host makes or names sits in a retained 2.4.4 root, and finding's data
/// folder is the state root.
#[test]
fn the_host_destinations_sit_in_no_retained_root() {
    let folders = fixture();
    let base = folders.root.join("base");
    let mut cases = vec![
        vec![(BASE, os(&base))],
        vec![
            (BASE, os(&base)),
            ("CRAZYAGENT_HOME", os(&folders.root.join("old"))),
        ],
    ];
    if cfg!(all(unix, not(target_os = "macos"))) {
        cases.push(vec![
            (BASE, os(&base)),
            ("XDG_DATA_HOME", os(&folders.root.join("xdg"))),
        ]);
    }
    for vars in cases {
        let layout = HostLayout::from_env(env(&vars)).unwrap();
        let (_, home, tmp) = launch(&layout);
        let mut paths = vec![
            layout.state_root().to_path_buf(),
            layout.profiles().to_path_buf(),
            layout.agents().to_path_buf(),
        ];
        paths.extend(named(&layout, &folders.root.join("project"), &home, &tmp));
        #[cfg(windows)]
        paths.push(grants_folder_in(&layout).unwrap());
        #[cfg(unix)]
        paths.push(tmp_path(&home));
        assert!(!layout.retained().is_empty());
        for path in &paths {
            for root in layout.retained() {
                assert!(!within(path, root), "{path:?} sits in {root:?}");
            }
        }
        assert_eq!(
            host_finding_seed(&layout).layout_root.as_deref(),
            Some(layout.state_root())
        );
        assert_eq!(
            HOST_FINDING_HOOKS.projects_marker,
            HOST_HOOKS.crazyagent_directory
        );
    }
}

/// Asserts the layout a set of variables gives: its state root and its retained roots in
/// any order. Inputs: the variables, the state root and the retained roots.
fn resolves(vars: &[(&'static str, OsString)], state: &Path, mut retained: Vec<PathBuf>) {
    let layout = HostLayout::from_env(env(vars)).unwrap();
    assert_eq!(layout.state_root(), state, "{vars:?}");
    let mut got = layout.retained().to_vec();
    got.sort();
    retained.sort();
    assert_eq!(got, retained, "{vars:?}");
}

/// The retained set is the 2.4.4 roots: an absolute override and the platform defaults,
/// with an empty or relative override left out, and the state root never follows it.
#[test]
fn the_retained_set_equals_the_2_4_4_roots() {
    let folders = fixture();
    let base = folders.root.join("base");
    let old = folders.root.join("old");
    let state = vendor(&base).join("host");
    let default = vendor(&base).join("engine");
    resolves(&[(BASE, os(&base))], &state, vec![default.clone()]);
    resolves(
        &[(BASE, os(&base)), ("CRAZYAGENT_HOME", os(&old))],
        &state,
        vec![old.clone(), default.clone()],
    );
    resolves(
        &[(BASE, os(&base)), ("CRAZYAGENT_HOME", OsString::new())],
        &state,
        vec![default.clone()],
    );
    resolves(
        &[(BASE, os(&base)), ("CRAZYAGENT_HOME", "rel/engine".into())],
        &state,
        vec![default.clone()],
    );
    if cfg!(all(unix, not(target_os = "macos"))) {
        let xdg = folders.root.join("xdg");
        let xdg_vendor = xdg.join("crazyagent");
        resolves(
            &[(BASE, os(&base)), ("XDG_DATA_HOME", os(&xdg))],
            &xdg_vendor.join("host"),
            vec![xdg_vendor.join("engine"), default.clone()],
        );
        resolves(
            &[(BASE, os(&base)), ("XDG_DATA_HOME", OsString::new())],
            &state,
            vec![default.clone()],
        );
        resolves(
            &[(BASE, os(&base)), ("XDG_DATA_HOME", "rel/data".into())],
            &state,
            vec![default],
        );
    }
}

/// A 2.4.4 override naming the vendor folder holds the state root, so the layout refuses.
#[test]
fn a_retained_root_around_the_state_root_is_refused() {
    let folders = fixture();
    let base = folders.root.join("base");
    let vars = [(BASE, os(&base)), ("CRAZYAGENT_HOME", os(&vendor(&base)))];
    assert_eq!(
        HostLayout::from_env(env(&vars)),
        Err("layout_state_in_retained")
    );
}

/// Each host folder is made a real folder of this user that no group or other may use,
/// and a second run accepts them.
#[cfg(unix)]
#[test]
fn prepare_makes_each_folder_private() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let folders = fixture();
    let layout = layout_at(&folders.root.join("base"));
    assert_eq!(layout.prepare(), Ok(()));
    let uid = fs::metadata(&folders.root).unwrap().uid();
    for folder in [layout.state_root(), layout.profiles(), layout.agents()] {
        let metadata = fs::symlink_metadata(folder).unwrap();
        assert!(metadata.file_type().is_dir(), "{folder:?}");
        assert_eq!(metadata.permissions().mode() & 0o777, 0o700, "{folder:?}");
        assert_eq!(metadata.uid(), uid, "{folder:?}");
    }
    assert_eq!(layout.prepare(), Ok(()));
}

/// A profiles folder that is a link to another private folder is refused.
#[test]
fn prepare_refuses_a_linked_profiles_folder() {
    let folders = fixture();
    let layout = layout_at(&folders.root.join("base"));
    assert_eq!(layout.prepare(), Ok(()));
    let elsewhere = folders.root.join("elsewhere");
    fs::create_dir(&elsewhere).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&elsewhere, fs::Permissions::from_mode(0o700)).unwrap();
    }
    fs::remove_dir(layout.profiles()).unwrap();
    link(&elsewhere, layout.profiles());
    assert_eq!(layout.prepare(), Err("layout_folder_unsafe"));
}

/// An agents folder that its group may read is refused.
#[cfg(unix)]
#[test]
fn prepare_refuses_a_shared_agents_folder() {
    use std::os::unix::fs::PermissionsExt;
    let folders = fixture();
    let layout = layout_at(&folders.root.join("base"));
    assert_eq!(layout.prepare(), Ok(()));
    fs::set_permissions(layout.agents(), fs::Permissions::from_mode(0o750)).unwrap();
    assert_eq!(layout.prepare(), Err("layout_folder_unsafe"));
}

/// A base variable that is missing, empty, relative or holds a `..` part is refused, and so
/// is an absolute 2.4.4 override or Linux data folder that holds a `..` part.
#[test]
fn a_missing_empty_or_relative_base_is_refused() {
    let folders = fixture();
    assert_eq!(HostLayout::from_env(|_| None), Err("layout_base_missing"));
    let climbing = folders.root.join("base").join("..").join("other");
    for value in [OsString::new(), "rel/home".into(), os(&climbing)] {
        assert_eq!(
            HostLayout::from_env(env(&[(BASE, value.clone())])),
            Err("layout_base_missing"),
            "{value:?}"
        );
    }
    let base = os(&folders.root.join("base"));
    let old = os(&folders.root.join("old").join("..").join("z"));
    assert_eq!(
        HostLayout::from_env(env(&[(BASE, base.clone()), ("CRAZYAGENT_HOME", old)])),
        Err("layout_base_missing")
    );
    if cfg!(all(unix, not(target_os = "macos"))) {
        let data = os(&folders.root.join("x").join("..").join("y"));
        assert_eq!(
            HostLayout::from_env(env(&[(BASE, base), ("XDG_DATA_HOME", data)])),
            Err("layout_base_missing")
        );
    }
}

/// An override equal to the state root, or inside it, is refused, in any letter case on
/// Windows.
#[test]
fn a_retained_root_equal_to_or_inside_the_state_root_is_refused() {
    let folders = fixture();
    let base = folders.root.join("base");
    let state = vendor(&base).join("host");
    let mut overrides = vec![os(&state), os(&state.join("x"))];
    if cfg!(windows) {
        overrides.push(state.to_string_lossy().to_uppercase().into());
    }
    for value in overrides {
        let vars = [(BASE, os(&base)), ("CRAZYAGENT_HOME", value.clone())];
        assert_eq!(
            HostLayout::from_env(env(&vars)),
            Err("layout_state_in_retained"),
            "{value:?}"
        );
    }
}

/// A profile anywhere but directly in the profiles folder is refused before any build,
/// with no layout set for the hooks and no folder on disk.
#[test]
fn agent_sandbox_refuses_a_profile_outside_the_profiles_folder() {
    let folders = fixture();
    let layout = layout_at(&folders.root.join("base"));
    let (_, home, tmp) = launch(&layout);
    let project = folders.root.join("project");
    let root = folders.root.ancestors().last().unwrap().to_path_buf();
    let profiles = layout.profiles();
    for profile in [
        layout.state_root().join("other").join("agent.sb"),
        profiles.join("deeper").join("agent.sb"),
        profiles.to_path_buf(),
        PathBuf::from("agent.sb"),
        profiles
            .join("..")
            .join("sandbox-profiles")
            .join("agent.sb"),
        root,
    ] {
        refused(
            call(&layout, &profile, &home, &tmp, &project),
            "layout_profile_outside",
        );
    }
}

/// An agent home or temp folder outside the agents folder, equal to it, relative or
/// climbing out of it is refused before any build.
#[test]
fn agent_sandbox_refuses_agent_folders_outside_agents() {
    let folders = fixture();
    let layout = layout_at(&folders.root.join("base"));
    let (profile, home, tmp) = launch(&layout);
    let project = folders.root.join("project");
    let agents = layout.agents();
    for bad in [
        folders.root.join("outside"),
        agents.to_path_buf(),
        PathBuf::from("run/home"),
        agents.join("..").join("escaped"),
    ] {
        refused(
            call(&layout, &profile, &bad, &tmp, &project),
            "layout_agent_outside",
        );
        refused(
            call(&layout, &profile, &home, &bad, &project),
            "layout_agent_outside",
        );
    }
}

/// A plain file where a host folder or the state root's parent should be is refused.
#[test]
fn prepare_refuses_a_plain_file_in_place_of_a_folder() {
    let folders = fixture();
    let layout = layout_at(&folders.root.join("base"));
    assert_eq!(layout.prepare(), Ok(()));
    fs::remove_dir(layout.agents()).unwrap();
    fs::write(layout.agents(), "").unwrap();
    assert_eq!(layout.prepare(), Err("layout_folder_unsafe"));
    let other = fixture();
    let blocked = layout_at(&other.root.join("base"));
    let parent = blocked.state_root().parent().unwrap();
    fs::create_dir_all(parent.parent().unwrap()).unwrap();
    fs::write(parent, "").unwrap();
    assert_eq!(blocked.prepare(), Err("layout_folder_unsafe"));
}

/// A folder in the system temp folder that a row made, removed when dropped.
#[cfg(unix)]
struct Made(PathBuf);

#[cfg(unix)]
impl Drop for Made {
    /// Removes the folder if it is still there.
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Makes a private folder with one file in it. Input: the folder. Output: its guard.
#[cfg(unix)]
fn made(folder: PathBuf) -> Made {
    use std::os::unix::fs::DirBuilderExt;
    fs::DirBuilder::new().mode(0o700).create(&folder).unwrap();
    fs::write(folder.join("keep"), "").unwrap();
    Made(folder)
}

/// The callbacks act only inside the layout's agents folder or a run's short temp folder,
/// refuse a path or link out of it and leave it in place, and fail closed when no layout is
/// set.
#[test]
fn the_host_callbacks_refuse_paths_outside_their_folder() {
    let folders = fixture();
    let layout = layout_at(&folders.root.join("base"));
    assert_eq!(layout.prepare(), Ok(()));
    let run = layout.agents().join("run");
    let tmp = run.join("tmp");
    fs::create_dir_all(&tmp).unwrap();
    let outside = folders.root.join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("keep"), "").unwrap();
    assert!(in_agent_tmp_in(&layout, &tmp.join("x")));
    assert!(!in_agent_tmp_in(&layout, &run.join("home").join("x")));
    assert!(!in_agent_tmp_in(&layout, &outside.join("keep")));
    assert!(
        in_agent_tmp(&outside.join("keep")),
        "no layout set fails closed"
    );
    assert!(remove_agent_tree_in(&layout, &outside).is_err());
    let linked = run.join("linked");
    link(&outside, &linked);
    assert!(remove_agent_tree_in(&layout, &linked).is_err());
    assert!(
        remove_agent_tree(&run).is_err(),
        "no layout set fails closed"
    );
    assert!(outside.join("keep").is_file() && run.is_dir());
    #[cfg(unix)]
    {
        let home = run.join("home");
        fs::create_dir(&home).unwrap();
        let short = made(tmp_path(&home));
        assert!(in_agent_tmp_in(&layout, &short.0.join("keep")));
        let foreign = made(tmp_path(&outside.join("home")));
        assert!(remove_agent_tree_in(&layout, &foreign.0).is_err());
        assert!(foreign.0.join("keep").is_file());
        assert!(remove_agent_tree_in(&layout, &short.0).is_ok());
        assert!(!short.0.exists());
    }
    #[cfg(unix)]
    {
        use std::os::fd::AsFd;
        let opened = fs::File::open(&outside).unwrap();
        assert!(remove_home_entry_in(&layout, opened.as_fd(), "keep", "test_refused").is_err());
        assert!(remove_home_entry(opened.as_fd(), "keep", "test_refused").is_err());
        assert!(outside.join("keep").is_file());
    }
    #[cfg(windows)]
    assert_eq!(
        grants_folder_in(&layout).unwrap(),
        layout.state_root().join("boundary-grants")
    );
    let _scope = LayoutScope::enter(&layout);
    assert!(!in_agent_tmp(&outside.join("keep")));
}

/// Removing a run's folder removes a link planted in it as a link: what the link names
/// stays.
#[test]
fn the_tree_removal_never_follows_a_planted_link() {
    let folders = fixture();
    let layout = layout_at(&folders.root.join("base"));
    assert_eq!(layout.prepare(), Ok(()));
    let outside = folders.root.join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("keep"), "").unwrap();
    let run = layout.agents().join("run");
    let home = run.join("home");
    fs::create_dir_all(&home).unwrap();
    link(&outside, &home.join("out"));
    assert!(remove_agent_tree_in(&layout, &run).is_ok());
    assert!(fs::symlink_metadata(&run).is_err());
    assert!(outside.join("keep").is_file());
}

/// A folder with a file in it, then shut to the given mode, as Go leaves its module cache.
#[cfg(unix)]
fn shut(folder: &Path, mode: u32) {
    fs::create_dir_all(folder).unwrap();
    fs::write(folder.join("module"), "").unwrap();
    set_mode(folder, mode);
}

#[cfg(unix)]
fn set_mode(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt as _;
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

#[cfg(unix)]
fn mode_of(path: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt as _;
    fs::symlink_metadata(path).unwrap().permissions().mode() & 0o777
}

/// A run's folder goes also when its home holds folders an agent shut.
#[cfg(unix)]
#[test]
fn a_torn_down_run_leaves_no_folder_the_agent_shut() {
    let folders = fixture();
    let layout = layout_at(&folders.root.join("base"));
    assert_eq!(layout.prepare(), Ok(()));
    let _scope = LayoutScope::enter(&layout);
    for (name, mode) in [("read-only", 0o555), ("closed", 0o000)] {
        let run = layout.agents().join(name);
        let module = run.join("home/go/pkg/mod/example");
        shut(&module.join("inner"), mode);
        set_mode(&module, mode);
        let profile = layout.profiles().join(name);
        fs::write(&profile, "").unwrap();
        assert!(crate::sdk_exec::torn_down(&run, &profile), "{name}");
        assert!(fs::symlink_metadata(&run).is_err(), "{name}");
    }
}

/// Opening what an agent shut changes nothing a planted link or hard link names outside its home.
#[cfg(unix)]
#[test]
fn opening_a_shut_folder_changes_no_mode_outside_the_run() {
    let folders = fixture();
    let layout = layout_at(&folders.root.join("base"));
    assert_eq!(layout.prepare(), Ok(()));
    let outside = folders.root.join("outside");
    shut(&outside, 0o555);
    let file = folders.root.join("file");
    fs::write(&file, "").unwrap();
    set_mode(&file, 0o400);
    let run = layout.agents().join("run");
    let home = run.join("home");
    fs::create_dir_all(home.join("shut")).unwrap();
    link(&outside, &home.join("shut/linked"));
    fs::hard_link(&file, home.join("shut/pinned")).unwrap();
    set_mode(&home.join("shut"), 0o555);
    assert!(remove_agent_tree_in(&layout, &run).is_ok());
    assert!(fs::symlink_metadata(&run).is_err());
    assert_eq!((mode_of(&outside), mode_of(&file)), (0o555, 0o400));
    assert!(outside.join("module").is_file());
    set_mode(&outside, 0o700);
}

/// What is set aside of the tool caches goes also with folders an agent shut.
#[cfg(target_os = "macos")]
#[test]
fn a_set_aside_cache_with_shut_folders_is_removed() {
    use std::os::fd::AsFd as _;
    let folders = fixture();
    let layout = layout_at(&folders.root.join("base"));
    assert_eq!(layout.prepare(), Ok(()));
    let _scope = LayoutScope::enter(&layout);
    let caches = layout.state_root().join(kernel_sandbox::tool_cache::FOLDER);
    shut(&caches.join(".removed-1/go/inner"), 0o555);
    set_mode(&caches.join(".removed-1/go"), 0o000);
    let opened = fs::File::open(&caches).unwrap();
    assert_eq!(
        super::remove_cache_entry(opened.as_fd(), ".removed-1", "test_refused"),
        Ok(())
    );
    assert!(fs::symlink_metadata(caches.join(".removed-1")).is_err());
}

/// Removing an entry of an agent home never follows a link: a link planted in the entry, or
/// the entry itself as a link, goes as that link, and what it names stays.
#[cfg(unix)]
#[test]
fn the_home_entry_removal_never_follows_a_planted_link() {
    use std::os::fd::AsFd;
    let folders = fixture();
    let layout = layout_at(&folders.root.join("base"));
    assert_eq!(layout.prepare(), Ok(()));
    let outside = folders.root.join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("keep"), "").unwrap();
    let home = layout.agents().join("run").join("home");
    fs::create_dir_all(home.join("entry")).unwrap();
    link(&outside, &home.join("entry").join("out"));
    link(&outside, &home.join("linked"));
    let opened = fs::File::open(&home).unwrap();
    assert_eq!(
        remove_home_entry_in(&layout, opened.as_fd(), "entry", "test_refused"),
        Ok(())
    );
    assert_eq!(
        remove_home_entry_in(&layout, opened.as_fd(), "linked", "test_refused"),
        Ok(())
    );
    assert!(fs::symlink_metadata(home.join("entry")).is_err());
    assert!(fs::symlink_metadata(home.join("linked")).is_err());
    assert!(outside.join("keep").is_file() && home.is_dir());
}

/// What is removed, opened up or moved below a named pipe in the place of its folder is an error at
/// once, never a wait for the other end.
#[cfg(unix)]
#[test]
fn no_work_below_a_pipe_in_the_place_of_a_folder_waits() {
    use crate::plain_file::pipes::{pipe, soon};
    let folders = fixture();
    let root = folders.root.canonicalize().unwrap();
    pipe(&root.join("pipe"));
    fs::create_dir(root.join("kept")).unwrap();
    let errors = soon(move || {
        let below = root.join("pipe/entry");
        [
            super::remove_folder(&below),
            super::open_up(&below),
            super::move_folder(&below, &root.join("moved")),
            super::move_folder(&root.join("kept"), &below),
        ]
        .map(|done| done.map_err(|error| error.kind()))
    });
    assert_eq!(errors, [Err(std::io::ErrorKind::NotADirectory); 4]);
}

/// The removal walk takes one plain entry name relative to its folder, never a path.
#[cfg(unix)]
#[test]
#[should_panic(expected = "one plain entry name")]
fn the_removal_walk_asserts_one_plain_name() {
    use std::os::fd::AsFd;
    let folders = fixture();
    let opened = fs::File::open(&folders.root).unwrap();
    let mut left = 8;
    let _ = remove_below(opened.as_fd(), c"a/b", 0, &mut left);
}

/// A folder name holding the given bytes, which need not be UTF-8. Inputs: the parent and
/// the bytes. Output: the path.
#[cfg(unix)]
fn byte_named(parent: &Path, bytes: &[u8]) -> PathBuf {
    use std::os::unix::ffi::OsStringExt;
    parent.join(OsString::from_vec(bytes.to_vec()))
}

/// Retained roots whose names differ only in bytes that are not UTF-8 stay two roots, and
/// the same native root named twice stays one.
#[cfg(unix)]
#[test]
fn retained_roots_differing_in_non_utf8_bytes_stay_apart() {
    let folders = fixture();
    let base = byte_named(&folders.root, b"h\xff");
    let own = vendor(&base).join("engine");
    let other = vendor(&byte_named(&folders.root, b"h\xfe")).join("engine");
    let vars = [(BASE, os(&base)), ("CRAZYAGENT_HOME", os(&other))];
    let layout = HostLayout::from_env(env(&vars)).unwrap();
    assert!(
        layout.retained().contains(&other),
        "the override under h<FE> is retained"
    );
    assert!(
        layout.retained().contains(&own),
        "the default root under h<FF> is retained"
    );
    let vars = [(BASE, os(&base)), ("CRAZYAGENT_HOME", os(&own))];
    let layout = HostLayout::from_env(env(&vars)).unwrap();
    assert_eq!(
        layout
            .retained()
            .iter()
            .filter(|root| **root == own)
            .count(),
        1,
        "the same native root named twice is kept once"
    );
}

/// A state root is not judged inside a retained root whose name differs from its own only
/// in bytes that are not UTF-8.
#[cfg(unix)]
#[test]
fn a_state_root_is_not_inside_a_root_differing_in_non_utf8_bytes() {
    let folders = fixture();
    let base = byte_named(&folders.root, b"h\xff");
    let other = vendor(&byte_named(&folders.root, b"h\xfe"));
    let vars = [(BASE, os(&base)), ("CRAZYAGENT_HOME", os(&other))];
    assert!(
        HostLayout::from_env(env(&vars)).is_ok(),
        "a state root under h<FF> is not inside vendor(h<FE>)"
    );
}

/// Retained roots whose Windows names differ only in unpaired surrogates stay two roots,
/// and a state root is not judged inside a root that differs from it only in such units.
#[cfg(windows)]
#[test]
fn retained_roots_differing_in_unpaired_surrogates_stay_apart() {
    use std::os::windows::ffi::OsStringExt;
    let folders = fixture();
    let named = |unit: u16| {
        folders
            .root
            .join(OsString::from_wide(&[u16::from(b'h'), unit]))
    };
    let base = named(0xD800);
    let own = vendor(&base).join("engine");
    let other = vendor(&named(0xDC00)).join("engine");
    let vars = [(BASE, os(&base)), ("CRAZYAGENT_HOME", os(&other))];
    let layout = HostLayout::from_env(env(&vars)).unwrap();
    assert!(
        layout.retained().contains(&own),
        "the default root under h<D800> is retained"
    );
    let vars = [
        (BASE, os(&base)),
        ("CRAZYAGENT_HOME", os(&vendor(&named(0xDC00)))),
    ];
    assert!(
        HostLayout::from_env(env(&vars)).is_ok(),
        "a state root under h<D800> is not inside vendor(h<DC00>)"
    );
}

/// The agent home path the profile rule rows spell.
#[cfg(unix)]
const RULE_HOME: &str = "/agents/run/home";

/// Profile hooks with the given pinned entries in place of the host's. Input: the pinned
/// entries. Output: the hooks.
#[cfg(unix)]
fn pinned_hooks(pinned: fn() -> Vec<String>) -> &'static ProfileHooks {
    Box::leak(Box::new(ProfileHooks {
        pinned_entries: pinned,
        ..HOST_HOOKS
    }))
}

/// The host's pinned entries without one name. Input: the name. Output: the rest.
#[cfg(unix)]
fn pinned_without(name: &str) -> Vec<String> {
    let mut pinned = (HOST_HOOKS.pinned_entries)();
    pinned.retain(|entry| entry != name);
    pinned
}

/// Whether a profile rule writer panics for some hooks. Inputs: the writer and the hooks.
/// Output: the answer.
#[cfg(unix)]
fn writer_panics(writer: fn(&ProfileHooks, &Path) -> String, hooks: &'static ProfileHooks) -> bool {
    std::panic::catch_unwind(|| writer(hooks, Path::new(RULE_HOME))).is_err()
}

/// The host's pinned entries are the folders and links the profile rules require: both rule
/// writers accept them, and each writer refuses them with a required name left out.
#[cfg(unix)]
#[test]
fn the_pinned_entries_meet_the_profile_asserts() {
    use kernel_sandbox::profile::seatbelt::{agent_config_denies, launch_denies};
    assert_eq!(
        (HOST_HOOKS.pinned_entries)(),
        [
            "Library",
            ".cargo",
            ".cargo/registry",
            ".cargo/git",
            ".config"
        ]
    );
    let home = Path::new(RULE_HOME);
    assert!(!launch_denies(&HOST_HOOKS, home).is_empty());
    assert!(!agent_config_denies(&HOST_HOOKS, home).is_empty());
    assert!(writer_panics(
        launch_denies,
        pinned_hooks(|| pinned_without("Library"))
    ));
    assert!(writer_panics(
        launch_denies,
        pinned_hooks(|| pinned_without(".cargo/registry"))
    ));
    assert!(writer_panics(
        launch_denies,
        pinned_hooks(|| pinned_without(".config"))
    ));
    assert!(writer_panics(
        agent_config_denies,
        pinned_hooks(|| pinned_without(".cargo"))
    ));
}

/// Each entry the host keeps in an agent home gets its own flag and ACL deny, and an empty
/// list would leave that deny with no filter, so it would cover every path.
#[cfg(unix)]
#[test]
fn the_kept_entries_each_get_a_flags_deny() {
    use kernel_sandbox::profile::seatbelt::agent_config_denies;
    const FLAGS: &str = "(deny file-write-flags file-write-acl";
    assert_eq!(
        (HOST_HOOKS.kept_entries)(),
        [HOST_HOOKS.launch_state, HOST_HOOKS.launch_lock]
    );
    let home = Path::new(RULE_HOME);
    let text = agent_config_denies(&HOST_HOOKS, home);
    let flags = text.split(FLAGS).nth(1).unwrap();
    assert_eq!(flags.matches("(regex #\"^/").count(), 2);
    let bare: &'static ProfileHooks = Box::leak(Box::new(ProfileHooks {
        kept_entries: Vec::new,
        ..HOST_HOOKS
    }));
    assert!(agent_config_denies(bare, home).contains(&format!("{FLAGS})\n")));
}

/// A state root whose agents folder holds more run folders than one runtime folder may
/// list still guards: it is a plain record folder; without that it would be refused.
#[cfg(unix)]
#[test]
fn a_launch_still_builds_with_1025_run_folders() {
    use kernel_sandbox::engine_root::EngineRoot;
    use kernel_sandbox::profile::{ProfileHooks, ProjectSandbox};
    let folders = fixture();
    let layout = layout_at(&folders.root.join("base"));
    assert_eq!(layout.prepare(), Ok(()));
    for run in 0..1025 {
        fs::create_dir(layout.agents().join(format!("run-{run}"))).unwrap();
    }
    let run = layout.agents().join("run-0");
    let (home, tmp) = (run.join("home"), run.join("tmp"));
    let project = folders.root.join("project");
    for folder in [&home, &tmp, &project] {
        fs::create_dir_all(folder).unwrap();
    }
    let database = layout.state_root().join("engine.db");
    fs::write(&database, "").unwrap();
    let engine = EngineRoot::of_database(&database).unwrap();
    let built = ProjectSandbox::new(&HOST_HOOKS, &project, &home, &tmp, SandboxNetwork::Open)
        .and_then(|sandbox| sandbox.guard_engine(&engine));
    assert!(built.is_ok(), "{:?}", built.err());
    let unlisted: &'static ProfileHooks = Box::leak(Box::new(ProfileHooks {
        plain_record_folders: &[],
        ..HOST_HOOKS
    }));
    let full = ProjectSandbox::new(unlisted, &project, &home, &tmp, SandboxNetwork::Open)
        .and_then(|sandbox| sandbox.guard_engine(&engine))
        .err();
    let line = kernel_sandbox::lines::engine_folder_full_line("agents");
    assert!(
        matches!(&full, Some(SandboxError::Invalid(reason)) if *reason == line),
        "{full:?}"
    );
}

/// Recording a second, different layout in the same cell is a bug and panics.
#[test]
#[should_panic(expected = "one host layout per process")]
fn recording_a_second_host_layout_panics() {
    let folders = fixture();
    let first = layout_at(&folders.root.join("a"));
    let second = layout_at(&folders.root.join("b"));
    let cell = OnceLock::new();
    assert_eq!(*record_in(&cell, first.clone()), first);
    record_in(&cell, second);
}

/// The entry point panics when the hooks read another layout than the one it is given.
#[test]
#[should_panic(expected = "the hooks read the layout given")]
fn agent_sandbox_panics_when_the_hook_layout_differs() {
    let folders = fixture();
    let first = layout_at(&folders.root.join("a"));
    let second = layout_at(&folders.root.join("b"));
    let _scope = LayoutScope::enter(&first);
    let (profile, home, tmp) = launch(&second);
    let _ = call(
        &second,
        &profile,
        &home,
        &tmp,
        &folders.root.join("project"),
    );
}

/// The host's finding seed finds a program the system ships by its name in the system
/// folder: `env` in `/usr/bin` on Unix, `where.exe` in `System32` on Windows.
#[test]
fn the_host_finding_seed_resolves_a_real_program() {
    let folders = fixture();
    let layout = layout_at(&folders.root.join("base"));
    let _scope = LayoutScope::enter(&layout);
    let (folder, name) = if cfg!(windows) {
        let root = std::env::var_os("SystemRoot").expect("Windows names its system folder");
        (PathBuf::from(root).join("System32"), "where.exe")
    } else {
        (PathBuf::from("/usr/bin"), "env")
    };
    let real = fs::canonicalize(folder.join(name)).expect("the system program is there");
    let places = Places::new(vec![folder], None, host_finding_seed(&layout));
    let found = finding::resolve(name, &places).map(|found| found.program);
    assert_eq!(
        found.as_ref().ok(),
        Some(&real),
        "the host finding seed resolves {name}: {found:?}"
    );
}

/// The first instance lock makes the state root and its lock file, and a second lock on the
/// same state root is refused while the first is held.
#[test]
fn a_second_instance_lock_on_one_state_root_is_refused() {
    let folders = fixture();
    let layout = layout_at(&folders.root.join("base"));
    assert!(!instance_held(layout.state_root()));
    assert!(!layout.state_root().exists(), "asking makes nothing");
    let held = layout.lock_instance().expect("the first lock is taken");
    assert!(layout.state_root().is_dir());
    assert!(layout.state_root().join(INSTANCE_LOCK).is_file());

    assert_eq!(layout.lock_instance().err(), Some("host_already_running"));
    assert!(instance_held(layout.state_root()));

    drop(held);
    assert!(!instance_held(layout.state_root()));
}

/// The instance lock is taken again once its holder drops, and its file stays on disk.
#[test]
fn the_instance_lock_is_taken_again_once_its_holder_drops() {
    let folders = fixture();
    let layout = layout_at(&folders.root.join("base"));
    let first = layout.lock_instance().expect("the first lock is taken");
    let path = layout.state_root().join(INSTANCE_LOCK);
    drop(first);
    assert!(path.is_file());

    let again = layout.lock_instance();

    assert!(again.is_ok(), "{:?}", again.err());
    assert!(path.is_file());
}

/// An instance lock file that is a link is refused, as a link it is left in place and what
/// it names keeps its bytes.
#[cfg(unix)]
#[test]
fn a_linked_instance_lock_file_is_refused_and_its_target_kept() {
    let folders = fixture();
    let layout = layout_at(&folders.root.join("base"));
    assert_eq!(layout.prepare(), Ok(()));
    let target = folders.root.join("target");
    fs::write(&target, b"kept").unwrap();
    let path = layout.state_root().join(INSTANCE_LOCK);
    std::os::unix::fs::symlink(&target, &path).unwrap();

    assert_eq!(layout.lock_instance().err(), Some("host_lock_failed"));

    assert_eq!(fs::read(&target).unwrap(), b"kept");
    assert!(
        fs::symlink_metadata(&path)
            .unwrap()
            .file_type()
            .is_symlink()
    );
}

/// A state root any group or other may use is refused before any lock file is made.
#[cfg(unix)]
#[test]
fn a_shared_state_root_is_refused_before_any_lock_file_is_made() {
    use std::os::unix::fs::PermissionsExt;
    let folders = fixture();
    let layout = layout_at(&folders.root.join("base"));
    fs::create_dir_all(layout.state_root()).unwrap();
    fs::set_permissions(layout.state_root(), fs::Permissions::from_mode(0o755)).unwrap();

    assert_eq!(layout.lock_instance().err(), Some("layout_folder_unsafe"));

    assert!(fs::symlink_metadata(layout.state_root().join(INSTANCE_LOCK)).is_err());
}

#[cfg(unix)]
#[test]
fn hook_folders_sit_in_the_owners_home_outside_every_cleaned_place() {
    let Fixture { _temp, root } = fixture();
    let layout = layout_at(&root);
    let expected = if cfg!(target_os = "macos") {
        root.join("Library/CrazyAgent-hooks")
    } else {
        root.join(".local/state/crazyagent-hooks")
    };
    assert_eq!(layout.hooks_root(), expected);
    let state = root.join("state");
    let moved = HostLayout::from_env(env(&[(BASE, os(&root)), ("XDG_STATE_HOME", os(&state))]));
    let expected = if cfg!(target_os = "macos") {
        expected
    } else {
        state.join("crazyagent-hooks")
    };
    assert_eq!(moved.unwrap().hooks_root(), expected);
}

/// The access list of a file or folder, its inherited marks off.
#[cfg(windows)]
fn list_of(path: &Path) -> Vec<u8> {
    use crazyagent_win_sandbox::private;
    use std::os::windows::fs::OpenOptionsExt as _;
    const OPENS_A_FOLDER: u32 = 0x0200_0000;
    let opened = fs::OpenOptions::new()
        .read(true)
        .custom_flags(OPENS_A_FOLDER)
        .open(path)
        .unwrap();
    let list = private::facts(&opened).unwrap().list.unwrap();
    private::uninherited(&list).unwrap()
}

/// The list of a file or folder nobody but its owner and the system has rights to.
#[cfg(windows)]
fn owners(folder: bool) -> Vec<u8> {
    use crazyagent_win_sandbox::private;
    private::list(&private::user_sid().unwrap(), folder)
}

/// What a list allows beyond the owner's and the system's entries: each entry's account and
/// rights.
#[cfg(windows)]
fn beyond_owners(path: &Path, folder: bool) -> Vec<(Vec<u8>, u32)> {
    use crazyagent_win_sandbox::dacl;
    let owners = owners(folder);
    let owners = dacl::entries(&owners).unwrap();
    let list = list_of(path);
    dacl::entries(&list)
        .unwrap()
        .iter()
        .filter(|entry| owners.iter().all(|owner| owner.sid != entry.sid))
        .map(|entry| {
            assert!(entry.allows);
            (entry.sid.to_vec(), entry.mask)
        })
        .collect()
}

#[cfg(windows)]
#[test]
fn a_runs_hooks_file_is_read_by_its_agents_box_and_never_changed_by_it() {
    use crazyagent_win_sandbox::profile::{BoundaryProfile, Guard, Guarded};
    use crazyagent_win_sandbox::{container_sid, plan, release_run};
    const CONTAINER: &str = "crazyagent.test.hooks.read";

    let user = std::env::var_os("USERPROFILE").unwrap();
    let top = tempfile::tempdir_in(user).unwrap();
    let root = kernel_sandbox::paths::canonical(top.path()).unwrap();
    let layout = layout_at(&root);
    let [project, tmp, grants] = ["project", "tmp", "grants"].map(|name| root.join(name));
    for folder in [&project, &tmp, &grants] {
        fs::create_dir_all(folder).unwrap();
    }
    let home = root.join("run-1").join("home");
    let folder = layout.make_hook_folder(&home).unwrap();
    assert_eq!(layout.make_hook_folder(&home), Err(NoHookFolder::Unsafe));
    write_hooks(&folder, "kept").unwrap();
    let file = folder.join("hooks").join("hooks.json");
    assert_eq!(list_of(&folder), owners(true));
    assert_eq!(list_of(&file), owners(false));
    let closed = list_of(layout.hooks_root());
    let other = layout
        .make_hook_folder(&root.join("run-2").join("home"))
        .unwrap();
    write_hooks(&other, "another run's").unwrap();

    let text = |path: &Path| path.to_str().unwrap().to_owned();
    let inside = |path: &Path| {
        let below = path.strip_prefix(&root).unwrap();
        text(&Path::new("..").join(below))
    };
    let words = BoundaryProfile {
        container: CONTAINER.to_owned(),
        capabilities: Vec::new(),
        read_roots: vec![text(&folder)],
        opened: vec![text(&folder)],
        write_roots: vec![text(&project), text(&tmp)],
        guarded: vec![Guarded {
            path: text(layout.hooks_root()),
            guard: Guard::Hidden,
        }],
        active_processes: 32,
        grants: text(&grants),
        project: None,
    };
    let profile = root.join("agent.profile");
    fs::write(&profile, words.encode().unwrap()).unwrap();
    let tests = std::env::current_exe().unwrap();
    let helper = tests
        .parent()
        .and_then(Path::parent)
        .unwrap()
        .join("crazyagent-win-boundary.exe");
    assert!(helper.is_file(), "build crazyagent-win-boundary first");
    let shell = std::env::var("SystemRoot").unwrap() + r"\System32\cmd.exe";
    let boxed = |line: String| {
        std::process::Command::new(&helper)
            .arg("--profile")
            .arg(&profile)
            .args(["--", &shell, "/d", "/q", "/c", &line])
            .current_dir(&project)
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap()
    };

    let read = boxed(format!("type {}", inside(&file)));
    assert!(read.status.success(), "{read:?}");
    assert_eq!(String::from_utf8_lossy(&read.stdout).trim(), "kept");
    let others = other.join("hooks").join("hooks.json");
    let unread = boxed(format!("type {}", inside(&others)));
    assert!(!unread.status.success(), "{unread:?}");
    assert!(unread.stdout.is_empty(), "{unread:?}");
    let added = folder.join("hooks").join("added");
    for target in [&file, &added] {
        let written = boxed(format!("echo changed>{}", inside(target)));
        assert!(!written.status.success(), "{written:?}");
    }
    boxed(format!("del /q {}", inside(&file)));
    assert_eq!(fs::read_to_string(&file).unwrap(), "kept");
    assert!(!added.exists());

    let agent = container_sid(CONTAINER).unwrap();
    for (path, is_folder) in [(&folder, true), (&file, false)] {
        let given = beyond_owners(path, is_folder);
        assert!(!given.is_empty(), "{path:?}");
        for (sid, rights) in given {
            assert_eq!((&sid, rights), (&agent, plan::READ_EXECUTE), "{path:?}");
        }
    }
    assert_eq!(beyond_owners(&other, true), []);
    assert_eq!(beyond_owners(&others, false), []);

    release_run(&profile, std::time::Duration::from_secs(60)).unwrap();
    assert_eq!(list_of(&folder), owners(true));
    assert_eq!(list_of(&file), owners(false));
    assert_eq!(list_of(layout.hooks_root()), closed);
}

#[cfg(unix)]
#[test]
fn a_hook_folder_is_made_only_where_every_part_is_the_owners_own_folder() {
    use std::os::unix::fs::PermissionsExt;
    let Fixture { _temp, root } = fixture();
    let owner = root.join("owner");
    fs::create_dir(&owner).unwrap();
    let layout = layout_at(&owner);
    let home = root.join("run-1/home");
    let made = layout.make_hook_folder(&home).unwrap();
    for folder in [layout.hooks_root(), &made] {
        let mode = fs::metadata(folder).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700, "{folder:?}");
    }
    assert_eq!(layout.make_hook_folder(&home), Err(NoHookFolder::Unsafe));

    let next = root.join("run-2/home");
    fs::set_permissions(layout.hooks_root(), PermissionsExt::from_mode(0o750)).unwrap();
    assert_eq!(layout.make_hook_folder(&next), Err(NoHookFolder::Unsafe));
    assert_eq!(layout.hook_leftovers(8), Vec::<String>::new());

    let moved = root.join("moved");
    fs::rename(layout.hooks_root(), &moved).unwrap();
    fs::set_permissions(&moved, PermissionsExt::from_mode(0o700)).unwrap();
    link(&moved, layout.hooks_root());
    assert_eq!(layout.make_hook_folder(&next), Err(NoHookFolder::Unsafe));

    let linked = root.join("linked");
    link(&owner, &linked);
    let through = layout_at(&linked);
    assert_eq!(through.make_hook_folder(&next), Err(NoHookFolder::Unsafe));
    assert_eq!(fs::read_dir(&moved).unwrap().count(), 1);
}

#[cfg(unix)]
#[test]
fn the_start_sweep_removes_only_this_hosts_hook_folders() {
    let Fixture { _temp, root } = fixture();
    let layout = layout_at(&root);
    layout.prepare().unwrap();
    let _scope = LayoutScope::enter(&layout);
    let made = layout
        .make_hook_folder(&layout.agents().join("7-1/home"))
        .unwrap();
    fs::write(made.join("script"), "value").unwrap();
    let others = ["0000000000000000-7-1", "notes", "7-1"];
    let others = others.map(|name| layout.hooks_root().join(name));
    let mine_but_no_run = made.with_file_name(format!(
        "{}-notes",
        made.file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .split('-')
            .next()
            .unwrap()
    ));
    for folder in others.iter().chain([&mine_but_no_run]) {
        fs::create_dir(folder).unwrap();
    }

    assert_eq!(crate::sdk_exec::sweep_leftovers(&layout), 1);

    assert!(!made.exists());
    for folder in others.iter().chain([&mine_but_no_run]) {
        assert!(folder.is_dir(), "{folder:?}");
    }
}

/// macOS and Linux open a project shell, and Windows says that terminals are not there, whether or
/// not its agents are built.
#[test]
fn this_build_answers_for_a_project_shell() {
    let expected = match cfg!(windows) {
        true => Some("terminal_unserved"),
        false => None,
    };
    assert_eq!(shell_unserved(), expected);
}

/// The owner's own shell is started only where the system lists it and the sandbox opens it, then
/// the account's, then bash, then sh.
#[cfg(unix)]
#[test]
fn a_project_terminal_starts_the_owners_shell_or_a_named_one() {
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().canonicalize().unwrap();
    let made = |name: &str| {
        let shell = folder.join(name);
        fs::write(&shell, "").unwrap();
        shell
    };
    let (own, account, closed) = (made("own"), made("account"), made("closed"));
    let gone = folder.join("gone");
    let (bash, sh) = (PathBuf::from("/bin/bash"), PathBuf::from("/bin/sh"));
    let listed = [&own, &account, &closed, &gone].map(Clone::clone);
    let picked = |owners: &[&PathBuf], listed: &[PathBuf]| {
        let owners = owners.iter().map(|shell| (*shell).clone());
        super::shell::shell_that_runs(owners, listed, |real| !real.ends_with("closed"))
            .map(|started| started.shell)
    };

    assert_eq!(picked(&[&own, &account], &listed), Some(own.clone()));
    assert_eq!(picked(&[&account], &listed), Some(account.clone()));
    for lost in [&closed, &gone] {
        assert_eq!(picked(&[lost, &account], &listed), Some(account.clone()));
        assert_eq!(picked(&[lost], &listed), Some(bash.clone()));
    }
    assert_eq!(
        picked(&[&PathBuf::from("own")], &[PathBuf::from("own")]),
        Some(bash.clone())
    );
    assert_eq!(picked(&[&own], &[]), Some(bash));
    let only_sh = super::shell::shell_that_runs([own], &[], |real| {
        Some(real) == sh.canonicalize().ok().as_deref()
    });
    assert!(only_sh.is_some());
    assert_eq!(super::shell::shell_that_runs([], &listed, |_| false), None);
}

/// A terminal that starts another shell than the owner's says which one and why, on one line, and
/// one that starts the owner's says nothing.
#[cfg(unix)]
#[test]
fn a_terminal_names_a_shell_that_is_not_the_owners_with_the_reason() {
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().canonicalize().unwrap();
    let made = |name: &str| {
        let shell = folder.join(name);
        fs::write(&shell, "").unwrap();
        shell
    };
    let (own, unlisted, closed) = (made("own"), made("unlisted"), made("closed"));
    let gone = folder.join("gone\u{1b}[2J");
    let listed = [&own, &closed, &gone].map(Clone::clone);
    let said = |owners: &[&PathBuf]| {
        let owners = owners.iter().map(|shell| (*shell).clone());
        super::shell::shell_that_runs(owners, &listed, |real| !real.ends_with("closed"))
            .expect("a shell")
            .notice
    };
    assert_eq!(said(&[&own]), None);
    assert_eq!(said(&[&own, &closed]), None);
    let at = |name: &str| folder.join(name).display().to_string();
    for (first, why) in [
        (
            &unlisted,
            format!(
                "not your own {}, because it isn't in /etc/shells, the list of this computer's \
                 login shells. Add it there.",
                at("unlisted")
            ),
        ),
        (
            &gone,
            format!(
                "not your own {}, because there is no such program. Choose another login shell \
                 for your account.",
                at("gone?[2J")
            ),
        ),
        (
            &closed,
            format!(
                "not your own {}, because the sandbox can't open it. Use one that your system \
                 installed.",
                at("closed")
            ),
        ),
    ] {
        let line = |shell: &str| Some(format!("This terminal runs {shell}, {why}"));
        assert_eq!(said(&[first]), line("/bin/bash"));
        assert_eq!(said(&[first, &own]), line(&at("own")));
    }
    let unnamed = "This terminal runs /bin/bash, because your account names no login shell.";
    assert_eq!(said(&[]).as_deref(), Some(unnamed));
}
