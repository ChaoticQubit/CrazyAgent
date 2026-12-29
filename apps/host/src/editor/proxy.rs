use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;
use subtle::ConstantTimeEq;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

#[cfg(test)]
mod tests;

/// The folder of a build whose files every webview loads first.
pub const PRE: &str = "out/vs/workbench/contrib/webview/browser/pre";

/// The files a webview host is served, with their types; it is served nothing else.
const PRE_FILES: [(&str, &str); 3] = [
    ("index.html", "text/html; charset=utf-8"),
    ("fake.html", "text/html; charset=utf-8"),
    ("service-worker.js", "text/javascript; charset=utf-8"),
];

/// The cookie the editor server sets from `/?tkn=`.
const COOKIE: &str = "vscode-tkn=";
/// The page's configuration attribute the proxy adds to.
const MARKER: &str = "id=\"vscode-workbench-web-configuration\" data-settings=\"";
const WEBVIEW_LABEL_BYTES: usize = 52;
const HEAD_BYTES_MAX: usize = 16 * 1024;
const HEADERS_MAX: usize = 128;
const CANDIDATES_MAX: usize = 16;
const PAGE_BYTES_MAX: u64 = 4 * 1024 * 1024;
const FILE_BYTES_MAX: u64 = 1024 * 1024;
const BODY_BYTES_MAX: u64 = 64 * 1024 * 1024;
const CONNECTIONS_MAX: usize = 128;
const HEAD_TIME: Duration = Duration::from_secs(5);
const CONNECT_TIME: Duration = Duration::from_secs(5);
const REPLY_TIME: Duration = Duration::from_secs(30);
const HOP_HEADERS: [&str; 7] = [
    "connection",
    "keep-alive",
    "proxy-connection",
    "te",
    "trailer",
    "upgrade",
    "transfer-encoding",
];
/// Dropped from the page request, so the server sends the whole page as plain text.
const PAGE_DROPPED: [&str; 5] = [
    "accept-encoding",
    "if-none-match",
    "if-modified-since",
    "if-range",
    "range",
];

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
    /// The only workspace the page may open.
    pub workspace: String,
    /// The settings the page starts from.
    pub defaults: Value,
    /// Asked on each new connection to the server, before anything is sent: whether the
    /// launched server still holds the port.
    pub served: Box<dyn Fn() -> bool + Send + Sync>,
}

/// Serves one project's editor on its proxy port until the future is dropped, which ends
/// every connection. A webview host `<52 characters>.localhost` gets the [`PRE`] files only.
/// The page's own host needs the launch token; its page opens the workspace only and gets a
/// tighter content policy, and WebSocket upgrades and other requests pass to the server. Any
/// other host is refused. Inputs: the bound listener and the site.
pub async fn serve(listener: TcpListener, site: Site) {
    assert!(site.port != 0 && site.upstream != 0 && site.port != site.upstream);
    assert!(!site.token.is_empty() && site.workspace.starts_with('/'));
    let site = Arc::new(site);
    let mut connections = tokio::task::JoinSet::new();
    loop {
        while connections.try_join_next().is_some() {}
        let Ok((stream, _)) = kernel_processes::spawn_gate::accept_tcp(&listener).await else {
            tokio::time::sleep(Duration::from_millis(50)).await;
            continue;
        };
        if connections.len() < CONNECTIONS_MAX {
            connections.spawn(connection(stream, Arc::clone(&site)));
        }
    }
}

/// One parsed request head.
struct Request<'a> {
    method: &'a str,
    target: &'a str,
    version: &'a str,
    headers: Vec<(&'a str, &'a str)>,
}

