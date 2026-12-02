use super::{IdeReply, hex, refusal};
use crate::engine::EngineError;
use crate::engine::owner::{OwnerRuntimeHandle, failure};
use crate::harnesses::interactive::InteractiveCommand;
use crate::harnesses::leftovers::{Lineage, Unstopped};
use crate::ipc::{OwnedWriteHalf, Stream};
use crate::protocol::{ProjectId, encode_frame};
use crate::terminal::{TerminalFrame, TerminalRequest};
use kernel_processes::terminal::attach_again;
use kernel_processes::terminal::buffer::Chunk;
use kernel_processes::terminal::{
    AgentId, CHUNK_BYTES_MAX, Host, HostError, INPUT_BYTES_MAX, SIZE_MAX, SIZE_MIN, TerminalStream,
};
use kernel_sandbox::engine_root::EngineRoot;
use kernel_sandbox::error::SandboxError;
use kernel_sandbox::ide_shell::{self, Launch, TERMINAL_VARIABLES};
use kernel_sandbox::policy::AgentAccess;
use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncWrite, AsyncWriteExt};

/// The most Sandboxed IDE terminals one owner server runs at once, across its projects,
/// so they never take every IDE connection the owner server serves.
pub(super) const TERMINALS_MAX: usize = 8;

const PREFIX: &str = "ide-";
const NAME_BYTES: usize = 8;
const GRANT_CHECK: Duration = Duration::from_secs(5);
const WRITE_TIME: Duration = Duration::from_secs(10);
const REQUESTS_QUEUED: usize = 16;

const _: () = assert!(TERMINALS_MAX + super::SUBSCRIBERS_MAX < super::CONNECTIONS_MAX);

/// Reads the processes of a pane's session, before any kill, from the pane's process id.
type Reader = fn(u32) -> Result<Lineage, Unstopped>;

/// The Sandboxed IDE terminals one owner server runs, each a pane of the engine's terminal
/// host named `ide-<16 hex digits>` with the project it serves, the host they run on, the
/// projects whose capability was revoked since their last grant, which start no terminal,
/// whether the panes an earlier engine left were ended, which happens once, before the
/// first new one starts, the recorded panes whose start was not yet checked against a
/// revoke, those one caller is ending now, and what an end of a pane did not confirm gone,
/// which its next end tries again.
#[derive(Default)]
pub(super) struct Terminals {
    swept: bool,
    live: Vec<(AgentId, ProjectId)>,
    host: Option<Arc<dyn Host>>,
    revoked: std::collections::BTreeSet<ProjectId>,
    starting: std::collections::BTreeSet<AgentId>,
    ending: std::collections::BTreeSet<AgentId>,
    unfinished: std::collections::BTreeMap<AgentId, Unfinished>,
    #[cfg(test)]
    read: Option<Reader>,
}

/// What an end of a pane did not confirm gone, kept for its next end: the processes still
/// left in its session, or the pane's process id when its session could not be read. No
/// later end reads that session again, as the id may name another process by then, so such
/// a pane stays not ended until the engine restarts.
enum Unfinished {
    Left(Box<Lineage>),
    Unread(u32),
}

/// Reads a pane's session as the engine does: the sandboxed lineage of the pane's process,
/// with no token, as an IDE shell carries none. Input: the pane's process id. Output: the
/// lineage, or uncertain.
fn sandboxed(pid: u32) -> Result<Lineage, Unstopped> {
    Lineage::of_sandboxed(pid, None)
}

/// The reader the registry ends panes with: [`sandboxed`], or in a unit row the one the row
/// set. Input: the registry. Output: the reader.
fn reader(terminals: &Terminals) -> Reader {
    #[cfg(test)]
    if let Some(read) = terminals.read {
        return read;
    }
    let _ = terminals;
    sandboxed
}

