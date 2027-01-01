use super::*;
use kernel_common::relay_names::{KEY_BYTES_MAX, LOCAL_PLACEHOLDER, TOKEN_PREFIX};
use kernel_processes::install::curl_path;
use std::ffi::OsStr;
use std::io::Cursor;
use std::sync::Mutex;
use std::sync::mpsc;
use std::time::Instant;

const KEY: &str = "sk-test-relay-0123456789abcdef";
const WAIT: Duration = Duration::from_secs(20);

/// The wait for a reply the provider sends only after it has read the whole temp folder.
const SCAN_WAIT: Duration = Duration::from_secs(180);

fn key() -> SecretString {
    SecretString::new(KEY.as_bytes().to_vec()).unwrap()
}

/// Reads one whole HTTP/1.x request the way the relay does, head then body.
/// Input: the reader positioned at the request line.
/// Output: the request, or the HTTP status the relay would refuse it with.
fn read_request(reader: &mut impl BufRead) -> Result<Incoming, u16> {
    let mut incoming = read_head(reader)?;
    incoming.body = read_body(reader, &incoming.headers)?;
    Ok(incoming)
}

/// A real HTTP/1.1 provider stand-in on 127.0.0.1 that records every request it gets,
/// parsed with the relay's own request reader, and answers through the given handler.
struct Provider {
    port: u16,
    seen: Arc<Mutex<Vec<Incoming>>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Provider {
    fn start(mut answer: impl FnMut(&Incoming, &mut TcpStream) + Send + 'static) -> Self {
        let listener = kernel_processes::spawn_gate::bind_tcp_std(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let (recorded, stopping) = (Arc::clone(&seen), Arc::clone(&stop));
        let thread = std::thread::spawn(move || {
            while let Ok((mut stream, _)) = kernel_processes::spawn_gate::accept_tcp_std(&listener)
            {
                if stopping.load(Ordering::Acquire) {
                    break;
                }
                stream.set_read_timeout(Some(WAIT)).unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let incoming = read_request(&mut reader).unwrap();
                recorded.lock().unwrap().push(incoming.clone());
                answer(&incoming, &mut stream);
                let _ = stream.shutdown(Shutdown::Both);
            }
        });
        Self {
            port,
            seen,
            stop,
            thread: Some(thread),
        }
    }

    fn json() -> Self {
        Self::start(|_, stream| {
            let body = br#"{"ok":true}"#;
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            )
            .unwrap();
            stream.write_all(body).unwrap();
        })
    }

    fn origin(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    fn seen(&self) -> std::sync::MutexGuard<'_, Vec<Incoming>> {
        self.seen.lock().unwrap()
    }
}

impl Drop for Provider {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let _ = TcpStream::connect(("127.0.0.1", self.port));
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn header<'a>(incoming: &'a Incoming, name: &str) -> Option<&'a str> {
    incoming
        .headers
        .iter()
        .find(|(found, _)| found == name)
        .map(|(_, value)| value.as_str())
}

/// Sends one raw request to the relay and reads the whole reply.
/// Output: the status code, the header block and the body.
fn send(port: u16, raw: &[u8]) -> (u16, String, Vec<u8>) {
    send_within(port, raw, WAIT)
}

/// [`send`] for a provider that needs up to `wait` before each part of its reply.
fn send_within(port: u16, raw: &[u8], wait: Duration) -> (u16, String, Vec<u8>) {
    let mut stream = kernel_processes::spawn_gate::connect_tcp_std(("127.0.0.1", port)).unwrap();
    stream.set_read_timeout(Some(wait)).unwrap();
    stream.write_all(raw).unwrap();
    let mut reply = Vec::new();
    stream.read_to_end(&mut reply).unwrap();
    let split = reply
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .unwrap();
    let head = String::from_utf8(reply[..split].to_vec()).unwrap();
    let status = head.split(' ').nth(1).unwrap().parse().unwrap();
    (status, head, reply[split + 4..].to_vec())
}

fn post(target: &str, auth: &str, body: &str) -> Vec<u8> {
    format!(
        "POST {target} HTTP/1.1\r\nHost: 127.0.0.1\r\n{auth}\r\nanthropic-version: 2023-06-01\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
    .into_bytes()
}

#[test]
fn every_placeholder_fits_the_key_file_limit_and_a_relay_token_fills_it() {
    let longest = format!(
        "{TOKEN_PREFIX}{}",
        "f".repeat(KEY_BYTES_MAX - TOKEN_PREFIX.len())
    );
    assert!(is_placeholder(&longest));
    assert!(!is_placeholder(&format!("{longest}f")));
    assert!(LOCAL_PLACEHOLDER.len() <= KEY_BYTES_MAX);
}

#[test]
fn placeholders_are_the_local_value_or_a_relay_token() {
    assert!(is_placeholder(LOCAL_PLACEHOLDER));
    assert!(is_placeholder(&format!(
        "{TOKEN_PREFIX}{}",
        "a1".repeat(32)
    )));
    assert!(!is_placeholder(&format!(
        "{TOKEN_PREFIX}{}",
        "A1".repeat(32)
    )));
    assert!(!is_placeholder(&format!(
        "{TOKEN_PREFIX}{}",
        "a1".repeat(31)
    )));
    assert!(!is_placeholder(&format!(
        "{TOKEN_PREFIX}{}g",
        "a1".repeat(31)
    )));
    assert!(!is_placeholder(KEY));
    assert!(!is_placeholder(""));
}

#[test]
fn upstreams_are_https_or_loopback_http_without_credentials() {
    let openai = upstream("https://api.openai.com/v1/").unwrap();
    assert_eq!(openai.origin, "https://api.openai.com");
    assert_eq!(openai.path, "/v1");
    assert_eq!(openai.scheme, "https");
    let anthropic = upstream("https://api.anthropic.com").unwrap();
    assert_eq!(anthropic.path, "");
    assert_eq!(upstream("http://127.0.0.1:8080/v1").unwrap().scheme, "http");
    assert_eq!(upstream("http://localhost:8080").unwrap().scheme, "http");
    for refused in [
        "http://api.openai.com/v1",
        "http://192.168.1.10:8080",
        "https://user:pass@api.openai.com/v1",
        "https://api.openai.com/v1?key=x",
        "https://api.openai.com/v1#x",
        "ftp://127.0.0.1/v1",
        "file:///etc/passwd",
        "not a url",
    ] {
        assert_eq!(
            upstream(refused).err(),
            Some("agents_endpoint_refused"),
            "{refused}"
        );
    }
    assert!(Relay::start("http://api.openai.com/v1", Arc::new(key())).is_err());
}

#[test]
fn x_api_key_placeholder_is_replaced_by_the_real_key() {
    let provider = Provider::json();
    let relay = Relay::start(&provider.origin(), Arc::new(key())).unwrap();
    assert!(is_placeholder(relay.token()));
    assert_eq!(
        relay.base_url(),
        format!("http://127.0.0.1:{}", relay.port())
    );
    let (status, head, body) = send(
        relay.port(),
        &post(
            "/v1/messages",
            &format!("x-api-key: {}", relay.token()),
            r#"{"model":"m"}"#,
        ),
    );
    assert_eq!(status, 200);
    assert!(head.contains("Connection: close"), "{head}");
    assert_eq!(body, br#"{"ok":true}"#);
    let seen = provider.seen();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].method, "POST");
    assert_eq!(seen[0].target, "/v1/messages");
    assert_eq!(header(&seen[0], "x-api-key"), Some(KEY));
    assert_eq!(header(&seen[0], "authorization"), None);
    assert_eq!(header(&seen[0], "anthropic-version"), Some("2023-06-01"));
    assert_eq!(seen[0].body, br#"{"model":"m"}"#);
    assert!(
        seen[0]
            .headers
            .iter()
            .all(|(_, value)| !value.contains(relay.token()))
    );
}

#[test]
fn bearer_placeholder_is_replaced_in_the_same_form() {
    let provider = Provider::json();
    let relay = Relay::start(&format!("{}/v1", provider.origin()), Arc::new(key())).unwrap();
    assert_eq!(
        relay.base_url(),
        format!("http://127.0.0.1:{}/v1", relay.port())
    );
    let request = format!(
        "GET /v1/models HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {}\r\n\r\n",
        relay.token()
    );
    let (status, _, _) = send(relay.port(), request.as_bytes());
    assert_eq!(status, 200);
    let seen = provider.seen();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].method, "GET");
    assert_eq!(seen[0].target, "/v1/models");
    assert_eq!(
        header(&seen[0], "authorization"),
        Some(format!("Bearer {KEY}").as_str())
    );
    assert_eq!(header(&seen[0], "x-api-key"), None);
}

