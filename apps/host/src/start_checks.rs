//! What the host checks before it starts: which account runs it.

use crate::search_places::NARROWED;

#[cfg(test)]
mod tests;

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
    /// Windows did not say.
    Unknown,
}

/// Why the host does not start: the code it ends with and the words its owner reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct NotStarted {
    pub code: &'static str,
    pub words: &'static str,
}

const AS_ADMINISTRATOR: NotStarted = NotStarted {
    code: "host_run_as_administrator",
    words: "CrazyAgent runs as administrator, so it didn't start. Nothing was changed. Start \
            CrazyAgent as your own user, without \"Run as administrator\", then try again.",
};

const ACCOUNT_UNREAD: NotStarted = NotStarted {
    code: "host_account_unread",
    words: "CrazyAgent can't tell whether it runs as administrator, so it didn't start. Nothing \
            was changed. Start CrazyAgent as your own user, then try again.",
};

/// Whether the host may start for the account that runs it. Input: the account. Output:
/// nothing, or why it does not start.
pub(crate) const fn may_start(by: RunBy) -> Result<(), NotStarted> {
    match by {
        RunBy::Owner => Ok(()),
        RunBy::Administrator => Err(AS_ADMINISTRATOR),
        RunBy::Unknown => Err(ACCOUNT_UNREAD),
    }
}

/// Whether the host ended with one of this file's codes. Input: why it ended. Output: the
/// answer.
pub(crate) fn refused(ended: &str) -> bool {
    [AS_ADMINISTRATOR, ACCOUNT_UNREAD]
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
        Ok("unknown") => RunBy::Unknown,
        _ => RunBy::Owner,
    }
}

/// The account as this process's token names it. Output: the account.
#[cfg(windows)]
fn reported() -> RunBy {
    match crazyagent_win_sandbox::elevated() {
        Ok(true) => RunBy::Administrator,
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
