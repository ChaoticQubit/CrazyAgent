//! SIGTERM: the stop it asks for, and the bound on how long that stop may take.

use std::sync::Arc;
use std::time::Duration;

use tokio::signal::unix::{SignalKind, signal};
use tokio::sync::oneshot;

use crate::git_remote;
use crate::sdk_install::Installs;
use crate::serving::Serving;

/// How long a stop waits for running work to end on its own before the host ends it.
const END_WORK_AFTER: Duration = Duration::from_secs(10);

/// How long a stop then waits for the host to finish before it leaves regardless.
const LEAVE_AFTER: Duration = Duration::from_secs(10);

/// Watches for SIGTERM on a thread of its own, which no blocked work of the host delays. The
/// first one stops the serving flag, so writes are refused, closes installs and clones to new
/// ones and reports. Work still running after [`END_WORK_AFTER`] is ended with everything the
/// host started, and a host still there after [`LEAVE_AFTER`] more exits with failure. A
/// second SIGTERM ends what was started and exits at once. What a cut leaves is what a crash
/// leaves, which the next host finishes or removes.
///
/// Inputs: the serving flag and the count of installs and clones. Output: the report, or the
/// error watching for the signal.
pub(super) fn terminated(
    serving: Arc<Serving>,
    installs: Arc<Installs>,
) -> std::io::Result<oneshot::Receiver<()>> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_io()
        .enable_time()
        .build()?;
    let mut asked_to_stop = {
        let _inside = runtime.enter();
        signal(SignalKind::terminate())?
    };
    let (asked, report) = oneshot::channel();
    std::thread::Builder::new()
        .name("host-signals".to_owned())
        .spawn(move || {
            runtime.block_on(async {
                asked_to_stop.recv().await;
                serving.stop();
                let _ = installs.close(|_| Ok(()));
                eprintln!("host_stopping");
                let _ = asked.send(());
                let again = tokio::time::timeout(END_WORK_AFTER, asked_to_stop.recv()).await;
                git_remote::end_started();
                if again.is_err() {
                    let _ = tokio::time::timeout(LEAVE_AFTER, asked_to_stop.recv()).await;
                    git_remote::end_started();
                }
                eprintln!("host_terminated");
                std::process::exit(1);
            });
        })?;
    Ok(report)
}
