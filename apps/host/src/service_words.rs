//! `crazyagent service <word>`: the words that install, run and report this app's own login
//! service. The service is named for this app's state folder, so no other install's service
//! is reached.

use crate::sdk_service::{HOOKS, Manager, OsManager, host_service};
use crate::sdk_update::link_terminal;
#[cfg(unix)]
use bus_gateway::listener;
use kernel_processes::host_root;
use kernel_processes::service::{Service, ServiceError, persistable};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

#[cfg(test)]
mod tests;

/// The argument that makes the host answer a service word and leave.
pub const SERVICE_COMMAND: &str = "service";

/// What a word does with the service manager, beyond asking and installing.
pub trait Control: Manager {
    /// Removes this service. Input: the service.
    ///
    /// # Errors
    ///
    /// The manager's refusal.
    fn uninstall(&self, service: &Service) -> Result<(), ServiceError>;

    /// Starts the installed service. Input: the service.
    ///
    /// # Errors
    ///
    /// The manager's refusal.
    fn start(&self, service: &Service) -> Result<(), ServiceError>;

    /// Stops the service and keeps it installed. Input: the service.
    ///
    /// # Errors
    ///
    /// The manager's refusal.
    fn stop(&self, service: &Service) -> Result<(), ServiceError>;
}

const USAGE: &str = "usage: crazyagent service install|uninstall|start|stop|status|link-cli\n";

const USAGE_CODE: u8 = 2;

const NOT_INSTALLED: &str = "The background service is not installed, so nothing was done. \
    CrazyAgent starts it when it opens. To run it at login: crazyagent service install";

const STARTED_ELSEWHERE: &str = "A background service that was not started this way is running. \
    Quit CrazyAgent, then install again.";

/// Runs one word over this app's service. Inputs: the word, the service, the manager and
/// whether a host answers now. Output: what to say, or why it failed.
fn act(
    word: &str,
    service: &Service,
    control: &dyn Control,
    answering: impl Fn() -> bool,
) -> Result<String, String> {
    let told = |error: ServiceError| error.0;
    let installed = service.definition.is_file();
    let name = &service.name;
    match word {
        "start" | "stop" if !installed => Ok(NOT_INSTALLED.to_owned()),
        "start" if control.status(service).map_err(told)?.running => {
            Ok("The background service is already running.".to_owned())
        }
        "start" => {
            control.start(service).map_err(told)?;
            Ok(format!("Started {name}."))
        }
        "stop" => {
            control.stop(service).map_err(told)?;
            Ok(format!("Stopped {name}."))
        }
        "install" => {
            if answering() && !control.status(service).map_err(told)?.running {
                return Err(STARTED_ELSEWHERE.to_owned());
            }
            control.install(service).map_err(told)?;
            let file = service.definition.display();
            let program = service.executable.display();
            Ok(format!("Installed {name} ({file}); it runs {program}"))
        }
        "uninstall" => {
            control.uninstall(service).map_err(told)?;
            Ok(format!("Removed {name}."))
        }
        "status" => {
            let status = control.status(service).map_err(told)?;
            let running = match (status.running, status.pid) {
                (true, Some(pid)) => format!("yes (pid {pid})"),
                (true, None) => "yes".to_owned(),
                (false, _) => "no".to_owned(),
            };
            let kept = if status.installed {
                "installed"
            } else {
                "not installed"
            };
            Ok(format!(
                "service: {name}\ndefinition: {} ({kept})\nrunning: {running}\ndata folder: {}",
                service.definition.display(),
                service.root.display()
            ))
        }
        _ => unreachable!("the caller takes the words it knows"),
    }
}

/// This app's service: the one of this user's state folder, running this host program or,
/// from an AppImage, the copy of it that outlives the mount.
fn own_service() -> Result<Service, String> {
    let Some(root) = host_root::host_data_root() else {
        return Err("There is no folder for this app's data.".to_owned());
    };
    let mounted = std::env::var_os("APPDIR").map(PathBuf::from);
    std::env::current_exe()
        .and_then(|program| program.canonicalize())
        .map_err(|error| ServiceError(format!("Couldn't find this program: {error}")))
        .and_then(|program| persistable(&program, &root, mounted.as_deref(), &HOOKS))
        .and_then(|program| host_service(program, &root))
        .map_err(|error| error.0)
}

/// Whether a host answers on the socket of this state folder.
#[cfg(unix)]
fn answering(root: &Path) -> bool {
    std::os::unix::net::UnixStream::connect(listener::host_endpoint(root)).is_ok()
}

/// No host is looked for off unix, so an install there is not refused for one.
#[cfg(not(unix))]
fn answering(_: &Path) -> bool {
    false
}

/// Answers one service word. Input: the arguments after `service`. Output: success, 1 with
/// the failure on stderr, or 2 with the usage.
pub(crate) fn run(args: &[OsString]) -> ExitCode {
    let word = match args {
        [one] => one.to_str().unwrap_or_default(),
        _ => "",
    };
    let said = match word {
        "link-cli" => link_cli(),
        "install" | "uninstall" | "start" | "stop" | "status" => own_service()
            .and_then(|service| act(word, &service, &OsManager, || answering(&service.root))),
        _ => {
            eprint!("{USAGE}");
            return ExitCode::from(USAGE_CODE);
        }
    };
    match said {
        Ok(said) => {
            println!("{said}");
            ExitCode::SUCCESS
        }
        Err(why) => {
            eprintln!("{why}");
            ExitCode::FAILURE
        }
    }
}

fn link_cli() -> Result<String, String> {
    let var = |name: &str| std::env::var_os(name);
    let linked = link_terminal(std::env::current_exe().ok(), var("HOME"), var("APPDIR"));
    let link = linked.map_err(|_| {
        "Couldn't link the crazyagent command. CrazyAgent has to run from a folder that \
         stays, and ~/.local/bin/crazyagent has to be free or a link."
    })?;
    Ok(format!("Linked {link}"))
}
