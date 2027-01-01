#[cfg(windows)]
use super::windows::npm_env as base_env;
use super::{HOST_TARGET, IGNORE_SCRIPTS, Ran, Recipe, UNPINNED};
use crate::layout::{self, HostLayout, SetupFolders};
use kernel_processes::install::{self as kernel_install, InstallPaths, InstallResult, Step, Verb};
use std::ffi::OsString;
#[cfg(unix)]
use std::fs::{self, File};
use std::path::Path;
use std::time::{Duration, Instant};

/// No layout is recorded, so the executor has no state root.
const LAYOUT_UNRECORDED: &str = "install_layout_unrecorded";

/// An update of a package that is not in the 2.5 harness prefix.
pub(super) const NOT_INSTALLED_HERE: &str = "installer_not_installed_here";

/// The pinned Node's npm is absent or does not resolve inside the pinned Node folder.
pub(super) const NODE_MISSING: &str = "install_node_missing";

/// The prefix lock file cannot be made, checked or held.
const LOCK_FAILED: &str = "install_lock_failed";

/// The longest one npm run may take before its process group is stopped.
pub(super) const NPM_LIMIT: Duration = Duration::from_secs(15 * 60);

/// The longest one holder of the prefix lock may run programs for.
const LONGEST_HOLD: Duration = {
    let archive = super::archive::LONGEST;
    #[cfg(unix)]
    let tool = super::uv_tool::LONGEST;
    #[cfg(windows)]
    let tool = super::windows::TOOL_LONGEST;
    longer(longer(archive, tool), NPM_LIMIT)
};

/// How much longer than its programs a holder may take to check, place and clear its files.
const PLACING: Duration = Duration::from_secs(5 * 60);

/// The longest wait for the prefix lock: one holder's whole install.
const LOCK_WAIT: Duration = LONGEST_HOLD.saturating_add(PLACING);

/// The first and the longest pause between two tries of the prefix lock.
const LOCK_PAUSE_MIN: Duration = Duration::from_millis(10);
const LOCK_PAUSE_MAX: Duration = Duration::from_millis(500);

/// The longest the Rosetta read may take.
#[cfg(target_os = "macos")]
const SYSCTL_LIMIT: Duration = Duration::from_secs(1);

/// The program that reports whether this process runs under Rosetta.
#[cfg(target_os = "macos")]
const SYSCTL: &str = "/usr/sbin/sysctl";

/// The Claude Code wrapper package, the only one whose install ends with a placement.
pub(super) const CLAUDE_PACKAGE: &str = "@anthropic-ai/claude-code";

/// The Codex package.
pub(super) const CODEX_PACKAGE: &str = "@openai/codex";

const fn longer(one: Duration, other: Duration) -> Duration {
    if one.as_secs() > other.as_secs() {
        one
    } else {
        other
    }
}

/// The executor behind `InstallCaps::HOST`: runs one pinned npm install or update of a
/// harness CLI with package scripts off, from a fixed environment, in the prefix under the
/// recorded state root, and for Claude Code places its native binary after a successful
/// run. On Windows each tool has a folder of its own, put in place whole. Nothing from the call,
/// the process environment or npm's output names a path.
///
/// # Errors
///
/// `install_layout_unrecorded` with no recorded layout, `installer_unavailable` on Windows for
/// what is not installed there, `installer_unpinned` for any recipe the pins do not give,
/// `install_setup_unsafe`, `install_uv_missing` for a Python tool without the app's own uv,
/// `install_node_missing`, `installer_not_installed_here` for an update of a package that is
/// not in the prefix, `install_lock_failed`, the run's own code, an `install_native_*`
/// code from the placement, or on Windows `install_in_use` while a program of the tool runs.
pub(crate) fn pinned(recipe: &Recipe) -> Result<Ran, &'static str> {
    let layout = layout::installed_layout().ok_or(LAYOUT_UNRECORDED)?;
    #[cfg(windows)]
    {
        run_on(&layout, HOST_TARGET, recipe)
    }
    #[cfg(unix)]
    {
        run_on(&layout, HOST_TARGET, host_translated(HOST_TARGET), recipe)
    }
}