#[test]
fn both_headers_from_a_key_helper_forward_only_the_real_x_api_key() {
    let provider = Provider::json();
    let relay = Relay::start(&provider.origin(), Arc::new(key())).unwrap();
    let auth = format!(
        "Authorization: Bearer {token}\r\nX-Api-Key: {token}",
        token = relay.token()
    );
    assert_eq!(
        send(relay.port(), &post("/v1/messages", &auth, "{}")).0,
        200
    );
    let seen = provider.seen();
    assert_eq!(seen.len(), 1);
    assert_eq!(header(&seen[0], "x-api-key"), Some(KEY));
    assert_eq!(header(&seen[0], "authorization"), None);
}

/// Task 17 (DEC-180 addendum 2, answer 3): a harness on a Gemini API key account presents
/// the placeholder in `x-goog-api-key`, as Google's SDK does; the provider gets the real
/// key in that same header, once, beside no other key header, and a wrong token there is
/// refused before the provider is reached.
#[test]
fn a_gemini_placeholder_in_x_goog_api_key_is_replaced_by_the_real_key_in_the_same_header() {
    let provider = Provider::json();
    let relay = Relay::start(&provider.origin(), Arc::new(key())).unwrap();
    let target = "/v1beta/models/gemini-2.5-pro:streamGenerateContent?alt=sse";
    let request = format!(
        "POST {target} HTTP/1.1\r\nHost: 127.0.0.1\r\nx-goog-api-key: {}\r\nContent-Type: application/json\r\nContent-Length: 2\r\n\r\n{{}}",
        relay.token()
    );
    let (status, _, _) = send(relay.port(), request.as_bytes());
    assert_eq!(status, 200);
    let seen = provider.seen();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].target, target);
    let keys: Vec<&str> = seen[0]
        .headers
        .iter()
        .filter(|(name, _)| name == "x-goog-api-key")
        .map(|(_, value)| value.as_str())
        .collect();
    assert_eq!(keys, [KEY]);
    assert_eq!(header(&seen[0], "x-api-key"), None);
    assert_eq!(header(&seen[0], "authorization"), None);
    assert!(
        seen[0]
            .headers
            .iter()
            .all(|(_, value)| !value.contains(relay.token()))
    );
    drop(seen);
    let other = format!("{TOKEN_PREFIX}{}", "0".repeat(64));
    for wrong in [other.as_str(), KEY] {
        let request = format!(
            "GET /v1beta/models HTTP/1.1\r\nHost: 127.0.0.1\r\nx-goog-api-key: {wrong}\r\n\r\n"
        );
        assert_eq!(send(relay.port(), request.as_bytes()).0, 401, "{wrong}");
    }
    assert_eq!(provider.seen().len(), 1);
}

/// Task 17: when a harness sends the placeholder in `x-goog-api-key` beside the header the
/// relay keys the request by, the placeholder in `x-goog-api-key` is dropped, never
/// forwarded to the provider next to the real key; `x-api-key` and Bearer keep their order.
#[test]
fn a_placeholder_in_x_goog_api_key_beside_another_key_header_is_never_forwarded() {
    let provider = Provider::json();
    let relay = Relay::start(&provider.origin(), Arc::new(key())).unwrap();
    for (auth, kept, value) in [
        (
            format!(
                "X-Api-Key: {token}\r\nx-goog-api-key: {token}",
                token = relay.token()
            ),
            "x-api-key",
            KEY.to_owned(),
        ),
        (
            format!(
                "Authorization: Bearer {token}\r\nx-goog-api-key: {token}",
                token = relay.token()
            ),
            "authorization",
            format!("Bearer {KEY}"),
        ),
    ] {
        assert_eq!(
            send(relay.port(), &post("/v1/messages", &auth, "{}")).0,
            200,
            "{auth}"
        );
        let seen = provider.seen();
        let last = seen.last().unwrap();
        assert_eq!(header(last, kept), Some(value.as_str()), "{auth}");
        assert_eq!(header(last, "x-goog-api-key"), None, "{auth}");
        assert!(
            last.headers
                .iter()
                .all(|(_, value)| !value.contains(relay.token()))
        );
    }
    assert_eq!(provider.seen().len(), 2);
}

#[test]
fn wrong_or_missing_token_is_refused_without_reaching_the_provider() {
    let provider = Provider::json();
    let relay = Relay::start(&provider.origin(), Arc::new(key())).unwrap();
    let other = format!("{TOKEN_PREFIX}{}", "0".repeat(64));
    for auth in [
        "accept: */*".to_owned(),
        format!("x-api-key: {other}"),
        format!("x-api-key: {KEY}"),
        format!("Authorization: Bearer {KEY}"),
        format!("Authorization: Basic {}", relay.token()),
    ] {
        let (status, _, body) = send(relay.port(), &post("/v1/messages", &auth, "{}"));
        assert_eq!(status, 401, "{auth}");
        assert!(!String::from_utf8_lossy(&body).contains(KEY));
    }
    assert!(provider.seen().is_empty());
}