impl<'a> Request<'a> {
    /// Parses a head that ends with its blank line. Header names are plain tokens and values
    /// hold no control byte, so the server reads the head that was checked here.
    fn parse(head: &'a [u8]) -> Option<Self> {
        let text = std::str::from_utf8(head).ok()?.strip_suffix("\r\n\r\n")?;
        let mut lines = text.split("\r\n");
        let start = lines.next()?;
        if start.bytes().any(|byte| byte.is_ascii_control()) {
            return None;
        }
        let mut parts = start.split(' ');
        let (method, target, version) = (parts.next()?, parts.next()?, parts.next()?);
        if parts.next().is_some()
            || method.is_empty()
            || !method.bytes().all(|byte| byte.is_ascii_uppercase())
            || !target.starts_with('/')
            || !matches!(version, "HTTP/1.0" | "HTTP/1.1")
        {
            return None;
        }
        let token = |byte: u8| byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&byte);
        let mut headers = Vec::new();
        for line in lines {
            let (name, value) = line.split_once(':')?;
            if name.is_empty()
                || !name.bytes().all(token)
                || value
                    .bytes()
                    .any(|byte| byte.is_ascii_control() && byte != b'\t')
                || headers.len() == HEADERS_MAX
            {
                return None;
            }
            headers.push((name, value.trim_matches([' ', '\t'])));
        }
        Some(Self {
            method,
            target,
            version,
            headers,
        })
    }

    fn values<'b>(&'b self, name: &'b str) -> impl Iterator<Item = &'a str> + 'b {
        self.headers
            .iter()
            .filter(move |(known, _)| known.eq_ignore_ascii_case(name))
            .map(|(_, value)| *value)
    }

    fn path(&self) -> &'a str {
        self.target.split(['?', '#']).next().unwrap_or_default()
    }

    fn query(&self) -> impl Iterator<Item = &'a str> {
        let target = self.target.split('#').next().unwrap_or_default();
        let query = target.split_once('?').map_or("", |(_, query)| query);
        query.split('&').filter(|pair| !pair.is_empty())
    }

    /// Whether the request carries the token, in its `tkn` parameter or its cookie,
    /// compared in constant time.
    fn carries(&self, token: &str) -> bool {
        let queried = self.query().filter_map(|pair| pair.strip_prefix("tkn="));
        let cookies = self
            .values("cookie")
            .flat_map(|value| value.split(';'))
            .filter_map(|pair| pair.trim().strip_prefix(COOKIE));
        let mut found = false;
        for candidate in queried.chain(cookies).take(CANDIDATES_MAX) {
            found |= bool::from(candidate.as_bytes().ct_eq(token.as_bytes()));
        }
        found
    }

    /// Whether the page request opens exactly the workspace: one `workspace` naming it and
    /// nothing else but the token.
    fn pinned(&self, workspace: &str) -> bool {
        let mut named = 0;
        for (key, value) in
            url::form_urlencoded::parse(self.query().collect::<Vec<_>>().join("&").as_bytes())
        {
            match key.as_ref() {
                "tkn" => {}
                "workspace" if value == workspace => named += 1,
                _ => return false,
            }
        }
        named == 1
    }
}

