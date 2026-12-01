use super::fixture::{
    DetachingRun, RESPAWNING_RUN, RESPAWNS_MAX, reaped_within, survivors, survivors_in,
};
use super::*;
use crate::test_hooks::STAND_IN;
use rustix::process::Pid;
use std::os::unix::process::CommandExt;
use std::process::Stdio;

#[test]
fn the_profile_every_agent_gets_confines_its_signals_and_a_looser_one_does_not() {
    let run = DetachingRun::new(&STAND_IN);
    let generated = std::fs::read_to_string(&run.profile).unwrap();
    assert!(confines_signals(&generated));
    for looser in [
        generated.replace("(deny default)", "(allow default)"),
        generated.replace("(deny default)\n", ""),
        format!("{generated}(allow signal)\n"),
        format!("{generated}(allow signal (target others))\n"),
        format!("{generated}(allow file-read* signal)\n"),
        format!("{generated}(allow file-read* (literal \"x\\\"\") signal)\n"),
        format!("{generated}(allow file-read* (literal \"x signal)\n"),
        format!("{generated}(allow file-read* (literal \"x\") (allow default))\n"),
    ] {
        assert!(!confines_signals(&looser), "{looser}");
    }
}

#[test]
fn only_the_session_shim_under_a_confining_profile_gets_a_warden() {
    let run = DetachingRun::new(&STAND_IN);
    assert!(wardable(&run.command(&run.profile)).unwrap());
    let loose = run.project.join("loose.sb");
    std::fs::write(&loose, "(version 1)\n(allow default)\n").unwrap();
    assert!(!wardable(&run.command(&loose)).unwrap());
    let mut bare = Command::new(super::super::SANDBOX_EXEC);
    bare.arg("-f").arg(&run.profile).arg("/bin/sh");
    assert!(!wardable(&bare).unwrap());
    assert!(!wardable(&Command::new("/bin/sh")).unwrap());
}

#[test]
fn a_fired_warden_stops_every_process_its_run_detached_and_reports_it() {
    let run = DetachingRun::new(&STAND_IN);
    let (mut child, warden) = spawn(&mut run.command(&run.profile)).unwrap();
    let processes = run.processes();
    let warden = warden.unwrap();
    assert_eq!(warden.fire(FIRE_TIME), Ok(()));
    assert!(reaped_within(&mut child, Duration::from_secs(2)));
    assert_eq!(survivors(processes, Duration::from_secs(1)), []);
}

/// A project whose path holds the word `signal` gets the same confining profile, so its path
/// rules name `signal` while the one signal rule stays confined: the profile still confines
/// its signals, the run still gets a warden, and the warden still ends it.
#[test]
fn a_profile_granting_a_path_that_holds_signal_still_arms_its_warden() {
    arms_for_a_project_named("signal-app");
}

/// A project whose path holds `(allow default` names it only inside a quoted path, never as a
/// rule, so the profile still denies by default: it still confines its signals, the run still
/// gets a warden, and the warden still ends it.
#[test]
fn a_profile_granting_a_path_that_holds_allow_default_still_arms_its_warden() {
    arms_for_a_project_named("x(allow default");
}

/// Installs the agent profile for a project folder called `name`, checks a profile line names
/// it, then runs the detaching run under it and checks its warden arms and ends every process.
/// Input: the folder name.
fn arms_for_a_project_named(name: &str) {
    let run = DetachingRun::named(&STAND_IN, name);
    let generated = std::fs::read_to_string(&run.profile).unwrap();
    assert!(generated.lines().any(|line| line.contains(name)));
    assert!(confines_signals(&generated));
    let (mut child, warden) = spawn(&mut run.command(&run.profile)).unwrap();
    let processes = run.processes();
    let warden = warden.expect("a confining profile gets a warden");
    assert_eq!(warden.fire(FIRE_TIME), Ok(()));
    assert!(reaped_within(&mut child, Duration::from_secs(2)));
    assert_eq!(survivors(processes, Duration::from_secs(1)), []);
}

