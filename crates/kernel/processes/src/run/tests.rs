use super::*;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

/// The moved staging helper names its folder from the id its caller gives, so the engine's
/// own id source stays with the engine: the folder carries the id's first 24 characters,
/// is private, and a second folder from the same id is refused with the store code.
#[cfg(unix)]
#[test]
fn the_moved_helper_takes_its_id_from_the_caller() {
    let root = tempfile::tempdir().unwrap();
    let parent = root.path().join("setup");
    let id = "0123456789abcdef0123456789abcdef";
    let made = staging_folder(&parent, "pack", id).unwrap();
    assert_eq!(made, parent.join(".pack-0123456789abcdef01234567"));
    assert!(made.is_dir());
    assert_eq!(
        std::fs::metadata(&made).unwrap().permissions().mode() & 0o777,
        0o700
    );
    assert_eq!(
        staging_folder(&parent, "pack", id),
        Err(InstallError("setup_store_unavailable"))
    );
}

/// An id too short to name a staging folder is a caller bug, so it stops the helper
/// before anything is made.
#[cfg(unix)]
#[test]
#[should_panic(expected = "id.len() >= 24")]
fn a_staging_id_shorter_than_24_characters_stops_the_helper() {
    let parent = tempfile::tempdir().unwrap();
    let _ = staging_folder(parent.path(), "pack", "0123456789abcdef");
}

#[test]
fn version_reports_from_tmux_uv_and_graphify_read_the_same_way() {
    for (report, version) in [
        ("tmux 3.4\n", "3.4"),
        ("tmux next-3.5\n", "next-3.5"),
        ("uv 0.9.5 (0a1b2c3 2025-10-01)\n", "0.9.5"),
        ("graphify v0.9.9\n", "0.9.9"),
        ("0.9.9", "0.9.9"),
    ] {
        assert_eq!(
            reported_version(report.as_bytes()).unwrap().as_str(),
            version
        );
    }
    for report in ["", "tmux\n", "tmux 3.4;rm\n"] {
        assert_eq!(
            reported_version(report.as_bytes()),
            Err(InstallError("setup_version_unreadable"))
        );
    }
    assert_eq!(
        reported_version(&[0xff, b'3']),
        Err(InstallError("setup_version_unreadable"))
    );
}

#[cfg(target_os = "linux")]
#[test]
fn a_setup_command_keeps_its_report_fails_plainly_and_stops_at_its_limit() {
    let limit = Duration::from_secs(10);
    let report = run_bounded(Command::new("/bin/echo").args(["tmux", "3.4"]), limit, true).unwrap();
    assert_eq!(report, b"tmux 3.4\n");
    assert_eq!(
        run_bounded(Command::new("/bin/echo").arg("quiet"), limit, false),
        Ok(Vec::new())
    );
    assert_eq!(
        run_bounded(&mut Command::new("/bin/false"), limit, false),
        Err(InstallError("setup_install_failed"))
    );
    assert_eq!(
        run_bounded(
            &mut Command::new("/nonexistent/crazyagent-setup"),
            limit,
            false
        ),
        Err(InstallError("setup_install_failed"))
    );
    let started = Instant::now();
    assert_eq!(
        run_bounded(
            Command::new("/bin/sleep").arg("30"),
            Duration::from_millis(200),
            false
        ),
        Err(InstallError("setup_timeout"))
    );
    assert!(started.elapsed() < Duration::from_secs(10));
}

#[cfg(unix)]
#[test]
fn a_curl_or_tar_that_is_not_there_is_named_by_every_start() {
    let none = tempfile::tempdir().unwrap();
    let limit = Duration::from_secs(10);
    for (name, code) in [
        ("curl", "curl_missing"),
        ("tar", "tar_missing"),
        ("crazyagent-setup", "setup_install_failed"),
    ] {
        let program = none.path().join(name);
        let failed = Some(InstallError(code));
        let bounded = run_bounded(&mut Command::new(&program), limit, false);
        assert_eq!(bounded.err(), failed);
        assert_eq!(run_command(Command::new(&program), limit).err(), failed);
        let tails = run_tails(&program, &[], &[], none.path(), limit, 64);
        assert_eq!(tails.err(), failed);
    }
}

