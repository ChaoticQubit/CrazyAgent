use super::tests::{Case, closing, control, open_terminal, output_until, request};
use super::{MAGIC, issue, revoke};
use crate::protocol::ProjectId;
use serde_json::json;
use std::time::Duration;

/// A project move stops the project's IDE server, which revokes its capability, and only
/// then renames the folder: so when the revoke returns no sandboxed IDE shell pane of the
/// project may still be alive, with no wait for the pane to notice.
#[tokio::test]
async fn no_ide_terminal_pane_of_the_project_is_alive_once_its_revoke_returns() {
    let mut case = Case::start().await;
    let alpha = ProjectId::new("alpha").unwrap();
    let path = issue(&case.runtime, &alpha).unwrap();
    let socket = case.socket(&path);
    let ide = super::tests::packet(MAGIC, 0, &super::tests::session(&socket, &path).await);
    let body = request(
        "alpha",
        json!({ "name": "ide.terminal", "args": { "cols": 80, "rows": 24, "level": "sandboxed" } }),
    );
    let (mut stream, name) = open_terminal(&socket, ide, &body).await;
    let host = case.runtime.terminal().unwrap();
    output_until(&mut stream, None).await;
    assert!(host.alive().unwrap().contains(&name));
    revoke(&case.runtime, &alpha).unwrap();
    assert!(
        !host.alive().unwrap().contains(&name),
        "the pane outlived the revoke"
    );
    let closed = tokio::time::timeout(Duration::from_secs(2), closing(&mut stream))
        .await
        .unwrap();
    assert_eq!(
        closed,
        json!({ "kind": "closed", "reason": "ide_capability_revoked" })
    );
    case.stop().await;
}

/// The pid a line `pid-<digits>-end-7` in the terminal output names. Input: the output.
/// Output: the pid.
fn printed_pid(seen: &str) -> rustix::process::Pid {
    let found = seen.split("pid-").find_map(|rest| {
        let (digits, _) = rest.split_once("-end-7")?;
        digits.parse::<i32>().ok()
    });
    rustix::process::Pid::from_raw(found.expect("the shell printed the child's pid")).unwrap()
}

/// Starts a child in a Sandboxed IDE terminal of project alpha with `typed`, which must
/// print `pid-<pid>-end-7`, checks the child is in the pane's process group or not as
/// `in_pane_group` says, revokes the project and asserts the child is gone by its pid once
/// the revoke returns. Inputs: the typed line and where the child must be.
async fn child_gone_after_revoke(typed: &str, in_pane_group: bool) {
    let mut case = Case::start().await;
    let alpha = ProjectId::new("alpha").unwrap();
    let path = issue(&case.runtime, &alpha).unwrap();
    let socket = case.socket(&path);
    let ide = super::tests::packet(MAGIC, 0, &super::tests::session(&socket, &path).await);
    let body = request(
        "alpha",
        json!({ "name": "ide.terminal", "args": { "cols": 80, "rows": 24, "level": "sandboxed" } }),
    );
    let (mut stream, name) = open_terminal(&socket, ide, &body).await;
    output_until(&mut stream, None).await;
    control(
        &mut stream,
        &crate::terminal::TerminalRequest::Input {
            bytes: typed.as_bytes().to_vec(),
        },
    )
    .await;
    let pid = printed_pid(&output_until(&mut stream, Some("-end-7")).await);
    assert_eq!(rustix::process::test_kill_process(pid), Ok(()));
    let host = case.runtime.terminal().unwrap();
    let pane = host
        .pane_pid(&name)
        .unwrap()
        .expect("the pane has a process");
    let pane = rustix::process::Pid::from_raw(i32::try_from(pane).unwrap()).unwrap();
    assert_eq!(
        rustix::process::getpgid(Some(pid)).unwrap()
            == rustix::process::getpgid(Some(pane)).unwrap(),
        in_pane_group
    );
    revoke(&case.runtime, &alpha).unwrap();
    assert_eq!(
        rustix::process::test_kill_process(pid),
        Err(rustix::io::Errno::SRCH),
        "the child outlived the revoke"
    );
    case.stop().await;
}

/// A child the IDE shell left running in its pane's process group, ignoring SIGHUP, is
/// gone by its pid once the project's revoke returns: the pane's whole group is ended, not
/// only the pane.
#[tokio::test]
async fn a_child_that_ignores_hangup_is_gone_once_its_projects_revoke_returns() {
    child_gone_after_revoke(
        "set +m; sh -c 'trap \"\" HUP; echo pid-$$-end-$((3+4)); exec sleep 600' &\r",
        true,
    )
    .await;
}

/// A background job the IDE shell started with job control on, in a process group of its
/// own, ignoring SIGHUP, is gone by its pid once the project's revoke returns.
#[tokio::test]
async fn a_background_job_in_its_own_group_is_gone_once_its_projects_revoke_returns() {
    child_gone_after_revoke(
        "sh -c 'trap \"\" HUP; echo pid-$$-end-$((3+4)); exec sleep 600' &\r",
        false,
    )
    .await;
}

/// An IDE shell that ignores SIGTERM, as an interactive shell does, is gone by its pid once
/// its project's revoke returns, and the revoke confirms it.
#[tokio::test]
async fn a_shell_that_ignores_terminate_is_gone_once_its_projects_revoke_returns() {
    child_gone_after_revoke("trap \"\" TERM; echo pid-$$-end-$((3+4))\r", true).await;
}
