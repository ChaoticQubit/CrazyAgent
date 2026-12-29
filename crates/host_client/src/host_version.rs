//! What a client does with a host of another build than its own.

use std::io::ErrorKind;
use std::path::Path;
use std::time::{Duration, Instant};

use bus_gateway::listener;
use bus_gateway::owner_client::packet::owner_packet;
use bus_gateway::owner_client::{open_root, read_capability};
use kernel_processes::update::is_newer;
use kernel_processes::version::{VERSION, commit};
use serde_json::Value;
use zeroize::Zeroizing;

use crate::block_on;
use crate::sidecar::{Link, Sidecar};
use crate::work;

#[cfg(all(test, unix))]
#[path = "host_version_tests.rs"]
mod tests;

const STUCK: &str = "host_not_stopped: the CrazyAgent background service did not stop. \
                     Quit the app and open it again.";
const LOOK: &[u8] = br#"{"op":"version"}"#;
const WAIT: Duration = Duration::from_secs(5);
const REPLACE_WAIT: Duration = Duration::from_secs(20);
const REPLACE_STEP: Duration = Duration::from_millis(100);
const FIELD_BYTES_MAX: usize = 64;

const NEWER: &str = "host_newer_than_app: a newer CrazyAgent background service is running. \
                     Update this app, or stop that service and open the app again.";
const OLDER: &str = "host_older_than_app: an older CrazyAgent background service is running and \
                     could not be replaced. Stop it, then open the app again.";

/// The host an app of one build finds behind an endpoint.
#[derive(Debug, PartialEq, Eq)]
enum Found {
    /// No host answers there.
    Gone,
    Same,
    Newer,
    /// Another build that is not newer, with the pieces of work it runs.
    Other(u64),
    /// A host that names no version, which predates this exchange and cannot be stopped.
    Mute,
}

fn judge(reply: &[u8], version: &str, build: &str) -> Found {
    let reply: Value = serde_json::from_slice(reply).unwrap_or_default();
    let field = |name: &str| {
        reply[name]
            .as_str()
            .filter(|text| text.len() <= FIELD_BYTES_MAX)
    };
    let Some(running) = field("version") else {
        return Found::Mute;
    };
    if running == version && field("build") == Some(build) {
        Found::Same
    } else if is_newer(running, version).unwrap_or(false) {
        Found::Newer
    } else {
        reply["agents"].as_u64().map_or(Found::Mute, Found::Other)
    }
}

async fn look(endpoint: &Path) -> Found {
    match listener::exchange(endpoint, LOOK, WAIT).await {
        Ok(reply) => judge(&reply, VERSION, commit()),
        Err(error)
            if matches!(
                error.kind(),
                ErrorKind::NotFound | ErrorKind::ConnectionRefused | ErrorKind::PermissionDenied
            ) =>
        {
            Found::Gone
        }
        Err(_) => Found::Mute,
    }
}

