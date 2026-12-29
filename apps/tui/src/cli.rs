use std::ffi::OsString;
use std::future::Future;
use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use bus_gateway::listener;
use host_client::host_version;
use host_client::session::{Session, TERMINAL_SLOT, Timing};
use host_client::sidecar::{self, Sidecar};
use kernel_processes::host_root;

use crate::app::screen::plain;
use crate::prefs;

/// What the client prints for its help form and for any other argument.
const USAGE: &str = "usage: crazyagent-tui [SOCKET]\n";

const HELP: &str = "usage: crazyagent-tui [SOCKET]\n\
\n\
Opens the app's screens in this terminal. SOCKET is the background service's socket;\n\
without it the one of this user is used, and the service beside this program is started\n\
when none runs. Outside a terminal it reports whether the service answers and leaves.\n\
Press ? inside for the keys, Ctrl-Q to quit.\n";

const USAGE_CODE: u8 = 2;

/// The request the client sends to learn the host answers: a `close` of a session that was
/// never opened, which every host version answers with a frame.
const PROBE: &[u8] = br#"{"op":"close","session":"probe"}"#;

/// Where the client stands with the host.
#[derive(Debug, PartialEq, Eq)]
pub enum Link {
    /// The host answered with a reply frame of this many body bytes.
    Connected { reply_bytes: usize },
    /// The client could not reach or read the host, with the reason.
    Failed(String),
}

impl Link {
    /// Spells the link as the one line the client prints. Output: `tui_connected` with the
    /// reply length, or `tui_connect_failed` with the reason, its control characters left out.
    pub fn status_line(&self) -> String {
        match self {
            Link::Connected { reply_bytes } => format!("tui_connected reply_bytes={reply_bytes}"),
            Link::Failed(reason) => format!("tui_connect_failed {}", plain(reason)),
        }
    }
}

/// Connects to the host whose state root is `state_root` and sends it the probe request,
/// the one `close` request.
/// Input: the state root. Output: the link, connected with the reply length, or failed with
/// the connector's refusal.
pub async fn connect(state_root: &Path) -> Link {
    connect_via(state_root, |endpoint, body, wait| async move {
        listener::exchange(&endpoint, &body, wait).await
    })
    .await
}

/// [`connect`] with the exchange given, so a row can drive the wait without a real host. The
/// exchange gets the endpoint, the probe and the whole [`listener::EXCHANGE_MS`] a client
/// waits. Inputs: the state root and the exchange. Output: the link.
pub async fn connect_via<E, F>(state_root: &Path, exchange: E) -> Link
where
    E: FnOnce(PathBuf, Vec<u8>, Duration) -> F,
    F: Future<Output = std::io::Result<Vec<u8>>>,
{
    let endpoint = listener::host_endpoint(state_root);
    let wait = Duration::from_millis(listener::EXCHANGE_MS);
    link_of(exchange(endpoint, PROBE.to_vec(), wait).await)
}

/// Judges one exchange. Input: its result. Output: connected only when the host sent a reply
/// frame; failed with the exchange's refusal for anything else, an empty stream included.
pub fn link_of(answer: std::io::Result<Vec<u8>>) -> Link {
    match answer {
        Ok(reply) => Link::Connected {
            reply_bytes: reply.len(),
        },
        Err(error) => Link::Failed(error.to_string()),
    }
}

/// Runs the client: the help form, or one connect to this user's host.
///
/// Input: the arguments after the program name, where `tui`, the 2.4.4 word, names no socket.
/// Output: success with the status line on
/// stdout when the host answered; 1 with the failure on stderr when it did not; 2 with the
/// usage on stderr for any other argument; success with the usage on stdout for `--help`.
pub fn run(args: impl Iterator<Item = OsString>) -> ExitCode {
    let args: Vec<OsString> = args.collect();
    let named = match args.as_slice() {
        [] => None,
        [one] if one == "tui" => None,
        [one] if one == "--help" || one == "-h" => {
            print!("{HELP}");
            return ExitCode::SUCCESS;
        }
        [one] if !one.to_string_lossy().starts_with('-') => std::path::absolute(one).ok(),
        _ => {
            eprint!("{USAGE}");
            return ExitCode::from(USAGE_CODE);
        }
    };
    let (host, started) = match named {
        Some(endpoint) => (None, sidecar::Link::Serving(endpoint)),
        None => match host_root::host_data_root() {
            Some(root) => own_host(&listener::host_endpoint(&root)),
            None => (None, sidecar::Link::Failed("no_state_root".to_owned())),
        },
    };
    if std::io::stdin().is_terminal() && std::io::stdout().is_terminal() {
        return screens(host, started);
    }
    let endpoint = match started {
        sidecar::Link::Serving(endpoint) => endpoint,
        sidecar::Link::Failed(reason) => {
            eprintln!("{}", Link::Failed(reason).status_line());
            return ExitCode::FAILURE;
        }
    };
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("{}", Link::Failed(format!("runtime {error}")).status_line());
            return ExitCode::FAILURE;
        }
    };
    let wait = Duration::from_millis(listener::EXCHANGE_MS);
    let link =
        runtime.block_on(async { link_of(listener::exchange(&endpoint, PROBE, wait).await) });
    match link {
        Link::Connected { .. } => {
            println!("{}", link.status_line());
            ExitCode::SUCCESS
        }
        Link::Failed(_) => {
            eprintln!("{}", link.status_line());
            ExitCode::FAILURE
        }
    }
}

/// The link to this user's host, started from beside this program when none answers, and
/// held to this build by the rule the desktop follows. Input: the user's host endpoint.
/// Output: the started sidecar, if any, and the link.
fn own_host(endpoint: &Path) -> (Option<Sidecar>, sidecar::Link) {
    let start = || sidecar::reach(endpoint, std::env::current_exe());
    host_version::settle(start(), TERMINAL_SLOT, stop_work, start)
}

/// Asks the owner whether an older service's running work may be stopped. No terminal to ask
/// on is a no. Input: the count of running work. Output: the answer.
fn stop_work(running: u64) -> bool {
    if !(std::io::stdin().is_terminal() && std::io::stderr().is_terminal()) {
        return false;
    }
    eprint!(
        "An older CrazyAgent service is running {running} piece(s) of work. \
         Stop them and start this version? [y/N] "
    );
    let mut answer = String::new();
    std::io::stdin().read_line(&mut answer).is_ok() && matches!(answer.trim(), "y" | "Y" | "yes")
}

/// Runs the screens over a started link. Input: the sidecar, held until the screens close, and
/// the link. Output: the exit code.
fn screens(host: Option<Sidecar>, started: sidecar::Link) -> ExitCode {
    let kept_in = host_root::host_data_root().map(|root| prefs::path(&root));
    let endpoint = match started {
        sidecar::Link::Serving(endpoint) => Ok(endpoint),
        sidecar::Link::Failed(reason) => Err(reason),
    };
    let host = Mutex::new(host);
    let exited = move || {
        host.lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_mut()
            .is_some_and(Sidecar::exited)
    };
    let session = Session::new(endpoint, Box::new(exited), Timing::default());
    match crate::app::run::run(session.for_terminal(), kept_in) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("tui_terminal_failed {error}");
            ExitCode::FAILURE
        }
    }
}
