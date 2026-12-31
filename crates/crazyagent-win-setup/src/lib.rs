//! The administrator step of the Windows installer: it opens four places to CrazyAgent's agents
//! only, keeps the two devices among them open after a restart, and takes all of it back when
//! the last account that installed CrazyAgent removes it.
#![cfg_attr(not(windows), forbid(unsafe_code))]

pub mod files;
pub mod request;
pub mod steps;
pub mod task;
pub mod text;
#[cfg(windows)]
mod win;

use std::ffi::OsString;
use std::process::ExitCode;

/// The lasting program as the build put it in here, empty in a build that was given none.
const CARRIED: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/agent-access.exe"));

/// Stands in on other systems, where the workspace's checks still build both programs.
#[cfg(not(windows))]
mod win {
    use crate::request::{Access, Ended, Setup};

    const ELSEWHERE: &str = "this runs only on Windows\n";

    pub fn setup(_: &Setup, _: &[u8]) -> (Ended, String) {
        (Ended::Failed, ELSEWHERE.into())
    }

    pub fn access(_: &Access) -> (Ended, String) {
        (Ended::Failed, ELSEWHERE.into())
    }
}

/// Runs the program inside the installer. Input: its arguments. Output: how it ended, as an
/// [`request::Ended`].
pub fn setup(args: &[OsString]) -> ExitCode {
    ended(request::setup(args).map(|request| win::setup(&request, CARRIED)))
}

/// Runs the lasting program. Input: its arguments. Output: how it ended, as an
/// [`request::Ended`].
pub fn access(args: &[OsString]) -> ExitCode {
    ended(request::access(args).map(|request| win::access(&request)))
}

fn ended(told: Result<(request::Ended, String), &'static str>) -> ExitCode {
    let (ended, lines) =
        told.unwrap_or_else(|why| (request::Ended::Failed, format!("not run: {why}\n")));
    eprint!("{lines}");
    ExitCode::from(ended as u8)
}