/// The `stop` request, its owner packet read fresh from the state root beside the endpoint.
fn stop_body(endpoint: &Path, slot: u8, stop_agents: bool) -> Option<Zeroizing<String>> {
    let root = open_root(endpoint.parent()?).ok()?;
    let token = read_capability(&root, usize::from(slot)).ok()?;
    let packet = owner_packet(b"CAO1", slot, &token);
    let mut body = Zeroizing::new(String::with_capacity(256));
    body.push_str(r#"{"op":"stop","packet":""#);
    for byte in packet.iter() {
        for nibble in [byte >> 4, byte & 15] {
            body.push(char::from_digit(u32::from(nibble), 16)?);
        }
    }
    body.push_str(if stop_agents {
        r#"","agents":true}"#
    } else {
        r#"","agents":false}"#
    });
    Some(body)
}

/// Asks the host to stop. A lost answer is not an error: the caller looks again.
async fn stop(endpoint: &Path, slot: u8, stop_agents: bool) {
    if let Some(body) = stop_body(endpoint, slot, stop_agents) {
        let _ = listener::exchange(endpoint, body.as_bytes(), WAIT).await;
    }
}

/// The work the host at `endpoint` runs, in words for the owner.
pub(crate) async fn running_work(endpoint: &Path) -> String {
    let reply = listener::exchange(endpoint, LOOK, WAIT).await;
    let reply = reply
        .ok()
        .and_then(|reply| serde_json::from_slice(&reply).ok());
    work::words(&reply.unwrap_or_default())
}

/// Stops the client's host, its running work with it, and starts this client's own once the
/// old one no longer answers, again until the started host serves.
///
/// Inputs: the sidecar, the endpoint it serves, the client's owner slot and how to start
/// this client's host. Output: the sidecar and link now in use; a failed link when the old
/// host did not go.
///
/// # Panics
///
/// When called from inside a runtime.
pub fn restart(
    sidecar: Option<Sidecar>,
    endpoint: &Path,
    slot: u8,
    start: impl Fn() -> (Option<Sidecar>, Link),
) -> (Option<Sidecar>, Link) {
    block_on(stop(endpoint, slot, true));
    drop(sidecar);
    let deadline = Instant::now() + REPLACE_WAIT;
    while block_on(look(endpoint)) != Found::Gone {
        if Instant::now() >= deadline {
            return (None, Link::Failed(STUCK.to_owned()));
        }
        std::thread::sleep(REPLACE_STEP);
    }
    loop {
        let (sidecar, link) = start();
        if let Link::Serving(started) = &link
            && block_on(look(started)) == Found::Same
        {
            return (sidecar, link);
        }
        if Instant::now() >= deadline {
            let link = match link {
                Link::Serving(_) => Link::Failed(STUCK.to_owned()),
                failed => failed,
            };
            return (None, link);
        }
        std::thread::sleep(REPLACE_STEP);
    }
}

/// The link a client starts with, once the host behind it is one it may use.
///
/// A host of this build is used. A newer one is left alone and the client says to update. A host
/// of another build is replaced, at once when it runs nothing (no agent, terminal, sign-in,
/// harness install or workflow run) and otherwise only when `agree` says the owner lets that
/// work be stopped; without that word it keeps running and the app stays connected to it,
/// asking again at the next start.
///
/// Inputs: the started sidecar and its link, the client's owner slot, the owner's answer for
/// a count of running work, and how to start this client's own host. Output: the sidecar and
/// link to use.
///
/// # Panics
///
/// When called from inside a runtime.
pub fn settle(
    (sidecar, link): (Option<Sidecar>, Link),
    slot: u8,
    agree: impl Fn(u64) -> bool,
    start: impl Fn() -> (Option<Sidecar>, Link),
) -> (Option<Sidecar>, Link) {
    let Link::Serving(endpoint) = &link else {
        return (sidecar, link);
    };
    let endpoint = endpoint.clone();
    let seen = |endpoint: &Path| block_on(look(endpoint));
    let agents = match seen(&endpoint) {
        Found::Same | Found::Gone => return (sidecar, link),
        Found::Newer => return (None, Link::Failed(NEWER.to_owned())),
        Found::Mute => return (None, Link::Failed(OLDER.to_owned())),
        Found::Other(agents) => agents,
    };
    if agents > 0 && !agree(agents) {
        return (sidecar, link);
    }
    block_on(stop(&endpoint, slot, agents > 0));
    drop(sidecar);
    let deadline = Instant::now() + REPLACE_WAIT;
    loop {
        match seen(&endpoint) {
            Found::Gone => {
                let (sidecar, link) = start();
                if let Link::Serving(started) = &link
                    && seen(started) == Found::Same
                {
                    return (sidecar, link);
                }
            }
            Found::Same => return start(),
            Found::Other(now) if now > 0 && agents == 0 => {
                return (None, link);
            }
            Found::Other(_) | Found::Newer | Found::Mute => {}
        }
        if Instant::now() >= deadline {
            return (None, Link::Failed(OLDER.to_owned()));
        }
        std::thread::sleep(REPLACE_STEP);
    }
}
