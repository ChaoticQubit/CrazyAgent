use std::ffi::OsString;
use std::path::Path;
use std::process::ExitCode;

use bus_gateway::listener::{self, ClientLimits};

use crate::layout::{self, HostLayout};
use crate::sdk_exec;

mod unserved;

/// The file name of the host's endpoint in its state root: the socket on Unix and the pipe
/// purpose on Windows.
pub const ENDPOINT_NAME: &str = "host.sock";

/// What the host prints for its help form and for any other argument.
const USAGE: &str = "usage: crazyagent-host\n";

/// The exit code of a usage error, the plain form 2.4.4 uses for one.
const USAGE_CODE: u8 = 2;

/// Runs the host daemon's start sequence.
///
/// The help form, then the layout of this process's environment, this state root's
/// single-instance lock, the host folders, the layout and data root every later call reads,
/// the leftover runs of an earlier host, and the accept loop on the endpoint, which only an
/// accept failure ends. Input: the arguments after the program name. Output: success for the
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
    match args.as_slice() {
        [] => {}
        [one] if one == "--help" => {
            print!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        _ => {
            eprint!("{USAGE}");
            return ExitCode::from(USAGE_CODE);
        }
    }
    eprintln!("{}", stopped());
    ExitCode::FAILURE
}

/// Serves until something stops the host, every step under the instance lock.
/// Output: why it stopped, which a start always reaches.
fn stopped() -> String {
    let layout = match HostLayout::current() {
        Ok(layout) => layout,
        Err(refusal) => return refusal.to_owned(),
    };
    let _lock = match layout.lock_instance() {
        Ok(lock) => lock,
        Err(refusal) => return refusal.to_owned(),
    };
    if let Err(refusal) = layout.prepare() {
        return refusal.to_owned();
    }
    let layout = layout::record_host_layout(layout);
    kernel_processes::finding::record_engine_root(layout.state_root());
    eprintln!("host_swept runs={}", sdk_exec::sweep_leftovers(layout));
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
        let limits = ClientLimits::default();
        let listener = match listener::bind(&endpoint, &limits).await {
            Ok(listener) => listener,
            Err(error) => return format!("host_bind_failed {error}"),
        };
        serving(&endpoint);
        match listener::serve(listener, limits, unserved::unserved).await {
            Ok(()) => "host_serve_ended".to_owned(),
            Err(error) => format!("host_accept_failed {error}"),
        }
    })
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
            hex_of(&found),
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
