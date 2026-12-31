use super::*;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use kernel_sandbox::net::SandboxRemote;

use tokio::io::{AsyncReadExt, AsyncWriteExt};

const WORKSPACE: &str = "/p q/crazyagent.code-workspace";
const OPENED: &str = "workspace=%2Fp+q%2Fcrazyagent.code-workspace";
const TOKEN: &str = "0123456789abcdef";
const OTHERS: &str = "fedcba9876543210";
const PAGE: &str = "<meta id=\"vscode-workbench-web-configuration\" data-settings=\"{&quot;a&quot;:&quot;b&amp;c&quot;}\">";

/// A proxy before a stand-in server that keeps every request it hears whole, answers an
/// upgrade by echoing and anything else with `answer`.
struct Stand {
    port: u16,
    seen: Arc<Mutex<Vec<String>>>,
    held: Arc<AtomicBool>,
    answer: Arc<Mutex<String>>,
    folder: tempfile::TempDir,
}

fn html(fields: &str, body: &str) -> String {
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Security-Policy: script-src 'self'; Connect-Src *\r\n{fields}Content-Length: {}\r\n\r\n{body}",
        body.len()
    )
}

/// Reads one request: its head and as many body bytes as the head states.
async fn heard(stream: &mut TcpStream) -> Option<String> {
    let mut text = Vec::new();
    while !text.ends_with(b"\r\n\r\n") {
        text.push(stream.read_u8().await.ok()?);
    }
    let head = String::from_utf8(text).unwrap();
    let length = head
        .lines()
        .filter_map(|line| line.split_once(": "))
        .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
        .map_or(0, |(_, value)| value.parse().unwrap());
    let mut body = vec![0; length];
    stream.read_exact(&mut body).await.ok()?;
    Some(head + &String::from_utf8(body).unwrap())
}

async fn stand_in() -> (Stand, tokio::task::JoinSet<()>) {
    stand_in_on(SandboxNetwork::Open, b'k').await
}

/// [`stand_in`] for a project whose editor reaches this network and whose page seals what it
/// keeps with a key of this byte only.
async fn stand_in_on(network: SandboxNetwork, key: u8) -> (Stand, tokio::task::JoinSet<()>) {
    let bind = || kernel_processes::spawn_gate::bind_tcp(("127.0.0.1", 0));
    let (front, back) = (bind().await.unwrap(), bind().await.unwrap());
    let folder = tempfile::tempdir().unwrap();
    std::fs::write(folder.path().join("fake.html"), "fake").unwrap();
    std::os::unix::fs::symlink("/etc/hosts", folder.path().join("index.html")).unwrap();
    let stand = Stand {
        port: front.local_addr().unwrap().port(),
        seen: Arc::default(),
        held: Arc::new(AtomicBool::new(true)),
        answer: Arc::new(Mutex::new(html("", PAGE))),
        folder,
    };
    let asked = Arc::clone(&stand.held);
    let site = Site {
        port: stand.port,
        upstream: back.local_addr().unwrap().port(),
        pre: stand.folder.path().to_path_buf(),
        token: TOKEN.into(),
        sealing: std::array::from_fn(|_| key),
        workspace: WORKSPACE.into(),
        defaults: serde_json::json!({ "k": "<v>" }),
        network,
        served: Box::new(move || asked.load(Ordering::SeqCst)),
    };
    let mut tasks = tokio::task::JoinSet::new();
    tasks.spawn(serve(front, site));
    let (seen, answer) = (Arc::clone(&stand.seen), Arc::clone(&stand.answer));
    tasks.spawn(async move {
        loop {
            let (mut stream, _) = kernel_processes::spawn_gate::accept_tcp(&back)
                .await
                .unwrap();
            let Some(request) = heard(&mut stream).await else {
                continue;
            };
            let upgrade = request.contains("pgrade: websocket\r\n");
            seen.lock().unwrap().push(request);
            if upgrade {
                let hello = b"HTTP/1.1 101 Switching Protocols\r\n\r\n";
                stream.write_all(hello).await.unwrap();
                let mut word = [0; 4];
                stream.read_exact(&mut word).await.unwrap();
                word.reverse();
                stream.write_all(&word).await.unwrap();
            } else {
                let reply = answer.lock().unwrap().clone();
                stream.write_all(reply.as_bytes()).await.unwrap();
            }
        }
    });
    (stand, tasks)
}

