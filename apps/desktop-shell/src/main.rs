mod link;

use std::io::Read;
use std::process::ExitCode;

/// Starts the host daemon as a sidecar beside this executable, reports where it serves, and
/// stops it when standard input closes. Output: success after a clean stop, failure with the
/// reason on stderr when the host does not start.
fn main() -> ExitCode {
    let program = match std::env::current_exe().and_then(|exe| link::host_program_for(&exe)) {
        Ok(program) => program,
        Err(error) => {
            eprintln!("shell_exe_unknown {error}");
            return ExitCode::FAILURE;
        }
    };
    let sidecar = match link::Sidecar::start(&program) {
        Ok(sidecar) => sidecar,
        Err(error) => {
            eprintln!("shell_host_failed {error}");
            return ExitCode::FAILURE;
        }
    };
    println!("host_up {}", sidecar.endpoint().display());
    let answered = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map(|runtime| runtime.block_on(link::connected(sidecar.endpoint())));
    match answered {
        Ok(true) => println!("host_answered"),
        Ok(false) => {
            eprintln!("shell_host_unreachable");
            return ExitCode::FAILURE;
        }
        Err(error) => {
            eprintln!("shell_host_unreachable {error}");
            return ExitCode::FAILURE;
        }
    }
    let _ = std::io::stdin().read_to_end(&mut Vec::new());
    drop(sidecar);
    ExitCode::SUCCESS
}
