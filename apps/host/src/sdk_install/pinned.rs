#[cfg(unix)]
use super::IGNORE_SCRIPTS;
use super::{Ran, Recipe};
use crate::layout;
#[cfg(unix)]
use crate::layout::{HostLayout, SetupFolders};
#[cfg(unix)]
use kernel_processes::install::{self as kernel_install, InstallPaths, Verb};
#[cfg(unix)]
use std::ffi::OsString;
#[cfg(unix)]
use std::fs::{self, File};
#[cfg(unix)]
use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::time::Duration;

/// No layout is recorded, so the executor has no state root.
const LAYOUT_UNRECORDED: &str = "install_layout_unrecorded";

/// The recipe is not the one the pins give for its installer, verb and target.
#[cfg(unix)]
const UNPINNED: &str = "installer_unpinned";

/// An update of a package that is not in the 2.5 harness prefix.
#[cfg(unix)]
const NOT_INSTALLED_HERE: &str = "installer_not_installed_here";

/// The pinned Node's npm is absent or does not resolve inside the pinned Node folder.
#[cfg(unix)]
const NODE_MISSING: &str = "install_node_missing";

/// The prefix lock file cannot be made, checked or held.
#[cfg(unix)]
const LOCK_FAILED: &str = "install_lock_failed";

/// The longest one npm run may take before its process group is stopped.
#[cfg(unix)]
const NPM_LIMIT: Duration = Duration::from_secs(15 * 60);

/// The longest the Rosetta read may take.
#[cfg(target_os = "macos")]
const SYSCTL_LIMIT: Duration = Duration::from_secs(1);

/// The program that reports whether this process runs under Rosetta.
#[cfg(target_os = "macos")]
const SYSCTL: &str = "/usr/sbin/sysctl";

/// The Claude Code wrapper package, the only one whose install ends with a placement.
#[cfg(unix)]
const CLAUDE_PACKAGE: &str = "@anthropic-ai/claude-code";

/// The Codex package.
#[cfg(unix)]
const CODEX_PACKAGE: &str = "@openai/codex";

/// The executor behind `InstallCaps::HOST`: runs one pinned npm install or update of a
/// harness CLI with package scripts off, from a fixed environment, in the prefix under the
/// recorded state root, and for Claude Code places its native binary after a successful
/// run. Nothing from the call, the process environment or npm's output names a path.
///
/// # Errors
///
/// `install_layout_unrecorded` with no recorded layout, `installer_unavailable` on Windows,
/// `installer_unpinned` for any recipe the pins do not give, `install_setup_unsafe`,
/// `install_node_missing`, `installer_not_installed_here` for an update of a package that is
/// not in the prefix, `install_lock_failed`, the run's own code, or an `install_native_*`
/// code from the placement.
pub(crate) fn pinned(recipe: &Recipe) -> Result<Ran, &'static str> {
    let layout = layout::installed_layout().ok_or(LAYOUT_UNRECORDED)?;
    #[cfg(windows)]
    {
        let _ = (&layout, recipe);
        Err(installers::UNAVAILABLE)
    }
    #[cfg(unix)]
    {
        let target = super::native::HOST_TARGET;
        run_on(&layout, target, host_translated(target), recipe)
    }
}

/// Which CLI a recipe names and whether the pins give exactly this recipe on a target.
/// Inputs: the recipe and the target triple. Output: the CLI and its package, or the
/// refusal.
#[cfg(unix)]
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

/// The npm of the pinned Node: its path under the setup folder, when it resolves to a file
/// inside the pinned Node folder. Input: the setup folders. Output: the npm path, or
/// `install_node_missing`.
#[cfg(unix)]
fn pinned_npm(setup: &SetupFolders) -> Result<PathBuf, &'static str> {
    let npm = setup.node.join("bin").join(kernel_install::NPM);
    let real = fs::canonicalize(&npm).map_err(|_| NODE_MISSING)?;
    let node = fs::canonicalize(&setup.node).map_err(|_| NODE_MISSING)?;
    let file = fs::metadata(&real).map_err(|_| NODE_MISSING)?.is_file();
    if !file || !real.starts_with(&node) {
        return Err(NODE_MISSING);
    }
    Ok(npm)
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