fn cookie(port: u16, token: &str) -> String {
    format!("vscode-tkn-{port}={token}")
}

impl Stand {
    async fn ask(&self, request: &str) -> String {
        let mut stream = kernel_processes::spawn_gate::connect_tcp(("127.0.0.1", self.port))
            .await
            .unwrap();
        let request = request.replace("PORT", &self.port.to_string());
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut reply = Vec::new();
        let _ = stream.read_to_end(&mut reply).await;
        String::from_utf8(reply).unwrap()
    }

    /// A request of a signed-in page, with more fields and a body.
    async fn page(&self, line: &str, more: &str) -> String {
        let cookie = cookie(self.port, TOKEN);
        self.ask(&format!(
            "{line} HTTP/1.1\r\nHost: 127.0.0.1:PORT\r\nCookie: other=1; {cookie}\r\n{more}"
        ))
        .await
    }

    fn seen(&self) -> Vec<String> {
        self.seen.lock().unwrap().clone()
    }
}

fn status(reply: &str) -> &str {
    reply.split(' ').nth(1).unwrap_or("closed")
}

/// The policy of a reply that shows nothing.
const CLOSED: &str = "default-src 'none'; sandbox";

/// Every content policy a reply names.
fn policies(reply: &str) -> Vec<&str> {
    let lines = reply.lines().take_while(|line| !line.is_empty());
    let named = lines.filter_map(|line| line.split_once(": "));
    let own = named.filter(|(name, _)| name.eq_ignore_ascii_case("content-security-policy"));
    own.map(|(_, value)| value).collect()
}

fn run(test: impl Future<Output = ()>) {
    tokio::runtime::Builder::new_current_thread()
        .enable_io()
        .enable_time()
        .build()
        .unwrap()
        .block_on(test);
}

