use super::{IdeReply, hex, refusal};
use crate::engine::EngineError;
use crate::engine::owner::{OwnerRuntimeHandle, failure};
use crate::harnesses::interactive::InteractiveCommand;
use crate::harnesses::terminal_session::end_left_pane;
use crate::ipc::{OwnedWriteHalf, Stream};
use crate::protocol::{ProjectId, encode_frame};
use crate::terminal::{TerminalFrame, TerminalRequest};
use kernel_processes::terminal::attach_again;
use kernel_processes::terminal::buffer::Chunk;
use kernel_processes::terminal::{
    AgentId, CHUNK_BYTES_MAX, Host, HostError, INPUT_BYTES_MAX, SIZE_MAX, SIZE_MIN, TerminalStream,
};
use kernel_sandbox::error::SandboxError;
use kernel_sandbox::ide_shell::{self, Launch, TERMINAL_VARIABLES};
use kernel_sandbox::policy::AgentAccess;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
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
const OWNER: &str = "ide_terminal";

const _: () = assert!(TERMINALS_MAX + super::SUBSCRIBERS_MAX < super::CONNECTIONS_MAX);

/// The Sandboxed IDE terminals one owner server runs, each a pane of the engine's terminal
/// host named `ide-<16 hex digits>`, and whether the panes an earlier engine left were
/// ended, which happens once, before the first new one starts.
#[derive(Default)]
pub(super) struct Terminals {
    swept: bool,
    live: Vec<Pane>,
}