#[test]
fn a_request_without_the_token_is_refused_before_its_body_is_read() {
    let provider = Provider::json();
    let relay = Relay::start(&provider.origin(), Arc::new(key())).unwrap();
    let answer = Duration::from_secs(10);
    let announced = [
        format!("Content-Length: {BODY_BYTES_MAX}"),
        "Transfer-Encoding: chunked".to_owned(),
    ];
    for framing in &announced {
        let mut stream =
            kernel_processes::spawn_gate::connect_tcp_std(("127.0.0.1", relay.port())).unwrap();
        stream.set_read_timeout(Some(answer)).unwrap();
        let head = format!("POST /v1/messages HTTP/1.1\r\nHost: 127.0.0.1\r\n{framing}\r\n\r\n");
        stream.write_all(head.as_bytes()).unwrap();
        let started = Instant::now();
        let mut reply = Vec::new();
        let read = stream.read_to_end(&mut reply);
        assert!(
            read.is_ok(),
            "{framing}: the relay must answer before any body byte arrives, got {read:?} after {:?}",
            started.elapsed()
        );
        let reply = String::from_utf8_lossy(&reply);
        assert!(reply.starts_with("HTTP/1.1 401 "), "{framing}: {reply}");
    }

    let mut stream =
        kernel_processes::spawn_gate::connect_tcp_std(("127.0.0.1", relay.port())).unwrap();
    stream.set_read_timeout(Some(answer)).unwrap();
    let head = format!(
        "POST /v1/messages HTTP/1.1\r\nHost: 127.0.0.1\r\nx-api-key: {}\r\nContent-Length: {}\r\n\r\n",
        relay.token(),
        BODY_BYTES_MAX + 1
    );
    stream.write_all(head.as_bytes()).unwrap();
    let mut reply = Vec::new();
    stream.read_to_end(&mut reply).unwrap();
    let reply = String::from_utf8_lossy(&reply);
    assert!(
        reply.starts_with("HTTP/1.1 413 "),
        "an authenticated body keeps its bound: {reply}"
    );
    assert!(provider.seen().is_empty());
}

/// Callers without the token that fill every slot with request heads they never finish
/// must not starve the agent: its tokened request still reaches the provider, and
/// dropping the relay closes every connection still held open.
#[test]
fn callers_without_the_token_cannot_hold_the_slots_the_agent_needs() {
    let provider = Provider::json();
    let relay = Relay::start(&provider.origin(), Arc::new(key())).unwrap();
    let mut held: Vec<TcpStream> = (0..CONNECTIONS_MAX)
        .map(|_| {
            let mut stream =
                kernel_processes::spawn_gate::connect_tcp_std(("127.0.0.1", relay.port())).unwrap();
            stream
                .write_all(b"POST /v1/messages HTTP/1.1\r\nHost: 127.0.0.1\r\n")
                .unwrap();
            stream
        })
        .collect();
    let (status, _, body) = send(
        relay.port(),
        &post(
            "/v1/messages",
            &format!("x-api-key: {}", relay.token()),
            "{}",
        ),
    );
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
    assert_eq!(provider.seen().len(), 1);
    drop(relay);
    for stream in &mut held {
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let read = stream.read_to_end(&mut Vec::new());
        assert!(
            !matches!(&read, Err(error) if matches!(error.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut)),
            "a held connection must close when the relay stops: {read:?}"
        );
    }
}

#[test]
fn paths_outside_the_provider_base_and_other_methods_are_refused() {
    let provider = Provider::json();
    let relay = Relay::start(&format!("{}/v1", provider.origin()), Arc::new(key())).unwrap();
    let auth = format!("Authorization: Bearer {}", relay.token());
    for target in ["/v2/models", "/v1x", "/v1/../admin", "/v1/./models", "/"] {
        let (status, _, _) = send(relay.port(), &post(target, &auth, "{}"));
        assert_eq!(status, 404, "{target}");
    }
    let delete = format!("DELETE /v1/files/a HTTP/1.1\r\nHost: 127.0.0.1\r\n{auth}\r\n\r\n");
    assert_eq!(send(relay.port(), delete.as_bytes()).0, 405);
    assert!(provider.seen().is_empty());
}

#[test]
fn percent_encoded_dot_segments_are_refused() {
    let provider = Provider::json();
    let relay = Relay::start(&format!("{}/v1", provider.origin()), Arc::new(key())).unwrap();
    let auth = format!("Authorization: Bearer {}", relay.token());
    for target in [
        "/v1/%2e%2e/admin",
        "/v1/%2E%2E/admin",
        "/v1/%2E%2e/admin",
        "/v1/.%2e/admin",
        "/v1/%2e./admin",
        "/v1/%2e/models",
        "/v1/x/%2E%2e%2fadmin",
        "/v1/x%2f%2e%2e%2f%2e%2e/admin",
        "/v1/x/..%5cadmin",
        "/v1/%252e%252e/admin",
        "/v1/%25252525252e/admin",
    ] {
        let (status, _, _) = send(relay.port(), &post(target, &auth, "{}"));
        assert_eq!(status, 404, "{target}");
    }
    assert!(provider.seen().is_empty());
    let (status, _, _) = send(relay.port(), &post("/v1/models/a%2Db.c", &auth, "{}"));
    assert_eq!(status, 200);
    assert_eq!(provider.seen().len(), 1);
}

#[test]
fn chunked_request_bodies_reach_the_provider_whole() {
    let provider = Provider::json();
    let relay = Relay::start(&provider.origin(), Arc::new(key())).unwrap();
    let request = format!(
        "POST /v1/messages HTTP/1.1\r\nHost: 127.0.0.1\r\nx-api-key: {}\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n7;ext=1\r\n, world\r\n0\r\n\r\n",
        relay.token()
    );
    assert_eq!(send(relay.port(), request.as_bytes()).0, 200);
    let seen = provider.seen();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].body, b"hello, world");
    assert_eq!(header(&seen[0], "transfer-encoding"), None);
}

#[test]
fn a_length_or_chunk_size_the_standard_does_not_allow_is_refused() {
    let read = |headers: &[(&str, &str)], body: &str| {
        let held = |(name, value): &(&str, &str)| ((*name).to_owned(), (*value).to_owned());
        let headers: Vec<_> = headers.iter().map(held).collect();
        read_body(&mut Cursor::new(body.as_bytes()), &headers)
    };
    const LENGTH: &str = "content-length";
    const CODING: (&str, &str) = ("transfer-encoding", "chunked");
    for length in ["+2", "-0", "0x2", "2 2", "2,2", ""] {
        assert_eq!(read(&[(LENGTH, length)], "{}"), Err(400), "{length:?}");
    }
    for size in [
        "+2", " 2", "2 ", "2\\t", "0x2", "-0", "\u{a0}2", "2\u{a0}", "",
    ] {
        let body = format!("{size}\r\n{{}}\r\n0\r\n\r\n");
        assert_eq!(read(&[CODING], &body), Err(400), "{size:?}");
    }
    let chunked = "2\r\n{}\r\n0\r\n\r\n";
    for headers in [
        [(LENGTH, "2"), (LENGTH, "3")],
        [(LENGTH, "2"), (LENGTH, "2")],
        [CODING, (LENGTH, "2")],
        [CODING, CODING],
    ] {
        assert_eq!(read(&headers, chunked), Err(400), "{headers:?}");
    }
    assert_eq!(read(&[(LENGTH, "2")], "{}"), Ok(b"{}".to_vec()));
    for size in ["2", "02", "2;ext=1", "2 \t;ext"] {
        let body = format!("{size}\r\n{{}}\r\n0\r\n\r\n");
        assert_eq!(read(&[CODING], &body), Ok(b"{}".to_vec()), "{size:?}");
    }
}

