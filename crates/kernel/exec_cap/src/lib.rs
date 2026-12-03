#![forbid(unsafe_code)]

use kernel_processes::exec::{Owner, RunId, Runs};
use kernel_sandbox::profile::installed::InstalledSandbox;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The boundary runs its commands with no Seatbelt profile, so nothing would confine them.
pub const UNCONFINED_REFUSED: &str = "exec_unconfined_refused";

/// The working folder is not inside the granted folder, or the granted folder is not inside
/// the boundary's project, read after every link is followed.
pub const OUTSIDE_GRANT: &str = "exec_outside_grant";

/// The harness sets a variable that is not on [`ENV_ALLOWED`].
pub const ENV_REFUSED: &str = "exec_env_refused";

/// The boundary refused to wrap the harness command.
pub const WRAP_REFUSED: &str = "exec_wrap_refused";

/// The only variables a harness command may set for a confined launch, on top of the
/// boundary's own environment; a variable it removes is always allowed.
pub const ENV_ALLOWED: [&str; 3] = ["TERM", "COLORTERM", "NO_COLOR"];

/// The git settings a git launch adds on top of the ones every agent process gets: no system
/// attributes file and an empty graft file, so neither the owner's machine nor a graft file
/// left in the repository changes what git reads. Set after the caller's variables.
pub const GIT_KIND_ENV: [(&str, &str); 2] =
    [("GIT_ATTR_NOSYSTEM", "1"), ("GIT_GRAFT_FILE", "/dev/null")];

/// A harness command wrapped to start inside an installed boundary, and the boundary's
/// launcher it starts through. Only [`confined`] and [`confined_git`] make one, so every
/// launch [`start`] takes passed their checks.
#[derive(Debug)]
pub struct ConfinedLaunch {
    command: Command,
    launcher: PathBuf,
}

impl ConfinedLaunch {
    /// Test helper: a launch that skips [`confined`], so a row can show that [`start`]
    /// still refuses a program other than the launcher. Inputs: the command and the
    /// launcher. Output: the launch.
    #[cfg(test)]
    fn unchecked(command: Command, launcher: PathBuf) -> Self {
        Self { command, launcher }
    }
}

/// Wraps a harness command to start inside an installed boundary: refuses an unconfined
/// boundary first, then a working folder outside `granted` or a `granted` outside the
/// project, then a variable off [`ENV_ALLOWED`], then whatever the boundary refuses.
/// Inputs: the installed boundary, the caller's granted folder and the harness command.
/// Output: the launch, or the refusal code.
pub fn confined(
    installed: &InstalledSandbox,
    granted: &Path,
    harness: &Command,
) -> Result<ConfinedLaunch, &'static str> {
    checked(installed, granted, harness)?;
    wrapped(installed, harness)
}

/// Wraps a git command as [`confined`] does, with the same checks in the same order, then
/// sets [`GIT_KIND_ENV`] on a copy of the command after the caller's variables, so no caller
/// value replaces a fixed pair. Inputs: the installed boundary, the caller's granted folder
/// and the git command. Output: the launch, or the refusal code.
pub fn confined_git(
    installed: &InstalledSandbox,
    granted: &Path,
    harness: &Command,
) -> Result<ConfinedLaunch, &'static str> {
    checked(installed, granted, harness)?;
    let mut git = Command::new(harness.get_program());
    git.args(harness.get_args());
    if let Some(folder) = harness.get_current_dir() {
        git.current_dir(folder);
    }
    for (name, value) in harness.get_envs() {
        match value {
            Some(value) => git.env(name, value),
            None => git.env_remove(name),
        };
    }
    git.envs(GIT_KIND_ENV);
    assert!(GIT_KIND_ENV.iter().all(|(name, fixed)| {
        git.get_envs()
            .any(|(set, value)| set == *name && value == Some(std::ffi::OsStr::new(fixed)))
    }));
    wrapped(installed, &git)
}

/// The checks every launch passes before it is wrapped, in order: an unconfined boundary, a
/// working folder outside `granted` or a `granted` outside the project, then a variable off
/// [`ENV_ALLOWED`]. Inputs: the installed boundary, the granted folder and the command.
/// Output: nothing, or the refusal code.
fn checked(
    installed: &InstalledSandbox,
    granted: &Path,
    harness: &Command,
) -> Result<(), &'static str> {
    if installed.is_unconfined() {
        return Err(UNCONFINED_REFUSED);
    }
    let root = installed.sandbox().project_root();
    let project = followed(root)?;
    let granted = followed(granted)?;
    if !granted.starts_with(&project) {
        return Err(OUTSIDE_GRANT);
    }
    let folder = followed(harness.get_current_dir().unwrap_or(root))?;
    if !folder.starts_with(&granted) {
        return Err(OUTSIDE_GRANT);
    }
    let set_off_list = harness.get_envs().any(|(name, value)| {
        value.is_some() && !ENV_ALLOWED.iter().any(|allowed| name == *allowed)
    });
    if set_off_list {
        return Err(ENV_REFUSED);
    }
    Ok(())
}

/// Wraps a checked command in the boundary. Inputs: the installed boundary and the command.
/// Output: the launch, or `WRAP_REFUSED`.
fn wrapped(
    installed: &InstalledSandbox,
    harness: &Command,
) -> Result<ConfinedLaunch, &'static str> {
    let command = installed.wrap(harness).map_err(|_| WRAP_REFUSED)?;
    let launcher = installed.launcher().to_path_buf();
    assert!(launcher.is_absolute());
    assert_eq!(command.get_program(), launcher.as_os_str());
    Ok(ConfinedLaunch { command, launcher })
}

/// An absolute folder with every link followed. Input: the folder. Output: the real
/// folder, or `OUTSIDE_GRANT` for a relative or unreadable one.
fn followed(folder: &Path) -> Result<PathBuf, &'static str> {
    if !folder.is_absolute() {
        return Err(OUTSIDE_GRANT);
    }
    let real = std::fs::canonicalize(folder).map_err(|_| OUTSIDE_GRANT)?;
    assert!(real.is_absolute());
    Ok(real)
}

/// Starts a confined launch in the run table, which refuses any program other than the
/// launch's launcher: confinement is always required. Inputs: the table, the owner and
/// the launch. Output: the run's id, or the table's refusal code.
pub fn start(runs: &Runs, owner: Owner, launch: ConfinedLaunch) -> Result<RunId, &'static str> {
    let ConfinedLaunch {
        mut command,
        launcher,
    } = launch;
    runs.start(owner, &mut command, &launcher, true)
}

#[cfg(all(test, target_os = "macos"))]
#[path = "../../../crazyagent/tests/poll_support/mod.rs"]
mod poll_support;

#[cfg(test)]
mod tests;
