use std::ffi::OsString;
use std::path::PathBuf;
use std::process::{Command, ExitCode};

use kernel_processes::version;

/// The terminal client that ships beside this command.
const TUI: &str = "crazyagent-tui";

/// The `crazyagent` command of a release, for what 2.4.4 left behind: its updater, its login
/// service and its command line link. `--version` answers as the updater reads it, `service`
/// and `engine` succeed and start nothing, and anything else opens the terminal client. It
/// reads and writes no data.
fn main() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    match args.first().and_then(|word| word.to_str()) {
        Some("--version") => println!("{}", version::line()),
        Some("service") => println!("CrazyAgent has no engine service any more."),
        Some("engine") => {}
        _ => return open(&args),
    }
    ExitCode::SUCCESS
}

/// The terminal client in the folder of this executable, links followed.
fn beside() -> Option<PathBuf> {
    let this = std::env::current_exe()
        .and_then(std::fs::canonicalize)
        .ok()?;
    let tui = this.with_file_name(format!("{TUI}{}", std::env::consts::EXE_SUFFIX));
    tui.is_file().then_some(tui)
}

fn open(args: &[OsString]) -> ExitCode {
    let Some(tui) = beside() else {
        eprintln!("The CrazyAgent terminal app is missing. Install CrazyAgent again.");
        return ExitCode::FAILURE;
    };
    match Command::new(tui).args(args).status() {
        Ok(status) => status
            .code()
            .and_then(|code| u8::try_from(code).ok())
            .map_or(ExitCode::FAILURE, ExitCode::from),
        Err(error) => {
            eprintln!("Couldn't open the CrazyAgent terminal app: {error}");
            ExitCode::FAILURE
        }
    }
}
