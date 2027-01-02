use crate::service_words::{self, SERVICE_COMMAND};
use background::BACKGROUND;
use std::ffi::OsString;
use std::future::Future;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::{Arc, Mutex, PoisonError};
use std::task::Poll;

use bus_gateway::listener::{self, ClientLimits};
use kernel_storage::StorageError;
use kernel_storage::fs_home::move_home;
use rusqlite::Connection;
use tokio::sync::oneshot;

#[cfg(unix)]
use crate::agents::AgentCaps;
#[cfg(unix)]
use crate::agents::desk::HostDesk;
#[cfg(unix)]
use crate::agents::graph;
#[cfg(unix)]
use crate::agents::host::{HostAccounts, HostProjects};
#[cfg(unix)]
use crate::agents::watch;
use crate::gateway;
use crate::git_remote;
use crate::github_worker;
use crate::layout::{self, HostLayout};
#[cfg(unix)]
use crate::limits;
use crate::model_rows::first_pool;
#[cfg(unix)]
use crate::owner_auth::Identity;
use crate::owner_auth::{Created, KEYS, KeyRoot, OwnerError, OwnerKeys, open_root};
use crate::sdk_exec::{self, ExecCaps};
use crate::sdk_install::programs::HostPrograms;
use crate::sdk_install::{Installs, drain};
use crate::search_places;
use crate::serving::Serving;
use crate::session::{SessionStore, system_fill};
use crate::start_checks;
use crate::store;
use crate::switches::HostSwitches;
use crate::tick::{self, Tick};
#[cfg(unix)]
use crate::workflow_agents;

mod background;
pub(crate) mod dispatch;
mod leaving;
mod requests;
#[cfg(unix)]
mod signals;

use dispatch::Dispatch;
use requests::{HostOwner, Requests, SocketCheck};

/// The file name of the host's endpoint in its state root: the socket on Unix and the pipe
/// purpose on Windows.
pub const ENDPOINT_NAME: &str = "host.sock";

/// What the host prints for its help form and for any other argument.
const USAGE: &str = "usage: crazyagent-host [--stop-with-stdin | --background]\n";

/// The argument a parent that owns the host passes, so the host ends when its stdin closes.
const STOP_WITH_STDIN: &str = "--stop-with-stdin";

/// Why a host that `stop` ended says it stopped. It exits with success, so no service
/// manager starts it again.
const STOPPED_BY_OWNER: &str = "host_stopped_by_owner";

/// How long a stopping host keeps serving, so the answer to `stop` reaches its client.
const REPLY_GRACE: std::time::Duration = std::time::Duration::from_millis(200);

/// The exit code of a usage error, the plain form 2.4.4 uses for one.
const USAGE_CODE: u8 = 2;

const ALREADY_RUNNING: &str = "host_already_running";

const ROOT_MISMATCH: &str = "host_service_root_mismatch";