#[test]
fn an_unsound_or_foreign_request_is_refused_and_never_reaches_the_server() {
    run(async {
        let (stand, _tasks) = stand_in().await;
        let own = format!(
            "Host: 127.0.0.1:PORT\r\nCookie: {}\r\n",
            cookie(stand.port, TOKEN)
        );
        let view = format!("Host: {}.localhost:PORT\r\n", "a1".repeat(26));
        let upgrade = "Upgrade: websocket\r\nConnection: Upgrade\r\n";
        let rows = [
            ("400", format!("get /x HTTP/1.1\r\n{own}\r\n")),
            ("400", format!("GET x HTTP/1.1\r\n{own}\r\n")),
            ("400", format!("GET /x y HTTP/1.1\r\n{own}\r\n")),
            ("400", format!("GET /x HTTP/2.0\r\n{own}\r\n")),
            ("400", format!("GET /x HTTP/1.1\r\n{own} folded\r\n\r\n")),
            ("400", format!("GET /x HTTP/1.1\r\n{own}a b: 1\r\n\r\n")),
            ("400", format!("GET /x HTTP/1.1\r\n{own}a: 1\n2\r\n\r\n")),
            ("400", format!("GET /x HTTP/1.1\r\n{own}a: \u{1}\r\n\r\n")),
            (
                "400",
                format!("GET /x HTTP/1.1\r\n{own}{}\r\n", "a: 1\r\n".repeat(127)),
            ),
            ("400", "GET /x HTTP/1.1\r\n\r\n".to_owned()),
            (
                "400",
                format!("GET /x HTTP/1.1\r\n{own}Host: example.invalid\r\n\r\n"),
            ),
            (
                "403",
                format!(
                    "GET /x HTTP/1.1\r\n{}\r\n",
                    own.replace("127.0.0.1", "evil.localhost")
                ),
            ),
            (
                "403",
                format!("GET /x HTTP/1.1\r\n{}\r\n", own.replace("PORT", "1")),
            ),
            (
                "403",
                "GET /x HTTP/1.1\r\nHost: 127.0.0.1:PORT\r\n\r\n".to_owned(),
            ),
            (
                "403",
                format!("GET /x?tkn={OTHERS} HTTP/1.1\r\nHost: 127.0.0.1:PORT\r\n\r\n"),
            ),
            (
                "411",
                format!("POST /x HTTP/1.1\r\n{own}Transfer-Encoding: chunked\r\n\r\n"),
            ),
            (
                "400",
                format!("POST /x HTTP/1.1\r\n{own}Content-Length: +5\r\n\r\n"),
            ),
            (
                "400",
                format!("POST /x HTTP/1.1\r\n{own}Content-Length: 1\r\nContent-Length: 1\r\n\r\n1"),
            ),
            (
                "413",
                format!("POST /x HTTP/1.1\r\n{own}Content-Length: 67108865\r\n\r\n"),
            ),
            (
                "400",
                format!("GET / HTTP/1.1\r\n{own}Content-Length: 1\r\n\r\n1"),
            ),
            (
                "404",
                format!("GET /stable-abc/?folder=%2F HTTP/1.1\r\n{own}\r\n"),
            ),
            ("400", format!("POST /x HTTP/1.1\r\n{own}{upgrade}\r\n")),
            (
                "403",
                format!("GET /x HTTP/1.1\r\n{own}{upgrade}Origin: http://127.0.0.1:1\r\n\r\n"),
            ),
            ("405", format!("POST /fake.html HTTP/1.1\r\n{view}\r\n")),
            ("404", format!("GET / HTTP/1.1\r\n{view}\r\n")),
            ("404", format!("GET /index.html HTTP/1.1\r\n{view}\r\n")),
            ("404", format!("GET /etc/hosts HTTP/1.1\r\n{view}\r\n")),
            (
                "403",
                format!(
                    "GET /fake.html HTTP/1.1\r\n{}\r\n",
                    view.replace("a1a1", "a1")
                ),
            ),
            (
                "403",
                format!(
                    "GET /fake.html HTTP/1.1\r\n{}\r\n",
                    view.replace("a1", "z1")
                ),
            ),
        ];
        for (expected, request) in rows {
            let reply = stand.ask(&request).await;
            assert_eq!(status(&reply), expected, "{request}");
            assert_eq!(policies(&reply), [CLOSED], "{request}");
        }
        assert_eq!(stand.seen(), Vec::<String>::new());
    });
}

#[test]
fn a_request_passes_with_its_body_and_only_this_editors_token() {
    run(async {
        let (stand, _tasks) = stand_in().await;
        let foreign = cookie(1, OTHERS);
        let more = format!(
            "Cookie: {foreign}; vscode-tkn={OTHERS}\r\nTE: trailers\r\nX-Kept: a: b\r\nContent-Length: 4\r\n\r\nbodyextra"
        );
        *stand.answer.lock().unwrap() = "HTTP/1.1 204 No Content\r\n\r\n".to_owned();
        let reply = stand.page("POST /x?a=1", &more).await;
        assert_eq!(reply, "HTTP/1.1 204 No Content\r\n\r\n");
        let seen = stand.seen()[0].to_ascii_lowercase();
        assert!(seen.starts_with("post /x?a=1 http/1.1\r\n"), "{seen}");
        assert!(seen.ends_with("\r\n\r\nbody"), "{seen}");
        assert!(seen.contains("\r\nx-kept: a: b\r\n"), "{seen}");
        assert!(seen.contains("\r\nconnection: close\r\n"), "{seen}");
        assert!(!seen.contains("\r\nte:"), "{seen}");
        assert!(seen.contains("other=1"), "{seen}");
        assert!(seen.contains(&format!("vscode-tkn={TOKEN}")), "{seen}");
        assert!(!seen.contains(OTHERS), "{seen}");
    });
}

