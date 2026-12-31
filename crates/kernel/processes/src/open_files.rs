//! How many files this process may hold open, and how many the programs it starts may.

use std::io;
use std::sync::OnceLock;

use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};

/// The files a program that waits with `select` can hold open.
const SELECT_MAX: u64 = 1024;
/// The files this process is given, far more than all of its agents together need.
const OWN_MAX: u64 = 4096;

/// What a program started from here may hold open, once this process may hold more.
static CHILDREN: OnceLock<Rlimit> = OnceLock::new();

/// A limit no lower than the one found and, up to `files`, as high as the hard one lets it be.
fn at_least(found: &Rlimit, files: u64) -> Rlimit {
    let most = found.maximum.map_or(files, |hard| hard.min(files));
    Rlimit {
        current: found.current.map(|now| now.max(most)),
        maximum: found.maximum,
    }
}

/// Lets this process hold more files open than it was started with. A program it starts from then
/// on through [`crate::spawn_gate`] gets what this process was started with, or as many as `select`
/// can wait for when that is more. It gets what this process has now only where this process holds
/// so many files that it could not be started under the lower limit.
///
/// # Errors
///
/// The system's own, with the limit as it was.
pub fn raise() -> io::Result<()> {
    let found = getrlimit(Resource::Nofile);
    CHILDREN.get_or_init(|| at_least(&found, SELECT_MAX));
    Ok(setrlimit(Resource::Nofile, at_least(&found, OWN_MAX))?)
}

/// Gives this process its own limit back when dropped.
pub(crate) struct Lowered(Rlimit);

impl Drop for Lowered {
    fn drop(&mut self) {
        let own = self.0;
        setrlimit(Resource::Nofile, own).expect("a limit this process had");
    }
}

/// Whether a call failed because this process may hold no further file. Input: the failure.
pub(crate) fn none_free(error: &io::Error) -> bool {
    error.raw_os_error() == Some(rustix::io::Errno::MFILE.raw_os_error())
}

/// Has this process hold no more files than a program it starts, which takes the limit over as it
/// starts. A file already open stays open. The caller starts one program at a time. Output: what
/// ends that, none where nothing was raised, or the system's refusal.
pub(crate) fn lowered() -> io::Result<Option<Lowered>> {
    let Some(children) = CHILDREN.get() else {
        return Ok(None);
    };
    let own = getrlimit(Resource::Nofile);
    if own.current == children.current {
        return Ok(None);
    }
    setrlimit(Resource::Nofile, *children)?;
    Ok(Some(Lowered(own)))
}

#[cfg(test)]
mod tests {
    use std::process::{Command, Stdio};

    use super::*;
    use crate::spawn_gate;

    fn own() -> Option<u64> {
        getrlimit(Resource::Nofile).current
    }

    /// What a program started from here is allowed.
    fn childs() -> String {
        let mut asked = Command::new("/bin/sh");
        asked.args(["-c", "ulimit -S -n"]).stdin(Stdio::null());
        asked.stdout(Stdio::piped()).stderr(Stdio::inherit());
        let told = spawn_gate::output(&mut asked).expect("it runs").stdout;
        String::from_utf8(told).expect("a number").trim().to_owned()
    }

    fn alone(row: &str, prelude: &str) {
        let folder = tempfile::tempdir().expect("a folder");
        let row = format!("open_files::tests::{row}");
        spawn_gate::row_alone(&row, prelude, folder.path());
    }

    #[test]
    #[ignore = "run by the row below in a process of its own"]
    fn raised_from_few() {
        assert_eq!((own(), childs()), (Some(256), "256".to_owned()));
        for _ in 0..2 {
            raise().expect("raised");
            let files: Result<Vec<_>, _> = (0..1500)
                .map(|_| std::fs::File::open("/dev/null"))
                .collect();
            drop(files.expect("this process opens many"));
            assert_eq!(childs(), "1024");
            assert_eq!(own(), Some(OWN_MAX));
        }
    }

    #[test]
    #[ignore = "run by the row below in a process of its own"]
    fn raised_from_many() {
        raise().expect("raised");
        assert_eq!((own(), childs()), (Some(OWN_MAX), "2000".to_owned()));
    }

    #[test]
    #[ignore = "run by the row below in a process of its own"]
    fn kept_by_a_hard_limit() {
        raise().expect("raised");
        assert_eq!((own(), childs()), (Some(300), "300".to_owned()));
    }

    #[test]
    #[ignore = "run by the row below in a process of its own"]
    fn raised_and_full() {
        raise().expect("raised");
        let files: Result<Vec<_>, _> = (0..1500)
            .map(|_| std::fs::File::open("/dev/null"))
            .collect();
        let mut files = files.expect("this process opens many");
        assert_eq!(childs(), OWN_MAX.to_string());
        assert_eq!(own(), Some(OWN_MAX));
        drop(files.drain(..16));
        assert_eq!(childs(), "1024");
        assert_eq!(own(), Some(OWN_MAX));
    }

    /// A process that holds more files than a child may still starts one: with this process's
    /// limit while no number under the child's is free, and with the child's once one is.
    #[test]
    fn a_child_starts_however_many_files_this_process_holds() {
        alone("raised_and_full", "ulimit -S -n 256");
    }

    /// This process may open more files than it was started with and its children never inherit
    /// that: they get no more than `select` can wait for, unless this process was given more.
    #[test]
    fn a_raised_limit_is_not_given_to_a_child() {
        alone("raised_from_few", "ulimit -S -n 256");
        alone("raised_from_many", "ulimit -S -n 2000");
        alone("kept_by_a_hard_limit", "ulimit -n 300");
    }
}
