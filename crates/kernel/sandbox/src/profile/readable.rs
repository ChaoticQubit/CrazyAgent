#[cfg(unix)]
use super::{ProfileHooks, ProjectSandbox, SandboxError, invalid};
#[cfg(unix)]
use crate::net::SandboxNetwork;
#[cfg(unix)]
use crate::profile::consts::PROFILE_BYTES_MAX;
#[cfg(unix)]
use crate::profile::seatbelt::sbpl_overlong;
#[cfg(unix)]
use std::path::Path;
#[cfg(unix)]
use std::time::Duration;

/// The refusal of hidden folders whose sandbox profile the system cannot read.
pub const UNREAD: &str = "hidden_path_profile_refused";

/// How long the system may take to read a profile before it counts as unreadable.
#[cfg(unix)]
pub(super) const READ_TIME: Duration = Duration::from_secs(10);

/// Whether the system reads a Seatbelt profile: `sandbox-exec` runs a program under it in a
/// process of its own, ended after `time`. Inputs: the profile file, the one git a narrowed
/// profile starts, else `true` is run, and the time. Output: true when it ran within the time;
/// true on a system without Seatbelt.
#[cfg(unix)]
pub(super) fn read_by_seatbelt(profile: &Path, git: Option<&Path>, time: Duration) -> bool {
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (profile, git, time);
        true
    }
    #[cfg(target_os = "macos")]
    {
        use super::command::SANDBOX_EXEC;
        use std::process::{Command, Stdio};
        use std::time::Instant;

        let mut command = Command::new(SANDBOX_EXEC);
        command.env_clear().arg("-f").arg(profile);
        match git {
            Some(git) => command
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .arg(git)
                .arg("--version"),
            None => command.arg("/usr/bin/true"),
        };
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let deadline = Instant::now() + time;
        let Ok(mut child) = kernel_processes::spawn_gate::spawn(&mut command) else {
            return false;
        };
        loop {
            match (Instant::now() < deadline).then(|| child.try_wait()) {
                Some(Ok(Some(status))) => return status.success(),
                Some(Ok(None)) => std::thread::sleep(Duration::from_millis(2)),
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return false;
                }
            }
        }
    }
}

/// Has the system read the profile a project's sandbox gets with these folders hidden, so a
/// choice is refused before anything starts under it. The sandbox and its profile are made in
/// a folder of their own under `scratch`, removed after. Inputs: the hooks, the canonical
/// project folder, the canonical hidden folders and a canonical folder no agent writes.
/// Output: nothing, [`UNREAD`] for a profile over a bound or one the system does not read, or
/// the refusal of the sandbox or the disk.
#[cfg(unix)]
pub fn check_hidden(
    hooks: &'static ProfileHooks,
    project: &Path,
    hidden: &[&Path],
    scratch: &Path,
) -> Result<(), SandboxError> {
    let mut unique = [0; 8];
    getrandom::fill(&mut unique).map_err(std::io::Error::other)?;
    let folder = scratch.join(format!(".check-{:016x}", u64::from_ne_bytes(unique)));
    let [home, tmp] = ["home", "tmp"].map(|name| folder.join(name));
    let checked = std::fs::create_dir(&folder)
        .and_then(|()| std::fs::create_dir(&home))
        .and_then(|()| std::fs::create_dir(&tmp))
        .map_err(SandboxError::from)
        .and_then(|()| {
            let network = SandboxNetwork::Open;
            let new = ProjectSandbox::new(hooks, project, &home, &tmp, network)?;
            let sandbox = hidden
                .iter()
                .try_fold(new, |sandbox, folder| sandbox.hide(folder))?;
            let profile = sandbox.profile();
            if !sbpl_overlong(&profile).is_empty() || profile.len() > PROFILE_BYTES_MAX {
                return Err(invalid(UNREAD));
            }
            let file = folder.join("check.sb");
            std::fs::write(&file, profile)?;
            match read_by_seatbelt(&file, None, READ_TIME) {
                true => Ok(()),
                false => Err(invalid(UNREAD)),
            }
        });
    std::fs::remove_dir_all(&folder)?;
    checked
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn a_profile_is_read_only_when_it_compiles_in_time() {
        let folder = tempfile::tempdir().unwrap();
        let profile = folder.path().join("row.sb");
        for (text, time, read) in [
            ("(version 1)\n(allow default)\n", READ_TIME, true),
            (
                "(version 1)\n(allow default)\n(deny nothing",
                READ_TIME,
                false,
            ),
            ("(version 1)\n(allow default)\n", Duration::ZERO, false),
        ] {
            std::fs::write(&profile, text).unwrap();
            assert_eq!(
                read_by_seatbelt(&profile, None, time),
                read,
                "{text} {time:?}"
            );
        }
    }
}
