use super::*;
#[cfg(target_os = "macos")]
use kernel_sandbox::profile::command::{KEEPER, SANDBOX_EXEC, unkept_pane};
#[cfg(target_os = "macos")]
use rustix::process::{Pid, Signal};
#[cfg(target_os = "macos")]
use std::time::Instant;

/// A level above the project's is refused.
#[test]
fn a_terminal_above_the_projects_level_is_refused() {
    assert_eq!(
        terminal::terminal_level(AgentAccess::Sandboxed, AgentAccess::OwnBranch),
        Err("ide_terminal_above_project")
    );
}

/// The longest a row waits for a pid file its shell writes, or for a process to be gone.
#[cfg(target_os = "macos")]
const ROW_WAIT: Duration = Duration::from_secs(10);

/// The command every process a row's shell leaves behind runs, so a row ends only its own.
#[cfg(target_os = "macos")]
const ROW_SLEEP: &str = "/bin/sleep 600";

/// Whether a process still runs the row's own sleep. Input: its id. Output: true only when
/// `ps` names exactly [`ROW_SLEEP`] for it.
#[cfg(target_os = "macos")]
fn sleeping(pid: Pid) -> bool {
    let mut ps = std::process::Command::new("/bin/ps");
    ps.args([
        "-o",
        "command=",
        "-p",
        &pid.as_raw_nonzero().get().to_string(),
    ])
    .stdin(std::process::Stdio::null())
    .stdout(std::process::Stdio::piped())
    .stderr(std::process::Stdio::null());
    kernel_processes::spawn_gate::output(&mut ps)
        .is_ok_and(|out| String::from_utf8_lossy(&out.stdout).trim() == ROW_SLEEP)
}

