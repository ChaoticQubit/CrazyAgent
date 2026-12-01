use super::tests::{Case, closing, open_terminal, output_until, request};
use super::{MAGIC, issue, revoke};
use crate::protocol::ProjectId;
use serde_json::json;
use std::time::Duration;

/// A project move stops the project's IDE server, which revokes its capability, and only
/// then renames the folder: so when the revoke returns no sandboxed IDE shell pane of the
/// project may still be alive, with no wait for the pane to notice.
#[tokio::test]
async fn no_ide_terminal_pane_of_the_project_is_alive_once_its_revoke_returns() {
    let mut case = Case::start().await;
    let alpha = ProjectId::new("alpha").unwrap();
    let path = issue(&case.runtime, &alpha).unwrap();
    let socket = case.socket(&path);
    let ide = super::tests::packet(MAGIC, 0, &super::tests::session(&socket, &path).await);
    let body = request(
        "alpha",
        json!({ "name": "ide.terminal", "args": { "cols": 80, "rows": 24, "level": "sandboxed" } }),
    );
    let (mut stream, name) = open_terminal(&socket, ide, &body).await;
    let host = case.runtime.terminal().unwrap();
    output_until(&mut stream, None).await;
    assert!(host.alive().unwrap().contains(&name));
    revoke(&case.runtime, &alpha).unwrap();
    assert!(
        !host.alive().unwrap().contains(&name),
        "the pane outlived the revoke"
    );
    let closed = tokio::time::timeout(Duration::from_secs(2), closing(&mut stream))
        .await
        .unwrap();
    assert_eq!(
        closed,
        json!({ "kind": "closed", "reason": "ide_capability_revoked" })
    );
    case.stop().await;
}
