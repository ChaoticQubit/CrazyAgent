use super::super::Grants;
use super::{TERMINALS_MAX, Terminals, claim, claim_and_start, release, start_checked};
use crate::engine::owner::failure;
use crate::harnesses::leftovers::{Lineage, Unstopped};
use crate::protocol::ProjectId;
use kernel_processes::terminal::{AgentId, Host, HostError, PaneCommand, PaneRef, TerminalStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};

type Gate = Mutex<Option<(mpsc::Sender<()>, mpsc::Receiver<()>)>>;

/// A terminal host whose panes run nothing: a spawn succeeds, an attach succeeds unless
/// `refuse_attach` is set, and each kill is answered with `answer`, empty for Ok. A pane
/// has the process `pane` names, none when unset, and is unknown once killed when it had
/// one. It keeps the names it was asked to kill. With a gate, its first kill says it
/// started and then waits for the gate's release; with `spawned`, its first spawn does the
/// same.
struct Stub {
    answer: &'static str,
    killed: Mutex<Vec<AgentId>>,
    gate: Gate,
    spawned: Gate,
    pane: Mutex<Option<u32>>,
    refuse_attach: AtomicBool,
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
        if self.refuse_attach.load(Ordering::SeqCst) {
            return Err(HostError("terminal_unavailable".to_owned()));
        }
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
        refuse_attach: AtomicBool::new(false),
    });
    let host: Arc<dyn Host> = stub.clone();
    (stub, host)
}

/// Records a started pane of a project, as an open whose start returned does. Inputs: the
/// registry, the host, the pane's name and its project.
fn claimed(registry: &Mutex<Terminals>, host: &Arc<dyn Host>, name: &AgentId, project: &ProjectId) {
    claim(registry, host, name, project).unwrap();
    start_checked(registry, name, project).unwrap();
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
    claimed(&grants.terminals, &host, &pane(1), &alpha);
    claimed(&grants.terminals, &host, &pane(2), &alpha);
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
    claimed(&grants.terminals, &host, &pane(1), &alpha);
    assert_eq!(grants.revoke(&alpha), Ok(()));
    assert_eq!(*stub.killed.lock().unwrap(), vec![pane(1)]);
}

#[test]
fn a_poisoned_terminal_registry_refuses_the_revoke() {
    let grants = Grants::default();
    let (_stub, host) = stub("");
    let alpha = project("alpha");
    claimed(&grants.terminals, &host, &pane(1), &alpha);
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
    claimed(&grants.terminals, &host, &pane(1), &alpha);
    assert_eq!(grants.revoke(&alpha), Ok(()));
    assert_eq!(
        claim(&grants.terminals, &host, &pane(2), &alpha),
        Err(failure("ide_capability_revoked"))
    );
    claimed(&grants.terminals, &host, &pane(3), &beta);
    let root = tempfile::tempdir().unwrap();
    grants.issue(root.path(), &alpha).unwrap();
    claimed(&grants.terminals, &host, &pane(4), &alpha);
}