/// The remover behind `InstallCaps::HOST`: takes away one tool the app installed in a folder
/// of its own, under the setup lock. Input: the tool's package. Output: what was done.
///
/// # Errors
///
/// `install_layout_unrecorded` with no recorded layout, `installer_unavailable` on Windows for
/// anything but PowerShell, context-mode and the Python tools, `installer_unpinned` for any other package,
/// `install_setup_unsafe`, `install_lock_failed`, `install_store_unavailable` when the tool stayed
/// or, but on Windows, a file of it, or on Windows `install_in_use` while a program of it runs.
pub(crate) fn removed(package: &str) -> Result<Ran, &'static str> {
    let layout = layout::installed_layout().ok_or(LAYOUT_UNRECORDED)?;
    #[cfg(windows)]
    {
        let tool = installers::tool_pin(package);
        let folder = if package == super::programs::POWERSHELL {
            super::windows::POWERSHELL_FOLDER
        } else if package == installers::CONTEXT_MODE.package {
            super::context_mode::SHELF
        } else {
            tool.ok_or(installers::UNAVAILABLE)?.id
        };
        let setup = layout.setup();
        setup.prepare()?;
        let _lock = PrefixLock::take(&setup.prefix_lock)?;
        match tool {
            Some(pin) => super::windows::remove_tool(&setup.setup, pin)?,
            None => super::windows::remove(&setup.setup, folder)?,
        }
        Ok(Ran {
            code: 0,
            output: b"removed".to_vec(),
            env: Vec::new(),
        })
    }
    #[cfg(unix)]
    {
        remove_on(&layout, package)
    }
}

/// Removes one tool with a given layout; [`removed`] passes the host's own.
#[cfg(unix)]
pub(super) fn remove_on(layout: &HostLayout, package: &str) -> Result<Ran, &'static str> {
    let pin = installers::tool_pin(package);
    if pin.is_none() && package != installers::CONTEXT_MODE.package {
        return Err(UNPINNED);
    }
    let setup = layout.setup();
    setup.prepare()?;
    let _lock = PrefixLock::take(&setup.prefix_lock)?;
    match pin {
        Some(pin) => super::uv_tool::remove(&setup, pin)?,
        None => super::context_mode::remove(&setup)?,
    }
    Ok(Ran {
        code: 0,
        output: b"removed".to_vec(),
        env: Vec::new(),
    })
}

/// Which CLI a recipe names and whether the pins give exactly this recipe on a target.
/// Inputs: the recipe and the target triple. Output: the CLI and its package, or the
/// refusal.
fn pinned_cli(
    recipe: &Recipe,
    target: &str,
) -> Result<(installers::Installer, Verb), &'static str> {
    let Recipe::NpmGlobal { package, verb, .. } = recipe else {
        return Err(UNPINNED);
    };
    let cli = match package.as_str() {
        CLAUDE_PACKAGE => installers::Installer::ClaudeCode,
        CODEX_PACKAGE => installers::Installer::Codex,
        _ => return Err(UNPINNED),
    };
    let want = installers::recipe(cli, *verb, target)?;
    if want != *recipe {
        return Err(UNPINNED);
    }
    Ok((cli, *verb))
}

/// How the npm of the pinned Node is started, before npm's own words. Input: the setup folders.
/// Output: as [`super::windows::npm`].
#[cfg(windows)]
pub(super) fn pinned_npm(setup: &SetupFolders) -> Result<Step, &'static str> {
    super::windows::npm(&setup.setup)
}