/// Runs the host daemon's start sequence.
///
/// A first argument of [`SERVICE_COMMAND`] is a word about the login service: it is answered
/// by [`service_words::run`] and starts no host. Else the help form, then the account that
/// runs the host, which must not be an administrator, then the layout of this process's environment, this state root's
/// single-instance lock, the host folders, the layout and data root every later call reads,
/// the leftover runs of an earlier host, the host tick, whose first job is the periodic
/// prune of plugin events, and the accept loop on the endpoint, which an accept failure ends,
/// and with `--stop-with-stdin` the end of stdin too. The login service starts the host as
/// `engine --home <root>`. Input: the arguments after the program name. Output: success for the
/// help form, 2 for any other argument, and failure with the reason on stderr for every
/// refusal and for the end of the accept loop.
///
/// # Panics
///
/// When a process starts the host twice, since the layout and the finding's data root are
/// each recorded once ([`layout::record_host_layout`],
/// [`kernel_processes::finding::record_engine_root`]).
pub fn run(args: impl Iterator<Item = OsString>) -> ExitCode {
    let args: Vec<OsString> = args.collect();
    if let Some((first, words)) = args.split_first()
        && first == SERVICE_COMMAND
    {
        return service_words::run(words);
    }
    let background = args.len() == 1 && args[0] == BACKGROUND;
    let (service_root, stop_with_stdin) = match args.as_slice() {
        [] => (None, false),
        [_] if background => (None, false),
        [one] if one == STOP_WITH_STDIN => (None, true),
        [one] if one == "--help" => {
            print!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        [engine, home, root] if engine == "engine" && home == "--home" => {
            (Some(PathBuf::from(root)), false)
        }
        _ => {
            eprint!("{USAGE}");
            return ExitCode::from(USAGE_CODE);
        }
    };
    let ended = stopped(service_root.as_deref(), stop_with_stdin, background);
    let _ = writeln!(std::io::stderr(), "{ended}");
    let settled =
        ended == ALREADY_RUNNING || ended == ROOT_MISMATCH || start_checks::refused(&ended);
    match settled && service_root.is_some() || ended == STOPPED_BY_OWNER {
        true => ExitCode::SUCCESS,
        false => ExitCode::FAILURE,
    }
}

/// Serves until something stops the host, every step under the instance lock.
/// A host an administrator runs makes nothing and tells its owner why.
/// Output: why it stopped, which a start always reaches.
fn stopped(service_root: Option<&Path>, stop_with_stdin: bool, background: bool) -> String {
    if let Err(refusal) = start_checks::may_start(start_checks::run_by()) {
        eprintln!("host_says {}", refusal.words);
        return refusal.code.to_owned();
    }
    #[cfg(unix)]
    if let Err(error) = kernel_processes::open_files::raise() {
        eprintln!("host_open_files_unraised {error}");
    }
    let layout = match HostLayout::current() {
        Ok(layout) => layout,
        Err(refusal) => return refusal.to_owned(),
    };
    if service_root.is_some_and(|root| root != layout.state_root()) {
        return ROOT_MISMATCH.to_owned();
    }
    let _lock = match layout.lock_instance() {
        Ok(lock) => lock,
        Err(refusal) => {
            if refusal == ALREADY_RUNNING {
                let endpoint = layout.state_root().join(ENDPOINT_NAME);
                eprintln!("host_running endpoint_hex={}", hex_of(&endpoint));
            }
            return refusal.to_owned();
        }
    };
    if let Err(refusal) = layout.prepare() {
        return refusal.to_owned();
    }
    let layout = layout::record_host_layout(layout);
    kernel_processes::finding::record_engine_root(layout.state_root());
    let leftovers = sdk_exec::Leftovers::read(layout);
    #[cfg(not(windows))]
    eprintln!("host_swept runs={}", leftovers.clear());
    let writer = match opened(layout) {
        Ok(db) => db,
        Err(refusal) => return refusal.0,
    };
    if let Err(refusal) = move_home::recover(&writer, layout.state_root()) {
        eprintln!("home_move_recover_failed code={}", refusal.0);
    }
    if let Err(refusal) = first_pool::start(&writer) {
        eprintln!("host_first_pool_not_made {refusal:?}");
    }
    let calls = match opened(layout) {
        Ok(db) => db,
        Err(refusal) => return refusal.0,
    };
    let resumer = match opened(layout) {
        Ok(db) => db,
        Err(refusal) => return refusal.0,
    };
    let reader = match store::reader(layout.state_root()) {
        Ok(db) => db,
        Err(refusal) => return refusal.0,
    };
    let switches = HostSwitches::load(&writer);
    let sessions = SessionStore::new(
        reader,
        gateway::bundled_grants(),
        requests::bundled,
        system_fill,
    );
    let endpoint = layout.state_root().join(ENDPOINT_NAME);
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_io()
        .enable_time()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => return format!("host_runtime_failed {error}"),
    };
    runtime.block_on(async {
        let limits = ClientLimits {
            timeout_ms: listener::HOST_REQUEST_MS,
            ..ClientLimits::default()
        };
        let listener = match listener::bind(&endpoint, &limits).await {
            Ok(listener) => listener,
            Err(error) => return format!("host_bind_failed {error}"),
        };
        let root = match open_root(layout.state_root()) {
            Ok(root) => root,
            Err(error) => return error.0,
        };
        let mut created = Vec::new();
        let owners = match owner_keys(&root, &mut created) {
            Ok(owners) => owners,
            Err(error) => {
                unlink(&root, &created);
                return error.0;
            }
        };
        let socket = match endpoint_check(&endpoint) {
            Ok(check) => check,
            Err(error) => {
                unlink(&root, &created);
                return error.0;
            }
        };
        let running = Arc::new(Serving::new());
        let dispatch = Dispatch::new(
            layout.state_root().to_path_buf(),
            gateway::bundled_grants(),
            switches.clone(),
            calls,
            Arc::clone(&running),
        )
        .with_exec(exec_provider(layout))
        .with_owner_home(std::env::var_os("HOME").map(PathBuf::from));
        #[cfg(unix)]
        let agents = agent_provider(layout, &running)
            .map(Arc::new)
            .inspect_err(|error| eprintln!("host_agents_unavailable {error}"))
            .ok();
        #[cfg(unix)]
        let dispatch = match &agents {
            Some(agents) => dispatch.with_agents(Arc::clone(agents)),
            None => dispatch,
        };
        #[cfg(unix)]
        dispatch.settle_project_move();
        #[cfg(unix)]
        dispatch.at_start();
        #[cfg(unix)]
        let editor = dispatch.editor_host();
        let left = dispatch::LeftKeys::read(layout.state_root());
        std::thread::spawn(move || left.clear());
        #[cfg(windows)]
        std::thread::spawn(move || eprintln!("host_swept runs={}", leftovers.clear()));
        dispatch.mcp_at_start();
        #[cfg(unix)]
        let mover = tick::Job::new("project-move", dispatch.project_mover());
        let installs = dispatch.installs();
        let security = dispatch.security();
        let (asked, stop_asked) = oneshot::channel();
        let asked = Mutex::new(Some(asked));
        let requests =
            Requests::new(sessions, owners, socket, dispatch).stopping_with(Box::new(move || {
                if let Some(asked) = asked.lock().unwrap_or_else(PoisonError::into_inner).take() {
                    let _ = asked.send(());
                }
            }));
        let requests = Arc::new(requests);
        let (answered, stopped_by_owner) = oneshot::channel();
        tokio::spawn(async move {
            if stop_asked.await.is_ok() {
                tokio::time::sleep(REPLY_GRACE).await;
                let _ = answered.send(());
            } else {
                std::future::pending::<()>().await;
            }
        });
        let parent = match stop_with_stdin.then(stdin_end).transpose() {
            Ok(parent) => parent,
            Err(error) => {
                unlink(&root, &created);
                return format!("host_stdin_watch_unavailable {error}");
            }
        };
        #[cfg(unix)]
        let terminated = match signals::terminated(Arc::clone(&running), Arc::clone(&installs)) {
            Ok(report) => Some(report),
            Err(error) => {
                unlink(&root, &created);
                return format!("host_signal_watch_unavailable {error}");
            }
        };
        #[cfg(not(unix))]
        let terminated = None;
        let jobs = Tick::new(tick::prune_job(writer)).with(tick::resume_job(
            resumer,
            switches.clone(),
            Arc::clone(&running),
        ));
        #[cfg(unix)]
        let jobs = jobs.with(mover);
        let jobs = match drain_job(layout, &running, Arc::clone(&installs), switches.clone()) {
            Ok(job) => jobs.with(job),
            Err(error) => {
                unlink(&root, &created);
                return format!("host_install_unavailable {}", error.0);
            }
        };
        let ticking = tokio::spawn({
            let running = Arc::clone(&running);
            async move { jobs.serve(running).await }
        });
        #[cfg(unix)]
        let watching = agents.as_ref().and_then(|agents| {
            watch::spawn(layout.state_root(), Arc::clone(agents), &running, &switches)
        });
        #[cfg(unix)]
        let graphing = agents
            .as_ref()
            .and_then(|agents| graph::spawn(Arc::clone(agents), &running));
        #[cfg(unix)]
        let closing = agents.clone();
        #[cfg(unix)]
        let working = agents.and_then(|agents| {
            workflow_agents::spawn(layout.state_root(), agents, &running, &switches)
        });
        #[cfg(unix)]
        let polling = limits::spawn(layout.state_root(), &running, &switches);
        github_worker::start(
            layout.state_root(),
            &running,
            security,
            Arc::clone(&installs),
            switches.clone(),
        );
        serving(&endpoint);
        if background && let Err(error) = background::detach(layout.state_root()) {
            eprintln!("host_log_unavailable {error}");
        }
        let sweeping = Arc::clone(&requests);
        std::thread::spawn(move || sweeping.sweep_folders());
        let serve = listener::serve_peers(listener, limits, move |frame: Vec<u8>, process| {
            let requests = Arc::clone(&requests);
            async move {
                tokio::task::spawn_blocking(move || requests.answer_from(frame, process))
                    .await
                    .unwrap_or_default()
            }
        });
        let served = until(
            Some(stopped_by_owner),
            until(parent, until(terminated, serve)),
        )
        .await;
        running.stop();
        let by_owner = served.is_none();
        let by_signal = matches!(served, Some(Some(None)));
        if !by_signal && let Err(error) = leaving::bound(i32::from(!by_owner)) {
            eprintln!("host_leaving_unbounded {error}");
        }
        #[cfg(unix)]
        editor.close();
        #[cfg(unix)]
        if !by_owner {
            let installs = Arc::clone(&installs);
            let ended = move || leaving::end_agents(closing.as_deref(), &installs);
            let _ = tokio::task::spawn_blocking(ended).await;
        }
        let _ = ticking.await;
        git_remote::drain(&installs);
        #[cfg(unix)]
        if let Some(working) = working {
            let _ = working.await;
        }
        #[cfg(unix)]
        if let Some(polling) = polling {
            let _ = polling.join();
        }
        #[cfg(unix)]
        if let Some(graphing) = graphing {
            let _ = graphing.join();
        }
        #[cfg(unix)]
        if let Some(watching) = watching {
            let _ = watching.await;
        }
        unlink(&root, &created);
        match served {
            None => STOPPED_BY_OWNER.to_owned(),
            Some(None) => "host_stdin_closed".to_owned(),
            Some(Some(None)) => "host_terminated".to_owned(),
            Some(Some(Some(Ok(())))) => "host_serve_ended".to_owned(),
            Some(Some(Some(Err(error)))) => format!("host_accept_failed {error}"),
        }
    })
}