/// A run that keeps respawning a detached process, at most `RESPAWNS_MAX` times, is ended by
/// its warden's fire within `FIRE_TIME`, or the fire reports it unconfirmed: a confirmed fire
/// never leaves one of the run's processes alive.
#[test]
fn a_fired_warden_never_confirms_a_run_whose_respawned_process_still_lives() {
    assert!(RESPAWNING_RUN.contains(&format!("0 .. {}", RESPAWNS_MAX - 1)));
    let run = DetachingRun::new(&STAND_IN);
    let mut command = run.command_running(&run.profile, RESPAWNING_RUN);
    let (mut child, warden) = spawn(&mut command).unwrap();
    let respawner = run.written("respawner.pid");
    let mut processes = vec![run.written("leader.pid"), respawner];
    run.written("spawn-0.pid");
    let Some(warden) = warden else {
        let _ = rustix::process::kill_process(respawner, rustix::process::Signal::KILL);
        processes.extend(run.respawned());
        let ended = survivors_in(&processes, Duration::ZERO);
        let _ = child.kill();
        let _ = child.wait();
        panic!("a confining profile got no warden; ended {ended:?} by recorded pid");
    };
    let started = std::time::Instant::now();
    let fired = warden.fire(FIRE_TIME);
    assert!(started.elapsed() <= FIRE_TIME + Duration::from_millis(500));
    assert!(reaped_within(&mut child, Duration::from_secs(2)));
    let respawned = run.respawned();
    assert!(!respawned.is_empty() && respawned.len() <= RESPAWNS_MAX);
    processes.extend(respawned);
    let left = survivors_in(&processes, Duration::from_secs(1));
    match fired {
        Ok(()) => assert_eq!(left, []),
        Err(code) => assert_eq!(code, "warden_unconfirmed"),
    }
}

/// Starts a run whose session shim is forked by a process inside the run's own sandbox, so
/// the warden can signal the process that started it. Takes the run. Returns the child and
/// the engine's end of its warden.
fn unarmed_run(run: &DetachingRun) -> (std::process::Child, std::os::unix::net::UnixStream) {
    let mut command = Command::new(super::super::SANDBOX_EXEC);
    command
        .arg("-f")
        .arg(&run.profile)
        .args([
            "/usr/bin/perl",
            "-mPOSIX",
            "-e",
            "defined(my $pid = fork()) or exit 1; if (!$pid) { exec {$ARGV[0]} @ARGV; exit 1 } POSIX::close($ENV{CRAZYAGENT_WARDEN_FD}); waitpid($pid, 0)",
        ])
        .args(super::super::SESSION_SHIM)
        .args(["/bin/sh", "-c", "echo $$ > leader.pid; exec /bin/sleep 30"])
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .current_dir(&run.project)
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let (engine, warden) = kernel_processes::spawn_gate::unix_pair_std().unwrap();
    let handed = std::os::fd::OwnedFd::from(warden);
    command.env(
        WARDEN_FD,
        std::os::fd::AsRawFd::as_raw_fd(&handed).to_string(),
    );
    let child = kernel_processes::spawn_gate::spawn_handing(&mut command, handed).unwrap();
    (child, engine)
}

#[test]
fn a_warden_that_can_signal_the_process_that_started_it_does_not_arm() {
    let run = DetachingRun::new(&STAND_IN);
    let (mut child, engine) = unarmed_run(&run);
    assert_eq!(
        Warden::reported(engine, ARM_TIME).fire(FIRE_TIME),
        Err("warden_unarmed")
    );
    let harness = run.written("leader.pid");
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(rustix::process::test_kill_process(harness), Ok(()));
    assert!(child.try_wait().unwrap().is_none());
    rustix::process::kill_process(harness, rustix::process::Signal::KILL).unwrap();
    assert!(reaped_within(&mut child, Duration::from_secs(2)));
}

#[test]
fn an_unarmed_warden_that_already_exited_is_still_reported_unarmed() {
    let run = DetachingRun::new(&STAND_IN);
    let (mut child, engine) = unarmed_run(&run);
    let warden = Warden::reported(engine, ARM_TIME);
    assert_eq!(warden.report, b"U");
    assert_eq!(
        hear(
            &warden.engine,
            &mut [0_u8; 1],
            Instant::now() + Duration::from_secs(2)
        ),
        Heard::Closed
    );
    assert_eq!(warden.fire(FIRE_TIME), Err("warden_unarmed"));
    rustix::process::kill_process(run.written("leader.pid"), rustix::process::Signal::KILL)
        .unwrap();
    assert!(reaped_within(&mut child, Duration::from_secs(2)));
}

