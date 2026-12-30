//! The administrator step of the Windows installer: it opens four places to CrazyAgent's agents
//! only, keeps the two devices among them open after a restart, and takes all of it back when
//! the last account that installed CrazyAgent removes it.
#![cfg_attr(not(windows), forbid(unsafe_code))]

pub mod request;
pub mod steps;
pub mod task;
pub mod text;
#[cfg(windows)]
mod win;

use std::ffi::OsString;
use std::process::ExitCode;

/// The lasting program as the build put it in here, empty in a build that was given none.
#[cfg(windows)]
const CARRIED: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/agent-access.exe"));

/// Runs the program inside the installer. Input: its arguments. Output: how it ended, as an
/// [`request::Ended`].
pub fn setup(args: &[OsString]) -> ExitCode {
    ended(request::setup(args).map(|request| {
        #[cfg(windows)]
        return win::setup(&request, CARRIED);
        #[cfg(not(windows))]
        elsewhere(request)
    }))
}

/// Runs the lasting program. Input: its arguments. Output: how it ended, as an
/// [`request::Ended`].
pub fn access(args: &[OsString]) -> ExitCode {
    ended(request::access(args).map(|request| {
        #[cfg(windows)]
        return win::access(&request);
        #[cfg(not(windows))]
        elsewhere(request)
    }))
}

#[cfg(not(windows))]
fn elsewhere<T>(_request: T) -> (request::Ended, String) {
    (request::Ended::Failed, "this runs only on Windows\n".into())
}

fn ended(told: Result<(request::Ended, String), &'static str>) -> ExitCode {
    let (ended, lines) =
        told.unwrap_or_else(|why| (request::Ended::Failed, format!("not run: {why}\n")));
    eprint!("{lines}");
    ExitCode::from(ended as u8)
}