/// Serves one Sandboxed IDE terminal: starts the owner's shell under the project's agent
/// sandbox in a new pane of the engine's terminal host, outside the IDE server's sandbox,
/// sends `ok` with its name and size, its screen, then its output, and types and resizes
/// what the extension sends, until the extension detaches, the shell ends or the
/// capability stops working. The pane ends with the connection. Inputs: the stream, the
/// handshake packet, the owner runtime, the project, the size and the level asked for.
pub(super) async fn serve(
    mut stream: Stream,
    packet: crate::engine::secret_frame::OwnerPacket,
    runtime: OwnerRuntimeHandle,
    project: ProjectId,
    size: (u16, u16),
    level: AgentAccess,
) {
    let opened = open(&runtime, &project, size, level).await;
    let (host, registry, mut viewer) = match opened {
        Ok(opened) => opened,
        Err(error) => {
            let _ = send(&mut stream, &refusal(&error)).await;
            let _ = stream.shutdown().await;
            return;
        }
    };
    let name = viewer.agent.clone();
    let (reader, mut writer) = stream.into_split();
    let reason = match greet(&mut writer, &viewer).await {
        Ok(()) => {
            relay(
                reader,
                &mut writer,
                &packet,
                &runtime,
                &project,
                &host,
                &mut viewer,
            )
            .await
        }
        Err(_) => "terminal_viewer_gone",
    };
    let ended = tokio::task::spawn_blocking(move || release(&registry, host.as_ref(), &name)).await;
    assert!(ended.is_ok());
    let closed = TerminalFrame::Closed {
        reason: reason.into(),
    };
    let _ = send(&mut writer, &closed).await;
    let _ = writer.shutdown().await;
}

/// Builds the shell's sandboxed command, then claims a terminal slot and starts it, on a
/// blocking thread, so a system with no qualified sandbox refuses before the terminal host
/// is touched. Inputs: the owner runtime, the project, the size and the level asked for.
/// Output: the host, the registry the pane is recorded in and the attached viewer, or
/// `ide_terminal_unavailable`, `ide_terminal_refused`, `ide_terminals_busy` or the host's
/// code.
async fn open(
    runtime: &OwnerRuntimeHandle,
    project: &ProjectId,
    size: (u16, u16),
    level: AgentAccess,
) -> Result<(Arc<dyn Host>, Arc<Mutex<Terminals>>, TerminalStream), EngineError> {
    let engine = runtime.ide()?.engine;
    let settings = runtime.ide_servers().settings_files();
    let host = runtime.terminal_off_worker().await?;
    let registry = runtime.ide_grants().terminals.clone();
    let name = pane_name()?;
    let project = project.clone();
    let (started_host, started_registry) = (host.clone(), registry.clone());
    let started = tokio::task::spawn_blocking(move || {
        let command = prepare(&engine, &project, level, settings.as_ref())?;
        let command = kernel_processes::terminal::PaneCommand::from(&command);
        claim_and_start(
            &started_registry,
            &started_host,
            &name,
            &project,
            &command,
            size,
        )
    })
    .await
    .map_err(|_| failure("ide_terminal_unavailable"))??;
    Ok((host, registry, started))
}

/// Claims a terminal slot for a new pane of a project and starts the pane command in it,
/// releasing the slot when the pane does not start. A revoke of the project during the
/// start refuses while the pane is starting; once the start returns, the pane is ended and
/// refused as revoked. Inputs: the registry, the host, the pane's name, its project, the
/// command and the size. Output: the attached viewer, or `ide_capability_revoked`,
/// `ide_terminal_unavailable` or the codes of [`claim`] and [`start`].
fn claim_and_start(
    registry: &Mutex<Terminals>,
    host: &Arc<dyn Host>,
    name: &AgentId,
    project: &ProjectId,
    command: &kernel_processes::terminal::PaneCommand,
    size: (u16, u16),
) -> Result<TerminalStream, EngineError> {
    claim(registry, host, name, project)?;
    let viewer = start(host.as_ref(), name, command, size);
    let begun = start_checked(registry, name, project);
    match (viewer, begun) {
        (Ok(viewer), Ok(())) => Ok(viewer),
        (viewer, begun) => {
            drop(viewer);
            release(registry, host.as_ref(), name);
            Err(begun
                .err()
                .unwrap_or_else(|| failure("ide_terminal_unavailable")))
        }
    }
}