/// A setup command that exits is heard through one watch armed on the calling thread, not
/// found by a poll, and its report is kept. The command waits for the arm, so it cannot
/// exit before its watch arms.
#[test]
fn a_setup_command_that_exits_is_heard_through_one_watch() {
    use crate::exit_wait::tests::hooks;
    let folder = tempfile::tempdir().unwrap();
    let release = folder.path().join("armed");
    let mut command = hooks::held_until(&release, "echo 'tmux 3.4'", "'tmux 3.4'");
    let before = hooks::arms();
    hooks::release_on_arm(Some(release.clone()));
    let report = run_bounded(&mut command, Duration::from_secs(30), true);
    hooks::release_on_arm(None);
    assert!(report.unwrap().starts_with(b"tmux 3.4"));
    assert_eq!(hooks::arms() - before, 1);
    assert!(release.exists());
}

/// A setup command past its limit is killed, then reaped once through its watch, after its
/// waiter answers that it exited, even with that waiter held back from its wait until the
/// reap releases it. Linux takes the waiter thread too, with process descriptors refused.
#[cfg(unix)]
#[test]
fn a_setup_command_past_its_limit_is_received_then_reaped_once() {
    use crate::exit_wait::{Heard, tests::hooks};
    #[cfg(target_os = "linux")]
    hooks::refuse_pidfd(Some(rustix::io::Errno::NOSYS));
    hooks::hold(true);
    let (before, _) = hooks::reaps();
    let stopped = run_bounded(
        Command::new("/bin/sleep").arg("5"),
        Duration::from_millis(200),
        false,
    );
    hooks::hold(false);
    #[cfg(target_os = "linux")]
    hooks::refuse_pidfd(None);
    assert_eq!(stopped, Err(InstallError("setup_timeout")));
    let (after, heard) = hooks::reaps();
    assert_eq!(after - before, 1);
    assert_eq!(heard, Some(Heard::Exited));
}

/// A setup command whose watch fails returns `setup_install_failed` at once, with the
/// command killed and reaped and the process it left in its group stopped, not left to run
/// out their sleeps: neither process number is found when the call returns.
#[cfg(unix)]
#[test]
fn a_setup_command_whose_watch_fails_is_killed_and_reaped() {
    use crate::exit_wait::tests::hooks;
    let folder = tempfile::tempdir().unwrap();
    let holder = folder.path().join("holder");
    let mut command = Command::new("/bin/sh");
    command
        .arg("-c")
        .arg("sleep 30 & echo $! > \"$1.part\" && mv \"$1.part\" \"$1\"; sleep 5")
        .arg("sh")
        .arg(&holder);
    hooks::force_watch_error(true);
    hooks::fail_watch_when(Some(holder.clone()));
    let started = Instant::now();
    let result = run_bounded(&mut command, Duration::from_secs(30), false);
    let child = hooks::failed_watch_child();
    hooks::fail_watch_when(None);
    hooks::force_watch_error(false);
    assert_eq!(result, Err(InstallError("setup_install_failed")));
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "{:?}",
        started.elapsed()
    );
    let child = child.expect("the watch was forced to fail");
    let held: u32 = std::fs::read_to_string(&holder)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert!(!found(child), "the command {child} is still found");
    let gone =
        crate::poll_support::poll_until(Instant::now() + Duration::from_secs(2), || !found(held));
    assert!(gone, "the process {held} the command left is still found");
}

/// Whether `kill -0` still finds a process number, a zombie included. Input: the number.
/// Output: true when found.
#[cfg(unix)]
fn found(pid: u32) -> bool {
    crate::spawn_gate::status(
        Command::new("/bin/kill")
            .args(["-0", &pid.to_string()])
            .stderr(std::process::Stdio::null()),
    )
    .unwrap()
    .success()
}

