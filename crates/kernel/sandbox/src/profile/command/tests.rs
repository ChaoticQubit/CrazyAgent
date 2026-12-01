use super::*;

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

/// The warden a session or pane shim forks kills every process in its sandbox again until a
/// kill finds none left, and reports fired only then, so a process forked between two passes
/// cannot outlive a fired warden.
#[test]
fn the_warden_kills_until_none_is_left_and_reports_fired_only_then() {
    for shim in [SESSION_SHIM[3], PANE_SHIM[3]] {
        assert!(
            shim.contains("if (!kill(9, -1))"),
            "the kill repeats: {shim}"
        );
        assert!(
            shim.contains("$!{ESRCH}"),
            "the kill ends on none left: {shim}"
        );
        assert!(
            shim.contains(r#"syswrite($line, "F") if $gone"#),
            "fired is reported only once none is left: {shim}"
        );
        assert!(!shim.contains(r#"syswrite($line, "F"); kill(9, -1)"#));
    }
}

/// A keeper whose warden found signals not confined keeps its pane, as for every report but a
/// fired one, so the engine's stop reads the pane's cleanup as uncertain instead of confirmed.
#[test]
fn a_keeper_whose_warden_found_signals_unconfined_never_confirms_its_pane() {
    assert!(KEEPER[4].contains(r#"POSIX::_exit(0) if $said =~ /\AA[sc]*F\z/ || $why eq "HUP";"#));
    assert!(!KEEPER[4].contains(r#"$said eq "U""#));
}

/// The longest a keeper may take to end once nothing is left to hold it: its report read is
/// at most 4 s, and the hold checks its parent once a second.
const KEEPER_END_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

/// Waits up to [`KEEPER_END_WAIT`] for a process to be gone. Input: its id. Output: whether it
/// is gone in time.
fn gone_within(pid: rustix::process::Pid) -> bool {
    let deadline = std::time::Instant::now() + KEEPER_END_WAIT;
    while rustix::process::test_kill_process(pid).is_ok() {
        if std::time::Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    true
}

/// The shell an orphaned keeper starts through: it waits for the row's go, starts the keeper
/// in the background, hands over its id, then waits for the row to close its input and leaves
/// with success, as that read ends at the closed input.
const ORPHANING_SHELL: &str = concat!(
    "read -r go && [ \"$go\" = go ] || exit 1; ",
    "\"$@\" < /dev/null > /dev/null 2>&1 & echo $!; read -r _; exit 0"
);

/// A keeper running `command` with no warden, started by a shell in a process group of its
/// own once the row named that group, which leaves once the row has read the keeper's id, so
/// the keeper's parent is then the system's. A failure before the group is named starts no
/// keeper, and any later failure ends the whole group, so no keeper is left unrecorded.
/// Inputs: a marker naming the row and the command. Output: the keeper's id.
fn orphan_keeper(marker: &str, command: &[&str]) -> rustix::process::Pid {
    use std::io::BufRead;
    use std::os::unix::process::CommandExt;

    let mut launch = std::process::Command::new("/bin/sh");
    launch
        .arg("-c")
        .arg(ORPHANING_SHELL)
        .arg(marker)
        .args(KEEPER)
        .args(command)
        .process_group(0)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null());
    let mut shell = kernel_processes::spawn_gate::spawn(&mut launch).unwrap();
    let Some(group) = i32::try_from(shell.id())
        .ok()
        .and_then(rustix::process::Pid::from_raw)
    else {
        drop(shell.stdin.take());
        let _ = shell.wait();
        panic!("the keeper's shell id is not a process id; it started no keeper");
    };
    let go = shell
        .stdin
        .as_mut()
        .map(|input| std::io::Write::write_all(input, b"go\n"));
    if !matches!(go, Some(Ok(()))) {
        drop(shell.stdin.take());
        let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
        let _ = shell.wait();
        panic!("the keeper's shell took no go");
    }
    let mut line = String::new();
    let read = shell
        .stdout
        .take()
        .map(|out| std::io::BufReader::new(out).read_line(&mut line));
    let keeper = match read {
        Some(Ok(_)) => line
            .trim()
            .parse::<i32>()
            .ok()
            .and_then(rustix::process::Pid::from_raw),
        _ => None,
    };
    drop(shell.stdin.take());
    let left = shell.wait().is_ok_and(|status| status.success());
    match keeper {
        Some(keeper) if left => keeper,
        _ => {
            let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
            panic!("the keeper's shell did not hand over its id: {line:?}, left {left}");
        }
    }
}

/// Ends a keeper a row started, so a red row leaves no keeper behind: a hangup first, then a
/// kill of the same process when the hangup did not end it, then fails with `why`. Inputs: the
/// keeper's id and the failure.
fn end_keeper_and_fail(pid: rustix::process::Pid, why: &str) -> ! {
    let _ = rustix::process::kill_process(pid, rustix::process::Signal::HUP);
    if !gone_within(pid) {
        let _ = rustix::process::kill_process(pid, rustix::process::Signal::KILL);
        let killed = gone_within(pid);
        panic!("{why}; the row's own keeper outlived its hangup, and the kill ended it: {killed}");
    }
    panic!("{why}");
}

/// A keeper whose command ended without a fired warden, whose engine is gone, ends instead of
/// holding forever with nothing left to hang it up.
#[test]
fn a_keeper_left_by_its_engine_ends_once_its_command_ended_unconfirmed() {
    let pid = orphan_keeper("hold-orphan-1", &["/bin/sh", "-c", "exit 0"]);
    if !gone_within(pid) {
        end_keeper_and_fail(
            pid,
            "a keeper with no engine left holds after its command ended",
        );
    }
}

/// Ends the process group of a keeper a row started as its own group leader, the keeper's
/// command with it, and reaps the keeper, then fails with `why`. Inputs: the keeper, its group
/// and the failure.
fn end_group_and_fail(
    child: &mut std::process::Child,
    group: rustix::process::Pid,
    why: &str,
) -> ! {
    let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
    let _ = child.wait();
    panic!("{why}");
}

/// A keeper asked to stop that is then hung up while it still reads its warden's report ends
/// with that hangup instead of holding the pane forever.
#[test]
fn a_keeper_hung_up_while_reading_its_report_ends() {
    use std::os::unix::process::CommandExt;

    let mut keeper = std::process::Command::new(KEEPER[0]);
    keeper
        .args(&KEEPER[1..])
        .args(["/bin/sleep", "30"])
        .process_group(0)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    let mut child = kernel_processes::spawn_gate::spawn(&mut keeper).unwrap();
    let Some(group) = i32::try_from(child.id())
        .ok()
        .and_then(rustix::process::Pid::from_raw)
    else {
        let _ = child.kill();
        let _ = child.wait();
        panic!("the keeper's id is not a process id");
    };
    std::thread::sleep(std::time::Duration::from_millis(500));
    if rustix::process::kill_process(group, rustix::process::Signal::TERM).is_err() {
        end_group_and_fail(&mut child, group, "the keeper refused terminate");
    }
    std::thread::sleep(std::time::Duration::from_millis(500));
    if rustix::process::kill_process(group, rustix::process::Signal::HUP).is_err() {
        end_group_and_fail(&mut child, group, "the keeper refused hangup");
    }
    let deadline = std::time::Instant::now() + KEEPER_END_WAIT;
    let ended = loop {
        match child.try_wait() {
            Ok(Some(_)) => break true,
            Ok(None) if std::time::Instant::now() >= deadline => break false,
            Ok(None) => std::thread::sleep(std::time::Duration::from_millis(50)),
            Err(_) => end_group_and_fail(&mut child, group, "the keeper could not be waited on"),
        }
    };
    if !ended {
        end_group_and_fail(
            &mut child,
            group,
            "a keeper hung up while reading its report still holds",
        );
    }
    let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
}