/// Marks a pane's start as done, under the registry lock, and checks its project was not
/// revoked meanwhile. Inputs: the registry, the pane's name and its project. Output: Ok, or
/// `ide_capability_revoked`, or `ide_terminal_unavailable` for a registry that cannot be
/// read.
fn start_checked(
    registry: &Mutex<Terminals>,
    name: &AgentId,
    project: &ProjectId,
) -> Result<(), EngineError> {
    let mut terminals = registry
        .lock()
        .map_err(|_| failure("ide_terminal_unavailable"))?;
    let was = terminals.starting.remove(name);
    assert!(was);
    if terminals.revoked.contains(project) {
        return Err(failure("ide_capability_revoked"));
    }
    Ok(())
}

/// A fresh pane name: `ide-` and 16 random hex digits. Output: the name, or
/// `ide_entropy_unavailable`.
fn pane_name() -> Result<AgentId, EngineError> {
    let mut suffix = [0; NAME_BYTES];
    getrandom::fill(&mut suffix).map_err(|_| failure("ide_entropy_unavailable"))?;
    let name = AgentId::new(&format!("{PREFIX}{}", hex(&suffix)))?;
    assert!(name.as_str().starts_with(PREFIX));
    Ok(name)
}

/// Records a new terminal of a project, at most `TERMINALS_MAX` at once, refused for a
/// project revoked since its last grant; the first claim of an owner server first ends
/// every `ide-` pane an earlier engine left. The pane is recorded as starting until
/// [`start_checked`] checks it. Inputs: the registry, the host, the new pane's name and its
/// project. Output: Ok, or `ide_capability_revoked`, `ide_terminals_busy` or the host's code.
fn claim(
    registry: &Mutex<Terminals>,
    host: &Arc<dyn Host>,
    name: &AgentId,
    project: &ProjectId,
) -> Result<(), EngineError> {
    let mut terminals = registry
        .lock()
        .map_err(|_| failure("ide_terminal_unavailable"))?;
    if terminals.revoked.contains(project) {
        return Err(failure("ide_capability_revoked"));
    }
    if !terminals.swept {
        for agent in host.alive()? {
            if agent.as_str().starts_with(PREFIX)
                && !terminals.live.iter().any(|(live, _)| *live == agent)
            {
                ended(host.kill(&agent))?;
            }
        }
        terminals.swept = true;
    }
    if terminals.live.len() >= TERMINALS_MAX {
        return Err(failure("ide_terminals_busy"));
    }
    assert!(!terminals.live.iter().any(|(live, _)| live == name));
    terminals.live.push((name.clone(), project.clone()));
    terminals.starting.insert(name.clone());
    terminals.host = Some(host.clone());
    assert!(terminals.live.len() <= TERMINALS_MAX);
    Ok(())
}

/// Ends a terminal's pane through [`end_recorded`]; a pane not ended stays recorded, so its
/// project's next revoke tries it again. Inputs: the registry, the host and the pane's name.
fn release(registry: &Mutex<Terminals>, host: &dyn Host, name: &AgentId) {
    let _ = end_recorded(registry, host, name);
}

/// Ends one recorded pane through [`end_pane`], with the processes an earlier end left, and
/// forgets it only once the pane and those processes are confirmed gone. Processes still
/// left are kept for the next end. A pane another caller is ending now is left to it and
/// counts as not ended, so two ends never share its processes. Inputs: the registry, the
/// host and the pane's name. Output: whether it is ended and forgotten.
fn end_recorded(registry: &Mutex<Terminals>, host: &dyn Host, name: &AgentId) -> bool {
    let (stored, read) = {
        let Ok(mut terminals) = registry.lock() else {
            return false;
        };
        if !terminals.ending.insert(name.clone()) {
            return false;
        }
        (terminals.unfinished.remove(name), reader(&terminals))
    };
    let ended = end_pane(host, name, read, stored);
    let Ok(mut terminals) = registry.lock() else {
        return false;
    };
    let was = terminals.ending.remove(name);
    assert!(was);
    match ended {
        Ok(()) => {
            terminals.live.retain(|(live, _)| live != name);
            terminals.starting.remove(name);
            true
        }
        Err(left) => {
            if let Some(left) = left
                && terminals.live.iter().any(|(live, _)| live == name)
            {
                terminals.unfinished.insert(name.clone(), left);
            }
            false
        }
    }
}

