use std::path::Path;
use std::process::Command;

use kernel_processes::exec::Containment;

struct Unconfirming;

impl Containment for Unconfirming {
    fn end(self: Box<Self>) -> Result<(), &'static str> {
        Err("still_running")
    }
}

/// Starts a process whose end is not confirmed, unless it is the host's own git.
pub(super) fn unconfirming(
    command: &mut Command,
) -> std::io::Result<(std::process::Child, Option<Box<dyn Containment>>)> {
    let is_git = |word: &std::ffi::OsStr| Path::new(word).file_name() == Some("git".as_ref());
    let own = is_git(command.get_program()) || command.get_args().any(is_git);
    let child = kernel_processes::spawn_gate::spawn(command)?;
    if own {
        return Ok((child, None));
    }
    Ok((child, Some(Box::new(Unconfirming))))
}