#[test]
fn a_websocket_needs_the_token_and_carries_both_ways() {
    run(async {
        let (stand, _tasks) = stand_in().await;
        let origin = "Origin: http://127.0.0.1:PORT\r\n";
        let more = format!("Upgrade: websocket\r\nConnection: Upgrade\r\n{origin}\r\nping");
        let refused = stand
            .ask(&format!(
                "GET /s?reconnection=1 HTTP/1.1\r\nHost: 127.0.0.1:PORT\r\n{more}"
            ))
            .await;
        assert_eq!(status(&refused), "403");
        assert!(stand.seen().is_empty());
        let carried = stand.page("GET /s?reconnection=1", &more).await;
        assert_eq!(status(&carried), "101");
        assert!(carried.ends_with("\r\n\r\ngnip"), "{carried}");
        assert!(stand.seen()[0].contains(&format!("vscode-tkn={TOKEN}")));
    });
}

#[test]
fn the_token_in_the_address_becomes_a_cookie_of_this_port() {
    run(async {
        let (stand, _tasks) = stand_in().await;
        let first = stand
            .ask(&format!(
                "GET /?tkn={TOKEN}&folder=%2Fetc HTTP/1.1\r\nHost: 127.0.0.1:PORT\r\n\r\n"
            ))
            .await;
        assert_eq!(status(&first), "302");
        assert_eq!(policies(&first), [CLOSED]);
        let fields = first.to_ascii_lowercase();
        assert!(
            fields.contains(&format!("\r\nlocation: /?{OPENED}\r\n").to_ascii_lowercase()),
            "{first}"
        );
        assert!(
            fields.contains(&format!(
                "\r\nset-cookie: {}; path=/; httponly; samesite=lax\r\n",
                cookie(stand.port, TOKEN)
            )),
            "{first}"
        );
        for target in ["/", "/?folder=%2Fetc", "/?workspace=%2Fother"] {
            let reply = stand.page(&format!("GET {target}"), "\r\n").await;
            assert_eq!(status(&reply), "302", "{target}");
        }
        let both = format!("GET /?{OPENED}&folder=%2Fetc");
        assert_eq!(status(&stand.page(&both, "\r\n").await), "302");
        assert!(stand.seen().is_empty());
    });
}

#[test]
fn two_editors_in_one_browser_stay_signed_in() {
    run(async {
        let (one, _first) = stand_in().await;
        let (two, _second) = stand_in().await;
        let both = format!(
            "Cookie: {}; {}\r\n",
            cookie(one.port, TOKEN),
            cookie(two.port, TOKEN)
        );
        let foreign = format!("Cookie: {}\r\n", cookie(two.port, TOKEN));
        for stand in [&one, &two] {
            let ask = format!("GET /x HTTP/1.1\r\nHost: 127.0.0.1:PORT\r\n{both}\r\n");
            assert_eq!(status(&stand.ask(&ask).await), "200");
        }
        let ask = format!("GET /x HTTP/1.1\r\nHost: 127.0.0.1:PORT\r\n{foreign}\r\n");
        assert_eq!(status(&one.ask(&ask).await), "403");
    });
}