/// Ends one IDE pane and every process its shell started, with no keeper, as an IDE pane
/// has none and its interactive shell may ignore SIGTERM: the pane's session is read before
/// any kill, with no lineage token, as an IDE shell carries none; the pane is killed, its
/// process group is killed until gone, bounded by the group wait, then every process left
/// in its session outside that group is ended through [`Lineage::end_now`], bounded by twice
/// its grace. Processes an earlier end left are ended first, the same way, and while any is
/// left nothing else is tried; a pane whose session an earlier end could not read is not
/// ended. A pane the host no longer knows is otherwise ended. A pane the host names no
/// process for is ended once killed and no longer listed. Inputs: the host, the pane's
/// name, the reader of its session and what an earlier end left. Output: Ok once everything
/// is confirmed gone, else what is still unconfirmed, if any, to keep for the next end,
/// whether or not the kill worked.
fn end_pane(
    host: &dyn Host,
    name: &AgentId,
    read: Reader,
    stored: Option<Unfinished>,
) -> Result<(), Option<Unfinished>> {
    let not_ended = |code: &str| eprintln!("ide_terminal_not_ended code={code}");
    match stored {
        Some(Unfinished::Unread(pid)) => {
            eprintln!("ide_terminal_not_ended code=ide_pane_session_unread pid={pid}");
            return Err(Some(Unfinished::Unread(pid)));
        }
        Some(Unfinished::Left(stored)) => {
            if let Err(left) = stored.end_now() {
                not_ended("ide_pane_processes_left");
                return Err(Some(Unfinished::Left(left)));
            }
        }
        None => {}
    }
    let pid = match host.pane_pid(name) {
        Ok(pid) => pid,
        Err(problem) if problem.0 == "terminal_agent_unknown" => return Ok(()),
        Err(problem) => {
            not_ended(&problem.0);
            return Err(None);
        }
    };
    let held = pid.and_then(kernel_processes::group::Ending::claim);
    let lineage = pid.map(read);
    let killed = match host.kill(name) {
        Ok(()) => true,
        Err(problem) if problem.0 == "terminal_agent_unknown" => true,
        Err(problem) => {
            not_ended(&problem.0);
            false
        }
    };
    let (swept, left) = match (pid, lineage) {
        (Some(pid), Some(lineage)) => {
            let ended = crate::harnesses::launch::end_pane_group(pid, held);
            match lineage.map(|lineage| lineage.end_now()) {
                Ok(Ok(())) => (ended, None),
                Ok(Err(left)) => (false, Some(Unfinished::Left(left))),
                Err(_) => (false, Some(Unfinished::Unread(pid))),
            }
        }
        _ => (host.alive().is_ok_and(|alive| !alive.contains(name)), None),
    };
    if killed && swept {
        return Ok(());
    }
    if killed {
        not_ended("ide_pane_processes_left");
    }
    Err(left)
}

/// Ends every terminal pane of a project now, as its capability is revoked, so none
/// outlives the revoke: each through [`end_recorded`] and [`end_pane`], which read the
/// pane's session before any kill, kill the pane and its process group, then end every
/// process left in its session, and keep what a pane's end did not confirm gone for the
/// next revoke; a pane whose session could not be read stays not ended until the engine
/// restarts. At most `TERMINALS_MAX` panes, each bounded by the group wait
/// and twice the lineage grace, plus twice that grace for processes an earlier end left. The
/// project starts no terminal until its next grant. A pane still starting is left alone and
/// counts as not ended, as its open ends it once its start returns. Its panes keep their
/// registry slots while they are ended, and only those confirmed gone are forgotten, so no
/// other project's claim can take a slot meanwhile. Every pane is tried even after one
/// fails; a pane already gone counts as ended. Inputs: the registry and the project.
/// Output: Ok, or `ide_terminal_not_ended` for a pane not confirmed gone, still starting or
/// being ended by another caller, or a registry that cannot be read.
pub(super) fn end_project(
    registry: &Mutex<Terminals>,
    project: &ProjectId,
) -> Result<(), EngineError> {
    let not_ended = || failure("ide_terminal_not_ended");
    let (starting, names, host) = {
        let mut terminals = registry.lock().map_err(|_| not_ended())?;
        terminals.revoked.insert(project.clone());
        let mut names: Vec<AgentId> = terminals
            .live
            .iter()
            .filter(|(_, owner)| owner == project)
            .map(|(name, _)| name.clone())
            .collect();
        let count = names.len();
        names.retain(|name| !terminals.starting.contains(name));
        (names.len() < count, names, terminals.host.clone())
    };
    assert!(names.len() <= TERMINALS_MAX);
    let Some(host) = host else {
        return if starting { Err(not_ended()) } else { Ok(()) };
    };
    let mut left = starting;
    for name in names {
        if !end_recorded(registry, host.as_ref(), &name) {
            left = true;
        }
    }
    let terminals = registry.lock().map_err(|_| not_ended())?;
    assert!(terminals.live.len() <= TERMINALS_MAX);
    if left { Err(not_ended()) } else { Ok(()) }
}

