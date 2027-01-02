#[cfg(any(target_os = "linux", all(test, unix)))]
use std::ffi::OsString;
use std::path::{Path, PathBuf};
#[cfg(not(target_os = "linux"))]
use std::process::Command;

use kernel_processes::exec::{Owner, RunId, Runs, Size};
use kernel_sandbox::error::SandboxError;
#[cfg(target_os = "linux")]
use kernel_sandbox::lines::refusal_code;
#[cfg(not(target_os = "linux"))]
use kernel_sandbox::model_proxy;
use kernel_sandbox::net::SandboxNetwork;
#[cfg(target_os = "linux")]
use kernel_sandbox::policy::{AGENT_ACCESS_UNAVAILABLE, AgentAccess};

use crate::layout::{HostLayout, project_shell};
use crate::project_policy::LaunchPaths;

/// The refusal of a shell whose sandbox was not set up, for a reason with no code of its own.
const REFUSED: &str = "terminal_shell_refused";

/// The shell used on macOS when the owner's `SHELL` names none.
#[cfg(not(target_os = "linux"))]
const DEFAULT_SHELL: &str = "/bin/sh";

/// What makes a login shell of the program before it.
#[cfg(any(target_os = "linux", all(test, unix)))]
const LOGIN: &str = "-l";

/// The words that print the one after them and become the program after that.
#[cfg(any(target_os = "linux", all(test, unix)))]
const SAYS_THEN_STARTS: [&str; 4] = [
    "/bin/sh",
    "-c",
    "printf '%s\\n\\n' \"$1\"; shift; exec \"$@\"",
    "sh",
];

/// The words that start a login shell, after a line when there is one to say first. Inputs: the
/// shell and the line.
#[cfg(any(target_os = "linux", all(test, unix)))]
fn login_words(shell: &Path, notice: Option<&str>) -> Vec<OsString> {
    let says = notice.into_iter().flat_map(|line| {
        let words = SAYS_THEN_STARTS.into_iter().chain([line]);
        words.map(OsString::from)
    });
    says.chain([shell.into(), LOGIN.into()]).collect()
}

/// Where a shell opens and what it may reach.
pub(super) struct Place<'a> {
    pub(super) layout: &'a HostLayout,
    pub(super) project: &'a str,
    pub(super) root: &'a Path,
    pub(super) paths: &'a LaunchPaths,
}

/// A project's shell, confined and ready to start on a terminal.
pub(super) struct ShellLaunch {
    #[cfg(target_os = "linux")]
    launch: kernel_exec_cap::ConfinedLaunch,
    #[cfg(not(target_os = "linux"))]
    command: Command,
}

/// The shell the owner's `SHELL` names, when it is an absolute path.
fn owners_shell() -> Option<PathBuf> {
    std::env::var_os("SHELL")
        .map(PathBuf::from)
        .filter(|shell| shell.is_absolute())
}

/// The code of a shell whose sandbox was not installed, with the reason in the host's log: on
/// Linux first what this computer or its settings lack, as an agent is told, then a hidden folder
/// that cannot be held, else [`REFUSED`]. Input: the error. Output: the code.
fn refused(error: &SandboxError) -> &'static str {
    eprintln!("{REFUSED} {error}");
    #[cfg(target_os = "linux")]
    if let Some(code) = refusal_code(error) {
        return code;
    }
    crate::project_policy::refusal(error)
        .filter(|code| code.starts_with("hidden_path"))
        .unwrap_or(REFUSED)
}

impl ShellLaunch {
    /// Installs the sandbox of a project's shell and builds the launch of the shell in it. Inputs:
    /// the place, the network and the port of the proxy that carries its traffic, if any.
    ///
    /// # Errors
    ///
    /// What the computer lacks for it, a hidden folder that cannot be held, or [`REFUSED`].
    #[cfg(not(target_os = "linux"))]
    pub(super) fn prepared(
        place: &Place<'_>,
        network: SandboxNetwork,
        proxy: Option<u16>,
    ) -> Result<Self, &'static str> {
        let shell = owners_shell().unwrap_or_else(|| DEFAULT_SHELL.into());
        let Place {
            layout,
            project,
            root,
            paths,
        } = place;
        let mut command = project_shell(layout, project, root, &shell, paths, network)
            .map_err(|error| refused(&error))?;
        if let Some(port) = proxy {
            command.envs(model_proxy::variables(port));
        }
        Ok(Self {
            command: super::on_terminal(&command),
        })
    }

    /// Installs the sandbox of a project's shell and builds the launch of the shell in it, which
    /// takes the terminal inside the sandbox as an agent's session does. Inputs: the place, the
    /// network and the port of the proxy that carries its traffic, if any.
    ///
    /// # Errors
    ///
    /// Full access, which has no sandbox to start in, what the computer lacks for it, a hidden
    /// folder that cannot be held, or [`REFUSED`].
    #[cfg(target_os = "linux")]
    pub(super) fn prepared(
        place: &Place<'_>,
        network: SandboxNetwork,
        proxy: Option<u16>,
    ) -> Result<Self, &'static str> {
        use kernel_exec_cap::{ENV_REFUSED, OUTSIDE_GRANT, WRAP_REFUSED};
        let Place {
            layout,
            project,
            root,
            paths,
        } = place;
        if paths.policy().access == AgentAccess::Full {
            return Err(AGENT_ACCESS_UNAVAILABLE);
        }
        let (installed, shell) =
            project_shell(layout, project, root, owners_shell(), paths, network)
                .map_err(|error| refused(&error))?;
        let words = login_words(&shell.shell, shell.notice.as_deref());
        let (program, arguments) = words.split_first().expect("a shell is a word");
        let mut command = super::shimmed(program);
        command.args(arguments).current_dir(root);
        let lang = super::lang::of_shell();
        let launch = kernel_exec_cap::confined_shell(&installed, root, &command, &lang, proxy);
        launch
            .map(|launch| Self { launch })
            .map_err(|code| match code {
                WRAP_REFUSED | OUTSIDE_GRANT | ENV_REFUSED => REFUSED,
                code => code,
            })
    }

    /// Starts the shell on a new terminal. Inputs: the runs, the owner and the size.
    ///
    /// # Errors
    ///
    /// The run table's refusal.
    pub(super) fn start(
        self,
        runs: &Runs,
        owner: Owner,
        size: Size,
    ) -> Result<RunId, &'static str> {
        #[cfg(target_os = "linux")]
        return kernel_exec_cap::start_terminal(runs, owner, self.launch, size);
        #[cfg(not(target_os = "linux"))]
        {
            let mut command = self.command;
            let launcher = PathBuf::from(command.get_program());
            runs.start_terminal(owner, &mut command, &launcher, true, size)
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::process::Command;

    use super::*;

    /// What a login shell started by [`login_words`] shows when it is a program that prints its words.
    fn shown(notice: Option<&str>) -> String {
        let words = login_words(Path::new("/bin/echo"), notice);
        let mut command = Command::new(&words[0]);
        command.args(&words[1..]);
        let shown = kernel_processes::spawn_gate::collected(&mut command).expect("it runs");
        assert!(shown.status.success());
        String::from_utf8(shown.stdout).expect("text")
    }

    #[test]
    fn a_login_shell_starts_after_the_line_it_has_to_say() {
        assert_eq!(shown(None), "-l\n");
        let line = "It's \"$HOME\" `id` %s \\n é";
        assert_eq!(shown(Some(line)), format!("{line}\n\n-l\n"));
    }
}