#[test]
fn a_warden_stops_its_run_when_the_engine_holding_its_end_is_killed() {
    let run = DetachingRun::new(&STAND_IN);
    let (mut child, warden) = spawn(&mut run.command(&run.profile)).unwrap();
    let processes = run.processes();
    let Warden { engine, .. } = warden.unwrap();
    let mut engine_process = kernel_processes::spawn_gate::spawn_handing(
        Command::new("/bin/sleep")
            .arg("30")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
        std::os::fd::OwnedFd::from(engine),
    )
    .unwrap();
    std::thread::sleep(Duration::from_millis(200));
    for process in processes {
        assert_eq!(rustix::process::test_kill_process(process), Ok(()));
    }
    engine_process.kill().unwrap();
    engine_process.wait().unwrap();
    assert!(reaped_within(&mut child, Duration::from_secs(2)));
    assert_eq!(survivors(processes, Duration::from_secs(1)), []);
}

#[test]
fn a_group_signal_right_after_spawn_cannot_reach_the_warden() {
    let run = DetachingRun::new(&STAND_IN);
    let (mut child, warden) = spawn(&mut run.command(&run.profile)).unwrap();
    rustix::process::kill_process_group(
        rustix::process::Pid::from_child(&child),
        rustix::process::Signal::TERM,
    )
    .unwrap();
    assert!(reaped_within(&mut child, Duration::from_secs(2)));
    assert_eq!(warden.unwrap().fire(FIRE_TIME), Ok(()));
}

#[test]
fn a_warden_that_fired_and_closed_before_the_engine_reads_is_confirmed() {
    let run = DetachingRun::new(&STAND_IN);
    let (mut child, warden) = spawn(&mut run.command(&run.profile)).unwrap();
    let processes = run.processes();
    let warden = warden.unwrap();
    warden.engine.shutdown(std::net::Shutdown::Write).unwrap();
    assert!(reaped_within(&mut child, Duration::from_secs(2)));
    assert_eq!(survivors(processes, Duration::from_secs(1)), []);
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(warden.fire(FIRE_TIME), Ok(()));
}

/// Starts runs at the same time, each through [`spawn`] from its own thread. Takes the runs.
/// Returns each run's child, warden and three processes, in the order given.
fn started_together(runs: &[&DetachingRun]) -> Vec<(std::process::Child, Warden, [Pid; 3])> {
    let barrier = std::sync::Barrier::new(runs.len());
    let barrier = &barrier;
    let started: Vec<(std::process::Child, Warden)> = std::thread::scope(|scope| {
        let threads: Vec<_> = runs
            .iter()
            .map(|run| {
                scope.spawn(move || {
                    barrier.wait();
                    let (child, warden) = spawn(&mut run.command(&run.profile)).unwrap();
                    (child, warden.unwrap())
                })
            })
            .collect();
        threads
            .into_iter()
            .map(|thread| thread.join().unwrap())
            .collect()
    });
    assert_eq!(started.len(), runs.len());
    started
        .into_iter()
        .zip(runs)
        .map(|((child, warden), run)| (child, warden, run.processes()))
        .collect()
}

/// Checks that a run still stands: its harness is not reaped and its detached processes
/// still take signals. Takes the label, the child and its three processes.
fn standing(label: &str, child: &mut std::process::Child, processes: [Pid; 3]) {
    std::thread::sleep(Duration::from_millis(200));
    assert!(child.try_wait().unwrap().is_none(), "{label} harness ended");
    for process in processes {
        assert_eq!(
            rustix::process::test_kill_process(process),
            Ok(()),
            "{label} lost {process:?}"
        );
    }
}