/// With process descriptors refused, a setup command's exit is still heard, through the
/// waiter thread, and the command succeeds. The command waits for the arm, so it cannot
/// exit before its watch arms.
#[cfg(target_os = "linux")]
#[test]
fn a_refused_pidfd_still_hears_the_exit() {
    use crate::exit_wait::{Heard, tests::hooks};
    let folder = tempfile::tempdir().unwrap();
    let release = folder.path().join("armed");
    let mut command = hooks::held_until(&release, ":", "");
    hooks::refuse_pidfd(Some(rustix::io::Errno::NOSYS));
    hooks::release_on_arm(Some(release.clone()));
    let ran = run_bounded(&mut command, Duration::from_secs(30), false);
    hooks::release_on_arm(None);
    hooks::refuse_pidfd(None);
    assert!(release.exists());
    assert_eq!(ran, Ok(Vec::new()));
    assert_eq!(hooks::reaps().1, Some(Heard::Exited));
}

/// A setup command that exits at once while a process it left behind still
/// holds its standard output is stopped at the limit, not held until that process ends.
#[cfg(unix)]
#[test]
fn a_report_held_open_by_a_background_process_stops_at_the_limit() {
    let started = Instant::now();
    assert_eq!(
        run_bounded(
            Command::new("/bin/sh").args(["-c", "/bin/sleep 5 & echo tmux 3.4"]),
            Duration::from_millis(500),
            true
        ),
        Err(InstallError("setup_timeout"))
    );
    assert!(started.elapsed() < Duration::from_secs(3));
}

/// A process a setup command leaves holding its report past the limit is stopped with the
/// command's process group: the call returns `setup_timeout` within 3 s and the holder is
/// gone soon after, not left to run out its 30 s. A shell loop bounded by `run_bounded`
/// watches the holder, so no row sleeps.
#[cfg(unix)]
#[test]
fn a_report_holder_past_the_limit_is_stopped_with_its_group() {
    let folder = tempfile::tempdir().unwrap();
    let holder = folder.path().join("holder");
    let started = Instant::now();
    assert_eq!(
        run_bounded(
            Command::new("/bin/sh")
                .args([
                    "-c",
                    r#"/bin/sleep 30 & echo $! > "$1"; echo tmux 3.4"#,
                    "sh"
                ])
                .arg(&holder),
            Duration::from_millis(500),
            true
        ),
        Err(InstallError("setup_timeout"))
    );
    assert!(started.elapsed() < Duration::from_secs(3));
    let pid = std::fs::read_to_string(&holder).unwrap();
    let pid = pid.trim();
    assert!(pid.parse::<u32>().is_ok_and(|pid| pid > 1), "{pid}");
    let gone = r#"while kill -0 "$1" 2>/dev/null && ! ps -o stat= -p "$1" | grep -q Z; do /bin/sleep 0.05; done"#;
    assert_eq!(
        run_bounded(
            Command::new("/bin/sh").args(["-c", gone, "sh", pid]),
            Duration::from_secs(5),
            false
        ),
        Ok(Vec::new()),
        "the holder {pid} outlived its command's process group"
    );
}