#[tokio::test]
async fn a_pane_an_idle_stop_could_not_end_refuses_a_later_move_hold() {
    let grants = Arc::new(Grants::default());
    let (stub, host) = stub("terminal_unavailable");
    let alpha = project("alpha");
    claimed(&grants.terminals, &host, &pane(1), &alpha);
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
    claimed(&grants.terminals, &gated_host, &pane(1), &alpha);
    std::thread::scope(|scope| {
        let released = released;
        let revoking = scope.spawn(|| grants.revoke(&alpha));
        started_seen.recv().unwrap();
        let mut claimed = Vec::new();
        for number in 2..=u8::try_from(TERMINALS_MAX + 1).unwrap() {
            match claim(&grants.terminals, &host, &pane(number), &beta) {
                Ok(()) => {
                    start_checked(&grants.terminals, &pane(number), &beta).unwrap();
                    claimed.push(pane(number));
                }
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
    claimed(&grants.terminals, &host, &pane(20), &beta);
}

#[test]
fn a_pane_its_viewer_could_not_end_on_close_is_tried_again_by_the_revoke() {
    let grants = Grants::default();
    let (stub, host) = stub("terminal_unavailable");
    let alpha = project("alpha");
    claimed(&grants.terminals, &host, &pane(1), &alpha);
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
        let released = released;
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

/// The listing command each fixture row's lineage reader reads, by its pane's process id.
static LISTINGS: Mutex<Vec<(u32, &'static [&'static str])>> = Mutex::new(Vec::new());

/// Reads a pane's session from the listing its row set in [`LISTINGS`] in place of the
/// process table. Input: the pane's process id. Output: the lineage, or uncertain.
fn listed(pid: u32) -> Result<Lineage, Unstopped> {
    let table = LISTINGS
        .lock()
        .unwrap()
        .iter()
        .find(|(owner, _)| *owner == pid)
        .map(|(_, table)| *table)
        .expect("the row set its listing");
    Lineage::listed_by(pid, table)
}

/// A child process of the row that leads a session of its own, with a fixture listing that
/// names it and is registered in [`LISTINGS`] under its id. The child is killed and reaped,
/// and the listing dropped, when the row ends.
struct Session {
    child: Option<std::process::Child>,
    pid: u32,
    raw: rustix::process::Pid,
    fixture: std::path::PathBuf,
    _folder: tempfile::TempDir,
}

impl Session {
    /// Starts a `sleep` in a session of its own and writes its one process table row to a
    /// fixture listing. Output: the session.
    fn start() -> Self {
        let mut child = std::process::Command::new("/usr/bin/perl");
        child.args(["-e", "use POSIX; setsid(); exec '/bin/sleep', '600'"]);
        child.stdin(std::process::Stdio::null());
        child.stdout(std::process::Stdio::null());
        child.stderr(std::process::Stdio::null());
        let child = kernel_processes::spawn_gate::spawn(&mut child).unwrap();
        let pid = child.id();
        let raw = rustix::process::Pid::from_raw(i32::try_from(pid).unwrap()).unwrap();
        let folder = tempfile::tempdir().unwrap();
        let fixture = folder.path().join("listing");
        let session = Self {
            child: Some(child),
            pid,
            raw,
            fixture,
            _folder: folder,
        };
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while rustix::process::getsid(Some(raw)).ok() != Some(raw) {
            assert!(
                std::time::Instant::now() < deadline,
                "the child never led a session"
            );
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let mut ps = std::process::Command::new("/bin/ps");
        ps.args([
            "-ww",
            "-o",
            "pid=,ppid=,uid=,stat=,lstart=",
            "-p",
            &pid.to_string(),
        ]);
        ps.stdin(std::process::Stdio::null());
        ps.stdout(std::process::Stdio::piped());
        ps.stderr(std::process::Stdio::null());
        let line = kernel_processes::spawn_gate::output(&mut ps)
            .unwrap()
            .stdout;
        assert_eq!(String::from_utf8_lossy(&line).lines().count(), 1);
        std::fs::write(&session.fixture, &line).unwrap();
        let path: &'static str = Box::leak(
            session
                .fixture
                .to_string_lossy()
                .into_owned()
                .into_boxed_str(),
        );
        let table: &'static [&'static str] = Box::leak(Box::new(["/bin/cat", path]));
        LISTINGS.lock().unwrap().push((pid, table));
        session
    }

    /// Waits for the child to end and reaps it, then checks its id is gone. Output: none.
    fn reap(&mut self) {
        let mut child = self.child.take().expect("the child is reaped once");
        child.wait().unwrap();
        assert_eq!(
            rustix::process::test_kill_process(self.raw),
            Err(rustix::io::Errno::SRCH)
        );
    }

    /// Empties the fixture listing, so the lineage reads its processes as gone. Output: none.
    fn clear(&self) {
        std::fs::write(&self.fixture, "").unwrap();
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        if let Ok(mut listings) = LISTINGS.lock() {
            listings.retain(|(owner, _)| *owner != self.pid);
        }
    }
}

#[test]
fn a_pane_whose_processes_were_not_confirmed_ended_refuses_every_revoke_until_they_are() {
    let mut session = Session::start();
    let pid = session.pid;
    let grants = Grants::default();
    let (stub, host) = stub("");
    *stub.pane.lock().unwrap() = Some(pid);
    grants.terminals.lock().unwrap().read = Some(listed);
    let alpha = project("alpha");
    claimed(&grants.terminals, &host, &pane(1), &alpha);
    assert_eq!(
        grants.revoke(&alpha),
        Err(failure("ide_terminal_not_ended"))
    );
    session.reap();
    assert_eq!(
        grants.revoke(&alpha),
        Err(failure("ide_terminal_not_ended"))
    );
    session.clear();
    assert_eq!(grants.revoke(&alpha), Ok(()));
    assert!(grants.terminals.lock().unwrap().live.is_empty());
}

#[test]
fn a_pane_whose_kill_failed_keeps_its_unfinished_processes_for_the_next_revoke() {
    let mut session = Session::start();
    let grants = Grants::default();
    let (stub, host) = stub("terminal_unavailable");
    *stub.pane.lock().unwrap() = Some(session.pid);
    grants.terminals.lock().unwrap().read = Some(listed);
    let alpha = project("alpha");
    claimed(&grants.terminals, &host, &pane(1), &alpha);
    assert_eq!(
        grants.revoke(&alpha),
        Err(failure("ide_terminal_not_ended"))
    );
    session.reap();
    assert_eq!(
        grants.revoke(&alpha),
        Err(failure("ide_terminal_not_ended"))
    );
    session.clear();
    assert_eq!(grants.revoke(&alpha), Ok(()));
    assert!(grants.terminals.lock().unwrap().live.is_empty());
}

/// A lineage reader that cannot read any pane's session. Input: the pane's process id.
/// Output: uncertain.
fn unreadable(_: u32) -> Result<Lineage, Unstopped> {
    Err(Unstopped::Uncertain)
}

#[test]
fn a_pane_whose_session_could_not_be_read_refuses_every_revoke() {
    let session = Session::start();
    let grants = Grants::default();
    let (stub, host) = stub("");
    *stub.pane.lock().unwrap() = Some(session.pid);
    grants.terminals.lock().unwrap().read = Some(unreadable);
    let alpha = project("alpha");
    claimed(&grants.terminals, &host, &pane(1), &alpha);
    assert_eq!(
        grants.revoke(&alpha),
        Err(failure("ide_terminal_not_ended"))
    );
    assert_eq!(
        grants.revoke(&alpha),
        Err(failure("ide_terminal_not_ended"))
    );
    assert_eq!(
        grants.revoke(&alpha),
        Err(failure("ide_terminal_not_ended"))
    );
    assert_eq!(grants.terminals.lock().unwrap().live.len(), 1);
}

#[test]
fn a_pane_whose_attach_failed_keeps_its_slot_until_its_sessions_processes_are_gone() {
    let mut session = Session::start();
    let grants = Grants::default();
    let (stub, host) = stub("");
    *stub.pane.lock().unwrap() = Some(session.pid);
    stub.refuse_attach.store(true, Ordering::SeqCst);
    grants.terminals.lock().unwrap().read = Some(listed);
    let alpha = project("alpha");
    let command = PaneCommand {
        argv: vec!["/bin/sh".to_owned()],
        cwd: std::path::PathBuf::from("/"),
        env: Vec::new(),
    };
    let opened = claim_and_start(
        &grants.terminals,
        &host,
        &pane(1),
        &alpha,
        &command,
        (80, 24),
    );
    assert!(opened.is_err(), "the open reports the failed attach");
    assert_eq!(
        grants.revoke(&alpha),
        Err(failure("ide_terminal_not_ended")),
        "the pane's session was read and its process is kept until confirmed gone"
    );
    session.reap();
    session.clear();
    assert_eq!(grants.revoke(&alpha), Ok(()));
    assert!(grants.terminals.lock().unwrap().live.is_empty());
}
