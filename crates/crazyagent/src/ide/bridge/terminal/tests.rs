use super::super::Grants;
use super::claim;
use crate::engine::owner::failure;
use crate::protocol::ProjectId;
use kernel_processes::terminal::{AgentId, Host, HostError, PaneCommand, PaneRef, TerminalStream};
use std::sync::{Arc, Mutex};

/// A terminal host that starts nothing and answers each kill with `answer`, empty for Ok,
/// naming `pid` as every pane's process. It keeps the names it was asked to kill.
struct Stub {
    answer: &'static str,
    pid: Option<u32>,
    killed: Mutex<Vec<AgentId>>,
}

impl Host for Stub {
    fn spawn(&self, _: &AgentId, _: &PaneCommand) -> Result<PaneRef, HostError> {
        Err(HostError("terminal_unavailable".to_owned()))
    }

    fn attach(&self, _: &AgentId) -> Result<TerminalStream, HostError> {
        Err(HostError("terminal_unavailable".to_owned()))
    }

    fn input(&self, _: &AgentId, _: &[u8]) -> Result<(), HostError> {
        Ok(())
    }

    fn resize(&self, _: &AgentId, _: u16, _: u16) -> Result<(), HostError> {
        Ok(())
    }

    fn kill(&self, agent: &AgentId) -> Result<(), HostError> {
        self.killed.lock().unwrap().push(agent.clone());
        if self.answer.is_empty() {
            Ok(())
        } else {
            Err(HostError(self.answer.to_owned()))
        }
    }

    fn alive(&self) -> Result<Vec<AgentId>, HostError> {
        Ok(Vec::new())
    }

    fn pane_pid(&self, _: &AgentId) -> Result<Option<u32>, HostError> {
        Ok(self.pid)
    }
}

/// The pid of a process that already ended and was reaped, so no group answers to it.
/// Output: the pid.
fn gone_pid() -> u32 {
    let mut child =
        kernel_processes::spawn_gate::spawn(&mut std::process::Command::new("/usr/bin/true"))
            .unwrap();
    let pid = child.id();
    child.wait().unwrap();
    pid
}

/// A stub host answering kills with `answer`. Input: the answer. Output: the stub, and the
/// same stub as the host the registry keeps.
fn stub(answer: &'static str) -> (Arc<Stub>, Arc<dyn Host>) {
    let stub = Arc::new(Stub {
        answer,
        pid: Some(gone_pid()),
        killed: Mutex::default(),
    });
    let host: Arc<dyn Host> = stub.clone();
    (stub, host)
}

fn pane(number: u8) -> AgentId {
    AgentId::new(&format!("ide-{number:016x}")).unwrap()
}

fn project(name: &str) -> ProjectId {
    ProjectId::new(name).unwrap()
}

#[test]
fn a_pane_the_host_cannot_end_refuses_the_revoke_after_trying_every_pane() {
    let grants = Grants::default();
    let (stub, host) = stub("terminal_unavailable");
    let alpha = project("alpha");
    claim(&grants.terminals, &host, &pane(1), &alpha).unwrap();
    claim(&grants.terminals, &host, &pane(2), &alpha).unwrap();
    assert_eq!(
        grants.revoke(&alpha),
        Err(failure("ide_terminal_not_ended"))
    );
    assert_eq!(stub.killed.lock().unwrap().len(), 2);
}

#[test]
fn a_pane_already_gone_counts_as_ended() {
    let grants = Grants::default();
    let (stub, host) = stub("terminal_agent_unknown");
    let alpha = project("alpha");
    claim(&grants.terminals, &host, &pane(1), &alpha).unwrap();
    assert_eq!(grants.revoke(&alpha), Ok(()));
    assert_eq!(*stub.killed.lock().unwrap(), vec![pane(1)]);
}

#[test]
fn a_poisoned_terminal_registry_refuses_the_revoke() {
    let grants = Grants::default();
    let (_stub, host) = stub("");
    let alpha = project("alpha");
    claim(&grants.terminals, &host, &pane(1), &alpha).unwrap();
    let poisoned = std::thread::scope(|scope| {
        scope
            .spawn(|| {
                let _held = grants.terminals.lock().unwrap();
                panic!("the registry is poisoned while held");
            })
            .join()
    });
    assert!(poisoned.is_err());
    assert_eq!(
        grants.revoke(&alpha),
        Err(failure("ide_terminal_not_ended"))
    );
}

#[test]
fn a_terminal_claimed_after_its_projects_revoke_is_refused_until_a_new_grant() {
    let grants = Grants::default();
    let (_stub, host) = stub("");
    let (alpha, beta) = (project("alpha"), project("beta"));
    claim(&grants.terminals, &host, &pane(1), &alpha).unwrap();
    assert_eq!(grants.revoke(&alpha), Ok(()));
    assert_eq!(
        claim(&grants.terminals, &host, &pane(2), &alpha),
        Err(failure("ide_capability_revoked"))
    );
    claim(&grants.terminals, &host, &pane(3), &beta).unwrap();
    let root = tempfile::tempdir().unwrap();
    grants.issue(root.path(), &alpha).unwrap();
    claim(&grants.terminals, &host, &pane(4), &alpha).unwrap();
}

#[tokio::test]
async fn a_pane_an_idle_stop_could_not_end_refuses_a_later_move_hold() {
    let grants = Arc::new(Grants::default());
    let (stub, host) = stub("terminal_unavailable");
    let alpha = project("alpha");
    claim(&grants.terminals, &host, &pane(1), &alpha).unwrap();
    assert_eq!(
        grants.revoke(&alpha),
        Err(failure("ide_terminal_not_ended"))
    );
    let data = tempfile::tempdir().unwrap();
    let servers = crate::ide::server::Servers::new(
        data.path(),
        std::time::Duration::from_secs(60),
        std::time::Duration::from_secs(60),
        Arc::clone(&grants),
        data.path().join("engine").join("owner.sock"),
        None,
    );
    assert_eq!(
        servers.hold_for_delete(&alpha).await.err(),
        Some(failure("ide_terminal_not_ended"))
    );
    assert_eq!(*stub.killed.lock().unwrap(), vec![pane(1), pane(1)]);
}