/// A process a failing setup command leaves behind is stopped with the command's process
/// group, with or without a kept report: the call returns `setup_install_failed` and the
/// holder is gone soon after, not left to run out its 30 s.
#[cfg(unix)]
#[test]
fn a_holder_left_by_a_failed_setup_command_is_stopped_with_its_group() {
    for capture in [true, false] {
        let folder = tempfile::tempdir().unwrap();
        let holder = folder.path().join("holder");
        let started = Instant::now();
        assert_eq!(
            run_bounded(
                Command::new("/bin/sh")
                    .args(["-c", r#"/bin/sleep 30 & echo $! > "$1"; exit 1"#, "sh"])
                    .arg(&holder),
                Duration::from_secs(5),
                capture
            ),
            Err(InstallError("setup_install_failed")),
            "capture {capture}"
        );
        assert!(
            started.elapsed() < Duration::from_secs(3),
            "capture {capture}"
        );
        let pid = std::fs::read_to_string(&holder).unwrap();
        let pid = pid.trim();
        assert!(pid.parse::<u32>().is_ok_and(|pid| pid > 1), "{pid}");
        let gone = r#"while kill -0 "$1" 2>/dev/null && ! ps -o stat= -p "$1" | grep -q Z; do /bin/sleep 0.05; done"#;
        assert_eq!(
            run_bounded(
                Command::new("/bin/sh").args(["-c", gone, "sh", pid]),
                Duration::from_secs(5),
                false
            ),
            Ok(Vec::new()),
            "the holder {pid} outlived its failed command's process group, capture {capture}"
        );
    }
}

/// Windows PowerShell under the `SystemRoot` folder. Input: none. Output: its path.
#[cfg(windows)]
fn powershell() -> std::path::PathBuf {
    let root = std::env::var_os("SystemRoot").expect("the SystemRoot variable is set");
    std::path::PathBuf::from(root)
        .join("System32")
        .join("WindowsPowerShell")
        .join("v1.0")
        .join("powershell.exe")
}

/// On Windows, a setup command past its limit with no report kept is ended at the limit and
/// reaped once through its watch, not waited on until its own exit 5 s later.
#[cfg(windows)]
#[test]
fn a_setup_command_past_its_limit_is_ended_and_reaped_once_on_windows() {
    use crate::exit_wait::tests::hooks;
    let root = std::env::var_os("SystemRoot").expect("the SystemRoot variable is set");
    let ping = std::path::PathBuf::from(root)
        .join("System32")
        .join("PING.EXE");
    let (before, _) = hooks::reaps();
    let started = Instant::now();
    let stopped = run_bounded(
        Command::new(ping).args(["-n", "6", "127.0.0.1"]),
        Duration::from_millis(200),
        false,
    );
    assert_eq!(stopped, Err(InstallError("setup_timeout")));
    assert!(started.elapsed() < Duration::from_secs(3));
    assert_eq!(hooks::reaps().0 - before, 1);
}

/// On Windows, a process a setup command starts that holds the report past the limit is
/// ended with the command: the call returns `setup_timeout` and the holder, a `PING.EXE`
/// that inherits the report pipe, is gone soon after, not left to run out its 60 s. A
/// PowerShell loop bounded by `run_bounded` watches the holder, so no row sleeps.
#[cfg(windows)]
#[test]
fn a_report_holder_past_the_limit_is_ended_with_its_command_on_windows() {
    let folder = tempfile::tempdir().unwrap();
    let holder = folder.path().join("holder");
    let quoted = holder.display().to_string().replace('\'', "''");
    let start = format!(
        "$i = New-Object System.Diagnostics.ProcessStartInfo \
         ([IO.Path]::Combine($env:SystemRoot, 'System32', 'PING.EXE')), '-n 60 127.0.0.1'; \
         $i.UseShellExecute = $false; \
         $p = [System.Diagnostics.Process]::Start($i); \
         Set-Content -LiteralPath '{quoted}' -Value $p.Id; \
         'tmux 3.4'"
    );
    let started = Instant::now();
    assert_eq!(
        run_bounded(
            Command::new(powershell()).args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                start.as_str()
            ]),
            Duration::from_secs(10),
            true
        ),
        Err(InstallError("setup_timeout"))
    );
    assert!(started.elapsed() < Duration::from_secs(20));
    let pid = std::fs::read_to_string(&holder)
        .unwrap_or_else(|error| panic!("{}: {error}", holder.display()));
    let pid = pid.trim();
    assert!(pid.parse::<u32>().is_ok_and(|pid| pid > 4), "{pid}");
    let gone = format!(
        "while (Get-Process -Id {pid} -ErrorAction SilentlyContinue) \
         {{ Start-Sleep -Milliseconds 50 }}"
    );
    assert_eq!(
        run_bounded(
            Command::new(powershell()).args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                gone.as_str()
            ]),
            Duration::from_secs(10),
            false
        ),
        Ok(Vec::new()),
        "the holder {pid} outlived its command"
    );
}

