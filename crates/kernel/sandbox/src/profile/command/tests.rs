use super::*;
use crate::poll_support::poll_until;

/// A confined pane command the keeper wraps reads back as the same command, and the
/// boundary program is the sandbox runner.
#[test]
fn a_kept_pane_reads_back_as_the_command_it_wrapped() {
    let plain: Vec<String> = [SANDBOX_EXEC, "-f", "/tmp/agent.sb", "/bin/zsh", "-l"]
        .iter()
        .map(|part| (*part).to_owned())
        .collect();
    let kept = kept_pane(plain.clone(), None).unwrap();
    assert_eq!(kept.len(), KEEPER.len() + PANE_SHIM.len() + plain.len());
    assert_eq!(unkept_pane(&kept), Some(plain));
    assert!(starts_at_boundary(std::ffi::OsStr::new(SANDBOX_EXEC)));
}

/// The keeper's words around `program` under `profile`, as a server keeper starts one.
fn kept(profile: &Path, program: &[&str]) -> Vec<String> {
    let plain = [SANDBOX_EXEC, "-f", profile.to_str().unwrap()]
        .iter()
        .chain(program)
        .map(|part| (*part).to_owned())
        .collect();
    kept_pane(plain, None).unwrap()
}

/// A command with a cleared environment, no terminal and no output. Input: its words.
fn quiet(words: &[String]) -> Command {
    let mut command = Command::new(&words[0]);
    command
        .args(&words[1..])
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .process_group(0);
    command
}

/// Starts a keeper whose starter has ended. Inputs: the keeper's words and the deadline reads
/// it is given, if any. Output: its process number.
fn left(words: Vec<String>, deadline: Option<String>) -> rustix::process::Pid {
    let mut starter = vec!["/bin/sh".into(), "-c".into(), LEAVES.into(), "sh".into()];
    starter.extend(words);
    let mut starter = quiet(&starter);
    if let Some(deadline) = deadline {
        starter.env(KEEPER_DEADLINE, deadline);
    }
    let said = kernel_processes::spawn_gate::collected(&mut starter).unwrap();
    assert!(said.status.success());
    let number = String::from_utf8(said.stdout).unwrap();
    rustix::process::Pid::from_raw(number.trim().parse().unwrap()).unwrap()
}

/// Leaves its words running and says their process number.
const LEAVES: &str = r#""$@" > /dev/null 2>&1 & echo $!"#;

/// Whether a keeper is gone within `wait`, leaving one that is not alone. Inputs: its process
/// number and the wait. Output: the answer.
fn gone_within(keeper: rustix::process::Pid, wait: std::time::Duration) -> bool {
    poll_until(std::time::Instant::now() + wait, || {
        rustix::process::test_kill_process(keeper).is_err()
    })
}

/// Whether a left keeper ends within `wait`; one that does not is ended here. Inputs: its
/// process number and the wait. Output: the answer.
fn ends_within(keeper: rustix::process::Pid, wait: std::time::Duration) -> bool {
    let ended = gone_within(keeper, wait);
    if !ended {
        let _ = rustix::process::kill_process(keeper, rustix::process::Signal::KILL);
    }
    ended
}

const BOUND: std::time::Duration = std::time::Duration::from_secs(20);

/// The words of the keeper and of the pane shim that the process crate's rows start are the
/// ones the app starts.
#[test]
fn the_rows_copy_of_the_keeper_and_the_shim_is_the_apps() {
    let copy = include_str!("../../../../processes/src/terminal/tmux/test_seams.rs");
    assert!(copy.contains(KEEPER[5]));
    assert!(copy.contains(PANE_SHIM[4]));
}

/// A keeper whose command cannot start, as under a profile the system refuses, ends by itself,
/// and cleanly, since nothing ran, whether its starter still runs or not.
#[test]
fn a_keeper_whose_command_cannot_start_ends_by_itself() {
    let folder = tempfile::tempdir().unwrap();
    let profile = folder.path().join("empty.sb");
    std::fs::write(&profile, "").unwrap();
    let words = kept(&profile, &["/usr/bin/false"]);
    let mut command = quiet(&words);
    command.stdout(std::process::Stdio::null());
    let mut keeper = kernel_processes::spawn_gate::spawn(&mut command).unwrap();
    let ended = crate::profile::warden::fixture::reaped_within(&mut keeper, BOUND);
    if !ended {
        keeper.kill().unwrap();
    }
    let status = keeper.wait().unwrap();
    assert!(ended, "the keeper stayed");
    assert!(status.success(), "{status}");
    assert!(
        ends_within(left(words, None), BOUND),
        "a left keeper stayed"
    );
}

/// A keeper whose starter ended has its command ended and ends, at once without a deadline
/// record and after the late reads with one it can never read.
#[test]
fn a_keeper_whose_starter_ended_ends_its_command_and_itself() {
    let run = crate::profile::warden::fixture::DetachingRun::new(&crate::test_hooks::STAND_IN);
    let words = kept(&run.profile, &["/bin/sleep", "60"]);
    let missing = run.project.join("no-record");
    for deadline in [None, Some(format!("1 2 {}", missing.display()))] {
        let keeper = left(words.clone(), deadline.clone());
        assert!(ends_within(keeper, BOUND), "stayed with {deadline:?}");
    }
}

/// A server keeper whose starter ended keeps its server until the deadline it read, so a
/// restarted app finds the server.
#[test]
fn a_server_keeper_whose_starter_ended_lasts_until_its_deadline() {
    use std::os::unix::fs::PermissionsExt;
    let run = crate::profile::warden::fixture::DetachingRun::new(&crate::test_hooks::STAND_IN);
    let record = run.project.join("deadline");
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    std::fs::write(&record, (now + 8).to_string()).unwrap();
    std::fs::set_permissions(&record, std::fs::Permissions::from_mode(0o600)).unwrap();
    let words = kept(&run.profile, &["/bin/sleep", "60"]);
    let keeper = left(words, Some(format!("1 2 {}", record.display())));
    assert!(!gone_within(keeper, std::time::Duration::from_secs(4)));
    assert!(ends_within(keeper, BOUND), "stayed past its deadline");
}

#[test]
fn a_kept_pane_runs_its_command_whatever_the_launch_asks_of_perl() {
    let folder = tempfile::tempdir().unwrap();
    let profile = folder.path().join("open.sb");
    std::fs::write(&profile, "(version 1)\n(allow default)\n").unwrap();
    for value in ["SDA", "D", ""] {
        let words = kept(&profile, &["/bin/sh", "-c", "/bin/sleep 1; echo ran"]);
        let mut command = quiet(&words);
        command
            .env("LC_ALL", "en_US.UTF-8")
            .env("PERL_UNICODE", value)
            .stderr(std::process::Stdio::piped());
        let ran = kernel_processes::spawn_gate::collected(&mut command).unwrap();
        let said = String::from_utf8_lossy(&ran.stderr);
        assert!(ran.status.success(), "[{value}] {} {said}", ran.status);
        assert_eq!((&ran.stdout[..], &*said), (&b"ran\n"[..], ""), "[{value}]");
    }
}