/// What the proxy does with one request.
#[derive(Debug, PartialEq, Eq)]
enum Action {
    Refuse(&'static str),
    Pre(&'static str, &'static str),
    Page,
    Pin,
    Upgrade,
    Forward(u64),
}

fn decide(request: &Request<'_>, port: u16, token: &str, workspace: &str) -> Action {
    let hosts: Vec<&str> = request.values("host").collect();
    let [host] = hosts[..] else {
        return Action::Refuse("400 Bad Request");
    };
    let webview = host
        .strip_suffix(&format!(".localhost:{port}"))
        .is_some_and(|label| {
            label.len() == WEBVIEW_LABEL_BYTES
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'v').contains(&byte))
        });
    if webview {
        if !matches!(request.method, "GET" | "HEAD") {
            return Action::Refuse("405 Method Not Allowed");
        }
        let name = request.path().strip_prefix('/');
        return PRE_FILES
            .iter()
            .find(|(file, _)| Some(*file) == name)
            .map_or(Action::Refuse("404 Not Found"), |(file, kind)| {
                Action::Pre(file, kind)
            });
    }
    let local = [format!("127.0.0.1:{port}"), format!("localhost:{port}")];
    if !local.iter().any(|name| name == host) || !request.carries(token) {
        return Action::Refuse("403 Forbidden");
    }
    if request.values("transfer-encoding").next().is_some() {
        return Action::Refuse("411 Length Required");
    }
    let lengths: Vec<&str> = request.values("content-length").collect();
    let body = match lengths[..] {
        [] => 0,
        [length] if !length.is_empty() && length.bytes().all(|byte| byte.is_ascii_digit()) => {
            match length.parse::<u64>() {
                Ok(body) if body <= BODY_BYTES_MAX => body,
                _ => return Action::Refuse("413 Content Too Large"),
            }
        }
        _ => return Action::Refuse("400 Bad Request"),
    };
    let upgrade = request
        .values("upgrade")
        .any(|value| value.eq_ignore_ascii_case("websocket"));
    if upgrade {
        let own = request.values("origin").all(|origin| {
            origin
                .strip_prefix("http://")
                .is_some_and(|at| local.iter().any(|name| name == at))
        });
        return match (request.method == "GET" && body == 0, own) {
            (true, true) => Action::Upgrade,
            (true, false) => Action::Refuse("403 Forbidden"),
            (false, _) => Action::Refuse("400 Bad Request"),
        };
    }
    let path = request.path();
    if path == "/" && request.method == "GET" {
        return match (body, request.pinned(workspace)) {
            (0, true) => Action::Page,
            (0, false) => Action::Pin,
            _ => Action::Refuse("400 Bad Request"),
        };
    }
    if path != "/" && path.ends_with('/') {
        return Action::Refuse("404 Not Found");
    }
    Action::Forward(body)
}

async fn connection(mut client: TcpStream, site: Arc<Site>) {
    let Ok(Ok((head, rest))) = tokio::time::timeout(HEAD_TIME, read_head(&mut client)).await else {
        return;
    };
    let Some(request) = Request::parse(&head) else {
        return send(client, &refusal("400 Bad Request")).await;
    };
    match decide(&request, site.port, &site.token, &site.workspace) {
        Action::Refuse(status) => send(client, &refusal(status)).await,
        Action::Pre(name, kind) => {
            let reply = pre_file(&site.pre, name, kind, request.method == "HEAD");
            send(client, &reply).await;
        }
        Action::Pin => send(client, &pin_reply(&request, &site.workspace)).await,
        Action::Page => {
            let reply = match tokio::time::timeout(REPLY_TIME, page(&request, &site)).await {
                Ok(Ok(reply)) => reply,
                _ => refusal("502 Bad Gateway"),
            };
            send(client, &reply).await;
        }
        Action::Upgrade => {
            let Ok(mut server) = upstream(&site).await else {
                return send(client, &refusal("502 Bad Gateway")).await;
            };
            if server.write_all(&head).await.is_ok() && server.write_all(&rest).await.is_ok() {
                let _ = tokio::io::copy_bidirectional(&mut client, &mut server).await;
            }
        }
        Action::Forward(body) => {
            let Ok(server) = upstream(&site).await else {
                return send(client, &refusal("502 Bad Gateway")).await;
            };
            let _ = forward(client, server, &request, &rest, body).await;
        }
    }
}

async fn read_head(stream: &mut TcpStream) -> io::Result<(Vec<u8>, Vec<u8>)> {
    let mut buffer = Vec::with_capacity(2048);
    let mut chunk = [0_u8; 2048];
    loop {
        let read = stream.read(&mut chunk).await?;
        buffer.extend_from_slice(&chunk[..read]);
        if let Some(at) = find(&buffer, b"\r\n\r\n") {
            if at + 4 <= HEAD_BYTES_MAX {
                let rest = buffer.split_off(at + 4);
                return Ok((buffer, rest));
            }
        }
        if read == 0 || buffer.len() > HEAD_BYTES_MAX {
            return Err(io::Error::other("editor_proxy_head"));
        }
    }
}