/// Starts three runs at the same time, ends the first by firing its warden and the second by
/// killing a process that holds its warden's end, as when the engine dies, and checks after
/// each end that only the ended run is gone. The third run's warden then still reports its
/// own kill. Takes the three runs.
fn each_warden_ends_only_its_own_run(runs: [&DetachingRun; 3]) {
    let mut started = started_together(&runs).into_iter();
    let (mut fired, fired_warden, fired_processes) = started.next().unwrap();
    let (mut orphaned, orphaned_warden, orphaned_processes) = started.next().unwrap();
    let (mut spared, spared_warden, spared_processes) = started.next().unwrap();
    assert!(started.next().is_none());
    standing("orphaned", &mut orphaned, orphaned_processes);
    standing("spared", &mut spared, spared_processes);

    assert_eq!(fired_warden.fire(FIRE_TIME), Ok(()));
    assert!(reaped_within(&mut fired, Duration::from_secs(2)));
    assert_eq!(survivors(fired_processes, Duration::from_secs(1)), []);
    standing("orphaned after the fire", &mut orphaned, orphaned_processes);
    standing("spared after the fire", &mut spared, spared_processes);

    let Warden { engine, .. } = orphaned_warden;
    let mut engine_process = kernel_processes::spawn_gate::spawn_handing(
        Command::new("/bin/sleep")
            .arg("30")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
        std::os::fd::OwnedFd::from(engine),
    )
    .unwrap();
    standing(
        "orphaned with its end handed",
        &mut orphaned,
        orphaned_processes,
    );
    engine_process.kill().unwrap();
    engine_process.wait().unwrap();
    assert!(reaped_within(&mut orphaned, Duration::from_secs(2)));
    assert_eq!(survivors(orphaned_processes, Duration::from_secs(1)), []);
    standing(
        "spared after the engine kill",
        &mut spared,
        spared_processes,
    );

    assert_eq!(spared_warden.fire(FIRE_TIME), Ok(()));
    assert!(reaped_within(&mut spared, Duration::from_secs(2)));
    assert_eq!(survivors(spared_processes, Duration::from_secs(1)), []);
}

#[test]
fn runs_started_together_from_one_profile_file_are_each_ended_only_by_their_own_warden() {
    let run = DetachingRun::new(&STAND_IN);
    let runs = [
        run.beside("fired"),
        run.beside("orphaned"),
        run.beside("spared"),
    ];
    assert!(runs.iter().all(|beside| beside.profile == run.profile));
    each_warden_ends_only_its_own_run([&runs[0], &runs[1], &runs[2]]);
}

#[test]
fn runs_started_together_from_their_own_profiles_are_each_ended_only_by_their_own_warden() {
    let runs = [
        DetachingRun::new(&STAND_IN),
        DetachingRun::new(&STAND_IN),
        DetachingRun::new(&STAND_IN),
    ];
    assert_ne!(runs[0].profile, runs[1].profile);
    assert_ne!(runs[1].profile, runs[2].profile);
    each_warden_ends_only_its_own_run([&runs[0], &runs[1], &runs[2]]);
}

/// Runs [`hear`] for `wait` on the engine end of a fresh pair while `peer` acts on the
/// warden's end on its own thread. Inputs: what the warden end does and the wait. Output:
/// what `hear` found and how many read passes it made.
fn heard_with(
    peer: impl FnOnce(std::os::unix::net::UnixStream) + Send + 'static,
    wait: Duration,
) -> (Heard, usize) {
    let (engine, warden) = kernel_processes::spawn_gate::unix_pair_std().unwrap();
    engine.set_nonblocking(true).unwrap();
    let acting = std::thread::spawn(move || peer(warden));
    let before = HEARD.get();
    let heard = hear(&engine, &mut [0_u8; 1], Instant::now() + wait);
    let passes = HEARD.get() - before;
    acting.join().unwrap();
    assert!(passes >= 1);
    (heard, passes)
}

#[test]
fn a_silent_warden_is_waited_for_in_one_wait_not_a_retry_loop() {
    let (heard, passes) = heard_with(
        |warden| {
            std::thread::sleep(Duration::from_millis(400));
            drop(warden);
        },
        Duration::from_millis(200),
    );
    assert_eq!(heard, Heard::Silent);
    assert!(passes <= 3, "{passes} read passes over a silent 200 ms");
}

#[test]
fn a_warden_report_that_comes_late_ends_the_wait_in_a_few_passes() {
    let (heard, passes) = heard_with(
        |mut warden| {
            use std::io::Write;

            std::thread::sleep(Duration::from_millis(100));
            warden.write_all(b"A").unwrap();
        },
        Duration::from_secs(2),
    );
    assert_eq!(heard, Heard::Bytes(1));
    assert!(passes <= 3, "{passes} read passes for a report 100 ms late");
}

#[test]
fn a_warden_end_closed_while_the_engine_waits_ends_the_wait_without_spinning() {
    let (heard, passes) = heard_with(
        |warden| {
            std::thread::sleep(Duration::from_millis(100));
            drop(warden);
        },
        Duration::from_secs(2),
    );
    assert_eq!(heard, Heard::Closed);
    assert!(
        passes <= 3,
        "{passes} read passes for an end closed 100 ms in"
    );
}
