use super::*;
use crate::poll_support::poll_until;
use crazyagent_macos_fs::{Birth, birth, signal_born};
use kernel_processes::exec::{End, Owner, RunId, Runs};
use rustix::process::Signal;
use std::path::Path;

const OWNER: Owner = Owner(1);

const WAIT: Duration = Duration::from_secs(20);

/// How often a row may see an end that is not confirmed, as a process another program detaches in
/// the same moment makes it.
const TRIES: usize = 20;

/// Starts a process whose parent ended and which made a session of its own, and prints its number.
const DETACH: &str = r#"/usr/bin/perl -mPOSIX -e '
    my $middle = fork() // exit 1;
    if (!$middle) {
        if (!fork()) {
            POSIX::setsid() > 0 or POSIX::_exit(1);
            syswrite(STDOUT, "$$\n");
            close STDIN; close STDOUT; close STDERR;
            exec "/bin/sleep", "60";
        }
        POSIX::_exit(0);
    }
    waitpid($middle, 0);
'"#;

/// A process a row's own run detached, ended on drop by its own birth.
struct Detached {
    pid: i32,
    unique: u64,
}

impl Detached {
    fn printed(runs: &Runs, run: RunId) -> Self {
        let mut pid = None;
        assert!(poll_until(Instant::now() + WAIT, || {
            let said = runs.read(OWNER, run, 0).expect("a run").data;
            let said = String::from_utf8(said).expect("a number");
            pid = said.strip_suffix('\n').and_then(|said| said.parse().ok());
            pid.is_some()
        }));
        let pid = pid.expect("the detached process said its number");
        let unique = birth(pid).expect("it is running").ids.unique;
        Self { pid, unique }
    }

    /// Its birth until it ended. One that ended and that launchd has not reaped yet still takes a
    /// signal by its number, but runs nothing and holds no file.
    fn running(&self) -> Option<Birth> {
        birth(self.pid).filter(|born| born.ids.unique == self.unique && !born.ended)
    }
}

impl Drop for Detached {
    fn drop(&mut self) {
        if let Some(born) = self.running() {
            let _ = signal_born(self.pid, &born, Signal::KILL.as_raw());
        }
    }
}

fn started(runs: &Runs, script: &str) -> RunId {
    let mut command = Command::new("/bin/sh");
    command.args(["-c", script]);
    runs.start(OWNER, &mut command, Path::new("/bin/sh"), true)
        .expect("started")
}

/// Starts a run that detaches a process and then waits, ends it, and does so again until its end
/// is confirmed.
fn confirmed(end_of: impl Fn(&Runs, RunId) -> End) {
    let whole = (0..TRIES).any(|_| {
        let runs = Runs::contained(followed);
        let run = started(&runs, &format!("{DETACH}\nread -r go"));
        let detached = Detached::printed(&runs, run);
        let end = end_of(&runs, run);
        assert!(
            detached.running().is_none() || end == End::Unconfirmed,
            "{end:?}"
        );
        end == End::Whole
    });
    assert!(whole, "no end of {TRIES} was confirmed");
}

#[test]
fn a_stop_of_an_unsandboxed_run_ends_a_process_it_detached() {
    confirmed(|runs, run| runs.kill(OWNER, run).expect("a run"));
}

#[test]
fn an_unsandboxed_run_that_ends_by_itself_ends_a_process_it_detached() {
    confirmed(|runs, run| {
        runs.write(OWNER, run, b"go\n").expect("written");
        assert!(poll_until(Instant::now() + WAIT, || {
            runs.read(OWNER, run, 0).expect("a run").ended
        }));
        runs.end(OWNER, run).expect("a run")
    });
}
