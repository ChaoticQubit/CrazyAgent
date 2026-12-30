use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use kernel_sandbox::net::SandboxNetwork;
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Semaphore;

use gate::{Gate, Way};
use head::Head;
use reply::{Dress, Reply};

mod gate;
mod head;
mod panels;
mod reply;
#[cfg(test)]
mod tests;

/// The folder of a build whose files every webview loads first.
pub const PRE: &str = "out/vs/workbench/contrib/webview/browser/pre";

/// The bytes of the half of its key a page asks for.
pub const KEY_BYTES: usize = 32;

/// What ends a head.
const BLANK_LINE: &[u8] = b"\r\n\r\n";
const HEAD_BYTES_MAX: u64 = 16 * 1024;
const PAGE_BYTES_MAX: u64 = 4 * 1024 * 1024;
const FILE_BYTES_MAX: u64 = 1024 * 1024;
const CONNECTIONS_MAX: usize = 128;
const HEAD_TIME: Duration = Duration::from_secs(5);
const CONNECT_TIME: Duration = Duration::from_secs(5);
const REPLY_TIME: Duration = Duration::from_secs(30);
const BAD_GATEWAY: &str = "502 Bad Gateway";

/// What one project's proxy serves.
pub struct Site {
    /// The proxy's own loopback port.
    pub port: u16,
    /// The editor server's loopback port.
    pub upstream: u16,
    /// The build's [`PRE`] folder.
    pub pre: PathBuf,
    /// The launch's token.
    pub token: String,
    /// The launch's half of the key the page seals its secrets with. It is only ever in memory,
    /// so what a page of an ended launch sealed stays sealed.
    pub sealing: [u8; KEY_BYTES],
    /// The only workspace the page may open.
    pub workspace: String,
    /// The settings the page starts from.
    pub defaults: Value,
    /// What the project's editor reaches, which its panels are held to.
    pub network: SandboxNetwork,
    /// Asked on each new connection to the server, before anything is sent: whether the
    /// launched server still holds the port.
    pub served: Box<dyn Fn() -> bool + Send + Sync>,
}

/// Serves one project's editor on its proxy port, one request a connection. The runtime it
/// runs on ends it with every connection. A webview host `<52 characters>.localhost` gets the
/// [`PRE`] files only, whose pages reach what the project reaches. The page's own host needs the launch token; its page opens the
/// workspace only and gets a tighter content policy, and websockets and other requests pass
/// to the server. Any other host is refused. Inputs: the bound listener and the site.
pub async fn serve(listener: TcpListener, site: Site) {
    assert!(site.port != 0 && site.upstream != 0 && site.port != site.upstream);
    assert!(!site.token.is_empty() && site.workspace.starts_with('/'));
    let gate = Gate::new(site.port, &site.token, &site.workspace);
    let door = Arc::new((site, gate));
    let seats = Arc::new(Semaphore::new(CONNECTIONS_MAX));
    while let Ok(seat) = Arc::clone(&seats).acquire_owned().await {
        match kernel_processes::spawn_gate::accept_tcp(&listener).await {
            Ok((client, _)) => {
                let door = Arc::clone(&door);
                tokio::spawn(async move {
                    let _ = answer(client, &door).await;
                    drop(seat);
                });
            }
            Err(_) => tokio::time::sleep(Duration::from_millis(50)).await,
        }
    }
}

/// Answers the one request of a connection. Inputs: the connection, and the site with its
/// gate.
async fn answer(client: TcpStream, door: &Arc<(Site, Gate)>) -> io::Result<()> {
    let (site, gate) = &**door;
    let mut client = BufReader::new(client);
    let asked = tokio::time::timeout(HEAD_TIME, read_head(&mut client)).await??;
    let Ok(head) = asked.parse::<Head>() else {
        return say(client, Reply::empty(gate::BAD_REQUEST).wire(false)).await;
    };
    let way = match gate.way(&head) {
        Ok(way) => way,
        Err(status) => return say(client, Reply::empty(status).wire(false)).await,
    };
    let bytes = match way {
        Way::SignIn => gate.sign_in().wire(false),
        Way::Key => Reply::of("200 OK", site.sealing.to_vec())
            .with("content-type", "application/octet-stream")
            .with("cache-control", "no-store")
            .wire(false),
        Way::Webview(file, kind) => webview_file(site, file, kind)
            .unwrap_or_else(|_| Reply::empty(gate::NOT_FOUND))
            .wire(head.method == "HEAD"),
        Way::Page => {
            let page = tokio::time::timeout(REPLY_TIME, page(&head, door)).await;
            let page = page.unwrap_or_else(|late| Err(late.into()));
            page.unwrap_or_else(|_| Reply::empty(BAD_GATEWAY).wire(false))
        }
        Way::Socket | Way::Pass(_) => match server(door).await {
            Ok(server) => return carry(client, server, gate, &head, way).await,
            Err(_) => Reply::empty(BAD_GATEWAY).wire(false),
        },
    };
    say(client, bytes).await
}

