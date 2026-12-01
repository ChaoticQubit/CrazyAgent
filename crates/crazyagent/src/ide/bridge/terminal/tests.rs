use super::super::Grants;
use super::{TERMINALS_MAX, claim, claim_and_start, release};
use crate::engine::owner::failure;
use crate::protocol::ProjectId;
use kernel_processes::terminal::{AgentId, Host, HostError, PaneCommand, PaneRef, TerminalStream};
use std::sync::{Arc, Mutex, mpsc};

type Gate = Mutex<Option<(mpsc::Sender<()>, mpsc::Receiver<()>)>>;

/// A terminal host whose panes run nothing: a spawn and an attach succeed, and each kill is
/// answered with `answer`, empty for Ok. A pane has the process `pane` names, none when
/// unset, and is unknown once killed when it had one. It keeps the names it was asked to
/// kill. With a gate, its first kill says it started and then waits for the gate's release;
/// with `spawned`, its first spawn does the same.
struct Stub {
    answer: &'static str,
    killed: Mutex<Vec<AgentId>>,
    gate: Gate,
    spawned: Gate,
    pane: Mutex<Option<u32>>,
}

/// Says a gated call started, then waits for its release. Input: the gate.
fn pass_gate(gate: &Gate) {
    let gate = gate.lock().unwrap().take();
    if let Some((started, opened)) = gate {
        started.send(()).unwrap();
        opened.recv().unwrap();
    }
}

impl Host for Stub {
    fn spawn(&self, agent: &AgentId, _: &PaneCommand) -> Result<PaneRef, HostError> {
        pass_gate(&self.spawned);
        Ok(PaneRef {
            agent: agent.clone(),
            pane: "%1".to_owned(),
            pid: 0,
        })
    }

    fn attach(&self, agent: &AgentId) -> Result<TerminalStream, HostError> {
        Ok(TerminalStream {
            agent: agent.clone(),
            cols: 80,
            rows: 24,
            history: Vec::new(),
            screen: Vec::new(),
            chunks: kernel_processes::terminal::buffer::buffer().1,
            at: None,
        })
    }

    fn input(&self, _: &AgentId, _: &[u8]) -> Result<(), HostError> {
        Ok(())
    }

    fn resize(&self, _: &AgentId, _: u16, _: u16) -> Result<(), HostError> {
        Ok(())
    }

    fn kill(&self, agent: &AgentId) -> Result<(), HostError> {
        self.killed.lock().unwrap().push(agent.clone());
        pass_gate(&self.gate);
        if self.answer.is_empty() {
            Ok(())
        } else {
            Err(HostError(self.answer.to_owned()))
        }
    }

    fn alive(&self) -> Result<Vec<AgentId>, HostError> {
        Ok(Vec::new())
    }

    fn pane_pid(&self, agent: &AgentId) -> Result<Option<u32>, HostError> {
        let pane = *self.pane.lock().unwrap();
        if pane.is_some() && self.killed.lock().unwrap().contains(agent) {
            return Err(HostError("terminal_agent_unknown".to_owned()));
        }
        Ok(pane)
    }
}

/// A stub host answering kills with `answer`. Input: the answer. Output: the stub, and the
/// same stub as the host the registry keeps.
fn stub(answer: &'static str) -> (Arc<Stub>, Arc<dyn Host>) {
    let stub = Arc::new(Stub {
        answer,
        killed: Mutex::default(),
        gate: Mutex::default(),
        spawned: Mutex::default(),
        pane: Mutex::default(),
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

#[test]
fn slots_another_project_fills_while_a_revoke_waits_leave_the_registry_whole() {
    let grants = Grants::default();
    let (gated, gated_host) = stub("terminal_unavailable");
    let (started, started_seen) = mpsc::channel();
    let (released, held) = mpsc::channel();
    *gated.gate.lock().unwrap() = Some((started, held));
    let (_open, host) = stub("");
    let (alpha, beta) = (project("alpha"), project("beta"));
    claim(&grants.terminals, &gated_host, &pane(1), &alpha).unwrap();
    std::thread::scope(|scope| {
        let revoking = scope.spawn(|| grants.revoke(&alpha));
        started_seen.recv().unwrap();
        let mut claimed = Vec::new();
        for number in 2..=u8::try_from(TERMINALS_MAX + 1).unwrap() {
            match claim(&grants.terminals, &host, &pane(number), &beta) {
                Ok(()) => claimed.push(pane(number)),
                Err(refused) => {
                    assert_eq!(refused, failure("ide_terminals_busy"));
                    break;
                }
            }
        }
        assert!(!claimed.is_empty());
        released.send(()).unwrap();
        assert_eq!(
            revoking.join().expect("the revoke did not panic"),
            Err(failure("ide_terminal_not_ended"))
        );
        assert!(grants.terminals.lock().unwrap().live.len() <= TERMINALS_MAX);
        release(&grants.terminals, host.as_ref(), &claimed[0]);
    });
    claim(&grants.terminals, &host, &pane(20), &beta).unwrap();
}

#[test]
fn a_pane_its_viewer_could_not_end_on_close_is_tried_again_by_the_revoke() {
    let grants = Grants::default();
    let (stub, host) = stub("terminal_unavailable");
    let alpha = project("alpha");
    claim(&grants.terminals, &host, &pane(1), &alpha).unwrap();
    release(&grants.terminals, host.as_ref(), &pane(1));
    assert_eq!(
        grants.revoke(&alpha),
        Err(failure("ide_terminal_not_ended"))
    );
    assert_eq!(*stub.killed.lock().unwrap(), vec![pane(1), pane(1)]);
}

#[test]
fn a_pane_started_while_its_projects_revoke_runs_refuses_the_revoke_then_is_ended() {
    let grants = Grants::default();
    let (stub, host) = stub("");
    let (started, started_seen) = mpsc::channel();
    let (released, held) = mpsc::channel();
    *stub.spawned.lock().unwrap() = Some((started, held));
    let alpha = project("alpha");
    let command = PaneCommand {
        argv: vec!["/bin/sh".to_owned()],
        cwd: std::path::PathBuf::from("/"),
        env: Vec::new(),
    };
    std::thread::scope(|scope| {
        let opening = scope.spawn(|| {
            claim_and_start(
                &grants.terminals,
                &host,
                &pane(1),
                &alpha,
                &command,
                (80, 24),
            )
        });
        started_seen.recv().unwrap();
        assert_eq!(
            grants.revoke(&alpha),
            Err(failure("ide_terminal_not_ended"))
        );
        released.send(()).unwrap();
        let opened = opening.join().expect("the open did not panic");
        assert_eq!(opened.err(), Some(failure("ide_capability_revoked")));
    });
    assert_eq!(*stub.killed.lock().unwrap(), vec![pane(1)]);
    assert!(grants.terminals.lock().unwrap().live.is_empty());
    assert_eq!(grants.revoke(&alpha), Ok(()));
}