/// One Sandboxed IDE terminal: its project, its pane's name, the host that runs it and
/// whether its end is under way, which keeps it counted, and ended by that end alone, until
/// the end returns.
struct Pane {
    project: ProjectId,
    name: AgentId,
    host: Arc<dyn Host>,
    ending: bool,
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
    let ending = tokio::task::spawn_blocking(move || release(&registry, &name));
    let closed = TerminalFrame::Closed {
        reason: reason.into(),
    };
    let _ = send(&mut writer, &closed).await;
    let _ = writer.shutdown().await;
    assert!(ending.await.is_ok());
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
    let root = runtime.ide()?.root;
    let settings = runtime.ide_servers().settings_files();
    let host = runtime.terminal_off_worker().await?;
    let registry = runtime.ide_grants().terminals.clone();
    let name = pane_name()?;
    let project = project.clone();
    let (started_host, started_registry) = (host.clone(), registry.clone());
    let started = tokio::task::spawn_blocking(move || {
        let command = prepare(&root, &project, level, settings.as_ref())?;
        claim(&started_registry, &project, &started_host, &name)?;
        let viewer = start(started_host.as_ref(), &name, &command, size);
        if viewer.is_err() {
            release(&started_registry, &name);
        }
        viewer
    })
    .await
    .map_err(|_| failure("ide_terminal_unavailable"))??;
    Ok((host, registry, started))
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

/// Records a new terminal of a project, at most `TERMINALS_MAX` at once; the first claim of
/// an owner server first ends, through each one's keeper, every `ide-` pane an earlier engine
/// left. No pane is ended while the registry is held. Inputs: the registry, the project, the
/// host and the new pane's name. Output: Ok, or `ide_terminals_busy` or the host's code.
fn claim(
    registry: &Mutex<Terminals>,
    project: &ProjectId,
    host: &Arc<dyn Host>,
    name: &AgentId,
) -> Result<(), EngineError> {
    let left: Vec<AgentId> = {
        let mut terminals = registry
            .lock()
            .map_err(|_| failure("ide_terminal_unavailable"))?;
        let left = match terminals.swept {
            true => Vec::new(),
            false => host
                .alive()?
                .into_iter()
                .filter(|agent| agent.as_str().starts_with(PREFIX))
                .filter(|agent| !terminals.live.iter().any(|pane| &pane.name == agent))
                .collect(),
        };
        terminals.swept = true;
        left
    };
    for agent in &left {
        ended(end_left_pane(host.as_ref(), agent, OWNER))?;
    }
    let mut terminals = registry
        .lock()
        .map_err(|_| failure("ide_terminal_unavailable"))?;
    if terminals.live.len() >= TERMINALS_MAX {
        return Err(failure("ide_terminals_busy"));
    }
    assert!(!terminals.live.iter().any(|pane| &pane.name == name));
    terminals.live.push(Pane {
        project: project.clone(),
        name: name.clone(),
        host: host.clone(),
        ending: false,
    });
    assert!(terminals.live.len() <= TERMINALS_MAX);
    Ok(())
}

/// Ends a terminal's pane through its keeper, then forgets it; a pane already gone is fine,
/// and a pane whose end another caller already runs is left to that end. The registry is
/// not held while the pane ends, which can take the keeper's wait. Inputs: the registry and
/// the pane's name.
fn release(registry: &Mutex<Terminals>, name: &AgentId) {
    let host = {
        let mut terminals = registry.lock().unwrap_or_else(PoisonError::into_inner);
        let pane = terminals
            .live
            .iter_mut()
            .find(|pane| &pane.name == name && !pane.ending);
        pane.map(|pane| {
            pane.ending = true;
            pane.host.clone()
        })
    };
    if let Some(host) = host {
        let _ = end_left_pane(host.as_ref(), name, OWNER);
        forget(registry, std::slice::from_ref(name));
    }
}

/// Drops ended panes from the registry. Inputs: the registry and the panes' names.
fn forget(registry: &Mutex<Terminals>, names: &[AgentId]) {
    let mut terminals = registry.lock().unwrap_or_else(PoisonError::into_inner);
    terminals.live.retain(|pane| !names.contains(&pane.name));
    assert!(
        terminals
            .live
            .iter()
            .all(|pane| !names.contains(&pane.name))
    );
}

/// Treats a pane that is already gone as ended. Input: the host's answer. Output: Ok, or
/// the host's other code.
fn ended<T>(answer: Result<T, HostError>) -> Result<(), EngineError> {
    match answer {
        Err(problem) if problem.0 != "terminal_agent_unknown" => Err(problem.into()),
        _ => Ok(()),
    }
}

impl super::Grants {
    /// Ends every Sandboxed IDE terminal of a project through its keeper, as a Delete or a
    /// Move needs, each pane on a blocking thread of its own and all at once, so the wait is
    /// the slowest pane's end, about the keeper's wait plus its process group's end, not their
    /// sum. The registry is not held while a pane ends. Input: the project. Output: true only
    /// when every pane's end was confirmed and no other end of one of them was under way.
    pub(crate) async fn end_terminals(&self, project: &ProjectId) -> bool {
        let (taken, busy) = {
            let mut terminals = self
                .terminals
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let mut taken = Vec::new();
            let mut busy = false;
            for pane in terminals.live.iter_mut().filter(|p| &p.project == project) {
                busy |= pane.ending;
                if !pane.ending {
                    pane.ending = true;
                    taken.push((pane.name.clone(), pane.host.clone()));
                }
            }
            (taken, busy)
        };
        let ends: Vec<_> = taken
            .iter()
            .cloned()
            .map(|(name, host)| {
                tokio::task::spawn_blocking(move || end_left_pane(host.as_ref(), &name, OWNER))
            })
            .collect();
        let mut confirmed = !busy;
        for end in ends {
            confirmed &= matches!(end.await, Ok(Ok(true)));
        }
        let names: Vec<AgentId> = taken.into_iter().map(|(name, _)| name).collect();
        forget(&self.terminals, &names);
        confirmed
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
/// starting in the project folder, and on macOS under the keeper, whose warden ends what the
/// shell started when the pane ends. Inputs: the engine root, the project, the level asked for
/// and the engine's settings files. Output: the command, or
/// `ide_terminal_project_unavailable`, `ide_terminal_above_project`,
/// `ide_terminal_level_refused`, `ide_settings_unavailable`, `ide_terminal_shell_unknown`,
/// `ide_terminal_unavailable`, `cleanup_walk_too_long` or `ide_terminal_refused`
/// ([`shell_refusal`]).
pub(super) fn prepare(
    root: &Path,
    project: &ProjectId,
    asked: AgentAccess,
    settings: Option<&(PathBuf, PathBuf)>,
) -> Result<InteractiveCommand, EngineError> {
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
            root,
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
    #[cfg(target_os = "macos")]
    let command = InteractiveCommand {
        argv: kernel_sandbox::profile::command::kept_pane(command.argv, None)
            .ok_or_else(|| failure("ide_terminal_refused"))?,
        ..command
    };
    #[cfg(target_os = "macos")]
    assert_eq!(
        command.argv.first().map(String::as_str),
        Some(kernel_sandbox::profile::command::KEEPER[0])
    );
    Ok(command)
}

/// Starts a pane command in a new pane, sized and attached; a pane that cannot be sized or
/// attached is left for the caller's release to end. Inputs: the host, the pane's name, the
/// command and the size. Output: the viewer, or the host's code.
fn start(
    host: &dyn Host,
    name: &AgentId,
    command: &InteractiveCommand,
    (cols, rows): (u16, u16),
) -> Result<TerminalStream, EngineError> {
    host.spawn(
        name,
        &kernel_processes::terminal::PaneCommand::from(command),
    )?;
    let attached = host
        .resize(name, cols, rows)
        .and_then(|()| host.attach(name));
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
impl super::Grants {
    /// Records a terminal pane of `project` as a start does, for a row that starts a pane the
    /// bridge cannot, such as one under a fixture profile. Inputs: the project, the pane's
    /// host and its name. Output: Ok, or `ide_terminals_busy` or the host's code.
    pub(crate) fn claim_terminal_for_tests(
        &self,
        project: &ProjectId,
        host: &Arc<dyn Host>,
        name: &AgentId,
    ) -> Result<(), EngineError> {
        claim(&self.terminals, project, host, name)
    }

    /// Ends a terminal pane and forgets it as a closed terminal does. Inputs: the pane's host,
    /// which the registry already holds, and its name.
    pub(crate) fn release_terminal_for_tests(&self, _host: &dyn Host, name: &AgentId) {
        release(&self.terminals, name);
    }
}

#[cfg(all(test, target_os = "macos"))]
impl super::Grants {
    /// Records a terminal pane of `project` and starts it as a kept pane whose sandbox
    /// profile does not confine signals, so its warden cannot arm and its end is held
    /// unconfirmed until the keeper's wait runs out. Its command is a 20 s sleep, which ends
    /// on its own, as an unarmed warden cannot end it. Inputs: the project, the host, the
    /// pane's name and a private folder for its profile. Output: Ok, or the claim's or host's
    /// code.
    pub(crate) fn claim_unarmed_terminal_for_tests(
        &self,
        project: &ProjectId,
        host: &Arc<dyn Host>,
        name: &AgentId,
        folder: &Path,
    ) -> Result<(), EngineError> {
        self.claim_terminal_for_tests(project, host, name)?;
        let profile = folder.join(format!("{}.sb", name.as_str()));
        std::fs::write(&profile, "(version 1)\n(allow default)\n")
            .map_err(|_| failure("ide_terminal_unavailable"))?;
        let plain = [
            kernel_sandbox::profile::command::SANDBOX_EXEC,
            "-f",
            profile
                .to_str()
                .ok_or_else(|| failure("ide_terminal_unavailable"))?,
            "/bin/sleep",
            "20",
        ];
        let argv = kernel_sandbox::profile::command::kept_pane(
            plain.iter().map(|part| (*part).to_owned()).collect(),
            None,
        )
        .ok_or_else(|| failure("ide_terminal_unavailable"))?;
        host.spawn(
            name,
            &kernel_processes::terminal::PaneCommand {
                argv,
                cwd: folder.to_path_buf(),
                env: Vec::new(),
            },
        )?;
        Ok(())
    }
}
