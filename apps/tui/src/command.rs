//! The `crazyagent` command of a release: its words, and what each of them runs.

pub mod update;

use std::ffi::{OsStr, OsString};
use std::path::PathBuf;
use std::process::{Command, ExitCode};
use std::time::Duration;

use kernel_processes::update::{Channel, MANIFEST_BYTES_MAX, download};
use kernel_processes::{host_root, version};

/// The terminal client that ships beside this command.
const TUI: &str = "crazyagent-tui";

/// The host that ships beside this command and owns the login service.
const HOST: &str = "crazyagent-host";

const NOTICES: &str = include_str!("../../../THIRD_PARTY_NOTICES.md");

const HELP: &str = "usage: crazyagent <word>\n\
\n\
crazyagent\n\
crazyagent tui [SOCKET]\n\
crazyagent service install|uninstall|start|stop|status|link-cli\n\
crazyagent service install|link-cli --replace\n\
crazyagent update [--check] [--channel stable|dev]\n\
crazyagent --help\n\
crazyagent --version\n\
crazyagent --third-party-notices\n";

const UPDATE_USAGE: &str = "usage: crazyagent update [--check] [--channel stable|dev]";

const USAGE_CODE: u8 = 2;

/// The longest a release feed is waited for.
const FEED_WAIT: Duration = Duration::from_secs(8);

/// Runs the command. No word opens the terminal client. `engine`, the word of the 2.4.4
/// login service, succeeds and starts nothing. Input: the arguments after the program name.
/// Output: the exit code, 2 with the usage on stderr for words it does not know.
pub fn run(args: &[OsString]) -> ExitCode {
    let word = args.first().map(|word| word.to_str().unwrap_or_default());
    let alone = args.len() == 1;
    match word {
        None | Some("tui") => beside(TUI, args.get(1..).unwrap_or_default()),
        Some("service") => beside(HOST, args),
        Some("engine") => ExitCode::SUCCESS,
        Some("update") => checked(args.get(1..).unwrap_or_default()),
        Some("--version") if alone => said(&format!("{}\n", version::line())),
        Some("--help" | "-h" | "help") if alone => said(HELP),
        Some("--third-party-notices") if alone => said(NOTICES),
        Some(_) => {
            eprint!("{HELP}");
            ExitCode::from(USAGE_CODE)
        }
    }
}

/// Runs `update` over this app's state folder and the released feed.
fn checked(args: &[OsString]) -> ExitCode {
    let Some(root) = host_root::host_data_root() else {
        eprintln!("There is no folder for this app's data.");
        return ExitCode::FAILURE;
    };
    let released = |channel: Channel| {
        let mut bytes = Vec::new();
        let url = channel.desktop_manifest_url();
        download(url, &mut bytes, MANIFEST_BYTES_MAX, FEED_WAIT).map(|_| bytes)
    };
    match update::update(args, &root, version::VERSION, released) {
        Ok(text) => said(&format!("{text}\n")),
        Err(update::Failed::Usage) => {
            eprintln!("{UPDATE_USAGE}");
            ExitCode::from(USAGE_CODE)
        }
        Err(update::Failed::Said(why)) => {
            eprintln!("{why}");
            ExitCode::FAILURE
        }
    }
}

fn said(text: &str) -> ExitCode {
    print!("{text}");
    ExitCode::SUCCESS
}

/// The program of that name in the folder of this executable, links followed.
fn found(name: &str) -> Option<PathBuf> {
    let file = format!("{name}{}", std::env::consts::EXE_SUFFIX);
    let own = std::env::current_exe().ok()?.canonicalize().ok()?;
    let other = own.parent()?.join(file);
    other.is_file().then_some(other)
}

/// Runs a program that ships beside this one with these words, and leaves with its code.
fn beside(name: &str, args: &[impl AsRef<OsStr>]) -> ExitCode {
    let Some(program) = found(name) else {
        eprintln!("A part of CrazyAgent is missing: {name}. Install CrazyAgent again.");
        return ExitCode::FAILURE;
    };
    match Command::new(program).args(args).status() {
        Ok(status) => status
            .code()
            .and_then(|code| u8::try_from(code).ok())
            .map_or(ExitCode::FAILURE, ExitCode::from),
        Err(error) => {
            eprintln!("Couldn't run {name}: {error}");
            ExitCode::FAILURE
        }
    }
}