/// Opens the host's store for writing. A refusal is told to the owner on stderr, as the line
/// `host_says` that the program which started the host shows them. Input: the layout. Output:
/// the connection, or the refusal of [`store::open`].
fn opened(layout: &HostLayout) -> Result<Connection, StorageError> {
    store::open(layout.state_root()).inspect_err(|refusal| {
        if let Some(words) = store::words(&refusal.0, layout.state_root()) {
            eprintln!("host_says {words}");
        }
    })
}

/// Reads stdin to its end on a thread of its own, and reports the end. A parent that holds the
/// other end of a piped stdin closes it by exiting, however it exits. Output: the report, or
/// the error starting the thread.
fn stdin_end() -> std::io::Result<oneshot::Receiver<()>> {
    drained_end(std::io::stdin())
}

/// Reads `input` to its end, or to its first failure, on a thread of its own and then reports.
fn drained_end(
    mut input: impl std::io::Read + Send + 'static,
) -> std::io::Result<oneshot::Receiver<()>> {
    let (tell, told) = oneshot::channel();
    let watcher = std::thread::Builder::new().name("host-stdin".to_owned());
    watcher.spawn(move || {
        let _ = std::io::copy(&mut input, &mut std::io::sink());
        let _ = tell.send(());
    })?;
    Ok(told)
}