/// Opens one request's connection to the editor server and sends nothing unless the launched
/// server still holds its port, so another process that took it gets no token.
async fn upstream(site: &Arc<Site>) -> io::Result<TcpStream> {
    let server = tokio::time::timeout(
        CONNECT_TIME,
        kernel_processes::spawn_gate::connect_tcp(("127.0.0.1", site.upstream)),
    )
    .await
    .map_err(|_| io::Error::other("editor_proxy_upstream_timeout"))??;
    let asked = Arc::clone(site);
    match tokio::task::spawn_blocking(move || (asked.served)()).await {
        Ok(true) => Ok(server),
        _ => Err(io::Error::other("editor_proxy_upstream_refused")),
    }
}

/// A request head for the server: hop headers and `dropped` left out, one request per
/// connection.
fn forwarded(request: &Request<'_>, version: &str, dropped: &[&str]) -> Vec<u8> {
    let mut head = format!("{} {} {version}\r\n", request.method, request.target);
    for (name, value) in &request.headers {
        let lower = name.to_ascii_lowercase();
        if !HOP_HEADERS.contains(&lower.as_str()) && !dropped.contains(&lower.as_str()) {
            head.push_str(&format!("{name}: {value}\r\n"));
        }
    }
    head.push_str("Connection: close\r\n\r\n");
    head.into_bytes()
}

async fn forward(
    mut client: TcpStream,
    mut server: TcpStream,
    request: &Request<'_>,
    rest: &[u8],
    body: u64,
) -> io::Result<()> {
    let early = rest.len().min(usize::try_from(body).unwrap_or(usize::MAX));
    server
        .write_all(&forwarded(request, request.version, &[]))
        .await?;
    server.write_all(&rest[..early]).await?;
    let left = body - early as u64;
    if tokio::io::copy(&mut (&mut client).take(left), &mut server).await? != left {
        return Err(io::Error::other("editor_proxy_body_cut"));
    }
    tokio::io::copy(&mut server, &mut client).await?;
    client.shutdown().await
}

async fn page(request: &Request<'_>, site: &Arc<Site>) -> io::Result<Vec<u8>> {
    let mut server = upstream(site).await?;
    server
        .write_all(&forwarded(request, "HTTP/1.0", &PAGE_DROPPED))
        .await?;
    let mut raw = Vec::new();
    server
        .take(PAGE_BYTES_MAX + 1)
        .read_to_end(&mut raw)
        .await?;
    if raw.len() as u64 > PAGE_BYTES_MAX {
        return Err(io::Error::other("editor_proxy_page_too_long"));
    }
    let host = request.values("host").next().unwrap_or_default();
    Ok(page_reply(&raw, site, host))
}

/// The reply for the page from the server's whole response: an HTML page gets the webview
/// address and the starting settings, a tighter policy and its new length; a page that
/// cannot be rewritten is a 502, and any other response passes unchanged.
fn page_reply(raw: &[u8], site: &Site, host: &str) -> Vec<u8> {
    let bad = || refusal("502 Bad Gateway");
    let Some(split) = find(raw, b"\r\n\r\n") else {
        return bad();
    };
    let (head, body) = raw.split_at(split + 4);
    let Ok(head) = std::str::from_utf8(&head[..split]) else {
        return bad();
    };
    let mut lines = head.split("\r\n");
    let status = lines.next().unwrap_or_default();
    let headers: Vec<(String, &str)> = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.to_ascii_lowercase(), value.trim()))
        .collect();
    let has = |wanted: &str| headers.iter().any(|(name, _)| name == wanted);
    let html = headers.iter().any(|(name, value)| {
        name == "content-type" && value.to_ascii_lowercase().starts_with("text/html")
    });
    if status.split(' ').nth(1) != Some("200") || !html {
        return raw.to_vec();
    }
    if has("transfer-encoding") || has("content-encoding") {
        return bad();
    }
    let Some(page) = std::str::from_utf8(body)
        .ok()
        .and_then(|page| inject(page, site.port, &site.defaults))
    else {
        return bad();
    };
    let mut reply = format!("{status}\r\n");
    let mut policy = "";
    for (name, value) in &headers {
        if name == "content-security-policy" {
            policy = value;
        } else if name != "content-length" && !HOP_HEADERS.contains(&name.as_str()) {
            reply.push_str(&format!("{name}: {value}\r\n"));
        }
    }
    reply.push_str(&format!(
        "content-security-policy: {}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
        tighten(policy, site.port, host),
        page.len()
    ));
    let mut bytes = reply.into_bytes();
    bytes.extend_from_slice(page.as_bytes());
    bytes
}

