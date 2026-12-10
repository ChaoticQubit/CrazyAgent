use std::ffi::OsString;
use std::process::ExitCode;

/// The file name of the host's endpoint in its state root: the socket on Unix and the pipe
/// purpose on Windows.
pub const ENDPOINT_NAME: &str = "host.sock";

/// Runs the host daemon's start sequence.
///
/// Input: the arguments after the program name. Output: the process's exit code.
pub fn run(args: impl Iterator<Item = OsString>) -> ExitCode {
    let _ = args.count();
    ExitCode::FAILURE
}
