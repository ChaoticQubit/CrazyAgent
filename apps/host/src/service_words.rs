//! `crazyagent service <word>`: the words that install, run and report this app's own login
//! service. The service is named for this app's state folder, so no other install's service
//! is reached.

use crate::sdk_service::{HOOKS, OsManager, host_service};
use crate::sdk_update::link_terminal;
use crate::start_checks::{self, RunBy};
use kernel_processes::host_root;
use kernel_processes::service::{Service, ServiceError, persistable};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

mod control;
#[cfg(test)]
mod tests;
mod words;

pub use control::{Control, Engine};
use words::act;

/// The argument that makes the host answer a service word and leave.
pub const SERVICE_COMMAND: &str = "service";

const USAGE: &str = "usage: crazyagent service install|uninstall|start|stop|status|link-cli\n       \
    install and link-cli take --replace to put this program in the place of another.\n";

const USAGE_CODE: u8 = 2;

/// This app's service: the one of this user's state folder, running this host program. Input:
/// whether it is to be installed ([`program_for`]). Output: the service.
fn own_service(kept: bool) -> Result<Service, String> {
    let Some(root) = host_root::host_data_root() else {
        return Err("There is no folder for this app's data.".to_owned());
    };
    let mounted = std::env::var_os("APPDIR").map(PathBuf::from);
    std::env::current_exe()
        .and_then(|program| program.canonicalize())
        .map_err(|error| ServiceError(format!("Couldn't find this program: {error}")))
        .and_then(|program| program_for(kept, program, &root, mounted.as_deref()))
        .and_then(|program| host_service(program, &root))
        .map_err(|error| error.0)
}

/// The program a word names. Inputs: whether it is to be installed, this program, the data
/// folder and the AppImage mount when there is one. Output: this program, or its copy in the
/// data folder when a mounted one is installed; no other word writes a file.
fn program_for(
    kept: bool,
    program: PathBuf,
    root: &Path,
    mounted: Option<&Path>,
) -> Result<PathBuf, ServiceError> {
    match kept {
        true => persistable(&program, root, mounted, &HOOKS),
        false => Ok(program),
    }
}

/// Refuses to take `~/.local/bin/crazyagent` from another program that is still there.
/// Inputs: the home folder and the command the link is to run.
///
/// # Errors
///
/// The refusal, with the program the link runs now and the word that replaces it.
fn refuse_other_link(home: &Path, command: &Path) -> Result<(), String> {
    let link = home.join(".local").join("bin").join("crazyagent");
    let (Ok(named), Ok(runs)) = (std::fs::read_link(&link), link.canonicalize()) else {
        return Ok(());
    };
    if command.canonicalize().is_ok_and(|command| command == runs) {
        return Ok(());
    }
    Err(format!(
        "{} already runs {}, so nothing was linked. To put this program in its place: \
         crazyagent service link-cli --replace",
        link.display(),
        named.display()
    ))
}

/// Whether a service word may run for the account that runs it: a word that writes files or
/// starts the service may not for an administrator. Inputs: the word and the account. Output:
/// nothing, or what its owner reads.
fn may_run(word: &str, by: RunBy) -> Result<(), &'static str> {
    if !["install", "start", "link-cli"].contains(&word) {
        return Ok(());
    }
    start_checks::may_start(by).map_err(|refusal| refusal.command)
}

/// Answers one service word. Input: the arguments after `service`. Output: success, 1 with
/// the failure on stderr, or 2 with the usage.
pub(crate) fn run(args: &[OsString]) -> ExitCode {
    let (word, replace) = match args {
        [word] => (word.to_str().unwrap_or_default(), false),
        [word, told] if told == "--replace" => (word.to_str().unwrap_or_default(), true),
        _ => ("", false),
    };
    if let Err(words) = may_run(word, start_checks::run_by()) {
        eprintln!("{words}");
        return ExitCode::FAILURE;
    }
    let said = match word {
        "link-cli" => link_cli(replace),
        "install" => own_service(true).and_then(|own| act(word, replace, &own, &OsManager)),
        "uninstall" | "start" | "stop" | "status" if !replace => {
            own_service(false).and_then(|own| act(word, false, &own, &OsManager))
        }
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

fn link_cli(replace: bool) -> Result<String, String> {
    let var = |name: &str| std::env::var_os(name);
    let own = std::env::current_exe().and_then(|program| program.canonicalize());
    if !replace && let (Some(home), Ok(own)) = (var("HOME"), own) {
        refuse_other_link(Path::new(&home), &own.with_file_name("crazyagent"))?;
    }
    let linked = link_terminal(std::env::current_exe().ok(), var("HOME"), var("APPDIR"));
    let link = linked.map_err(|_| {
        "Couldn't link the crazyagent command. CrazyAgent has to run from a folder that \
         stays, and ~/.local/bin/crazyagent has to be free or a link."
    })?;
    Ok(format!("Linked {link}"))
}