#[test]
fn the_workspace_page_gets_its_settings_and_a_tighter_policy() {
    run(async {
        let (stand, _tasks) = stand_in().await;
        let ask = format!("GET /?{OPENED}");
        let reply = stand
            .page(&ask, "Accept-Encoding: gzip\r\nRange: bytes=0-1\r\n\r\n")
            .await;
        assert_eq!(status(&reply), "200");
        let (head, body) = reply.split_once("\r\n\r\n").unwrap();
        assert!(
            head.to_ascii_lowercase()
                .contains(&format!("content-length: {}", body.len())),
            "{head}"
        );
        let settings = body
            .split_once("data-settings=\"")
            .and_then(|(_, rest)| rest.strip_suffix("\">"))
            .unwrap()
            .replace("&quot;", "\"")
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&amp;", "&");
        assert_eq!(
            serde_json::from_str::<Value>(&settings).unwrap(),
            serde_json::json!({
                "a": "b&c",
                "webviewEndpoint": format!("http://{{{{uuid}}}}.localhost:{}/", stand.port),
                "configurationDefaults": { "k": "<v>" },
                "connectionToken": TOKEN,
            })
        );
        assert!(head.contains(&format!("connect-src 'self' ws://127.0.0.1:{}", stand.port)));
        assert!(head.contains("script-src 'self'"));
        assert!(!head.contains("Connect-Src *"));
        let sent = stand.seen()[0].to_ascii_lowercase();
        assert!(sent.starts_with(&format!("get /?{OPENED} http/1.0\r\n").to_ascii_lowercase()));
        assert!(!sent.contains("accept-encoding") && !sent.contains("range:"));
    });
}

#[test]
fn a_page_that_cannot_be_dressed_is_a_bad_gateway() {
    run(async {
        let (stand, _tasks) = stand_in().await;
        let other = "HTTP/1.1 304 Not Modified\r\nETag: 1\r\n\r\n".to_owned();
        for (expected, answer) in [
            ("502", html("", "<p>no configuration</p>")),
            ("502", html("", &format!("{PAGE}{PAGE}"))),
            ("502", html("Content-Encoding: gzip\r\n", PAGE)),
            ("502", html("Transfer-Encoding: chunked\r\n", PAGE)),
            ("502", "HTTP/1.1 200 OK\r\n".to_owned()),
            ("304", other),
        ] {
            *stand.answer.lock().unwrap() = answer.clone();
            let reply = stand.page(&format!("GET /?{OPENED}"), "\r\n").await;
            assert_eq!(status(&reply), expected, "{answer}");
            if expected == "502" {
                assert_eq!(policies(&reply), [CLOSED], "{answer}");
            }
        }
    });
}

#[test]
fn a_webview_host_gets_a_webview_file_with_no_token() {
    run(async {
        let (stand, _tasks) = stand_in().await;
        let host = format!("Host: {}.localhost:PORT\r\n\r\n", "a1".repeat(26));
        let fake = stand
            .ask(&format!("GET /fake.html?x=1 HTTP/1.1\r\n{host}"))
            .await;
        assert!(fake.ends_with("\r\n\r\nfake"), "{fake}");
        assert!(
            fake.to_ascii_lowercase()
                .contains("\r\nx-content-type-options: nosniff\r\n")
        );
        let head = stand
            .ask(&format!("HEAD /fake.html HTTP/1.1\r\n{host}"))
            .await;
        assert_eq!(status(&head), "200");
        assert!(head.ends_with("\r\n\r\n"), "{head}");
        assert!(stand.seen().is_empty());
    });
}

