use std::ffi::OsString;
use std::process::ExitCode;

use kernel_security::store::git_helper::{GIT_HELPER_COMMAND, run_git_credential};

/// Answers git when the first argument is the credential helper command, else starts the
/// host daemon over this process's own arguments.
/// Output: the exit code of whichever ran.
fn main() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    match args.split_first() {
        Some((first, rest)) if first == GIT_HELPER_COMMAND => git_credential(rest),
        _ => host::daemon::run(args.into_iter()),
    }
}

/// Runs one credential helper call over stdin and stdout. Input: the arguments after the
/// command. Output: success, or failure with the fixed code on stderr.
fn git_credential(args: &[OsString]) -> ExitCode {
    match run_git_credential(args, std::io::stdin().lock(), std::io::stdout().lock()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(refused) => {
            eprintln!("{}", refused.0);
            ExitCode::FAILURE
        }
    }
}
