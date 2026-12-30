use std::path::Path;

/// The argument a client passes to start a host that outlives it: the host ends at no stdin
/// close and, once it serves, writes its log to [`LOG_NAME`] and not to the client's pipe.
pub(super) const BACKGROUND: &str = "--background";

/// The background host's log in its state root.
#[cfg(unix)]
pub(super) const LOG_NAME: &str = "host.log";

/// Points stderr at the state root's log, so the host never writes to a pipe whose reader is
/// gone. Input: the state root. Output: nothing.
///
/// # Errors
///
/// When the log cannot be opened or stderr cannot be moved.
#[cfg(unix)]
pub(super) fn detach(state_root: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let unfollowed = rustix::fs::OFlags::NOFOLLOW.bits().cast_signed();
    let mut appending = std::fs::File::options();
    appending
        .custom_flags(unfollowed)
        .mode(0o600)
        .create(true)
        .append(true);
    let log = appending.open(state_root.join(LOG_NAME))?;
    rustix::stdio::dup2_stderr(log)?;
    Ok(())
}

/// No host runs in the background here, since stderr cannot be moved without unsafe code.
///
/// # Errors
///
/// Always.
#[cfg(not(unix))]
pub(super) fn detach(_: &Path) -> std::io::Result<()> {
    Err(std::io::ErrorKind::Unsupported.into())
}

#[cfg(all(test, unix))]
mod tests;