/// How the npm of the pinned Node is started, before npm's own words: its path under the setup
/// folder, when that folder is a real directory and the path resolves to a file inside it.
/// Input: the setup folders. Output: the step, or `install_node_missing`.
#[cfg(unix)]
pub(super) fn pinned_npm(setup: &SetupFolders) -> Result<Step, &'static str> {
    let folder = fs::symlink_metadata(&setup.node).map_err(|_| NODE_MISSING)?;
    if !folder.file_type().is_dir() {
        return Err(NODE_MISSING);
    }
    let npm = setup.node.join("bin").join(kernel_install::NPM);
    let real = fs::canonicalize(&npm).map_err(|_| NODE_MISSING)?;
    let node = fs::canonicalize(&setup.node).map_err(|_| NODE_MISSING)?;
    let file = fs::metadata(&real).map_err(|_| NODE_MISSING)?.is_file();
    if !file || !real.starts_with(&node) {
        return Err(NODE_MISSING);
    }
    Ok(Step {
        program: npm,
        args: Vec::new(),
        env: Vec::new(),
    })
}

/// One run of npm. Inputs: how it is started, its own words and what the run adds to the
/// environment. Output: the step.
pub(super) fn started(npm: &Step, args: Vec<OsString>, env: Vec<(&'static str, OsString)>) -> Step {
    Step {
        program: npm.program.clone(),
        args: npm.args.iter().cloned().chain(args).collect(),
        env,
    }
}

/// What a run that failed leaves to tell. Input: the run. Output: its exit code with its
/// standard error, or its standard output when that is empty, and none for a run that did well.
pub(super) fn said(ran: InstallResult) -> Option<(u32, Vec<u8>)> {
    let told = if ran.stderr.is_empty() {
        ran.output
    } else {
        ran.stderr
    };
    (ran.code != 0).then_some((ran.code, told))
}

/// The one npm run of a CLI's recipe, as the kernel's template gives it. Inputs: the recipe, how
/// npm is started and the prefix it installs in. Output: the step, or the template's refusal.
///
/// # Panics
///
/// When the template gives more than one run or one that does not turn package scripts off.
pub(super) fn npm_step(recipe: &Recipe, npm: &Step, prefix: &Path) -> Result<Step, &'static str> {
    let paths = InstallPaths {
        program: Some(npm.program.with_file_name(kernel_install::NPM)),
        npm_prefix: Some(prefix.to_path_buf()),
        ..InstallPaths::default()
    };
    let mut built = kernel_install::steps(recipe, &paths)?;
    assert!(built.len() == 1, "one npm step per recipe");
    let step = built.remove(0);
    assert!(
        step.args
            .iter()
            .filter(|arg| *arg == IGNORE_SCRIPTS)
            .count()
            == 1,
        "an npm install runs with --ignore-scripts exactly once"
    );
    Ok(started(npm, step.args, step.env))
}

/// Whether the harness prefix already holds a package. Inputs: the setup folders and the
/// package name. Output: the answer.
#[cfg(unix)]
fn in_prefix(setup: &SetupFolders, package: &str) -> bool {
    let mut folder = setup.prefix.join("lib").join("node_modules");
    folder.extend(package.split('/'));
    fs::symlink_metadata(folder).is_ok_and(|found| found.file_type().is_dir())
}

/// Whether this process runs under Rosetta. It is read only for an Intel Mac target.
/// Input: the target triple. Output: the answer.
#[cfg(unix)]
fn host_translated(target: &str) -> bool {
    #[cfg(target_os = "macos")]
    {
        target == "x86_64-apple-darwin" && rosetta_translated()
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = target;
        false
    }
}

/// Reads `sysctl.proc_translated` through a fixed child with an empty environment. Output:
/// whether it printed `1`.
#[cfg(target_os = "macos")]
fn rosetta_translated() -> bool {
    let args = [
        OsString::from("-n"),
        OsString::from("sysctl.proc_translated"),
    ];
    let found =
        kernel_processes::run::run(Path::new(SYSCTL), &args, &[], Path::new("/"), SYSCTL_LIMIT);
    matches!(found, Ok((true, output)) if output.trim_ascii() == b"1")
}