/// Runs `work` until it ends or the report arrives. Inputs: the report, if one is watched, and
/// the work. Output: the work's output, or none once the report arrived first.
async fn until<T>(
    report: Option<oneshot::Receiver<()>>,
    work: impl Future<Output = T>,
) -> Option<T> {
    let reported = async {
        match report {
            Some(report) => drop(report.await),
            None => std::future::pending().await,
        }
    };
    let mut reported = std::pin::pin!(reported);
    let mut work = std::pin::pin!(work);
    std::future::poll_fn(|context| {
        if reported.as_mut().poll(context).is_ready() {
            return Poll::Ready(None);
        }
        work.as_mut().poll(context).map(Some)
    })
    .await
}

/// The process's `exec` provider over the recorded layout, finding programs from this
/// process's environment with the host's own folders set aside.
fn exec_provider(layout: &HostLayout) -> ExecCaps {
    ExecCaps::new(layout.clone(), search_places::places(layout))
}

/// The process's `agents` provider over the recorded layout: projects and accounts from the
/// host's own store, programs found as `exec` finds them. Output: it, or the error reading
/// its records.
#[cfg(unix)]
fn agent_provider(layout: &HostLayout, serving: &Arc<Serving>) -> std::io::Result<AgentCaps> {
    let places = search_places::places(layout);
    let state_root = layout.state_root().to_path_buf();
    let desk = HostDesk::new(state_root.clone(), Arc::clone(serving))
        .with_keys(dispatch::SavedKeys::new(&state_root));
    let agents = AgentCaps::new(
        layout.clone(),
        places,
        Box::new(HostProjects(state_root.clone())),
        Box::new(HostAccounts(
            state_root.clone(),
            Box::new(dispatch::SavedKeys::new(&state_root)),
        )),
    )?;
    Ok(agents.finding_afresh().with_desk(Arc::new(desk)))
}