/// Reads a request's head and leaves what follows it in the reader. Output: the head without
/// its blank line.
async fn read_head(client: &mut BufReader<TcpStream>) -> io::Result<String> {
    String::from_utf8(head_bytes(client).await?).map_err(io::Error::other)
}

/// [`read_head`] for a head in any encoding, such as a server's.
async fn head_bytes(from: &mut BufReader<TcpStream>) -> io::Result<Vec<u8>> {
    let mut head = Vec::new();
    let mut limited = from.take(HEAD_BYTES_MAX);
    while !head.ends_with(BLANK_LINE) {
        if limited.read_until(b'\n', &mut head).await? == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
    }
    head.truncate(head.len() - BLANK_LINE.len());
    Ok(head)
}

/// Opens one request's connection to the editor server, and hands it out only while the
/// launched server still holds its port, so another process that took it gets no token.
async fn server(door: &Arc<(Site, Gate)>) -> io::Result<TcpStream> {
    let address = (std::net::Ipv4Addr::LOCALHOST, door.0.upstream);
    let connecting = kernel_processes::spawn_gate::connect_tcp(address);
    let server = tokio::time::timeout(CONNECT_TIME, connecting).await??;
    let asked = Arc::clone(door);
    match tokio::task::spawn_blocking(move || (asked.0.served)()).await? {
        true => Ok(server),
        false => Err(io::ErrorKind::ConnectionRefused.into()),
    }
}

/// Carries a request to the server and what comes back to the client: a websocket both ways
/// until one side ends, anything else its stated body and then the reply.
async fn carry(
    mut client: BufReader<TcpStream>,
    mut server: TcpStream,
    gate: &Gate,
    head: &Head,
    way: Way,
) -> io::Result<()> {
    server.write_all(&gate.onward(head, way).wire()).await?;
    if let Way::Pass(body) = way {
        let sent = tokio::io::copy_buf(&mut (&mut client).take(body), &mut server).await?;
        if sent < body {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        let mut server = BufReader::new(server);
        let replied = reply::guarded(&head_bytes(&mut server).await?, false);
        client.write_all(&replied).await?;
        tokio::io::copy_buf(&mut server, &mut client).await?;
        return client.shutdown().await;
    }
    tokio::io::copy_bidirectional(&mut client, &mut server)
        .await
        .map(drop)
}

/// Asks the server for the whole page and dresses it.
async fn page(head: &Head, door: &Arc<(Site, Gate)>) -> io::Result<Vec<u8>> {
    let (site, gate) = &**door;
    let mut server = server(door).await?;
    server
        .write_all(&gate.onward(head, Way::Page).wire())
        .await?;
    let mut raw = Vec::new();
    let mut limited = server.take(PAGE_BYTES_MAX);
    limited.read_to_end(&mut raw).await?;
    if limited.limit() == 0 {
        return Err(io::ErrorKind::FileTooLarge.into());
    }
    let dress = Dress {
        port: site.port,
        host: head.all("host").first().copied().unwrap_or_default(),
        token: &site.token,
        defaults: &site.defaults,
    };
    dress.on(raw).map_err(|_| io::ErrorKind::InvalidData.into())
}

/// One of the webview files as a reply, held to the project's network. Inputs: the site, the
/// file as asked for and its type.
fn webview_file(site: &Site, file: &str, kind: &str) -> io::Result<Reply> {
    let body = super::plain(&site.pre.join(file.trim_start_matches('/')), FILE_BYTES_MAX)?;
    let reply = Reply::of("200 OK", body)
        .with("content-type", kind)
        .with("cache-control", "no-cache")
        .with("x-content-type-options", "nosniff");
    Ok(panels::held(reply, &site.network))
}

/// Sends a whole reply and ends the connection.
async fn say(mut client: BufReader<TcpStream>, bytes: Vec<u8>) -> io::Result<()> {
    let saying = async {
        client.write_all(&bytes).await?;
        client.shutdown().await
    };
    tokio::time::timeout(REPLY_TIME, saying).await?
}

/// Where the first blank line of a message starts.
fn blank_line(message: &[u8]) -> Option<usize> {
    let mut spans = message.windows(BLANK_LINE.len());
    spans.position(|span| span == BLANK_LINE)
}