/// Installs uv, Node or PowerShell from the pinned archive of a target, under the setup lock.
/// Inputs: the layout, the target triple and the recipe. Output: what ran,
/// `installer_unavailable` for a recipe with no archive, `installer_unpinned` for one that is
/// not the pin's, or the install's code.
fn run_archive(layout: &HostLayout, target: &str, recipe: &Recipe) -> Result<Ran, &'static str> {
    let tool = match recipe {
        Recipe::UvRelease { .. } => installers::Installer::Uv,
        Recipe::NodeArchive { .. } => installers::Installer::Node,
        Recipe::PowershellArchive { .. } => installers::Installer::PowerShell,
        _ => return Err(installers::UNAVAILABLE),
    };
    if installers::recipe(tool, Verb::Install, target)? != *recipe {
        return Err(UNPINNED);
    }
    let from = super::archive::source(recipe).ok_or(UNPINNED)?;
    let setup = layout.setup();
    setup.prepare()?;
    let _lock = PrefixLock::take(&setup.prefix_lock)?;
    #[cfg(windows)]
    {
        super::windows::install(&setup.setup, recipe, &from)
    }
    #[cfg(unix)]
    {
        super::archive::install(&setup, recipe, &from)
    }
}

/// Installs a pinned Python tool of a target, under the setup lock. Inputs: the layout,
/// the target triple, the recipe's package and the recipe. Output: what ran,
/// `installer_unpinned` for a recipe that is not the pin's, or the install's code.
fn run_tool(
    layout: &HostLayout,
    target: &str,
    package: &str,
    recipe: &Recipe,
) -> Result<Ran, &'static str> {
    let pin = installers::tool_pin(package).ok_or(UNPINNED)?;
    let tool = installers::installer(pin.id)?;
    if installers::recipe(tool, Verb::Install, target)? != *recipe {
        return Err(UNPINNED);
    }
    let setup = layout.setup();
    setup.prepare()?;
    let _lock = PrefixLock::take(&setup.prefix_lock)?;
    #[cfg(windows)]
    {
        super::windows::install_tool(&setup, pin, recipe, |step, env| {
            kernel_install::run(step, env, &setup.home, super::windows::UV_LIMIT)
        })
    }
    #[cfg(unix)]
    {
        super::uv_tool::install(&setup, pin, recipe)
    }
}

/// Installs the pinned context-mode with the pinned Node's npm, under the setup lock. Inputs:
/// the layout, the target triple and the recipe. Output: what ran, `installer_unpinned` for a
/// recipe that is not the pin's, or the install's code.
fn run_context_mode(
    layout: &HostLayout,
    target: &str,
    recipe: &Recipe,
) -> Result<Ran, &'static str> {
    let tool = installers::Installer::ContextMode;
    if installers::recipe(tool, Verb::Install, target)? != *recipe {
        return Err(UNPINNED);
    }
    let setup = layout.setup();
    setup.prepare()?;
    let _lock = PrefixLock::take(&setup.prefix_lock)?;
    let npm = pinned_npm(&setup)?;
    #[cfg(unix)]
    use super::context_mode::install;
    #[cfg(windows)]
    use super::context_mode::install_whole as install;
    install(&setup, &npm, &installers::CONTEXT_MODE, &base_env(&setup))
}

/// Runs one recipe on Windows with a given layout; [`pinned`] passes the host's own. Inputs: the
/// layout, the target triple and the recipe. Output: what ran, or the refusal.
#[cfg(windows)]
fn run_on(layout: &HostLayout, target: &str, recipe: &Recipe) -> Result<Ran, &'static str> {
    if let Recipe::UvTool { package, .. } = recipe {
        return run_tool(layout, target, package, recipe);
    }
    let Recipe::NpmGlobal { package, .. } = recipe else {
        return run_archive(layout, target, recipe);
    };
    if package == installers::CONTEXT_MODE.package {
        return run_context_mode(layout, target, recipe);
    }
    pinned_cli(recipe, target)?;
    let setup = layout.setup();
    setup.prepare()?;
    let _lock = PrefixLock::take(&setup.prefix_lock)?;
    super::windows::install_cli(&setup, &pinned_npm(&setup)?, target, recipe)
}