/// The tick's job that installs what the installer queue holds, over a writer of its own.
/// Inputs: the layout, the serving flag its writes are fenced by and the count of running
/// installs. Output: the job, or the error opening the store.
fn drain_job(
    layout: &HostLayout,
    serving: &Arc<Serving>,
    installs: Arc<Installs>,
    switches: HostSwitches,
) -> Result<tick::Job, StorageError> {
    let writer = store::open(layout.state_root())?;
    Ok(drain::job(
        Arc::new(Mutex::new(writer)),
        layout.state_root().to_path_buf(),
        gateway::bundled_grants(),
        switches,
        Arc::clone(serving),
        HostPrograms::new(layout.clone()),
        installs,
    ))
}

/// Makes the two owner capability files in the state root, after clearing the ones an earlier
/// host left, which this host's lock now makes its own to clear. Inputs: the held state root
/// and the list the files made are pushed to. Output: the keys, or the refusal.
fn owner_keys(
    root: &KeyRoot,
    created: &mut Vec<Created>,
) -> Result<OwnerKeys<HostOwner>, OwnerError> {
    for name in KEYS {
        if std::fs::symlink_metadata(root.path.join(name)).is_ok() {
            clear_stale(root, name)?;
        }
    }
    OwnerKeys::create(
        root,
        [(true, HostOwner::of(0)), (true, HostOwner::of(1))],
        created,
    )
}

/// Removes one capability file an earlier host left. Inputs: the held state root and the
/// file name. Output: Ok, or the refusal when the entry is not the private file the host made.
#[cfg(unix)]
fn clear_stale(root: &KeyRoot, name: &str) -> Result<(), OwnerError> {
    let file = root.open_key(name, false)?;
    root.unlink_owned(name, Identity::of_file(&file)?, false, None)
}