/// On Windows, a process a setup command starts is ended with the command even when the
/// command exits cleanly inside its limit: the call returns its empty report and the
/// `PING.EXE` it started, which would run 60 s, is gone soon after. A PowerShell loop
/// bounded by `run_bounded` watches it, so no row sleeps.
#[cfg(windows)]
#[test]
fn a_process_left_by_a_clean_setup_command_is_ended_with_it_on_windows() {
    let folder = tempfile::tempdir().unwrap();
    let holder = folder.path().join("holder");
    let quoted = holder.display().to_string().replace('\'', "''");
    let start = format!(
        "$i = New-Object System.Diagnostics.ProcessStartInfo \
         ([IO.Path]::Combine($env:SystemRoot, 'System32', 'PING.EXE')), '-n 60 127.0.0.1'; \
         $i.UseShellExecute = $false; \
         $p = [System.Diagnostics.Process]::Start($i); \
         Set-Content -LiteralPath '{quoted}' -Value $p.Id"
    );
    assert_eq!(
        run_bounded(
            Command::new(powershell()).args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                start.as_str()
            ]),
            Duration::from_secs(10),
            false
        ),
        Ok(Vec::new())
    );
    let pid = std::fs::read_to_string(&holder)
        .unwrap_or_else(|error| panic!("{}: {error}", holder.display()));
    let pid = pid.trim();
    assert!(pid.parse::<u32>().is_ok_and(|pid| pid > 4), "{pid}");
    let gone = format!(
        "while (Get-Process -Id {pid} -ErrorAction SilentlyContinue) \
         {{ Start-Sleep -Milliseconds 50 }}"
    );
    assert_eq!(
        run_bounded(
            Command::new(powershell()).args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                gone.as_str()
            ]),
            Duration::from_secs(10),
            false
        ),
        Ok(Vec::new()),
        "the process {pid} outlived its clean command"
    );
}

/// On Windows, a program run for its output sees the given environment and none of this
/// process's own, answers what it printed and how it ended, and one past its bound is ended.
#[cfg(windows)]
#[test]
fn a_program_run_for_its_output_on_windows_sees_only_what_it_is_given() {
    let system = crazyagent_win_sandbox::system_folder().unwrap();
    let windows = system.parent().unwrap().as_os_str().to_owned();
    let env = [("SystemRoot", windows), ("GIVEN", "one".into())];
    let ran = |program: &str, args: &[&str], limit| {
        let args: Vec<std::ffi::OsString> = args.iter().map(Into::into).collect();
        let program = system.join(program);
        run_tails(&program, &args, &env, &system, limit, OUTPUT_BYTES_MAX)
    };
    let set = ran("cmd.exe", &["/d", "/c", "set"], Duration::from_secs(30)).unwrap();
    let printed = String::from_utf8_lossy(&set.stdout).into_owned();
    assert!(set.success && set.stderr.is_empty());
    assert!(printed.contains("GIVEN=one"), "{printed}");
    assert!(!printed.contains("USERPROFILE"), "{printed}");
    let failed = ran("cmd.exe", &["/d", "/c", "exit 3"], Duration::from_secs(30)).unwrap();
    assert!(!failed.success);
    let started = Instant::now();
    let pinging = ["-n", "60", "127.0.0.1"];
    let stopped = ran("PING.EXE", &pinging, Duration::from_millis(200));
    assert_eq!(stopped, Err(InstallError("setup_timeout")));
    assert!(started.elapsed() < Duration::from_secs(10));
}

/// What a pipe gave is told apart from all it will give: with its writing end still open the
/// bytes so far come back as not ended, and once it is closed as ended.
#[test]
fn a_tail_tells_whether_its_pipe_reached_the_end() {
    use std::io::Write;
    let (reading, mut writing) = std::io::pipe().expect("a pipe");
    writing.write_all(b"good.txt\n").expect("written");
    let open = Tail::start(Some(reading), OUTPUT_BYTES_MAX);
    assert_eq!(open.taken(), (b"good.txt\n".to_vec(), false));
    let (reading, mut closed) = std::io::pipe().expect("a pipe");
    closed.write_all(b"good.txt\n").expect("written");
    drop(closed);
    let ended = Tail::start(Some(reading), OUTPUT_BYTES_MAX);
    assert_eq!(ended.taken(), (b"good.txt\n".to_vec(), true));
    drop(writing);
}
