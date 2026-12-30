#![forbid(unsafe_code)]

use crazyagent_win_sandbox::request::{self, REFUSED_EXIT, Request};
#[cfg(windows)]
use crazyagent_win_sandbox::{BoundaryError, request::BROKEN_EXIT};
use std::fmt::Display;
use std::process::ExitCode;

fn main() -> ExitCode {
    match request::parse(std::env::args_os().skip(1).collect()) {
        Ok(request) => launch(&request),
        Err(reason) => told(reason, REFUSED_EXIT),
    }
}

fn told(reason: impl Display, code: u8) -> ExitCode {
    eprintln!("crazyagent-win-boundary: {reason}");
    ExitCode::from(code)
}

#[cfg(windows)]
fn launch(request: &Request) -> ExitCode {
    match crazyagent_win_sandbox::run(request) {
        Ok(code) => std::process::exit(code as i32),
        Err(error @ BoundaryError::Ended(_)) => told(error, BROKEN_EXIT),
        Err(error) => told(error, REFUSED_EXIT),
    }
}

#[cfg(not(windows))]
fn launch(_request: &Request) -> ExitCode {
    told("this helper runs only on Windows", REFUSED_EXIT)
}
