#![forbid(unsafe_code)]

use crazyagent_win_sandbox::request::{self, Order, REFUSED_EXIT};
#[cfg(windows)]
use crazyagent_win_sandbox::{BoundaryError, request::BROKEN_EXIT};
use std::fmt::Display;
use std::process::ExitCode;

fn main() -> ExitCode {
    match request::order(std::env::args_os().skip(1).collect()) {
        Ok(order) => follow(order),
        Err(reason) => told(reason, REFUSED_EXIT),
    }
}

fn told(reason: impl Display, code: u8) -> ExitCode {
    eprintln!("crazyagent-win-boundary: {reason}");
    ExitCode::from(code)
}

#[cfg(windows)]
fn follow(order: Order) -> ExitCode {
    let ended = match order {
        Order::Pipe => return made(crazyagent_win_sandbox::makes_a_pipe()),
        Order::Start(request) => crazyagent_win_sandbox::run(&request),
        Order::Box => crazyagent_win_sandbox::run_in_own_logon(),
    };
    match ended {
        Ok(code) => std::process::exit(code as i32),
        Err(error @ BoundaryError::Ended(_)) => told(error, BROKEN_EXIT),
        Err(error) => told(error, REFUSED_EXIT),
    }
}

#[cfg(windows)]
fn made(pipe: Result<(), u32>) -> ExitCode {
    match pipe {
        Ok(()) => ExitCode::SUCCESS,
        Err(code) => told(format!("no pipe (Windows error {code})"), REFUSED_EXIT),
    }
}

#[cfg(not(windows))]
fn follow(_order: Order) -> ExitCode {
    told("this helper runs only on Windows", REFUSED_EXIT)
}