/// Runs one recipe on a target with a given layout; [`pinned`] passes the host's own.
/// Inputs: the layout, the target triple, whether the process is translated, the recipe.
/// Output: what ran, or the refusal.
#[cfg(unix)]
fn run_on(
    layout: &HostLayout,
    target: &str,
    translated: bool,
    recipe: &Recipe,
) -> Result<Ran, &'static str> {
    let (cli, verb) = pinned_cli(recipe, target)?;
    let setup = layout.setup();
    setup.prepare()?;
    let npm = pinned_npm(&setup)?;
    let lock = PrefixLock::take(&setup.prefix_lock)?;
    if verb == Verb::Update && !in_prefix(&setup, package_of(cli)) {
        return Err(NOT_INSTALLED_HERE);
    }
    let paths = InstallPaths {
        program: Some(npm),
        npm_prefix: Some(setup.prefix.clone()),
        ..InstallPaths::default()
    };
    let built = kernel_install::steps(recipe, &paths)?;
    assert!(built.len() == 1, "one npm step per recipe");
    let step = &built[0];
    assert!(
        step.args
            .iter()
            .filter(|arg| *arg == IGNORE_SCRIPTS)
            .count()
            == 1,
        "an npm install runs with --ignore-scripts exactly once"
    );
    let base = base_env(&setup);
    let ran = kernel_install::run(step, &base, &setup.home, NPM_LIMIT)?;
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
        installers::Installer::Uv | installers::Installer::Node => {
            unreachable!("only the two CLIs reach an npm run")
        }
    }
}

/// The whole environment of an install child besides the step's own `npm_config_prefix`: a
/// fixed list built from the setup folders and never read from the host process.
/// Input: the setup folders. Output: the pairs.
#[cfg(unix)]
fn base_env(setup: &SetupFolders) -> Vec<(&'static str, OsString)> {
    let mut path = setup.node.join("bin").into_os_string();
    path.push(":/usr/bin:/bin");
    vec![
        ("PATH", path),
        ("HOME", setup.home.clone().into_os_string()),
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
#[cfg(unix)]
pub(super) struct PrefixLock {
    file: File,
}

#[cfg(unix)]
impl PrefixLock {
    /// Takes the lock, waiting while another holder has it. The wait is bounded by that
    /// holder's own bounded run. Input: the lock file's path. Output: the lock, or
    /// `install_lock_failed`.
    pub(super) fn take(path: &Path) -> Result<Self, &'static str> {
        Self::acquire(path, rustix::fs::FlockOperation::LockExclusive)?.ok_or(LOCK_FAILED)
    }

    /// Takes the lock only if it is free. Input: the lock file's path. Output: the lock, or
    /// none while another holder has it, or `install_lock_failed`.
    #[cfg(test)]
    pub(super) fn try_take(path: &Path) -> Result<Option<Self>, &'static str> {
        Self::acquire(path, rustix::fs::FlockOperation::NonBlockingLockExclusive)
    }

    fn acquire(
        path: &Path,
        operation: rustix::fs::FlockOperation,
    ) -> Result<Option<Self>, &'static str> {
        use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
        let nofollow =
            i32::try_from(rustix::fs::OFlags::NOFOLLOW.bits()).map_err(|_| LOCK_FAILED)?;
        let file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(nofollow)
            .open(path)
            .map_err(|_| LOCK_FAILED)?;
        let found = file.metadata().map_err(|_| LOCK_FAILED)?;
        if !found.is_file()
            || found.uid() != rustix::process::geteuid().as_raw()
            || found.mode() & 0o077 != 0
            || found.nlink() != 1
        {
            return Err(LOCK_FAILED);
        }
        loop {
            match rustix::fs::flock(&file, operation) {
                Ok(()) => return Ok(Some(PrefixLock { file })),
                Err(rustix::io::Errno::WOULDBLOCK) => return Ok(None),
                Err(rustix::io::Errno::INTR) => {}
                Err(_) => return Err(LOCK_FAILED),
            }
        }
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