/// Lets a project start terminals again once it has a new grant. Inputs: the registry and
/// the project.
pub(super) fn reopen(registry: &Mutex<Terminals>, project: &ProjectId) {
    if let Ok(mut terminals) = registry.lock() {
        terminals.revoked.remove(project);
    }
}

/// Treats a pane that is already gone as ended. Input: the host's answer. Output: Ok, or
/// the host's other code.
fn ended(killed: Result<(), HostError>) -> Result<(), EngineError> {
    match killed {
        Err(problem) if problem.0 != "terminal_agent_unknown" => Err(problem.into()),
        _ => Ok(()),
    }
}

/// The level a terminal the extension asked for runs at. The engine decides from the level it
/// read itself, since the extension's ask is untrusted input. Inputs: the project's level and
/// the level asked. Output: the level, or `ide_terminal_above_project` for a wider ask, or
/// `ide_terminal_level_refused` for Full, which only the IDE server's own shell runs.
pub(super) fn terminal_level(
    project: AgentAccess,
    asked: AgentAccess,
) -> Result<AgentAccess, &'static str> {
    if asked == AgentAccess::Full {
        return Err("ide_terminal_level_refused");
    }
    if asked.wider_than(project) {
        return Err("ide_terminal_above_project");
    }
    assert!(!asked.wider_than(project));
    assert_ne!(asked, AgentAccess::Full);
    Ok(asked)
}

/// The code a pane refuses with when its sandbox will not be set up. Input: the sandbox
/// error. Output: `ide_terminal_unavailable` where no sandbox runs, `cleanup_walk_too_long`
/// when removing a name of its cargo home ran past its walk budget, which the terminal shows
/// (RESET-WALK-CODE code r1 F1), else `ide_terminal_refused`.
pub(super) fn shell_refusal(error: SandboxError) -> EngineError {
    match error {
        SandboxError::Unavailable(_) | SandboxError::Unreadable(_) => {
            failure("ide_terminal_unavailable")
        }
        SandboxError::Io(error) if crate::team::cleanup::walk_too_long_io(&error) => {
            failure(crate::team::cleanup::WALK_TOO_LONG)
        }
        SandboxError::Invalid(_) | SandboxError::Io(_) => failure("ide_terminal_refused"),
    }
}

/// Builds the pane command for the owner's login shell under the project's agent sandbox,
/// starting in the project folder. Inputs: the engine root, the project, the level asked for
/// and the engine's settings files. Output: the command, or
/// `ide_terminal_project_unavailable`, `ide_terminal_above_project`,
/// `ide_terminal_level_refused`, `ide_settings_unavailable`, `ide_terminal_shell_unknown`,
/// `ide_terminal_unavailable`, `cleanup_walk_too_long` or `ide_terminal_refused`
/// ([`shell_refusal`]).
pub(super) fn prepare(
    engine: &EngineRoot,
    project: &ProjectId,
    asked: AgentAccess,
    settings: Option<&(PathBuf, PathBuf)>,
) -> Result<InteractiveCommand, EngineError> {
    let root = engine.path();
    let place = crate::sandbox::ide_shell::project_place(root, project)
        .map_err(|_| failure("ide_terminal_project_unavailable"))?;
    let level = terminal_level(place.access, asked).map_err(failure)?;
    let kept_ports = crate::ide::workspace::kept_ports(settings)?;
    let agent_files = crate::ide::workspace::agent_files_rule(
        root,
        project,
        &place.folder,
        place.access,
        place.agent_files,
    )?;
    let shell = ide_shell::owner_shell().map_err(|_| failure("ide_terminal_shell_unknown"))?;
    let incoming: Vec<(OsString, OsString)> = std::env::vars_os()
        .filter(|(variable, _)| {
            TERMINAL_VARIABLES
                .iter()
                .any(|known| variable.as_os_str() == *known)
        })
        .collect();
    let pane = ide_shell::interactive(
        &crate::sandbox::PROFILE_HOOKS,
        &Launch {
            root: engine,
            project: project.as_str(),
            folder: &place.folder,
            cwd: &place.folder,
            shell: &shell,
            arguments: &[],
            incoming: &incoming,
            extra_reads: &place.extra_reads,
            level,
            network: place.network,
            kept_ports: &kept_ports,
            agent_files,
        },
        place.access,
    )
    .map_err(shell_refusal)?;
    let command = crate::ide::terminal::sandboxed_pane(pane);
    assert_eq!(
        command.argv.first().map(String::as_str),
        Some(kernel_sandbox::profile::command::SANDBOX_EXEC)
    );
    Ok(command)
}

