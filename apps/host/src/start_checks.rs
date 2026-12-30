//! What the host checks before it starts: which account runs it, and that nobody else who
//! uses the computer could replace a program it is about to run.

use std::path::Path;

use kernel_processes::finding::{Missing, Refusal, Resolved};

use crate::search_places::NARROWED;

#[cfg(test)]
mod tests;

/// A start refused because someone else who uses this computer could replace the program.
pub(crate) const PROGRAM_REPLACEABLE: &str = "exec_program_replaceable";

/// The variable in which a test names the account a debug build with `test-support` is to
/// believe runs it. No release build reads it.
const TEST_RUN_BY: &str = "CRAZYAGENT_TEST_RUN_BY";

/// The account that runs the host.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RunBy {
    /// The owner, with the owner's own rights.
    Owner,
    /// An administrator who gave the host an administrator's rights.
    Administrator,
    /// An account whose every program has an administrator's rights: the built-in
    /// Administrator, or any administrator while User Account Control is off.
    AlwaysAdministrator,
    /// Windows did not say.
    Unknown,
}

/// Why the host does not start: the code it ends with, the words its owner reads, and the
/// words for an owner who ran a `crazyagent service` command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct NotStarted {
    pub code: &'static str,
    pub words: &'static str,
    pub command: &'static str,
}

const AS_ADMINISTRATOR: NotStarted = NotStarted {
    code: "host_run_as_administrator",
    words: "CrazyAgent runs as administrator, so it didn't start. Nothing was changed. Start \
            CrazyAgent as your own user, without \"Run as administrator\", then try again.",
    command: "This command runs as administrator, so it changed nothing. Open a terminal as \
              your own user, without \"Run as administrator\", then run it again.",
};

const ALWAYS_ADMINISTRATOR: NotStarted = NotStarted {
    code: "host_always_administrator",
    words: "This Windows account always runs programs as administrator, so CrazyAgent didn't \
            start. Nothing was changed. Use a standard Windows account. Or, if User Account \
            Control is off, turn it on, restart the computer, then try again.",
    command: "This Windows account always runs programs as administrator, so this command \
              changed nothing. Use a standard Windows account. Or, if User Account Control is \
              off, turn it on, restart the computer, then run it again.",
};

const ACCOUNT_UNREAD: NotStarted = NotStarted {
    code: "host_account_unread",
    words: "CrazyAgent can't tell whether it runs as administrator, so it didn't start. Nothing \
            was changed. Start CrazyAgent as your own user, then try again.",
    command: "CrazyAgent can't tell whether this command runs as administrator, so it changed \
              nothing. Open a terminal as your own user, then run it again.",
};

/// Whether the host may start for the account that runs it. Input: the account. Output:
/// nothing, or why it does not start.
pub(crate) const fn may_start(by: RunBy) -> Result<(), NotStarted> {
    match by {
        RunBy::Owner => Ok(()),
        RunBy::Administrator => Err(AS_ADMINISTRATOR),
        RunBy::AlwaysAdministrator => Err(ALWAYS_ADMINISTRATOR),
        RunBy::Unknown => Err(ACCOUNT_UNREAD),
    }
}

/// Whether the host ended with one of this file's codes. Input: why it ended. Output: the
/// answer.
pub(crate) fn refused(ended: &str) -> bool {
    [AS_ADMINISTRATOR, ALWAYS_ADMINISTRATOR, ACCOUNT_UNREAD]
        .iter()
        .any(|refusal| refusal.code == ended)
}

/// The account that runs this host: in a build for tests the one the test names, else the
/// one the system reports. Output: the account.
pub(crate) fn run_by() -> RunBy {
    if !NARROWED {
        return reported();
    }
    match std::env::var(TEST_RUN_BY).as_deref() {
        Ok("administrator") => RunBy::Administrator,
        Ok("always_administrator") => RunBy::AlwaysAdministrator,
        Ok("unknown") => RunBy::Unknown,
        _ => RunBy::Owner,
    }
}

/// The account as this process's token names it. Output: the account.
#[cfg(windows)]
fn reported() -> RunBy {
    match crazyagent_win_sandbox::elevated() {
        Ok(true) => match crazyagent_win_sandbox::elevated_on_request() {
            Ok(false) => RunBy::AlwaysAdministrator,
            Ok(true) | Err(_) => RunBy::Administrator,
        },
        Ok(false) => RunBy::Owner,
        Err(error) => {
            eprintln!("host_account_unread {error}");
            RunBy::Unknown
        }
    }
}

/// The account on a system that has no "Run as administrator". Output: the owner.
#[cfg(not(windows))]
const fn reported() -> RunBy {
    RunBy::Owner
}

/// Whether the finder passed over a program because someone else could replace it. Input:
/// what the finder answered. Output: the answer.
pub(crate) fn replaceable(missing: &Missing) -> bool {
    missing
        .refused
        .as_ref()
        .is_some_and(|refused| matches!(refused.why, Refusal::OthersCanChange(_)))
}

/// Refuses a found program unless every file that starts it, the program and what runs it,
/// passes the system's check. Input: the found program. Output: nothing, or
/// [`PROGRAM_REPLACEABLE`].
pub(crate) fn only_ours(found: &Resolved) -> Result<(), &'static str> {
    each_passes(&found.grants(), checked)
}

/// Refuses the files unless each passes; one the check cannot read does not. Inputs: the
/// files and the check. Output: nothing, or [`PROGRAM_REPLACEABLE`].
fn each_passes<P: AsRef<Path>>(
    files: &[P],
    check: impl Fn(&Path) -> Result<(), String>,
) -> Result<(), &'static str> {
    assert!(!files.is_empty(), "a program is a file");
    for file in files {
        if let Err(reason) = check(file.as_ref()) {
            eprintln!("host_program_refused {reason}");
            return Err(PROGRAM_REPLACEABLE);
        }
    }
    Ok(())
}

/// The kernel's check of a program on Windows: its real file, its folder and every folder
/// above belong to the owner, Windows or an administrator, and nobody else may change them.
/// Input: the file. Output: nothing, or why it does not pass.
#[cfg(windows)]
fn checked(file: &Path) -> Result<(), String> {
    crazyagent_win_sandbox::program_trusted(file).map_err(|error| error.to_string())
}

/// The check on a system whose finder already judged the owner and mode of the file and of
/// every folder above it. Output: nothing.
#[cfg(not(windows))]
fn checked(_: &Path) -> Result<(), String> {
    Ok(())
}
