#![forbid(unsafe_code)]

use std::process::ExitCode;

fn main() -> ExitCode {
    crazyagent_win_setup::access(&std::env::args_os().skip(1).collect::<Vec<_>>())
}