#[test]
fn streamed_replies_reach_the_harness_before_the_provider_finishes() {
    let (release, released) = mpsc::channel::<()>();
    let waited = Arc::new(AtomicBool::new(false));
    let waiting = Arc::clone(&waited);
    let provider = Provider::start(move |_, stream| {
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\ndata: one\n\n")
            .unwrap();
        stream.flush().unwrap();
        if released.recv_timeout(WAIT).is_ok() {
            waiting.store(true, Ordering::Release);
        }
        stream.write_all(b"data: two\n\n").unwrap();
    });
    let relay = Relay::start(&provider.origin(), Arc::new(key())).unwrap();
    let mut stream =
        kernel_processes::spawn_gate::connect_tcp_std(("127.0.0.1", relay.port())).unwrap();
    stream.set_read_timeout(Some(WAIT)).unwrap();
    stream
        .write_all(&post(
            "/v1/messages",
            &format!("x-api-key: {}", relay.token()),
            r#"{"stream":true}"#,
        ))
        .unwrap();
    let started = Instant::now();
    let mut reply = Vec::new();
    let mut buffer = [0_u8; 4096];
    while !String::from_utf8_lossy(&reply).contains("data: one") {
        assert!(started.elapsed() < WAIT, "first event never arrived");
        let read = stream.read(&mut buffer).unwrap();
        assert_ne!(read, 0, "relay closed before the first event");
        reply.extend_from_slice(&buffer[..read]);
    }
    let first = String::from_utf8_lossy(&reply).into_owned();
    assert!(first.starts_with("HTTP/1.1 200 Relay\r\n"), "{first}");
    assert!(first.contains("text/event-stream"), "{first}");
    assert!(!first.contains("data: two"), "{first}");
    release.send(()).unwrap();
    stream.read_to_end(&mut reply).unwrap();
    assert!(String::from_utf8_lossy(&reply).ends_with("data: one\n\ndata: two\n\n"));
    drop(provider);
    assert!(
        waited.load(Ordering::Acquire),
        "provider finished before the harness saw the first event"
    );
}

#[test]
fn curl_arguments_and_environment_hold_no_key_url_or_token() {
    let target = upstream("https://api.example.test/v1").unwrap();
    let token = format!("{TOKEN_PREFIX}{}", "b".repeat(64));
    let incoming = Incoming {
        method: "POST".into(),
        target: "/v1/responses".into(),
        headers: vec![
            ("host".into(), "127.0.0.1:9".into()),
            ("authorization".into(), format!("Bearer {token}")),
            ("accept-encoding".into(), "gzip".into()),
            ("openai-beta".into(), "responses=v1".into()),
        ],
        body: b"{}".to_vec(),
    };
    let config = upstream_config(
        &target,
        &incoming,
        KeyHeader::Bearer,
        &key(),
        Some(Path::new("/dev/fd/7")),
    )
    .unwrap();
    let config = String::from_utf8(config).unwrap();
    assert!(config.contains("url = \"https://api.example.test/v1/responses\"\n"));
    assert!(config.contains("request = \"POST\"\n"));
    assert!(config.contains(&format!("header = \"Authorization: Bearer {KEY}\"\n")));
    assert!(config.contains("header = \"openai-beta: responses=v1\"\n"));
    assert!(config.contains("data-binary = \"@/dev/fd/7\"\n"));
    assert!(!config.contains(&token));
    assert!(!config.contains("gzip"));
    assert!(!config.contains("127.0.0.1:9"));
    let command = upstream_command(&target);
    assert_eq!(command.get_program(), curl_path());
    let arguments: Vec<String> = command
        .get_args()
        .map(|argument| argument.to_string_lossy().into_owned())
        .collect();
    assert!(
        arguments
            .windows(2)
            .any(|pair| pair == ["--proto", "=https"])
    );
    assert!(
        arguments
            .windows(2)
            .any(|pair| pair == ["--max-redirs", "0"])
    );
    assert!(arguments.windows(2).any(|pair| pair == ["--config", "-"]));
    assert_eq!(arguments[0], "-q");
    for argument in &arguments {
        assert!(!argument.contains(KEY) && !argument.contains("example"));
    }
    let environment: Vec<_> = command.get_envs().collect();
    assert_eq!(
        environment,
        [(OsStr::new("PATH"), Some(OsStr::new("/usr/bin:/bin")))]
    );
}

#[test]
fn request_limits_refuse_oversized_or_malformed_requests() {
    let read = |raw: &[u8]| read_request(&mut Cursor::new(raw.to_vec())).unwrap_err();
    assert_eq!(
        read(b"POST /v1 HTTP/1.1\r\nContent-Length: 67108865\r\n\r\n"),
        413
    );
    assert_eq!(
        read(b"POST /v1 HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n4000001\r\n"),
        413
    );
    assert_eq!(
        read(b"POST /v1 HTTP/1.1\r\nTransfer-Encoding: gzip\r\n\r\n"),
        501
    );
    assert_eq!(read(b"PUT /v1 HTTP/1.1\r\n\r\n"), 405);
    assert_eq!(read(b"GET http://evil.test/ HTTP/1.1\r\n\r\n"), 400);
    assert_eq!(read(b"GET /v1 HTTP/2\r\n\r\n"), 505);
    assert_eq!(read(b"GET /v1 HTTP/1.1\r\nBad Name: x\r\n\r\n"), 400);
    let mut many = b"GET /v1 HTTP/1.1\r\n".to_vec();
    for index in 0..=HEADERS_MAX {
        many.extend_from_slice(format!("x-h{index}: v\r\n").as_bytes());
    }
    many.extend_from_slice(b"\r\n");
    assert_eq!(read(&many), 400);
    let mut huge = b"GET /v1 HTTP/1.1\r\n".to_vec();
    for index in 0..8 {
        huge.extend_from_slice(format!("x-h{index}: {}\r\n", "v".repeat(10_000)).as_bytes());
    }
    huge.extend_from_slice(b"\r\n");
    assert_eq!(read(&huge), 431);
    let mut chunked = b"POST /v1 HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n".to_vec();
    for _ in 0..20_000 {
        chunked.extend_from_slice(b"1\r\na\r\n");
    }
    chunked.extend_from_slice(b"0\r\n\r\n");
    let incoming = read_request(&mut Cursor::new(chunked)).unwrap();
    assert_eq!(incoming.body.len(), 20_000);
}

#[test]
fn dropping_the_relay_after_a_request_stops_it() {
    let provider = Provider::json();
    let relay = Relay::start(&provider.origin(), Arc::new(key())).unwrap();
    let (status, _, _) = send(
        relay.port(),
        &post(
            "/v1/messages",
            &format!("x-api-key: {}", relay.token()),
            r#"{"body":"handed to curl on a pipe"}"#,
        ),
    );
    assert_eq!(status, 200);
    assert_eq!(
        provider.seen()[0].body,
        br#"{"body":"handed to curl on a pipe"}"#
    );
    drop(relay);
}