/// Starts a pane command in a new pane, sized and attached; a pane that cannot be sized or
/// attached is ended. Inputs: the host, the pane's name, the command and the size.
/// Output: the viewer, or the host's code.
fn start(
    host: &dyn Host,
    name: &AgentId,
    command: &kernel_processes::terminal::PaneCommand,
    (cols, rows): (u16, u16),
) -> Result<TerminalStream, EngineError> {
    host.spawn(name, command)?;
    let attached = host
        .resize(name, cols, rows)
        .and_then(|()| host.attach(name));
    if attached.is_err() {
        let _ = ended(host.kill(name));
    }
    Ok(attached?)
}

/// Sends `ok` with the pane's name and size, then its scrollback and screen. Inputs: the
/// writer and the viewer. Output: Ok once written.
async fn greet(writer: &mut OwnedWriteHalf, viewer: &TerminalStream) -> Result<(), EngineError> {
    let opened = IdeReply::Ok {
        data: serde_json::json!({
            "terminal": viewer.agent.as_str(),
            "cols": viewer.cols,
            "rows": viewer.rows,
        }),
    };
    send(writer, &opened).await?;
    for chunk in viewer
        .history
        .chunks(CHUNK_BYTES_MAX)
        .chain(viewer.screen.chunks(CHUNK_BYTES_MAX))
    {
        let output = TerminalFrame::Output {
            bytes: chunk.to_vec(),
        };
        send(writer, &output).await?;
    }
    Ok(())
}

/// Writes a fresh viewer's redrawn screen to an IDE terminal that fell behind, in output
/// frames of at most `CHUNK_BYTES_MAX` bytes. Inputs: the writer and the fresh viewer.
/// Output: Ok once written, or the first failed write's error.
async fn redraw(writer: &mut OwnedWriteHalf, viewer: &TerminalStream) -> Result<(), EngineError> {
    let bytes = viewer.redraw();
    assert!(!bytes.is_empty());
    for chunk in bytes.chunks(CHUNK_BYTES_MAX) {
        let output = TerminalFrame::Output {
            bytes: chunk.to_vec(),
        };
        send(writer, &output).await?;
    }
    Ok(())
}

