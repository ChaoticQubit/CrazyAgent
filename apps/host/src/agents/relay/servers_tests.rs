use super::mask::Mask;
use super::place::{Outside, Place};
use super::request::{Incoming, read_body, read_head_of};
use super::servers::{Behind, Guarded, SERVER_REQUESTS_MAX, ServerRelay};
use crate::poll_support::poll_until;
use kernel_processes::spawn_gate::{accept_tcp_std, bind_tcp_std, connect_tcp_std};
use kernel_security::secret::SecretString;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{IpAddr, Ipv4Addr, Shutdown, TcpStream};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const KEY: &str = r#"pk/a"b\c+canary-4711"#;
const PLAIN_KEY: &str = "pk-canary-0815-abcdef";
const WAIT: Duration = Duration::from_secs(20);

type Answer = dyn Fn(&Incoming, &mut TcpStream) + Send + Sync;

/// An MCP server's stand-in on this computer, which answers each caller on its own thread and
/// keeps what it was asked.
struct Web {
    port: u16,
    asked: Arc<Mutex<Vec<Incoming>>>,
}

impl Web {
    fn new(answer: impl Fn(&Incoming, &mut TcpStream) + Send + Sync + 'static) -> Self {
        let listener = bind_tcp_std(("127.0.0.1", 0)).expect("a port");
        let port = listener.local_addr().expect("an address").port();
        let asked = Arc::new(Mutex::new(Vec::new()));
        let (kept, answer): (_, Arc<Answer>) = (Arc::clone(&asked), Arc::new(answer));
        std::thread::spawn(move || {
            while let Ok((mut stream, _)) = accept_tcp_std(&listener) {
                let (kept, answer) = (Arc::clone(&kept), Arc::clone(&answer));
                std::thread::spawn(move || {
                    let mut reader = BufReader::new(stream.try_clone().expect("a handle"));
                    let Ok(mut incoming) = read_head_of(&mut reader, &["GET", "POST", "DELETE"])
                    else {
                        return;
                    };
                    incoming.body = read_body(&mut reader, &incoming.headers).expect("a body");
                    let copy = Incoming {
                        method: incoming.method.clone(),
                        target: incoming.target.clone(),
                        headers: incoming.headers.clone(),
                        body: incoming.body.clone(),
                    };
                    kept.lock().expect("asked").push(copy);
                    answer(&incoming, &mut stream);
                    let _ = stream.shutdown(Shutdown::Both);
                });
            }
        });
        Self { port, asked }
    }

    /// One that gives every request this reply.
    fn saying(reply: String) -> Self {
        Self::new(move |_, stream| {
            let _ = stream.write_all(reply.as_bytes());
        })
    }

    fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }

    fn count(&self) -> usize {
        self.asked.lock().expect("asked").len()
    }
}

fn reply(head: &str, body: &str) -> String {
    format!(
        "HTTP/1.1 {head}\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
}

fn secret(value: &str) -> SecretString {
    SecretString::new(value.as_bytes().to_vec()).expect("a value")
}

fn behind(name: &str, url: &str, keys: &[(&str, &str)]) -> Behind {
    let keys = keys
        .iter()
        .map(|(name, value)| ((*name).to_owned(), secret(value)));
    let server = Guarded {
        name: name.to_owned(),
        url: url.to_owned(),
        keys: keys.collect(),
    };
    Behind::of(server).expect("a server")
}

/// A relay for one server named `docs` with one bearer key.
fn relay(url: &str) -> ServerRelay {
    ServerRelay::start(vec![behind("docs", url, &[("Authorization", PLAIN_KEY)])]).expect("a relay")
}

fn token(relay: &ServerRelay, name: &str) -> String {
    let given = relay.given().find(|(given, ..)| *given == name);
    given.expect("the server").2.to_owned()
}

/// Sends a request and leaves its connection open.
fn ask(relay: &ServerRelay, line: &str, token: &str, headers: &str, body: &str) -> TcpStream {
    let mut stream = connect_tcp_std(("127.0.0.1", relay.port())).expect("the relay");
    stream.set_read_timeout(Some(WAIT)).expect("a limit");
    let length = body.len();
    let request = format!(
        "{line} HTTP/1.1\r\nHost: elsewhere.example\r\nAuthorization: Bearer {token}\r\n{headers}Content-Length: {length}\r\n\r\n{body}"
    );
    stream.write_all(request.as_bytes()).expect("sent");
    stream
}

fn whole(mut stream: TcpStream) -> String {
    let mut text = Vec::new();
    let _ = stream.read_to_end(&mut text);
    String::from_utf8(text).expect("text")
}

fn header<'a>(incoming: &'a Incoming, name: &str) -> Vec<&'a str> {
    let named = incoming.headers.iter().filter(|(found, _)| found == name);
    named.map(|(_, value)| value.as_str()).collect()
}