/// Waits up to [`ROW_WAIT`] for a process to be gone. Input: its id. Output: whether it is
/// gone in time.
#[cfg(target_os = "macos")]
fn gone_within(pid: Pid) -> bool {
    let deadline = Instant::now() + ROW_WAIT;
    while rustix::process::test_kill_process(pid).is_ok() {
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    true
}

/// A process a row's shell started and recorded, killed by its recorded id on every path
/// the row ends by, while it still runs the row's [`ROW_SLEEP`], so a red row leaves none.
#[cfg(target_os = "macos")]
struct KillOnDrop(Pid);

#[cfg(target_os = "macos")]
impl Drop for KillOnDrop {
    fn drop(&mut self) {
        if sleeping(self.0) {
            let _ = rustix::process::kill_process(self.0, Signal::KILL);
            let _ = gone_within(self.0);
        }
    }
}

/// Reads the id a row's shell wrote to `file` before it ran [`ROW_SLEEP`], waiting up to
/// [`ROW_WAIT`]. Inputs: the file and the row's marker. Output: the guard over that process;
/// a file never written, or one naming another command, fails the row's setup.
#[cfg(target_os = "macos")]
async fn recorded(file: &Path, marker: &str) -> KillOnDrop {
    let deadline = Instant::now() + ROW_WAIT;
    loop {
        let text = std::fs::read_to_string(file).unwrap_or_default();
        let digits = text.trim();
        if !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit()) {
            let pid = Pid::from_raw(digits.parse().unwrap()).unwrap();
            for _ in 0..40 {
                if sleeping(pid) {
                    return KillOnDrop(pid);
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            panic!(
                "{marker}: {} names a process that is not {ROW_SLEEP}",
                file.display()
            );
        }
        assert!(
            Instant::now() < deadline,
            "{marker}: the shell never wrote {}",
            file.display()
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// Opens a Sandboxed terminal of `alpha` and has its shell start `launch`, which writes its
/// own id to `<marker>.pid` in the project folder and then runs [`ROW_SLEEP`] with hangup
/// ignored. Inputs: the case, the marker and the shell line. Output: the terminal stream
/// and the guard over the recorded process.
#[cfg(target_os = "macos")]
async fn escaped(case: &Case, marker: &str, launch: &str) -> (Stream, KillOnDrop) {
    let alpha = ProjectId::new("alpha").unwrap();
    let folder = case.root.path().join("projects").join("alpha");
    let path = issue(&case.runtime, &alpha).unwrap();
    let socket = case.socket(&path);
    let ide = packet(MAGIC, 0, &session(&socket, &path).await);
    let body = request(
        "alpha",
        json!({ "name": "ide.terminal", "args": { "cols": 80, "rows": 24, "level": "sandboxed" } }),
    );
    let (mut stream, _) = open_terminal(&socket, ide, &body).await;
    output_until(&mut stream, None).await;
    let typed = format!("{launch}\recho {marker}-$((40+2))\r");
    control(
        &mut stream,
        &crate::terminal::TerminalRequest::Input {
            bytes: typed.into_bytes(),
        },
    )
    .await;
    output_until(&mut stream, Some(&format!("{marker}-42"))).await;
    let guard = recorded(&folder.join(format!("{marker}.pid")), marker).await;
    (stream, guard)
}

/// A shell line that starts [`ROW_SLEEP`] in a session of its own with hangup ignored,
/// after it wrote its id to `<marker>.pid`. Input: the marker. Output: the line.
#[cfg(target_os = "macos")]
fn own_session(marker: &str) -> String {
    format!(
        concat!(
            "/usr/bin/perl -MPOSIX -e 'POSIX::setsid(); $SIG{{HUP}} = q(IGNORE); ",
            "open(my $f, q(>), q({marker}.pid)) or exit 1; print $f $$; close($f); ",
            "exec(q(/bin/sleep), q(600))' &"
        ),
        marker = marker
    )
}

/// An IDE terminal pane runs under the keeper, around the same sandboxed shell it ran
/// before, so its end can be confirmed by the warden.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn an_ide_terminal_pane_runs_under_its_keeper() {
    let mut case = Case::start().await;
    let alpha = ProjectId::new("alpha").unwrap();
    let pane = terminal::prepare(case.root.path(), &alpha, AgentAccess::Sandboxed, None).unwrap();
    let first = pane.argv.first().cloned();
    let plain = unkept_pane(&pane.argv);
    case.stop().await;
    assert_eq!(first.as_deref(), Some(KEEPER[0]), "{:?}", pane.argv);
    assert_eq!(
        plain
            .as_ref()
            .and_then(|plain| plain.first())
            .map(String::as_str),
        Some(SANDBOX_EXEC)
    );
}

/// A process an IDE terminal's shell starts in a session of its own, with hangup ignored,
/// is gone once the project's IDE hold for a delete or a move returns.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn an_ide_pane_setsid_child_ends_before_the_projects_ide_hold_returns() {
    let mut case = Case::start().await;
    let alpha = ProjectId::new("alpha").unwrap();
    let (_stream, child) = escaped(&case, "r1", &own_session("r1")).await;
    let hold = case.runtime.ide_servers().hold_for_delete(&alpha).await;
    let gone = !sleeping(child.0);
    drop(hold);
    drop(child);
    case.stop().await;
    assert!(
        gone,
        "a setsid child of an IDE terminal outlived the project's IDE hold"
    );
}

/// A process an IDE terminal's shell double-forks, so its parent is the system's and its
/// environment empty, with hangup ignored, is gone once the project's IDE hold returns.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn an_ide_pane_double_forked_child_reparented_to_launchd_ends_before_the_hold_returns() {
    let mut case = Case::start().await;
    let alpha = ProjectId::new("alpha").unwrap();
    let launch =
        "(/usr/bin/env -i /bin/sh -c 'trap \"\" HUP; echo $$ > r2.pid; exec /bin/sleep 600' &) &";
    let (_stream, child) = escaped(&case, "r2", launch).await;
    let hold = case.runtime.ide_servers().hold_for_delete(&alpha).await;
    let gone = !sleeping(child.0);
    drop(hold);
    drop(child);
    case.stop().await;
    assert!(
        gone,
        "a double-forked child of an IDE terminal outlived the project's IDE hold"
    );
}

/// A closed IDE terminal ends the process its shell started in a session of its own by the
/// pane's warden, not only by the pane's hangup.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn a_closed_ide_terminal_ends_its_setsid_child_by_its_warden() {
    let mut case = Case::start().await;
    let (mut stream, child) = escaped(&case, "r3", &own_session("r3")).await;
    control(&mut stream, &crate::terminal::TerminalRequest::Detach).await;
    let closed = closing(&mut stream).await;
    let gone = gone_within(child.0);
    drop(child);
    case.stop().await;
    assert_eq!(
        closed,
        json!({ "kind": "closed", "reason": "terminal_detached" })
    );
    assert!(
        gone,
        "a setsid child of a closed IDE terminal outlived its pane"
    );
}

/// While one IDE pane's end is held for its unconfirmed keeper, a second terminal call on
/// the registry for another pane completes at once instead of waiting for that end.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn a_second_terminal_call_does_not_wait_on_a_held_ide_pane_end() {
    let mut case = Case::start().await;
    let alpha = ProjectId::new("alpha").unwrap();
    let host = case.runtime.terminal().unwrap();
    let grants = case.runtime.ide_grants();
    let held = AgentId::new("ide-00000000000000c3").unwrap();
    let other = AgentId::new("ide-00000000000000c4").unwrap();
    let folder = case.root.path().join("c3");
    std::fs::create_dir(&folder).unwrap();
    grants
        .claim_unarmed_terminal_for_tests(&alpha, host.as_ref(), &held, &folder)
        .unwrap();
    tokio::time::sleep(Duration::from_secs(1)).await;
    let (ended, second) = std::thread::scope(|scope| {
        let ending = scope.spawn(|| {
            let started = Instant::now();
            grants.release_terminal_for_tests(host.as_ref(), &held);
            started.elapsed()
        });
        std::thread::sleep(Duration::from_millis(500));
        let started = Instant::now();
        let claimed = grants.claim_terminal_for_tests(&alpha, host.as_ref(), &other);
        let second = started.elapsed();
        if claimed.is_ok() {
            grants.release_terminal_for_tests(host.as_ref(), &other);
        }
        (ending.join().unwrap(), second)
    });
    let _ = host.kill(&held);
    case.stop().await;
    assert!(
        ended >= Duration::from_secs(5),
        "an unarmed IDE pane's end did not hold for its keeper: {ended:?}"
    );
    assert!(
        second < Duration::from_secs(1),
        "a second terminal call waited {second:?} on a held IDE pane end"
    );
}