#[test]
fn a_panel_reaches_what_its_project_reaches() {
    const OWN: &str = "default-src 'self' data: blob: 'unsafe-inline' 'unsafe-eval' https://*.vscode-resource.vscode-cdn.net";
    const REST: &str = "; frame-src 'self'; form-action 'self'";
    let secure = SandboxNetwork::Only(vec![SandboxRemote::AnyHost(443)]);
    let model = SandboxNetwork::Only(vec![SandboxRemote::Loopback(8080)]);
    for (network, wanted) in [
        (SandboxNetwork::Open, None),
        (
            SandboxNetwork::Only(Vec::new()),
            Some(format!("{OWN}{REST}")),
        ),
        (model, Some(format!("{OWN}{REST}"))),
        (
            secure,
            Some(format!("{OWN} https://*:443 wss://*:443{REST}")),
        ),
    ] {
        run(async {
            let (stand, _tasks) = stand_in_on(network, b'k').await;
            let view = format!("Host: {}.localhost:PORT\r\n\r\n", "a1".repeat(26));
            for ask in ["GET /none.html", "HEAD /none.html", "POST /fake.html"] {
                let refused = stand.ask(&format!("{ask} HTTP/1.1\r\n{view}")).await;
                assert_eq!(policies(&refused), [CLOSED], "{ask}");
            }
            for file in ["index.html", "fake.html", "service-worker.js"] {
                let path = stand.folder.path().join(file);
                let _ = std::fs::remove_file(&path);
                std::fs::write(path, "file").unwrap();
                let host = format!("Host: {}.localhost:PORT\r\n\r\n", "a1".repeat(26));
                let reply = stand.ask(&format!("GET /{file} HTTP/1.1\r\n{host}")).await;
                let field = |name: &str| {
                    let mut lines = reply.lines().take_while(|line| !line.is_empty());
                    lines.find_map(|line| Some(line.strip_prefix(name)?.to_owned()))
                };
                assert_eq!(field("content-security-policy: "), wanted, "{file}");
                let lookups = wanted.as_ref().map(|_| "off".to_owned());
                assert_eq!(field("x-dns-prefetch-control: "), lookups, "{file}");
            }
        });
    }
}

#[test]
fn nothing_is_sent_once_the_port_is_no_longer_the_servers() {
    run(async {
        let (stand, _tasks) = stand_in().await;
        stand.held.store(false, Ordering::SeqCst);
        let upgrade = "Upgrade: websocket\r\nOrigin: http://127.0.0.1:PORT\r\n\r\n";
        for (line, more) in [
            ("GET /static/a.js", "\r\n"),
            (&format!("GET /?{OPENED}"), "\r\n"),
            ("GET /s", upgrade),
        ] {
            let reply = stand.page(line, more).await;
            assert_eq!(status(&reply), "502", "{line}");
            assert_eq!(policies(&reply), [CLOSED], "{line}");
        }
        assert!(stand.seen().is_empty());
    });
}

#[test]
fn no_reply_that_carries_the_token_may_be_kept() {
    run(async {
        let (stand, _tasks) = stand_in().await;
        let kept = |reply: &str| -> Vec<String> {
            let head = reply.split_once("\r\n\r\n").unwrap().0.to_ascii_lowercase();
            head.lines()
                .filter(|line| line.starts_with("cache-control:"))
                .map(str::to_owned)
                .collect()
        };
        let ask = format!("GET /?{OPENED}");
        let once = ["cache-control: no-store"];
        *stand.answer.lock().unwrap() = html("Cache-Control: max-age=60\r\n", PAGE);
        assert_eq!(kept(&stand.page(&ask, "\r\n").await), once);
        let moved = format!(
            "HTTP/1.1 302 Found\r\nSet-Cookie: vscode-tkn={TOKEN}\r\nCache-Control: max-age=60\r\nContent-Length: 0\r\n\r\n"
        );
        *stand.answer.lock().unwrap() = moved;
        let reply = stand.page(&ask, "\r\n").await;
        assert_eq!(status(&reply), "302");
        assert!(reply.contains(TOKEN), "{reply}");
        assert_eq!(kept(&reply), once);
        *stand.answer.lock().unwrap() = format!(
            "HTTP/1.1 200 OK\r\nSet-Cookie: vscode-tkn={TOKEN}\r\nCache-Control: max-age=60\r\nContent-Length: 4\r\n\r\nfile"
        );
        let reply = stand.page("GET /file", "\r\n").await;
        assert!(reply.ends_with("\r\n\r\nfile"), "{reply}");
        assert_eq!(kept(&reply), once);
        let plain = "HTTP/1.1 200 OK\r\nCache-Control: max-age=60\r\nContent-Length: 4\r\n\r\nfile";
        *stand.answer.lock().unwrap() = plain.to_owned();
        assert_eq!(stand.page("GET /file", "\r\n").await, plain);
    });
}