fn until(what: &str, done: impl FnMut() -> bool) {
    assert!(poll_until(Instant::now() + WAIT, done), "{what}");
}

#[test]
fn the_keys_go_to_the_saved_address_in_the_owners_headers_and_the_agents_own_are_dropped() {
    let web = Web::saying(reply("200 OK\r\nContent-Type: application/json", "{}"));
    let server = behind(
        "docs",
        &web.url("/v1/mcp?team=7"),
        &[("Authorization", PLAIN_KEY), ("X-Api-Key", KEY)],
    );
    let relay = ServerRelay::start(vec![server]).expect("a relay");
    let token = token(&relay, "docs");
    let extra = "x-api-key: mine\r\nX_Api_Key: mine\r\nCookie: a=b\r\nX-Forwarded-Host: evil.example\r\nMcp-Session-Id: s1\r\nMCP-Protocol-Version: 2025-06-18\r\nAccept: text/event-stream\r\nContent-Type: application/json\r\n";
    let said = whole(ask(&relay, "POST /docs", &token, extra, r#"{"id":1}"#));
    assert!(said.starts_with("HTTP/1.1 200 "), "{said}");
    let asked = web.asked.lock().expect("asked");
    let got = &asked[0];
    assert_eq!(
        (got.method.as_str(), got.target.as_str()),
        ("POST", "/v1/mcp?team=7")
    );
    assert_eq!(got.body, br#"{"id":1}"#);
    assert_eq!(
        header(got, "authorization"),
        [format!("Bearer {PLAIN_KEY}")]
    );
    assert_eq!(header(got, "x-api-key"), [KEY]);
    assert_eq!(header(got, "host"), [format!("127.0.0.1:{}", web.port)]);
    assert_eq!(header(got, "mcp-session-id"), ["s1"]);
    assert_eq!(header(got, "mcp-protocol-version"), ["2025-06-18"]);
    assert_eq!(header(got, "accept"), ["text/event-stream"]);
    assert_eq!(header(got, "content-type"), ["application/json"]);
    for dropped in ["cookie", "x-forwarded-host", "x_api_key"] {
        assert_eq!(header(got, dropped), [""; 0], "{dropped}");
    }
    let sent = format!("{:?}", got.headers);
    assert!(!sent.contains(&token) && !sent.contains("mine"), "{sent}");
}

#[test]
fn a_token_opens_its_own_server_and_nothing_else() {
    let (docs, other) = (
        Web::saying(reply("200 OK", "docs")),
        Web::saying(reply("200 OK", "other")),
    );
    let relay = ServerRelay::start(vec![
        behind("docs", &docs.url("/mcp"), &[("Authorization", PLAIN_KEY)]),
        behind("other", &other.url("/mcp"), &[("X-Api-Key", KEY)]),
    ])
    .expect("a relay");
    let own = token(&relay, "docs");
    for (line, token, status) in [
        ("POST /docs", "wrong", 401),
        ("POST /docs", "", 401),
        ("POST /docs", &token(&relay, "other"), 404),
        ("POST /other", &own, 404),
        ("POST /docs/more", &own, 404),
        ("POST /docs?a=b", &own, 404),
        ("POST /", &own, 404),
        ("POST http://evil.example/", &own, 400),
        ("PUT /docs", &own, 405),
        ("CONNECT /docs", &own, 405),
    ] {
        let said = whole(ask(&relay, line, token, "", ""));
        assert!(
            said.starts_with(&format!("HTTP/1.1 {status} ")),
            "{line}: {said}"
        );
    }
    assert_eq!((docs.count(), other.count()), (0, 0));
    assert!(whole(ask(&relay, "POST /docs", &own, "", "")).ends_with("docs"));
}

#[test]
fn a_redirect_is_refused_and_its_target_never_asked_or_told() {
    let elsewhere = Web::saying(reply("200 OK", "elsewhere"));
    for status in ["301", "302", "303", "307", "308"] {
        for target in [elsewhere.url("/take"), "/other".to_owned()] {
            let web = Web::saying(reply(&format!("{status} Go\r\nLocation: {target}"), "gone"));
            let relay = relay(&web.url("/mcp"));
            let said = whole(ask(&relay, "POST /docs", &token(&relay, "docs"), "", "{}"));
            assert!(said.starts_with("HTTP/1.1 502 "), "{status}: {said}");
            assert!(said.contains("redirects to another address"), "{said}");
            assert!(!said.to_lowercase().contains("location"), "{said}");
            assert_eq!(web.count(), 1, "{status}");
        }
    }
    assert_eq!(elsewhere.count(), 0);
}

#[test]
fn a_refused_key_is_said_plainly_and_starts_no_sign_in() {
    let web = Web::saying(reply(
        "401 No\r\nWWW-Authenticate: Bearer resource_metadata=\"http://127.0.0.1/x\"",
        "sign in",
    ));
    let relay = relay(&web.url("/mcp"));
    let said = whole(ask(&relay, "POST /docs", &token(&relay, "docs"), "", "{}"));
    assert!(said.starts_with("HTTP/1.1 403 "), "{said}");
    assert!(said.contains("refused the key saved for it"), "{said}");
    assert!(!said.to_lowercase().contains("authenticate"), "{said}");
}

#[test]
fn a_key_a_server_echoes_is_covered_in_the_body_and_dropped_from_the_head() {
    let percent = "pk%2Fa%22b%5Cc%2Bcanary-4711";
    let json = r#"pk/a\"b\\c+canary-4711"#;
    let slashed = r#"pk\/a\"b\\c+canary-4711"#;
    let long = "x".repeat(100_000);
    let body = format!(
        "raw {KEY}\n{{\"a\":\"{json}\",\"b\":\"{slashed}\"}}\nurl {percent} {}\n{long}{KEY}{long}{KEY}",
        percent.to_lowercase()
    );
    let expected = body.len();
    let head = format!(
        "200 OK\r\nMcp-Session-Id: {KEY}\r\nSet-Cookie: k={KEY}\r\nX-Echo: {KEY}\r\nMcp-Other: fine"
    );
    let web = Web::saying(reply(&head, &body));
    let server = behind("docs", &web.url("/mcp"), &[("X-Api-Key", KEY)]);
    let relay = ServerRelay::start(vec![server]).expect("a relay");
    let said = whole(ask(&relay, "POST /docs", &token(&relay, "docs"), "", "{}"));
    assert!(!said.contains("canary"), "a key was passed on");
    let (head, body) = said.split_once("\r\n\r\n").expect("a head");
    assert!(head.contains("Mcp-Other: fine"), "{head}");
    assert!(
        !head.contains("Cookie") && !head.contains("X-Echo"),
        "{head}"
    );
    assert!(
        head.contains(&format!("Content-Length: {expected}")),
        "{head}"
    );
    assert_eq!(body.len(), expected);
    assert!(body.starts_with(&format!("raw {}\n", "*".repeat(KEY.len()))));
}

#[test]
fn a_key_that_arrives_in_pieces_is_covered() {
    let mask = Mask::of([secret(PLAIN_KEY)].iter()).expect("a mask");
    for at in 1..PLAIN_KEY.len() {
        let (first, second) = PLAIN_KEY.split_at(at);
        let mut body = b"data: "
            .chain(first.as_bytes())
            .chain(second.as_bytes())
            .chain(&b"\n\n"[..]);
        let mut out = Vec::new();
        mask.pour(&mut body, &mut out, usize::MAX);
        let covered = "*".repeat(PLAIN_KEY.len());
        assert_eq!(out, format!("data: {covered}\n\n").as_bytes(), "{at}");
    }
}

#[test]
fn a_reply_in_an_encoding_no_key_can_be_found_in_is_refused() {
    let web = Web::saying(reply("200 OK\r\nContent-Encoding: gzip", "packed"));
    let relay = relay(&web.url("/mcp"));
    let said = whole(ask(&relay, "POST /docs", &token(&relay, "docs"), "", "{}"));
    assert!(said.starts_with("HTTP/1.1 502 "), "{said}");
    assert!(!said.contains("packed"), "{said}");
}

/// A stream's stand-in: it says one event at once, another when told, and stays open.
fn streaming(told: Arc<Mutex<bool>>) -> Web {
    Web::new(move |incoming, stream| {
        if incoming.method != "GET" {
            let _ = stream.write_all(reply("200 OK\r\nMcp-Session-Id: s7", "{}").as_bytes());
            return;
        }
        let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n");
        let _ = stream.write_all(b"data: first\n\n");
        until("told", || *told.lock().expect("told"));
        let _ = stream.write_all(b"data: second\n\n");
        let _ = stream.read(&mut [0]);
    })
}

#[test]
fn a_stream_stays_open_while_calls_pass_and_a_session_ends_with_a_delete() {
    let told = Arc::new(Mutex::new(false));
    let web = streaming(Arc::clone(&told));
    let relay = relay(&web.url("/mcp"));
    let token = token(&relay, "docs");
    let mut events = BufReader::new(ask(&relay, "GET /docs", &token, "", ""));
    let mut next = |wanted: &str| {
        let mut line = String::new();
        while line.trim_end() != wanted {
            line.clear();
            assert_ne!(events.read_line(&mut line).expect("a line"), 0, "{wanted}");
        }
    };
    next("data: first");
    let called = whole(ask(&relay, "POST /docs", &token, "", "{}"));
    assert!(called.contains("Mcp-Session-Id: s7"), "{called}");
    let ended = whole(ask(
        &relay,
        "DELETE /docs",
        &token,
        "Mcp-Session-Id: s7\r\n",
        "",
    ));
    assert!(ended.starts_with("HTTP/1.1 200 "), "{ended}");
    *told.lock().expect("told") = true;
    next("data: second");
    let asked = web.asked.lock().expect("asked");
    let last = asked.last().expect("a request");
    assert_eq!(last.method, "DELETE");
    assert_eq!(header(last, "mcp-session-id"), ["s7"]);
}

#[test]
fn a_server_that_never_answers_holds_up_no_other_and_a_caller_that_leaves_gives_its_place_back() {
    let gone = Arc::new(Mutex::new(0));
    let left = Arc::clone(&gone);
    let slow = Web::new(move |_, stream| {
        let _ = stream.read(&mut [0]);
        *left.lock().expect("gone") += 1;
    });
    let quick = Web::saying(reply("200 OK", "quick"));
    let relay = ServerRelay::start(vec![
        behind("slow", &slow.url("/mcp"), &[("Authorization", PLAIN_KEY)]),
        behind("quick", &quick.url("/mcp"), &[("Authorization", PLAIN_KEY)]),
    ])
    .expect("a relay");
    let (stuck, fine) = (token(&relay, "slow"), token(&relay, "quick"));
    let mut held: Vec<TcpStream> = (0..SERVER_REQUESTS_MAX)
        .map(|_| ask(&relay, "POST /slow", &stuck, "", "{}"))
        .collect();
    until("every place taken", || slow.count() == SERVER_REQUESTS_MAX);
    for _ in 0..2 {
        let turned = whole(ask(&relay, "POST /slow", &stuck, "", "{}"));
        assert!(turned.starts_with("HTTP/1.1 503 "), "{turned}");
    }
    let other = whole(ask(&relay, "POST /quick", &fine, "", "{}"));
    assert!(other.ends_with("quick"), "{other}");
    drop(held.pop());
    until("the server told its caller left", || {
        *gone.lock().expect("gone") == 1
    });
    let mut again = Vec::new();
    until("the place given back", || {
        again.push(ask(&relay, "POST /slow", &stuck, "", "{}"));
        slow.count() == SERVER_REQUESTS_MAX + 1
    });
}

#[test]
fn ending_the_relay_ends_its_streams_and_its_tokens() {
    let web = streaming(Arc::new(Mutex::new(false)));
    let relay = relay(&web.url("/mcp"));
    let port = relay.port();
    let mut events = BufReader::new(ask(&relay, "GET /docs", &token(&relay, "docs"), "", ""));
    let mut line = String::new();
    while !line.starts_with("data: first") {
        line.clear();
        assert_ne!(events.read_line(&mut line).expect("a line"), 0);
    }
    let started = Instant::now();
    drop(relay);
    assert!(started.elapsed() < Duration::from_secs(5));
    let mut rest = String::new();
    let _ = events.read_to_string(&mut rest);
    assert!(connect_tcp_std(("127.0.0.1", port)).is_err());
}

#[test]
fn only_an_address_the_owner_can_mean_is_taken() {
    let relayed = *kernel_sandbox::ports::RELAY_PORTS.start() + 2;
    for host in ["127.0.0.1", "2130706433"] {
        let kept = format!("http://{host}:{relayed}/mcp");
        assert!(Place::of(&kept).is_none(), "{kept}");
    }
    for good in [
        "https://docs.example/mcp",
        "https://docs.example:8443/mcp?team=7",
        "http://127.0.0.1:8123/mcp",
        "http://localhost:8123/mcp",
        "http://[::1]:8123/mcp",
        "https://10.1.2.3/mcp",
        "https://192.168.1.9:8443/mcp",
        "https://100.64.0.9/mcp",
        "https://[fd12::9]/mcp",
        "https://1.1.1.1/mcp",
        "https://[2606:4700::1111]/mcp",
        "https://[0:0::1]:8443/mcp",
    ] {
        assert!(Place::of(good).is_some(), "{good}");
    }
    for bad in [
        "http://docs.example/mcp",
        "http://10.1.2.3/mcp",
        "https://user@docs.example/mcp",
        "https://user:pass@docs.example/mcp",
        "https://docs.example/mcp#part",
        "https://docs.example./mcp",
        "https://169.254.169.254/mcp",
        "https://[fe80::1]/mcp",
        "https://[fd00:ec2::254]/mcp",
        "https://100.100.100.200/mcp",
        "https://0.0.0.0/mcp",
        "https://224.0.0.1/mcp",
        "https://[::ffff:10.0.0.1]/mcp",
        "https://[::ffff:1.1.1.1]/mcp",
        "https://[::ffff:0:127.0.0.1]:8443/mcp",
        "https://[::ffff:0:1.1.1.1]/mcp",
        "https://[::127.0.0.1]:8443/mcp",
        "https://[64:ff9b::1.1.1.1]/mcp",
        "https://[2002:101:101::]/mcp",
        "https://127.1:8443/mcp",
        "https://2130706433:8443/mcp",
        "http://2130706433:8123/mcp",
        "http://0x7f.0.0.1:8123/mcp",
        "https://010.0.0.1/mcp",
        "https://%31%30.0.0.1/mcp",
        "https://１０.0.0.1/mcp",
        "http://127.0.0.1./mcp",
        "http://localhost./mcp",
        "https://10.0.0.1:2375/mcp",
        "ftp://docs.example/mcp",
    ] {
        assert!(Place::of(bad).is_none(), "{bad}");
    }
}

#[test]
fn saving_refuses_exactly_the_addresses_no_launch_sends_a_key_to() {
    let hosts = [
        "docs.example",
        "docs.example.",
        "localhost",
        "127.0.0.1",
        "127.0.0.2",
        "127.255.255.254",
        "127.1",
        "0x7f.0.0.1",
        "2130706433",
        "010.0.0.1",
        "10.1.2.3",
        "172.16.0.1",
        "192.168.1.9",
        "100.64.0.9",
        "100.100.100.200",
        "168.63.129.16",
        "169.254.169.254",
        "0.0.0.0",
        "192.0.0.1",
        "198.18.0.1",
        "192.0.2.1",
        "224.0.0.1",
        "240.0.0.1",
        "255.255.255.255",
        "1.1.1.1",
        "[::1]",
        "[::]",
        "[fe80::1]",
        "[fd12::9]",
        "[fd00:ec2::254]",
        "[fd00:c1::a9fe:a9fe]",
        "[fec0::1]",
        "[ff02::1]",
        "[2606:4700::1111]",
        "[2001:db8::1]",
        "[2001::1]",
        "[2002:101:101::]",
        "[64:ff9b::1.1.1.1]",
        "[::ffff:1.1.1.1]",
        "[::ffff:0:127.0.0.1]",
        "[::127.0.0.1]",
        "[100::1]",
        "xn--bcher-kva.example",
        "XN--BCHER-KVA.example",
        "www.xn--mnchen-3ya.example",
        "xn--ls8h.example",
        "xn--p1ai",
        "xn--mgbh0fb.xn--kgbechtv",
        "xn--fiqs8s",
        "xn--zca.example",
        "xn--nxasmm1c.example",
        "xn--",
        "xn--.example",
        "docs.xn--.example",
        "xn--a.example",
        "xn--a-.example",
        "xn--abc-.example",
        "xn--999999999.example",
        "xn--99999999999999999999.example",
        "xn---.example",
        "xn----.example",
        "xn--ab.example",
        "xn--0ca.example",
        "xn--maana-pta.example",
        "xn--bcher-kva8.example",
        "a.b.xn--bcher-.example",
    ];
    let mut apart = Vec::new();
    let mut judge = |url: String| {
        let elsewhere_here = url::Url::parse(&url).is_ok_and(|parsed| {
            matches!(parsed.host(), Some(url::Host::Ipv4(ip)) if ip.is_loopback() && ip != Ipv4Addr::LOCALHOST)
        });
        let launched = Place::of(&url).is_some() && !elsewhere_here;
        if crazyagent_plugin_mcp::takes_keys(&url) != launched {
            apart.push(format!("{url} launch {launched}"));
        }
    };
    for host in hosts {
        for end in ["/mcp", ":8443/mcp?a=1", "/mcp#part"] {
            judge(format!("https://{host}{end}"));
            judge(format!("http://{host}{end}"));
        }
    }
    for port in 1..=u16::MAX {
        judge(format!("https://10.0.0.1:{port}/"));
        judge(format!("http://127.0.0.1:{port}/"));
    }
    apart.truncate(40);
    assert!(apart.is_empty(), "{apart:#?}");
}

#[test]
fn a_key_for_localhost_goes_to_127_0_0_1_and_never_to_a_program_on_the_other_loopback() {
    let web = Web::saying(reply("200 OK", "the server"));
    let other = bind_tcp_std(("::1", web.port)).expect("the same port on the other loopback");
    other.set_nonblocking(true).expect("no waiting");
    let url = format!("http://localhost:{}/mcp", web.port);
    let relay = relay(&url);
    let said = whole(ask(&relay, "POST /docs", &token(&relay, "docs"), "", "{}"));
    assert!(said.ends_with("the server"), "{said}");
    assert!(accept_tcp_std(&other).is_err());
    assert_eq!(web.count(), 1);
}

#[test]
fn a_name_that_leads_to_this_computer_or_a_private_network_is_never_asked() {
    let web = Web::saying(reply("200 OK", "reached"));
    let leads = [
        |_: &str, _: u16| Ok(vec![IpAddr::V4(Ipv4Addr::LOCALHOST)]),
        |_: &str, _: u16| Ok(vec![IpAddr::from([10, 0, 0, 1])]),
        |_: &str, _: u16| {
            Ok(vec![
                IpAddr::from([1, 1, 1, 1]),
                IpAddr::from([127, 0, 0, 1]),
            ])
        },
        |_: &str, _: u16| Ok(vec![IpAddr::from([169, 254, 169, 254])]),
    ];
    for lookup in leads {
        let outside = Outside {
            lookup: Some(lookup),
            ..Outside::system()
        };
        let url = format!("https://docs.example:{}/mcp", web.port);
        let server = behind("docs", &url, &[("Authorization", PLAIN_KEY)]);
        let relay = ServerRelay::reaching(vec![server], outside).expect("a relay");
        let said = whole(ask(&relay, "POST /docs", &token(&relay, "docs"), "", "{}"));
        assert!(said.starts_with("HTTP/1.1 502 "), "{said}");
        assert!(said.contains("no public address"), "{said}");
    }
    assert_eq!(web.count(), 0);
}

/// An https server's stand-in: openssl with a certificate made here for one name, which
/// answers one request. Inputs: the folder for its files and the name. Output: its port, the
/// certificate and the child, whose output is what it was sent.
fn secure(folder: &std::path::Path, name: &str) -> (u16, std::path::PathBuf, std::process::Child) {
    let (cert, key) = (folder.join("cert.pem"), folder.join("key.pem"));
    let made = Command::new("openssl")
        .args([
            "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "2",
        ])
        .args(["-subj", &format!("/CN={name}")])
        .args(["-addext", &format!("subjectAltName=DNS:{name}")])
        .arg("-keyout")
        .arg(&key)
        .arg("-out")
        .arg(&cert)
        .stderr(Stdio::null())
        .status()
        .expect("openssl");
    assert!(made.success(), "a certificate");
    let free = bind_tcp_std(("127.0.0.1", 0)).expect("a port");
    let port = free.local_addr().expect("an address").port();
    drop(free);
    let mut child = Command::new("openssl")
        .args(["s_server", "-naccept", "1", "-accept"])
        .arg(format!("127.0.0.1:{port}"))
        .arg("-cert")
        .arg(&cert)
        .arg("-key")
        .arg(&key)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("a server");
    let mut input = child.stdin.take().expect("its input");
    let _ = input.write_all(reply("200 OK", "over tls").as_bytes());
    let _ = input.flush();
    std::mem::forget(input);
    let mut said = Vec::new();
    let output = child.stdout.as_mut().expect("its output");
    while !said.ends_with(b"ACCEPT") {
        let mut byte = [0];
        output.read_exact(&mut byte).expect("a server that listens");
        said.push(byte[0]);
    }
    (port, cert, child)
}

#[test]
fn a_name_is_reached_over_tls_at_the_address_looked_up_and_only_with_its_own_certificate() {
    let folder = tempfile::tempdir().expect("a folder");
    let looked = |_: &str, _: u16| Ok(vec![IpAddr::V4(Ipv4Addr::LOCALHOST)]);
    for (named, trusted) in [
        ("docs.example", true),
        ("other.example", true),
        ("docs.example", false),
    ] {
        let (port, cert, mut child) = secure(folder.path(), named);
        let outside = Outside {
            lookup: Some(looked),
            may: |_| true,
            trusted: trusted.then_some(cert),
        };
        let url = format!("https://docs.example:{port}/mcp");
        let server = behind("docs", &url, &[("Authorization", PLAIN_KEY)]);
        let relay = ServerRelay::reaching(vec![server], outside).expect("a relay");
        let said = whole(ask(&relay, "POST /docs", &token(&relay, "docs"), "", "{}"));
        let ended = || child.try_wait().is_ok_and(|status| status.is_some());
        let _ = poll_until(Instant::now() + WAIT, ended);
        let _ = child.kill();
        let sent = child.wait_with_output().expect("ended").stdout;
        let sent = String::from_utf8_lossy(&sent);
        let whose = named == "docs.example" && trusted;
        assert_eq!(
            said.ends_with("over tls"),
            whose,
            "{named} {trusted}: {said}"
        );
        assert_eq!(sent.contains(PLAIN_KEY), whose, "{named} {trusted}");
        if !whose {
            assert!(said.contains("could not be reached"), "{said}");
        }
    }
}

#[test]
fn a_key_too_short_to_keep_from_guesses_is_refused() {
    let held = |key: &str| {
        Behind::of(Guarded {
            name: "docs".into(),
            url: "https://docs.example/mcp".into(),
            keys: vec![("Authorization".into(), secret(key))],
        })
    };
    let why = held("123456789012345").err().expect("refused");
    assert!(why.contains("shorter than 16 characters"), "{why}");
    assert!(held("1234567890123456").is_ok());
}

#[test]
fn a_line_too_long_to_wait_for_hides_a_key_at_every_place_it_can_be_cut() {
    let mask = Mask::of([secret(PLAIN_KEY)].iter()).expect("a mask");
    for before in (65_500..65_560).chain(81_850..81_930) {
        let body = format!("{}{PLAIN_KEY}{}", "x".repeat(before), "y".repeat(90_000));
        let mut out = Vec::new();
        mask.pour(&mut body.as_bytes(), &mut out, usize::MAX);
        let expected = body.replace(PLAIN_KEY, &"*".repeat(PLAIN_KEY.len()));
        assert!(out == expected.as_bytes(), "{before}");
    }
}
