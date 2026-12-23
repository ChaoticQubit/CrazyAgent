use std::io::ErrorKind;
use std::path::PathBuf;
use std::time::Duration;

use bus_gateway::listener;
use kernel_processes::host_root::host_data_root_from;
use kernel_processes::update::is_newer;
use kernel_processes::version::VERSION;
use serde_json::Value;

use crate::link::Link;

#[cfg(all(test, unix))]
#[path = "host_version_tests.rs"]
mod tests;

const ASK: &[u8] = br#"{"op":"version"}"#;
const ASK_WAIT: Duration = Duration::from_secs(5);
const VERSION_BYTES_MAX: usize = 64;
const HOST_RUNNING: &str = "host_already_running";

/// Judges the host that already serves at `endpoint`. A host of this version is used. One of
/// another version is never used: its failure names which side is older. A host that answers
/// but names no version predates this one.
///
/// Inputs: the endpoint and the start failure to keep when nothing can be reached. Output:
/// the link.
async fn judge(endpoint: PathBuf, failure: String) -> Link {
    let reply = match listener::exchange(&endpoint, ASK, ASK_WAIT).await {
        Ok(reply) => reply,
        Err(error)
            if matches!(
                error.kind(),
                ErrorKind::NotFound | ErrorKind::ConnectionRefused | ErrorKind::PermissionDenied
            ) =>
        {
            return Link::Failed(failure);
        }
        Err(_) => Vec::new(),
    };
    let reply: Value = serde_json::from_slice(&reply).unwrap_or_default();
    let running = reply["version"]
        .as_str()
        .filter(|version| version.len() <= VERSION_BYTES_MAX);
    if running == Some(VERSION) {
        return Link::Serving(endpoint);
    }
    let newer = running.is_some_and(|running| is_newer(running, VERSION).unwrap_or(false));
    Link::Failed(if newer {
        "host_newer_than_app: a newer CrazyAgent host is already running. Update this app, or \
         stop that host and open the app again."
            .to_owned()
    } else {
        "host_older_than_app: an older CrazyAgent host is already running. Stop it, then open \
         the app again."
            .to_owned()
    })
}

/// The link the app starts with. A start refused because another host already runs is judged
/// by that host's version; every other link stands.
///
/// Input: the link of the started sidecar. Output: the link to use.
pub fn settle(link: Link) -> Link {
    let failure = match &link {
        Link::Failed(reason) if reason.contains(HOST_RUNNING) => reason.clone(),
        _ => return link,
    };
    let Some(root) = host_data_root_from(|name| std::env::var_os(name)) else {
        return link;
    };
    tauri::async_runtime::block_on(judge(listener::host_endpoint(&root), failure))
}