/// The address the page is told to ask its key at.
fn key_address(page: &str) -> String {
    let told = page.lines().find_map(|line| {
        let cookie = line.strip_prefix("set-cookie: ")?;
        cookie.strip_prefix("vscode-secret-key-path=")
    });
    let (address, limits) = told
        .expect("the page is told an address")
        .split_once("; ")
        .unwrap();
    assert_eq!(
        limits, "Path=/; SameSite=Strict",
        "the page's script reads it"
    );
    address.to_owned()
}

#[test]
fn a_page_gets_the_key_that_seals_what_it_keeps_from_its_own_editor_only() {
    run(async {
        let (one, _first) = stand_in_on(SandboxNetwork::Open, b'1').await;
        let (two, _second) = stand_in_on(SandboxNetwork::Open, b'2').await;
        let ours = "Origin: http://127.0.0.1:PORT\r\nContent-Length: 0\r\n\r\n";
        let mut addresses = Vec::new();
        for (stand, key) in [(&one, "1"), (&two, "2")] {
            let page = stand.page(&format!("GET /?{OPENED}"), "\r\n").await;
            let address = key_address(&page);
            let ask = format!("POST {address}");
            for _ in 0..2 {
                let reply = stand.page(&ask, ours).await;
                let (head, body) = reply.split_once("\r\n\r\n").unwrap();
                assert_eq!((status(&reply), body), ("200", key.repeat(32).as_str()));
                assert!(head.contains("cache-control: no-store"), "{head}");
            }
            assert_eq!(stand.seen().len(), 1, "only the page reached the server");
            addresses.push(address);
        }
        assert_eq!(addresses[0], addresses[1], "a cookie is every port's");
    });
}

#[test]
fn nobody_but_the_signed_in_page_gets_its_key() {
    run(async {
        let (stand, _tasks) = stand_in().await;
        let page = stand.page(&format!("GET /?{OPENED}"), "\r\n").await;
        let at = key_address(&page);
        let own = format!(
            "Host: 127.0.0.1:PORT\r\nCookie: {}\r\n",
            cookie(stand.port, TOKEN)
        );
        let other = format!(
            "Host: 127.0.0.1:PORT\r\nCookie: {}\r\n",
            cookie(stand.port, OTHERS)
        );
        let label = "a1".repeat(26);
        let view = format!("Host: {label}.localhost:PORT\r\n");
        let origin = "Origin: http://127.0.0.1:PORT\r\n";
        let rows = [
            ("405", format!("GET {at} HTTP/1.1\r\n{own}{origin}\r\n")),
            (
                "400",
                format!("POST {at} HTTP/1.1\r\n{own}{origin}Content-Length: 1\r\n\r\n1"),
            ),
            ("403", format!("POST {at} HTTP/1.1\r\n{own}\r\n")),
            (
                "403",
                format!("POST {at} HTTP/1.1\r\n{own}Origin: null\r\n\r\n"),
            ),
            (
                "403",
                format!("POST {at} HTTP/1.1\r\n{own}Origin: http://127.0.0.1:1\r\n\r\n"),
            ),
            (
                "403",
                format!("POST {at} HTTP/1.1\r\n{own}Origin: http://{label}.localhost:PORT\r\n\r\n"),
            ),
            (
                "403",
                format!("POST {at} HTTP/1.1\r\n{own}{origin}Origin: null\r\n\r\n"),
            ),
            ("403", format!("POST {at} HTTP/1.1\r\n{other}{origin}\r\n")),
            (
                "403",
                format!("POST {at} HTTP/1.1\r\nHost: 127.0.0.1:PORT\r\n{origin}\r\n"),
            ),
            ("405", format!("POST {at} HTTP/1.1\r\n{view}{origin}\r\n")),
        ];
        for (wanted, request) in rows {
            let reply = stand.ask(&request).await;
            assert_eq!(status(&reply), wanted, "{request}");
            assert!(!reply.contains(&"k".repeat(32)), "{request}");
        }
        assert_eq!(stand.seen().len(), 1, "only the page reached the server");
    });
}