/// Streams the pane's output and applies the extension's input and resizes until one side
/// ends or the capability no longer admits this project, which each input and resize is
/// checked against first (CA-SEC-005); a revoked, replaced or ended grant stops it before
/// any further output, input or resize (V21-SEC-2-L1). Inputs: the read half, the writer,
/// the packet, the owner runtime, the project, the host and the viewer. Output: the plain
/// reason it ended.
async fn relay(
    mut reader: crate::ipc::OwnedReadHalf,
    writer: &mut OwnedWriteHalf,
    packet: &[u8; 37],
    runtime: &OwnerRuntimeHandle,
    project: &ProjectId,
    host: &Arc<dyn Host>,
    viewer: &mut TerminalStream,
) -> &'static str {
    let name = viewer.agent.clone();
    let (requests, mut asked) = tokio::sync::mpsc::channel(REQUESTS_QUEUED);
    let listener = tokio::spawn(async move {
        while let Ok(frame) = crate::engine::read_frame(&mut reader).await {
            let Ok(request) = serde_json::from_slice::<TerminalRequest>(&frame[4..]) else {
                break;
            };
            if requests.send(request).await.is_err() {
                break;
            }
        }
    });
    let admitted = || runtime.ide_grants().admit(packet).ok().as_ref() == Some(project);
    let Ok(mut ended) = runtime.ide_grants().watch(packet) else {
        listener.abort();
        return "ide_capability_revoked";
    };
    let mut check = tokio::time::interval(GRANT_CHECK);
    let reason = loop {
        tokio::select! {
            biased;
            _ = ended.changed() => break "ide_capability_revoked",
            request = asked.recv() => match request {
                None | Some(TerminalRequest::Detach) => break "terminal_detached",
                Some(
                    TerminalRequest::Attach { .. }
                    | TerminalRequest::AttachPane { .. }
                    | TerminalRequest::AttachSized { .. }
                    | TerminalRequest::AttachInput { .. }
                    | TerminalRequest::Paste { .. }
                    | TerminalRequest::Prompt { .. },
                ) => {
                    break "terminal_request_invalid";
                }
                Some(TerminalRequest::Input { bytes } | TerminalRequest::Scroll { bytes }) if bytes.is_empty() || bytes.len() > INPUT_BYTES_MAX => {
                    break "terminal_request_invalid";
                }
                Some(TerminalRequest::Resize { cols, rows })
                    if !(SIZE_MIN..=SIZE_MAX).contains(&cols) || !(SIZE_MIN..=SIZE_MAX).contains(&rows) =>
                {
                    break "terminal_request_invalid";
                }
                Some(request) => {
                    if !admitted() {
                        break "ide_capability_revoked";
                    }
                    if act(host, &name, request).await.is_err_and(|error| error.0 == "terminal_agent_unknown") {
                        break "terminal_ended";
                    }
                }
            },
            chunk = viewer.next() => match chunk {
                Some(Chunk::Output(bytes)) => {
                    if send(writer, &TerminalFrame::Output { bytes }).await.is_err() {
                        break "terminal_viewer_gone";
                    }
                }
                Some(Chunk::Behind) => match attach_again(host.clone(), name.clone()).await {
                    Ok(fresh) => {
                        *viewer = fresh;
                        if redraw(writer, viewer).await.is_err() {
                            break "terminal_viewer_gone";
                        }
                    }
                    Err(error) if error.0 == "terminal_agent_unknown" => break "terminal_ended",
                    Err(_) => break "terminal_unavailable",
                },
                None => break "terminal_ended",
            },
            _ = check.tick() => {
                if !admitted() {
                    break "ide_capability_revoked";
                }
            }
        }
    };
    listener.abort();
    reason
}

/// Types or resizes on a blocking thread. Inputs: the host, the pane and an `Input` or
/// `Resize` request. Output: the host's answer.
async fn act(
    host: &Arc<dyn Host>,
    name: &AgentId,
    request: TerminalRequest,
) -> Result<(), HostError> {
    let (host, name) = (host.clone(), name.clone());
    tokio::task::spawn_blocking(move || match request {
        TerminalRequest::Input { bytes } | TerminalRequest::Scroll { bytes } => {
            host.input(&name, &bytes)
        }
        TerminalRequest::Resize { cols, rows } => host.resize(&name, cols, rows),
        TerminalRequest::Attach { .. }
        | TerminalRequest::AttachPane { .. }
        | TerminalRequest::AttachSized { .. }
        | TerminalRequest::AttachInput { .. }
        | TerminalRequest::Paste { .. }
        | TerminalRequest::Prompt { .. }
        | TerminalRequest::Detach => Ok(()),
    })
    .await
    .unwrap_or_else(|_| Err(HostError("terminal_unavailable".into())))
}

/// Writes one frame within `WRITE_TIME`. Inputs: the writer and the frame. Output: Ok once
/// written, or `ide_reply_bounds`, `ide_reader_slow` or `ide_connection_closed`.
async fn send(
    stream: &mut (impl AsyncWrite + Unpin),
    frame: &impl serde::Serialize,
) -> Result<(), EngineError> {
    let bytes = encode_frame(frame).map_err(|_| failure("ide_reply_bounds"))?;
    tokio::time::timeout(WRITE_TIME, stream.write_all(&bytes))
        .await
        .map_err(|_| failure("ide_reader_slow"))?
        .map_err(|_| failure("ide_connection_closed"))
}

#[cfg(test)]
mod tests;
