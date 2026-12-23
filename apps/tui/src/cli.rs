use std::ffi::OsString;
use std::future::Future;
use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use bus_gateway::listener;
use host_client::session::{Session, Timing};
use kernel_processes::host_root;

/// What the client prints for its help form and for any other argument.
const USAGE: &str = "usage: crazyagent-tui [SOCKET]\n";

const HELP: &str = "usage: crazyagent-tui [SOCKET]\n\
\n\
Opens the app's screens in this terminal. SOCKET is the background service's socket;\n\
without it the one of this user is used. Outside a terminal it reports whether the\n\
service answers and leaves. Press ? inside for the keys, Ctrl-Q to quit.\n";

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
    /// reply length, or `tui_connect_failed` with the reason.
    pub fn status_line(&self) -> String {
        match self {
            Link::Connected { reply_bytes } => format!("tui_connected reply_bytes={reply_bytes}"),
            Link::Failed(reason) => format!("tui_connect_failed {reason}"),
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
    let default = || host_root::host_data_root().map(|root| listener::host_endpoint(&root));
    let Some(endpoint) = named.or_else(default) else {
        eprintln!("{}", Link::Failed("no_state_root".to_owned()).status_line());
        return ExitCode::FAILURE;
    };
    if std::io::stdin().is_terminal() && std::io::stdout().is_terminal() {
        return screens(endpoint);
    }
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

/// Runs the screens over one host endpoint. Input: the endpoint. Output: the exit code.
fn screens(endpoint: PathBuf) -> ExitCode {
    let session = Session::new(Ok(endpoint), Box::new(|| false), Timing::default());
    match crate::app::run::run(session.for_terminal()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("tui_terminal_failed {error}");
            ExitCode::FAILURE
        }
    }
}
