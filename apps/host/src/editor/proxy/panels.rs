use kernel_sandbox::net::{SandboxNetwork, SandboxRemote};

use super::reply::Reply;

/// What a panel shows without the network: its own page and what is written in it, and the
/// addresses its extension's files have, which the panel's service worker answers itself.
const OWN: &str = "default-src 'self' data: blob: 'unsafe-inline' 'unsafe-eval' https://*.vscode-resource.vscode-cdn.net";

/// A webview file that holds the panel it draws to the project's network: nothing is asked of
/// another address, no name is looked up ahead and no form is sent away. On the open network the
/// file is as it came. Inputs: the file's reply and the network. Output: the reply.
pub fn held(reply: Reply, network: &SandboxNetwork) -> Reply {
    let SandboxNetwork::Only(remotes) = network else {
        return reply;
    };
    let mut sources = OWN.to_owned();
    for remote in remotes {
        if let SandboxRemote::AnyHost(port) = remote {
            sources.push_str(&format!(" https://*:{port} wss://*:{port}"));
        }
    }
    let policy = format!("{sources}; frame-src 'self'; form-action 'self'");
    reply
        .with("content-security-policy", policy)
        .with("x-dns-prefetch-control", "off")
}
