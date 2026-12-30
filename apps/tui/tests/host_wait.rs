use std::io;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use crazyagent_tui::cli::{self, Link};
use tokio::sync::Notify;

/// A host that answers after the client's old 5 s limit and before the exchange limit is still
/// answered, and one that never answers fails at 15 s. The exchange is a held future the row
/// releases, on the paused clock the row moves, so no real time passes and no host runs.
#[tokio::test(start_paused = true)]
async fn the_client_waits_for_a_host_that_answers_after_five_seconds() {
    let released = Arc::new(Notify::new());
    let held = Arc::clone(&released);
    let linking = tokio::spawn(async move {
        cli::connect_via(Path::new("root"), move |_, _, wait| async move {
            tokio::time::timeout(wait, held.notified())
                .await
                .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "exchange_timed_out"))?;
            Ok(b"ok".to_vec())
        })
        .await
    });
    tokio::task::yield_now().await;
    tokio::time::advance(Duration::from_secs(6)).await;
    assert!(!linking.is_finished(), "the client gave up inside 15 s");
    released.notify_one();
    assert_eq!(linking.await.unwrap(), Link::Connected { reply_bytes: 2 });
}

/// A host silent past the exchange limit is reported as a timeout, not waited on.
#[tokio::test(start_paused = true)]
async fn the_client_fails_when_the_host_is_silent_past_the_exchange_limit() {
    let linking = tokio::spawn(async move {
        cli::connect_via(Path::new("root"), |_, _, wait| async move {
            tokio::time::timeout(wait, std::future::pending::<()>())
                .await
                .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "exchange_timed_out"))?;
            Ok(Vec::new())
        })
        .await
    });
    tokio::task::yield_now().await;
    tokio::time::advance(Duration::from_secs(14)).await;
    assert!(!linking.is_finished());
    tokio::time::advance(Duration::from_secs(2)).await;
    assert_eq!(
        linking.await.unwrap(),
        Link::Failed("exchange_timed_out".to_owned())
    );
}

#[test]
fn what_another_program_said_is_printed_as_one_plain_line() {
    let said = "no\u{1b}]0;owned\u{7} host\r\nleft \u{202e}now";
    let line = Link::Failed(said.to_owned()).status_line();
    assert_eq!(
        line,
        "tui_connect_failed no\\u001b]0;owned\\u0007 host\\u000d left \\u202enow"
    );
}