#[test]
fn dropping_the_relay_aborts_a_provider_request_still_in_flight() {
    let (reached, arrived) = mpsc::channel::<()>();
    let (ended, fate) = mpsc::channel::<(bool, Instant)>();
    let provider = Provider::start(move |_, stream| {
        reached.send(()).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut byte = [0_u8; 1];
        let closed = match stream.read(&mut byte) {
            Ok(read) => read == 0,
            Err(error) => !matches!(
                error.kind(),
                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
            ),
        };
        ended.send((closed, Instant::now())).unwrap();
    });
    let relay = Relay::start(&provider.origin(), Arc::new(key())).unwrap();
    let shared = Arc::clone(&relay.door.shared);
    let mut harness =
        kernel_processes::spawn_gate::connect_tcp_std(("127.0.0.1", relay.port())).unwrap();
    harness.set_read_timeout(Some(WAIT)).unwrap();
    harness
        .write_all(&post(
            "/v1/messages",
            &format!("x-api-key: {}", relay.token()),
            r#"{"stream":true}"#,
        ))
        .unwrap();
    arrived
        .recv_timeout(WAIT)
        .expect("the provider never saw the relayed request");
    let cancelled = Instant::now();
    drop(relay);
    let stopped = Instant::now();
    assert!(stopped - cancelled < WAIT, "stopping the relay hung");
    let (closed, at) = fate.recv_timeout(WAIT).unwrap();
    assert!(
        closed,
        "the provider request outlived the stopped relay and still holds the key"
    );
    assert!(at <= stopped + Duration::from_millis(500));
    assert_eq!(
        Arc::strong_count(&shared),
        1,
        "a relay request thread outlived the stopped relay"
    );
    assert!(shared.open().is_empty());
    let mut rest = Vec::new();
    let _ = harness.read_to_end(&mut rest);
    assert!(!String::from_utf8_lossy(&rest).contains("200"));
    drop(provider);
}

/// a relay listens on a port of the reserved relay block, so the port it
/// leaves when it ends is one no sandboxed agent can bind; relays running at once each hold
/// a port of their own there.
#[test]
fn a_relay_listens_only_on_a_reserved_relay_port() {
    let provider = Provider::json();
    let relays: Vec<Relay> = (0..3)
        .map(|_| Relay::start(&provider.origin(), Arc::new(key())).unwrap())
        .collect();
    let mut ports: Vec<u16> = relays.iter().map(Relay::port).collect();
    for port in &ports {
        assert!(kernel_sandbox::ports::RELAY_PORTS.contains(port), "{port}");
    }
    ports.sort_unstable();
    ports.dedup();
    assert_eq!(ports.len(), relays.len());
}

/// A relay port the system keeps from this user, as a Windows excluded port range answers
/// a bind with `PermissionDenied`, or one it cannot give (`AddrNotAvailable`), is skipped
/// as a taken one is, so the relay binds the next port of its block; any other bind error
/// still ends the start, and a block with no port left says every port is taken.
#[test]
fn a_relay_port_the_system_refuses_is_skipped_for_the_next_one() {
    use std::io::{Error, ErrorKind};
    let ports = [41_428, 41_429, 41_430, 41_431];
    let asked = Mutex::new(Vec::new());
    let refusing = |address: SocketAddr| -> std::io::Result<TcpListener> {
        asked.lock().unwrap().push(address.port());
        match address.port() {
            41_428 => Err(Error::from(ErrorKind::PermissionDenied)),
            41_429 => Err(Error::from(ErrorKind::AddrNotAvailable)),
            41_430 => Err(Error::from(ErrorKind::AddrInUse)),
            _ => kernel_processes::spawn_gate::bind_tcp_std("127.0.0.1:0"),
        }
    };
    let bound = first_bound(&ports, 0, refusing).unwrap();
    assert!(bound.local_addr().unwrap().ip().is_loopback());
    assert_eq!(*asked.lock().unwrap(), ports.to_vec());
    let excluded = first_bound(&ports, 1, |_| Err(Error::from(ErrorKind::PermissionDenied)));
    assert_eq!(excluded.unwrap_err().kind(), ErrorKind::AddrInUse);
    let broken = first_bound(&ports, 2, |_| Err(Error::other("no sockets")));
    assert_eq!(broken.unwrap_err().kind(), ErrorKind::Other);
}

/// The files a request body could have been left in where an agent's temp folder grant
/// reaches: every file directly in the temp folder or one folder below it, changed at or
/// after `since`, that holds `marker`. Inputs: when the row started and the body's marker.
/// Output: the paths.
fn temp_files_holding(since: std::time::SystemTime, marker: &[u8]) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut folders = vec![(std::env::temp_dir(), 0)];
    while let Some((folder, depth)) = folders.pop() {
        let Ok(entries) = std::fs::read_dir(&folder) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = path.symlink_metadata() else {
                continue;
            };
            if meta.is_dir() && depth == 0 {
                folders.push((path, depth + 1));
            } else if meta.is_file()
                && meta.len() <= 1 << 20
                && meta.modified().is_ok_and(|at| at >= since)
                && std::fs::read(&path)
                    .is_ok_and(|bytes| bytes.windows(marker.len()).any(|seen| seen == marker))
            {
                found.push(path);
            }
        }
    }
    found
}

/// SA vid 201: a keyed agent's request body never lands in the temp folder, which every
/// agent of a project holding the owner's temp folder grant reads and writes, so no agent
/// of another project can read or rewrite that model request: while the provider holds the
/// request, no file in the temp folder holds its body.
#[test]
fn a_request_body_never_lands_in_the_temp_folder_an_agent_grant_reaches() {
    let marker = format!(
        "vid201-{}",
        &RelayToken::mint().unwrap().as_str()[TOKEN_PREFIX.len()..]
    );
    let since = std::time::SystemTime::now();
    let during = Arc::new(Mutex::new(None));
    let (looked, probe) = (Arc::clone(&during), marker.clone());
    let provider = Provider::start(move |_, stream| {
        *looked.lock().unwrap() = Some(temp_files_holding(since, probe.as_bytes()));
        let body = br#"{"ok":true}"#;
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        )
        .unwrap();
        stream.write_all(body).unwrap();
    });
    let relay = Relay::start(&provider.origin(), Arc::new(key())).unwrap();
    let body = format!(r#"{{"messages":[{{"role":"user","content":"{marker}"}}]}}"#);
    let (status, _, _) = send_within(
        relay.port(),
        &post(
            "/v1/messages",
            &format!("x-api-key: {}", relay.token()),
            &body,
        ),
        SCAN_WAIT,
    );
    assert_eq!(status, 200);
    assert_eq!(provider.seen()[0].body, body.as_bytes());
    let held_in = during
        .lock()
        .unwrap()
        .take()
        .expect("the provider got the request");
    assert!(held_in.is_empty(), "the body sat in {held_in:?}");
}

