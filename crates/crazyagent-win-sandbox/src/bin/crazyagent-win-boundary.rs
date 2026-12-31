#![forbid(unsafe_code)]
#![deny(clippy::print_stderr)]

use crazyagent_win_sandbox::request::{self, Order, REFUSED_EXIT};
use crazyagent_win_sandbox::say::{leave, panics, say};
#[cfg(windows)]
use crazyagent_win_sandbox::{BoundaryError, request::BROKEN_EXIT};
use std::fmt::Display;

fn main() {
    panics();
    match request::order(std::env::args_os().skip(1).collect()) {
        Ok(order) => follow(order),
        Err(reason) => told(reason, REFUSED_EXIT),
    }
}

fn told(reason: impl Display, code: u8) -> ! {
    say(format_args!("crazyagent-win-boundary: {reason}"));
    leave(code.into())
}

#[cfg(windows)]
fn follow(order: Order) -> ! {
    let request = match order {
        Order::Start(request) => request,
        Order::Pipe => made(crazyagent_win_sandbox::makes_a_pipe()),
    };
    match crazyagent_win_sandbox::run(&request) {
        Ok(code) => leave(code as i32),
        Err(error @ BoundaryError::Ended(_)) => told(error, BROKEN_EXIT),
        Err(error) => told(error, REFUSED_EXIT),
    }
}

#[cfg(windows)]
fn made(pipe: Result<(), u32>) -> ! {
    match pipe {
        Ok(()) => leave(0),
        Err(code) => told(format!("no pipe (Windows error {code})"), REFUSED_EXIT),
    }
}

#[cfg(not(windows))]
fn follow(_order: Order) -> ! {
    told("this helper runs only on Windows", REFUSED_EXIT)
}