/// Adds the webview address and the starting settings to the page's configuration, after the
/// server's own members so they win. Output: none for a page without exactly one.
fn inject(page: &str, port: u16, defaults: &Value) -> Option<String> {
    let mut found = page.match_indices(MARKER);
    let (at, _) = found.next()?;
    if found.next().is_some() {
        return None;
    }
    let start = at + MARKER.len();
    let end = start + page[start..].find('"')?;
    let inner = page[start..end].strip_prefix('{')?.strip_suffix('}')?;
    let added = serde_json::json!({
        "webviewEndpoint": format!("http://{{{{uuid}}}}.localhost:{port}/"),
        "configurationDefaults": defaults,
    })
    .to_string();
    let added = added[1..added.len() - 1]
        .replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('\'', "&#39;");
    let comma = if inner.is_empty() { "" } else { "," };
    Some(format!(
        "{}{{{inner}{comma}{added}}}{}",
        &page[..start],
        &page[end..]
    ))
}

/// The page's content policy with frames from the webview hosts only, images from the page
/// and inline data, and connections to the page only; other directives are kept.
fn tighten(policy: &str, port: u16, host: &str) -> String {
    let set = [
        format!("frame-src 'self' http://*.localhost:{port} data:"),
        "img-src 'self' data: blob:".to_owned(),
        format!("connect-src 'self' ws://{host}"),
    ];
    let name = |directive: &str| {
        directive
            .split_ascii_whitespace()
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase()
    };
    let mut kept: Vec<String> = set.to_vec();
    for directive in policy.split(';').map(str::trim) {
        if !directive.is_empty() && !kept.iter().any(|known| name(known) == name(directive)) {
            kept.push(directive.to_owned());
        }
    }
    format!("{};", kept.join("; "))
}

/// Sends a page request anywhere but the workspace to it, keeping the token parameter so the
/// server still sets its cookie.
fn pin_reply(request: &Request<'_>, workspace: &str) -> Vec<u8> {
    let token = request.query().find(|pair| pair.starts_with("tkn="));
    let mut query = url::form_urlencoded::Serializer::new(String::new());
    query.append_pair("workspace", workspace);
    let query = query.finish();
    let location = match token {
        Some(token) => format!("/?{token}&{query}"),
        None => format!("/?{query}"),
    };
    assert!(!location.contains(['\r', '\n']));
    format!(
        "HTTP/1.1 302 Found\r\nLocation: {location}\r\nContent-Length: 0\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n"
    )
    .into_bytes()
}

/// One of the webview files, never through a link, or a 404.
fn pre_file(pre: &Path, name: &str, kind: &str, head_only: bool) -> Vec<u8> {
    let path = pre.join(name);
    let plain = std::fs::symlink_metadata(&path)
        .is_ok_and(|found| found.is_file() && found.len() <= FILE_BYTES_MAX);
    let Some(body) = plain.then(|| std::fs::read(&path).ok()).flatten() else {
        return refusal("404 Not Found");
    };
    let mut reply = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nCache-Control: no-cache\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n",
        body.len()
    )
    .into_bytes();
    if !head_only {
        reply.extend_from_slice(&body);
    }
    reply
}

fn refusal(status: &str) -> Vec<u8> {
    format!(
        "HTTP/1.1 {status}\r\nContent-Length: 0\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n"
    )
    .into_bytes()
}

async fn send(mut client: TcpStream, bytes: &[u8]) {
    let _ = tokio::time::timeout(REPLY_TIME, async {
        client.write_all(bytes).await?;
        client.shutdown().await
    })
    .await;
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}