/// Runs one recipe on a target with a given layout; [`pinned`] passes the host's own.
/// Inputs: the layout, the target triple, whether the process is translated, the recipe.
/// Output: what ran, or the refusal.
#[cfg(unix)]
pub(super) fn run_on(
    layout: &HostLayout,
    target: &str,
    translated: bool,
    recipe: &Recipe,
) -> Result<Ran, &'static str> {
    if let Recipe::UvRelease { .. }
    | Recipe::NodeArchive { .. }
    | Recipe::PowershellArchive { .. } = recipe
    {
        return run_archive(layout, target, recipe);
    }
    if let Recipe::UvTool { package, .. } = recipe {
        return run_tool(layout, target, package, recipe);
    }
    if matches!(recipe, Recipe::NpmGlobal { package, .. } if package == installers::CONTEXT_MODE.package)
    {
        return run_context_mode(layout, target, recipe);
    }
    let (cli, verb) = pinned_cli(recipe, target)?;
    let setup = layout.setup();
    setup.prepare()?;
    let npm = pinned_npm(&setup)?;
    let lock = PrefixLock::take(&setup.prefix_lock)?;
    if verb == Verb::Update && !in_prefix(&setup, package_of(cli)) {
        return Err(NOT_INSTALLED_HERE);
    }
    let step = npm_step(recipe, &npm, &setup.prefix)?;
    let base = base_env(&setup);
    let ran = kernel_install::run(&step, &base, &setup.home, NPM_LIMIT)?;
    if ran.code == 0 && cli == installers::Installer::ClaudeCode {
        place_claude(&lock, layout.state_root(), target, translated)?;
    }
    let env = base
        .into_iter()
        .chain(step.env.iter().map(|(name, value)| (*name, value.clone())))
        .filter(|(name, _)| *name != "npm_config_ignore_scripts")
        .map(|(_, value)| value)
        .collect();
    Ok(Ran {
        code: ran.code,
        output: ran.output,
        env,
    })
}

/// The package of a harness CLI. Input: the CLI. Output: its npm package name.
#[cfg(unix)]
fn package_of(cli: installers::Installer) -> &'static str {
    match cli {
        installers::Installer::ClaudeCode => CLAUDE_PACKAGE,
        installers::Installer::Codex => CODEX_PACKAGE,
        installers::Installer::Uv
        | installers::Installer::Node
        | installers::Installer::Graphify
        | installers::Installer::Headroom
        | installers::Installer::ContextMode
        | installers::Installer::PowerShell => {
            unreachable!("only the two CLIs reach an npm run")
        }
    }
}

/// The whole environment of an install child besides the step's own `npm_config_prefix`: a
/// fixed list built from the setup folders and never read from the host process.
/// Input: the setup folders. Output: the pairs.
#[cfg(unix)]
pub(super) fn base_env(setup: &SetupFolders) -> Vec<(&'static str, OsString)> {
    let mut path = setup.node.join("bin").into_os_string();
    path.push(":/usr/bin:/bin");
    let mut env = vec![
        ("PATH", path),
        ("HOME", setup.home.clone().into_os_string()),
    ];
    env.extend(npm_config(setup));
    env
}

/// What every npm run is told beside its own words: no package script, and the app's own two
/// empty files as the only configuration outside the install. Input: the setup folders. Output:
/// the pairs.
pub(super) fn npm_config(setup: &SetupFolders) -> [(&'static str, OsString); 3] {
    [
        ("npm_config_ignore_scripts", OsString::from("true")),
        (
            "npm_config_userconfig",
            setup.user_config.clone().into_os_string(),
        ),
        (
            "npm_config_globalconfig",
            setup.global_config.clone().into_os_string(),
        ),
    ]
}

/// Places the Claude Code native binary while the prefix lock is held; the lock argument is
/// the proof that no other writer touches the prefix. Inputs: the lock, the state root, the
/// target triple and whether the process is translated. Output: done, or the placement's
/// `install_native_*` code.
#[cfg(unix)]
fn place_claude(
    _held: &PrefixLock,
    state_root: &Path,
    target: &str,
    translated: bool,
) -> Result<(), &'static str> {
    super::native::place(state_root, target, translated)
}

