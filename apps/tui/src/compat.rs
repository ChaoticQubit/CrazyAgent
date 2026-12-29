use std::ffi::OsString;
use std::process::ExitCode;

/// The `crazyagent` command a release ships. It answers its own words and hands the rest to
/// the programs beside it.
fn main() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    crazyagent_tui::command::run(&args)
}