/// Removes one capability file an earlier host left, once it is the private labelled entry
/// the host makes. Inputs: the held state root and the file name. Output: Ok, or the refusal.
#[cfg(windows)]
fn clear_stale(root: &KeyRoot, name: &str) -> Result<(), OwnerError> {
    let file = root.open_key(name, false)?;
    root.held_entry(name, &file, "owner_capability_replaced_or_unsafe")?;
    drop(file);
    std::fs::remove_file(root.path.join(name)).map_err(|error| OwnerError(error.to_string()))
}

/// Removes the capability files this host made, each only while it is still the file made.
/// Inputs: the held state root and the files made. Output: none.
fn unlink(root: &KeyRoot, created: &[Created]) {
    for made in created {
        let _ = root.unlink_owned(made.name, made.identity, false, Some(&made.file));
    }
}

/// The check that the endpoint is still the socket this host bound, by its identity at the
/// time of the bind. Windows pipes have no file to compare, so the check there admits. Input:
/// the endpoint path. Output: the check, or the refusal when the endpoint is not a socket.
#[cfg(unix)]
fn endpoint_check(endpoint: &Path) -> Result<SocketCheck, OwnerError> {
    use std::os::unix::fs::FileTypeExt;
    let held =
        std::fs::symlink_metadata(endpoint).map_err(|error| OwnerError(error.to_string()))?;
    if !held.file_type().is_socket() {
        return Err(OwnerError("owner_socket_unsafe".to_owned()));
    }
    let bound = Identity::of(&held);
    let endpoint = endpoint.to_path_buf();
    Ok(Box::new(move || {
        let now =
            std::fs::symlink_metadata(&endpoint).map_err(|error| OwnerError(error.to_string()))?;
        Ok(now.file_type().is_socket() && Identity::of(&now) == bound)
    }))
}

/// The check that the endpoint is still the pipe this host bound. Input: the endpoint path.
/// Output: the check, which admits.
#[cfg(windows)]
fn endpoint_check(_endpoint: &Path) -> Result<SocketCheck, OwnerError> {
    Ok(Box::new(|| Ok(true)))
}

/// The path's platform bytes as lowercase hex: its bytes on Unix, each UTF-16 unit as four
/// digits on Windows. Input: the path. Output: the hex text, lossless for any path.
fn hex_of(path: &Path) -> String {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        path.as_os_str()
            .as_bytes()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        path.as_os_str()
            .encode_wide()
            .map(|unit| format!("{unit:04x}"))
            .collect()
    }
}

/// Prints the line a client waits for before it connects: the endpoint the host serves, and
/// on the one platform that reads it back the data root the program finding now looks in.
/// Each path is given as hex a client decodes and as lossy text for a person reading the log.
/// Input: the endpoint path. Output: none.
fn serving(endpoint: &Path) {
    #[cfg(target_os = "linux")]
    {
        let found = kernel_processes::finding::engine_root()
            .expect("the host recorded its data root before it bound");
        eprintln!(
            "host_serving endpoint_hex={} engine_root_hex={} endpoint={} engine_root={}",
            hex_of(endpoint),
            hex_of(found),
            endpoint.display(),
            found.display()
        );
    }
    #[cfg(not(target_os = "linux"))]
    eprintln!(
        "host_serving endpoint_hex={} endpoint={}",
        hex_of(endpoint),
        endpoint.display()
    );
}

#[cfg(all(test, unix))]
mod hex_tests {
    use super::*;
    use std::os::unix::ffi::OsStrExt;

    #[test]
    fn a_path_is_written_as_its_bytes() {
        let path = Path::new(std::ffi::OsStr::from_bytes(b"/a b\xff"));
        assert_eq!(hex_of(path), "2f612062ff");
    }
}

#[cfg(test)]
mod end_tests {
    use super::drained_end;
    use std::io::Write as _;

    #[test]
    fn the_end_is_reported_only_once_the_input_is_drained() {
        let (read, mut write) = std::io::pipe().expect("a pipe");
        let mut told = drained_end(read).expect("watching");
        write.write_all(&[7; 200_000]).expect("taken in");
        assert!(told.try_recv().is_err());
        drop(write);
        told.blocking_recv().expect("reported");
    }
}