/// One writer's exclusive hold on the harness prefix, kept in a file outside the prefix. It
/// is held from before the npm run until after the placement, so no second install or
/// placement touches the prefix between them. Dropping it releases the lock.
pub(super) struct PrefixLock {
    #[cfg(unix)]
    file: File,
    #[cfg(windows)]
    _held: layout::InstanceLock,
}

impl PrefixLock {
    /// Takes the lock, waiting while another holder has it, for at most [`LOCK_WAIT`].
    /// Input: the lock file's path. Output: the lock, or `install_lock_failed`.
    pub(super) fn take(path: &Path) -> Result<Self, &'static str> {
        Self::take_within(path, LOCK_WAIT)
    }

    /// Takes the lock, trying again with a growing pause until a deadline. Inputs: the lock
    /// file's path and the longest wait. Output: the lock, or `install_lock_failed` when the
    /// deadline passes.
    pub(super) fn take_within(path: &Path, wait: Duration) -> Result<Self, &'static str> {
        let asked = Instant::now();
        let mut pauses = std::iter::successors(Some(LOCK_PAUSE_MIN), |last| {
            Some(last.saturating_mul(2).min(LOCK_PAUSE_MAX))
        });
        loop {
            if let Some(held) = Self::try_take(path)? {
                return Ok(held);
            }
            let Some(left) = wait
                .checked_sub(asked.elapsed())
                .filter(|left| !left.is_zero())
            else {
                return Err(LOCK_FAILED);
            };
            std::thread::sleep(pauses.next().map_or(left, |pause| pause.min(left)));
        }
    }

    /// Takes the lock only if it is free. Input: the lock file's path. Output: the lock, or
    /// none while another holder has it, or `install_lock_failed`.
    #[cfg(windows)]
    pub(super) fn try_take(path: &Path) -> Result<Option<Self>, &'static str> {
        match layout::hold(path) {
            Ok(held) => Ok(Some(PrefixLock { _held: held })),
            Err(layout::ALREADY_HELD) => Ok(None),
            Err(_) => Err(LOCK_FAILED),
        }
    }

    /// Takes the lock only if it is free. Input: the lock file's path. Output: the lock, or
    /// none while another holder has it, or `install_lock_failed`.
    #[cfg(unix)]
    pub(super) fn try_take(path: &Path) -> Result<Option<Self>, &'static str> {
        use rustix::fs::{FlockOperation::NonBlockingLockExclusive, flock};
        let file = own_lock_file(path)?;
        match rustix::io::retry_on_intr(|| flock(&file, NonBlockingLockExclusive)) {
            Ok(()) => Ok(Some(PrefixLock { file })),
            Err(rustix::io::Errno::WOULDBLOCK) => Ok(None),
            Err(_) => Err(LOCK_FAILED),
        }
    }
}

/// Opens or makes the lock file, and accepts it only as a regular file of this user with one
/// name and no access for anyone else. Its bytes are left as they are.
#[cfg(unix)]
fn own_lock_file(path: &Path) -> Result<File, &'static str> {
    use rustix::fs::{Mode, OFlags};
    use std::os::unix::fs::MetadataExt;
    let flags = OFlags::RDWR | OFlags::CREATE | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let file = rustix::fs::open(path, flags, Mode::RUSR | Mode::WUSR)
        .map(File::from)
        .map_err(|_| LOCK_FAILED)?;
    let held = file.metadata().map_err(|_| LOCK_FAILED)?;
    let private = held.mode() & 0o077 == 0 && held.nlink() == 1;
    let ours = held.uid() == rustix::process::geteuid().as_raw();
    if held.is_file() && ours && private {
        Ok(file)
    } else {
        Err(LOCK_FAILED)
    }
}

#[cfg(unix)]
impl Drop for PrefixLock {
    /// Releases the lock before the file closes.
    fn drop(&mut self) {
        while rustix::fs::flock(&self.file, rustix::fs::FlockOperation::Unlock)
            == Err(rustix::io::Errno::INTR)
        {}
    }
}

#[cfg(test)]
mod tests;