/// A body longer than the longest line curl reads from its config (10 MB) still reaches the
/// provider byte for byte, so the body is never written into curl's config.
#[test]
fn a_body_longer_than_a_curl_config_line_reaches_the_provider_whole() {
    let provider = Provider::json();
    let relay = Relay::start(&provider.origin(), Arc::new(key())).unwrap();
    let body = format!(r#"{{"text":"{}"}}"#, "a\\nb".repeat(3 << 20));
    assert!(body.len() > 10 << 20);
    let (status, _, _) = send(
        relay.port(),
        &post(
            "/v1/messages",
            &format!("x-api-key: {}", relay.token()),
            &body,
        ),
    );
    assert_eq!(status, 200);
    let seen = provider.seen();
    assert!(
        seen[0].body == body.as_bytes(),
        "the provider got {} of {} bytes, or changed ones",
        seen[0].body.len(),
        body.len()
    );
}

/// SECRET-FORMAT-COPIES: the forwarded request's curl config keeps the same bytes in both
/// key forms, with a header and a key that need escaping, and a control byte in a header
/// still refuses it.
#[test]
fn upstream_config_bytes_stay_the_same() {
    let target = upstream("https://api.example.test/v1").unwrap();
    let key = SecretString::new(b"sk-pin\"q\\b".to_vec()).unwrap();
    let mut incoming = Incoming {
        method: "POST".into(),
        target: "/v1/messages".into(),
        headers: vec![
            ("host".into(), "127.0.0.1:9".into()),
            ("x-api-key".into(), "placeholder".into()),
            ("anthropic-version".into(), "2023-06-01".into()),
            ("x-pin".into(), "quote\" back\\slash".into()),
        ],
        body: b"{}".to_vec(),
    };
    let head = concat!(
        r#"url = "https://api.example.test/v1/messages""#,
        "\n",
        r#"request = "POST""#,
        "\n",
        r#"header = "Expect:""#,
        "\n",
        r#"header = "anthropic-version: 2023-06-01""#,
        "\n",
        r#"header = "x-pin: quote\" back\\slash""#,
        "\n",
    );
    let with_body = upstream_config(
        &target,
        &incoming,
        KeyHeader::XApiKey,
        &key,
        Some(Path::new("/dev/fd/7")),
    )
    .unwrap();
    assert_eq!(
        String::from_utf8(with_body).unwrap(),
        format!(
            "{head}{}\n{}\n",
            r#"header = "x-api-key: sk-pin\"q\\b""#, r#"data-binary = "@/dev/fd/7""#
        )
    );
    let bearer = upstream_config(&target, &incoming, KeyHeader::Bearer, &key, None).unwrap();
    assert_eq!(
        String::from_utf8(bearer).unwrap(),
        format!(
            "{head}{}\n",
            r#"header = "Authorization: Bearer sk-pin\"q\\b""#
        )
    );
    incoming
        .headers
        .push(("x-bad".into(), "line\u{1}break".into()));
    assert_eq!(
        upstream_config(&target, &incoming, KeyHeader::Bearer, &key, None).err(),
        Some("agents_key_relay_request")
    );
}

#[test]
fn dropping_an_idle_relay_stops_its_accept_thread_at_once() {
    let relay = Relay::start("http://127.0.0.1:9/v1", Arc::new(key())).unwrap();
    let (status, _, _) = send(
        relay.port(),
        &post("/v1/messages", "x-api-key: wrong", "{}"),
    );
    assert_eq!(status, 401);
    let started = Instant::now();
    drop(relay);
    let took = started.elapsed();
    assert!(took < Duration::from_millis(50), "dropping took {took:?}");
}

#[test]
fn a_redirect_of_the_provider_is_not_followed() {
    let provider = Provider::start(|_, stream| {
        let _ = stream.write_all(
            b"HTTP/1.1 302 Found\r\nLocation: /v1/elsewhere\r\nContent-Length: 0\r\n\r\n",
        );
    });
    let relay = Relay::start(&format!("{}/v1", provider.origin()), Arc::new(key())).unwrap();
    let auth = format!("x-api-key: {}", relay.token());
    let (status, _, _) = send(relay.port(), &post("/v1/messages", &auth, "{}"));
    assert_eq!(status, 302);
    assert_eq!(provider.seen().len(), 1);
}

/// Restarting agents many times over must never use up the relay's ports: a relay that
/// served a request leaves its port in the system's closing wait.
#[test]
fn relays_that_served_requests_leave_their_ports_usable() {
    let provider = Provider::start(|_, stream| {
        let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n");
    });
    let base = format!("{}/v1", provider.origin());
    for round in 0..2 * kernel_sandbox::ports::RELAY_PORTS.len() {
        let relay = Relay::start(&base, Arc::new(key()))
            .unwrap_or_else(|code| panic!("round {round}: {code}"));
        let auth = format!("x-api-key: {}", relay.token());
        let (status, _, _) = send(relay.port(), &post("/v1/messages", &auth, "{}"));
        assert_eq!(status, 200, "round {round}");
    }
}

#[test]
fn a_port_something_listens_on_is_never_shared() {
    for address in ["127.0.0.1:0", "0.0.0.0:0"] {
        let held = TcpListener::bind(address).unwrap();
        let port = held.local_addr().unwrap().port();
        let asked = SocketAddr::from(([127, 0, 0, 1], port));
        let refused = super::closing_bound(asked).unwrap_err();
        assert_eq!(refused.kind(), std::io::ErrorKind::AddrInUse, "{address}");
    }
}

fn refused(raw: &[u8]) -> Option<u16> {
    read_request(&mut Cursor::new(raw.to_vec())).err()
}

fn head_with(headers: &str) -> Vec<u8> {
    format!("GET /v1 HTTP/1.1\r\n{headers}\r\n").into_bytes()
}

#[test]
fn a_head_line_and_a_whole_head_hold_their_byte_limits() {
    let line = |length: usize| head_with(&format!("x-a: {}\r\n", "v".repeat(length - 7)));
    assert_eq!(refused(&line(LINE_BYTES_MAX as usize)), None);
    assert_eq!(refused(&line(LINE_BYTES_MAX as usize + 1)), Some(431));
    let whole = |last: usize| {
        let mut headers = String::new();
        for _ in 0..3 {
            headers.push_str(&format!("x-a: {}\r\n", "v".repeat(16_000)));
        }
        headers.push_str(&format!("x-b: {}\r\n", "v".repeat(16_000)));
        let used = "GET /v1 HTTP/1.1\r\n".len() + headers.len() + "\r\n".len();
        headers.push_str(&format!("x-c: {}\r\n", "v".repeat(last - used - 7)));
        head_with(&headers)
    };
    assert_eq!(refused(&whole(HEADER_BYTES_MAX)), None);
    assert_eq!(refused(&whole(HEADER_BYTES_MAX + 1)), Some(431));
    assert_eq!(refused(b""), Some(431));
    assert_eq!(refused(b"GET /v1 HTTP/1.1\r\n"), Some(431));
    assert_eq!(refused(b"GET /v1 HTTP/1.1"), Some(431));
}

#[test]
fn a_head_is_refused_by_the_first_rule_it_breaks() {
    for (raw, status) in [
        (&b"PUT  /v1 HTTP/2\r\n"[..], 400),
        (b"PUT /v1 HTTP/2\r\n", 505),
        (b"PUT v1 HTTP/1.1\r\n", 405),
        (b"GET v1 HTTP/1.1\r\n", 400),
        (b"GET /a\"b HTTP/1.1\r\n", 400),
        (b"GET /a#b HTTP/1.1\r\n", 400),
        (b"GET /a\\b HTTP/1.1\r\n", 400),
        (b"get /v1 HTTP/1.1\r\n", 405),
        (b"\xff /v1 HTTP/1.1\r\n", 400),
        (b"GET /v1 HTTP/1.1\r\nno-colon\r\n", 400),
        (b"GET /v1 HTTP/1.1\r\n: x\r\n", 400),
        (b"GET /v1 HTTP/1.1\r\nx: a\x01b\r\n", 400),
        (b"GET /v1 HTTP/1.1\r\nContent-Length: 2\r\r\n", 400),
        (b"GET /v1 HTTP/1.1\r\nx: a\xc2\x85b\r\n", 400),
    ] {
        assert_eq!(
            refused(raw),
            Some(status),
            "{}",
            String::from_utf8_lossy(raw)
        );
    }
    let long = |length: usize| format!("GET /{} HTTP/1.0\r\n\r\n", "a".repeat(length - 1));
    assert_eq!(refused(long(TARGET_BYTES_MAX).as_bytes()), None);
    assert_eq!(refused(long(TARGET_BYTES_MAX + 1).as_bytes()), Some(400));
    let many = |count: usize| head_with(&"x-a: v\r\n".repeat(count));
    assert_eq!(refused(&many(HEADERS_MAX)), None);
    assert_eq!(refused(&many(HEADERS_MAX + 1)), Some(400));
    let kept = read_head(&mut Cursor::new(
        b"GET /v1 HTTP/1.1\nX-Up: \t a:b \t\r\n\n".to_vec(),
    ))
    .unwrap();
    assert_eq!(kept.headers, [("x-up".to_owned(), "a:b".to_owned())]);
}

#[test]
fn a_body_is_read_as_its_one_framing_header_says() {
    let body = |raw: &str| {
        read_request(&mut Cursor::new(
            format!("POST /v1 HTTP/1.1\r\n{raw}").into_bytes(),
        ))
        .map(|incoming| incoming.body)
    };
    assert_eq!(body("Content-Length: x\r\n\r\n"), Err(400));
    assert_eq!(body("Content-Length: -1\r\n\r\n"), Err(400));
    assert_eq!(body("Content-Length: 3\r\n\r\nab"), Err(400));
    assert_eq!(body("\r\nignored"), Ok(Vec::new()));
    let chunked = |raw: &str| body(&format!("Transfer-Encoding: CHUNKED\r\n\r\n{raw}"));
    assert_eq!(
        chunked("2 ;x\r\nab\r\n0\r\nx-t: 1\r\n\r\n"),
        Ok(b"ab".to_vec())
    );
    assert_eq!(chunked("2\r\nab\r\n"), Err(431));
    assert_eq!(chunked("2\r\na"), Err(400));
    assert_eq!(chunked("2\r\nabc\r\n0\r\n\r\n"), Err(400));
    assert_eq!(chunked("zz\r\n"), Err(400));
    assert_eq!(chunked("\r\n"), Err(400));
    assert_eq!(chunked("0\r\n"), Err(431));
    assert_eq!(chunked("1\r\na\r\n4000000\r\n"), Err(413));
    assert_eq!(body("Transfer-Encoding: identity\r\n\r\nab"), Err(501));
}

#[test]
fn the_token_is_looked_for_in_x_api_key_then_bearer_then_x_goog_api_key() {
    let token = RelayToken::mint().unwrap();
    let right = token.as_str();
    let found = |headers: &[(&str, String)]| {
        authorized(
            &Incoming {
                method: "GET".into(),
                target: "/".into(),
                headers: headers
                    .iter()
                    .map(|(name, value)| ((*name).to_owned(), value.clone()))
                    .collect(),
                body: Vec::new(),
            },
            &token,
        )
    };
    let bearer = ("authorization", format!("Bearer {right}"));
    let api = ("x-api-key", right.to_owned());
    let goog = ("x-goog-api-key", right.to_owned());
    assert_eq!(
        found(&[goog.clone(), bearer.clone(), api.clone()]),
        Some(KeyHeader::XApiKey)
    );
    assert_eq!(found(&[goog.clone(), bearer]), Some(KeyHeader::Bearer));
    assert_eq!(
        found(&[("x-api-key", "no".to_owned()), goog]),
        Some(KeyHeader::XGoogApiKey)
    );
    assert_eq!(
        found(&[("x-api-key", "no".to_owned()), api]),
        Some(KeyHeader::XApiKey)
    );
    for wrong in [
        ("authorization", format!("bearer {right}")),
        ("authorization", right.to_owned()),
        ("x-api-key", format!("Bearer {right}")),
        ("x-api-key", format!("{right}0")),
        ("cookie", right.to_owned()),
    ] {
        assert_eq!(found(std::slice::from_ref(&wrong)), None, "{wrong:?}");
    }
}

#[test]
fn a_target_stays_inside_the_base_path_through_every_decoding() {
    let base = upstream("https://api.example.test/v1").unwrap();
    let root = upstream("https://api.example.test").unwrap();
    for inside in [
        "/v1",
        "/v1/",
        "/v1?x=/..",
        "/v1/a..b",
        "/v1/...",
        "/v1/%zz%2",
        "/v1/%25252541",
    ] {
        assert_eq!(confined(inside, &base), Ok(()), "{inside}");
    }
    for outside in [
        "/v10",
        "/v1%2fa",
        "/",
        "/V1",
        "/v1/a\\..",
        "/v1/..",
        "/v1/%2525252541",
    ] {
        assert_eq!(confined(outside, &base), Err(404), "{outside}");
    }
    assert_eq!(confined("/anything", &root), Ok(()));
    assert_eq!(confined("/a/../b", &root), Err(404));
    let deep = |length: usize| upstream(&format!("https://a.test/{}", "a".repeat(length - 1)));
    assert!(deep(TARGET_BYTES_MAX / 2).is_ok());
    assert!(deep(TARGET_BYTES_MAX / 2 + 1).is_err());
}

/// What the harness is sent for a provider reply, and how the relaying ended.
fn relayed(reply: &[u8]) -> (Result<(), u16>, String) {
    let listener = kernel_processes::spawn_gate::bind_tcp_std(("127.0.0.1", 0)).unwrap();
    let mut near =
        kernel_processes::spawn_gate::connect_tcp_std(listener.local_addr().unwrap()).unwrap();
    let (mut far, _) = kernel_processes::spawn_gate::accept_tcp_std(&listener).unwrap();
    let outcome = relay_reply(&mut Cursor::new(reply.to_vec()), &mut far);
    drop(far);
    let mut sent = String::new();
    near.read_to_string(&mut sent).unwrap();
    (outcome, sent)
}

#[test]
fn a_reply_loses_interim_answers_and_the_headers_of_one_connection() {
    let (outcome, sent) = relayed(
        b"HTTP/1.1 100 Continue\r\n\r\nHTTP/2 201\r\nContent-Type:  t \r\nTransfer-Encoding: chunked\r\nCONNECTION: keep-alive\r\nbad name: x\r\n\r\nbody",
    );
    assert_eq!(outcome, Ok(()));
    assert_eq!(
        sent,
        "HTTP/1.1 201 Relay\r\nContent-Type:  t \r\nConnection: close\r\n\r\nbody"
    );
    let many = format!(
        "HTTP/1.1 200 OK\r\n{}\r\n",
        "x-a: v\r\n".repeat(HEADERS_MAX + 5)
    );
    assert_eq!(
        relayed(many.as_bytes()).1.matches("x-a: v").count(),
        HEADERS_MAX
    );
    for broken in [
        "",
        "HTTP/1.1 200 OK\r\n",
        "HTTP/1.1 200 OK\r\nno-colon\r\n\r\n",
        "HTTP/1.1 99 X\r\n\r\n",
        "HTTP/1.1 600 X\r\n\r\n",
        "HTTP/1.1  200\r\n\r\n",
        "ICY 200 OK\r\n\r\n",
        "HTTP/1.1 100 Continue\r\n\r\n",
    ] {
        assert_eq!(
            relayed(broken.as_bytes()),
            (Err(502), String::new()),
            "{broken:?}"
        );
    }
    let interim = "HTTP/1.1 100 Continue\r\n\r\n".repeat(HEADER_BYTES_MAX / 25 + 1);
    assert_eq!(
        relayed(format!("{interim}HTTP/1.1 200 OK\r\n\r\n").as_bytes()).0,
        Err(502)
    );
}

#[test]
fn a_caller_is_turned_away_when_every_slot_holds_the_token() {
    let (release, released) = mpsc::channel::<()>();
    let provider = Provider::start(move |_, stream| {
        let _ = released.recv_timeout(WAIT);
        let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n");
    });
    let relay = Relay::start(&provider.origin(), Arc::new(key())).unwrap();
    let head = format!(
        "POST /v1 HTTP/1.1\r\nx-api-key: {}\r\nContent-Length: 1\r\n\r\n",
        relay.token()
    );
    let held: Vec<TcpStream> = (0..CONNECTIONS_MAX)
        .map(|_| {
            let mut stream =
                kernel_processes::spawn_gate::connect_tcp_std(("127.0.0.1", relay.port())).unwrap();
            stream.write_all(head.as_bytes()).unwrap();
            stream
        })
        .collect();
    let deadline = Instant::now() + WAIT;
    while relay
        .door
        .shared
        .open()
        .iter()
        .filter(|open| open.authorized)
        .count()
        < CONNECTIONS_MAX
    {
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    }
    let mut extra =
        kernel_processes::spawn_gate::connect_tcp_std(("127.0.0.1", relay.port())).unwrap();
    extra.set_read_timeout(Some(WAIT)).unwrap();
    let mut reply = String::new();
    extra.read_to_string(&mut reply).unwrap();
    assert!(reply.starts_with("HTTP/1.1 503 Relay\r\n"), "{reply}");
    assert!(
        reply.ends_with("{\"error\":\"agents_key_relay_503\"}"),
        "{reply}"
    );
    drop((held, release));
}

#[test]
fn curl_is_started_with_no_setting_of_its_own_or_of_the_user() {
    let command = upstream_command(&upstream("http://127.0.0.1:9").unwrap());
    let args: Vec<&OsStr> = command.get_args().collect();
    assert_eq!(
        args,
        [
            "-q",
            "--silent",
            "--no-buffer",
            "--include",
            "--globoff",
            "--proto",
            "=http",
            "--max-redirs",
            "0",
            "--connect-timeout",
            "15",
            "--max-time",
            "1800",
            "--config",
            "-"
        ]
    );
    assert_eq!(command.get_program(), "/usr/bin/curl");
    assert_eq!(command.get_current_dir(), Some(Path::new("/")));
    assert_eq!(
        command.get_envs().collect::<Vec<_>>(),
        [(OsStr::new("PATH"), Some(OsStr::new("/usr/bin:/bin")))]
    );
}

/// Says back the line it was sent, then far more than a socket holds.
#[cfg(target_os = "macos")]
struct Echo;

#[cfg(target_os = "macos")]
impl Serves for Echo {
    fn answer(
        &self,
        reader: &mut BufReader<Harness>,
        caller: &mut Harness,
        _: &Slot,
    ) -> Result<(), Refused> {
        let mut line = String::new();
        reader.read_line(&mut line).map_err(|_| 400)?;
        caller.write_all(line.as_bytes()).map_err(|_| 400)?;
        caller.write_all(&vec![7; 8 << 20]).map_err(|_| 400)?;
        Ok(())
    }
}

/// Waits a while on `far`, which hears nothing and no close: the other end is by then inside
/// its own wait. Input: a socket nothing is due on.
#[cfg(target_os = "macos")]
fn quiet(mut far: &TcpStream) {
    use std::io::Read;
    far.set_read_timeout(Some(Duration::from_millis(100)))
        .unwrap();
    let heard = far.read(&mut [0_u8; 1]).map_err(|error| error.kind());
    assert_eq!(heard, Err(std::io::ErrorKind::WouldBlock));
    far.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
}

/// A program that reads the record of a caller's connection while a process closes its copy
/// makes every waiting read and write of it fail. The request is still read and answered.
#[cfg(target_os = "macos")]
#[test]
fn a_caller_another_program_looked_at_is_still_answered() {
    let listener = kernel_processes::spawn_gate::bind_tcp_std(("127.0.0.1", 0)).unwrap();
    let at = listener.local_addr().unwrap();
    let mut far = kernel_processes::spawn_gate::connect_tcp_std(at).unwrap();
    let (held, _) = kernel_processes::spawn_gate::accept_tcp_std(&listener).unwrap();
    assert_eq!(
        kernel_sandbox::marked::mark_closing(&held),
        Some(rustix::io::Errno::BADF.raw_os_error())
    );
    let shared = Arc::new(Shared {
        serves: Arc::new(Echo),
        connections: Connections::of(1),
        workers: Mutex::default(),
        stop: AtomicBool::new(false),
    });
    Doorway::new(&shared).admit(held);
    far.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    quiet(&far);
    far.write_all(b"asked\n").unwrap();
    let mut got = Vec::new();
    far.read_to_end(&mut got).unwrap();
    assert!(
        got.len() == 6 + (8 << 20),
        "{}",
        String::from_utf8_lossy(&got[..got.len().min(200)])
    );
    held_workers(&shared);
}

#[cfg(target_os = "macos")]
fn held_workers(shared: &Shared) {
    for worker in held(&shared.workers).drain(..) {
        worker.join().unwrap();
    }
}

#[test]
fn a_request_with_no_curl_is_told_to_install_it() {
    let none = tempfile::tempdir().unwrap();
    let mut command = std::process::Command::new(none.path().join("curl"));
    let refused = Curl::configured(&mut command, &[], |_| Some(Vec::new()));
    assert_eq!(refused.err(), Some(Refused::Said(502, CURL_ABSENT)));
}
