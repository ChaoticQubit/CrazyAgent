use super::*;
use kernel_security::error::StoreError;
use kernel_security::net::{CaptureRules, Egress, Method, Request, Requests};
use kernel_security::secret::SecretString;
use kernel_security::secrets::{Handles, Scopes, Secrets};
use kernel_security::store::{SecretRef, Store};
use std::sync::Mutex;

/// The host table of the allowlist rows.
const HOSTS: &[(&str, &[&str])] = &[
    (
        "github",
        &["github.com", "api.github.com", "ghe.example:8443"],
    ),
    ("local", &["127.0.0.1:8080", "[::1]:9000"]),
];

#[test]
fn a_host_outside_the_allowlist_is_refused() {
    let egress = Curl::with_hosts(HOSTS);
    let refused = Err(StoreError::code("net_host_refused"));
    assert_eq!(egress.allows("github", "https", "github.com", 443), Ok(()));
    assert_eq!(
        egress.allows("github", "https", "ghe.example", 8443),
        Ok(())
    );
    assert_eq!(egress.allows("local", "http", "127.0.0.1", 8080), Ok(()));
    assert_eq!(egress.allows("local", "http", "[::1]", 9000), Ok(()));
    assert_eq!(egress.allows("local", "http", "::1", 9000), refused);
    assert_eq!(
        egress.allows("github", "https", "evil.example", 443),
        refused
    );
    assert_eq!(
        egress.allows("github", "https", "github.com", 8443),
        refused
    );
    assert_eq!(
        egress.allows("github", "https", "ghe.example", 443),
        refused
    );
    assert_eq!(egress.allows("local", "https", "github.com", 443), refused);
    assert_eq!(egress.allows("notes", "https", "github.com", 443), refused);
    assert_eq!(egress.allows("local", "http", "127.0.0.1", 9090), refused);
}

/// A store these rows never open: their requests carry no secret, or only a held one.
struct Unopened;

impl Store for Unopened {
    fn put(&self, _: &str, _: &str, _: &SecretString) -> Result<SecretRef, StoreError> {
        unreachable!("a request with no stored secret needs no store call")
    }

    fn get(&self, _: &SecretRef) -> Result<SecretString, StoreError> {
        unreachable!("a request with no stored secret needs no store call")
    }

    fn delete(&self, _: &SecretRef) -> Result<(), StoreError> {
        unreachable!("a request with no stored secret needs no store call")
    }

    fn git_credential_helper(&self, _: &SecretRef, _: &str) -> Result<String, StoreError> {
        unreachable!("a request with no stored secret needs no store call")
    }
}

#[test]
fn a_reply_header_other_than_the_scopes_is_refused_before_curl() {
    let scopes = Scopes::new(&[("github", "github")]).unwrap();
    let handles = Mutex::new(Handles::new());
    let secrets = Secrets::for_request(
        &Unopened,
        "dev.crazyagent.e0123456789ab",
        &scopes,
        &handles,
        None,
    );
    let rules = CaptureRules::new(&[]).unwrap();
    let egress = Curl::with_hosts(&[("github", &["127.0.0.1:9"])]);
    let requests = Requests::new(&secrets, &egress, &rules);
    let refused = requests.request(
        "github",
        Request {
            method: Method::Get,
            url: "http://127.0.0.1:9/v1".to_owned(),
            headers: Vec::new(),
            bearer: None,
            form: Vec::new(),
            secret_form: Vec::new(),
            secret_headers: Vec::new(),
            json: None,
            reply_headers: vec!["X-OAuth-Scopes".to_owned(), "set-cookie".to_owned()],
            capture: Vec::new(),
        },
    );
    assert_eq!(
        refused,
        Err(StoreError::code("net_reply_header_unsupported"))
    );
}

/// A stand-in for curl: a shell that reads its whole config from stdin, then prints the
/// given output and exits with the given code. Inputs: the output and the exit code.
/// Output: the command, piped as [`exchange`] expects.
#[cfg(unix)]
fn stand_in(output: &str, exit: u8) -> Command {
    let mut command = Command::new("/bin/sh");
    command
        .args([
            "-c",
            "cat >/dev/null; printf '%s' \"$1\"; exit \"$2\"",
            "sh",
        ])
        .args([output, &exit.to_string()])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    command
}

#[cfg(unix)]
#[test]
fn an_exchange_reads_the_body_scopes_and_status() {
    let reply = exchange(
        stand_in("hello\nrepo, read:org\n201", 0),
        b"url = x\n".to_vec(),
    )
    .unwrap();
    assert_eq!(reply.status, 201);
    assert_eq!(reply.body, b"hello");
    assert_eq!(
        reply.scopes,
        Some(vec!["repo".to_owned(), "read:org".to_owned()])
    );
}

#[cfg(unix)]
#[test]
fn an_exchange_whose_output_is_not_a_reply_is_reply_invalid() {
    for output in ["no status", "body\n\n99", "body\n\nabc"] {
        assert_eq!(
            exchange(stand_in(output, 0), b"url = x\n".to_vec()).err(),
            Some(ExchangeError::ReplyInvalid),
            "{output:?}"
        );
    }
}

#[cfg(unix)]
#[test]
fn an_exchange_that_does_not_finish_is_unreachable() {
    assert_eq!(
        exchange(stand_in("body\n\n200", 7), b"url = x\n".to_vec()).err(),
        Some(ExchangeError::Unreachable)
    );
    let mut missing = Command::new("/nonexistent/program");
    missing.stdin(Stdio::piped()).stdout(Stdio::piped());
    assert_eq!(
        exchange(missing, b"url = x\n".to_vec()).err(),
        Some(ExchangeError::Unreachable)
    );
}

#[test]
fn each_exchange_failure_maps_to_its_net_code() {
    assert_eq!(net_code(ExchangeError::Unreachable), "net_unreachable");
    assert_eq!(net_code(ExchangeError::ReplyInvalid), "net_reply_invalid");
}

/// A plugin request's lookup that never answers is `net_host_unresolved` once the lookup
/// bound passes. The lookup runs on its own thread so a lookup with no bound fails this
/// row instead of hanging it.
#[test]
fn a_plugin_lookup_that_never_answers_is_unresolved_within_the_bound() {
    let (_held, never) = std::sync::mpsc::channel::<()>();
    let (done, finished) = std::sync::mpsc::channel();
    let started = Instant::now();
    std::thread::spawn(move || {
        let found = resolve_with("api.github.com", 443, move |_, _| {
            let _ = never.recv();
            Ok(Vec::new())
        });
        let _ = done.send(found.map_err(|error| error.0));
    });
    let margin = Duration::from_secs(5);
    let answer = finished.recv_timeout(LOOKUP_TIME + margin);
    assert_eq!(answer, Ok(Err("net_host_unresolved".to_owned())));
    assert!(started.elapsed() < LOOKUP_TIME + margin);
}

/// While as many lookups as the cap are still running past their bound, a new lookup is
/// refused at once as a timeout, and lookups answer again once those end. The row counts on
/// its own counter, so lookups of rows running beside it never take one of its places.
#[test]
fn stalled_lookups_at_the_cap_refuse_a_new_lookup_until_they_end() {
    static COUNTED: AtomicUsize = AtomicUsize::new(0);
    let public = |_: &str, _: u16| Ok(vec![IpAddr::from([140, 82, 112, 4])]);
    let mut held = Vec::new();
    let mut calls = Vec::new();
    for _ in 0..LOOKUPS_MAX {
        let (hold, never) = std::sync::mpsc::channel::<()>();
        held.push(hold);
        calls.push(std::thread::spawn(move || {
            lookup_counted(&COUNTED, "stalled.example", 443, move |_, _| {
                let _ = never.recv();
                Ok(Vec::new())
            })
            .map_err(|error| error.kind())
        }));
    }
    for call in calls {
        assert_eq!(call.join().unwrap(), Err(std::io::ErrorKind::TimedOut));
    }
    let started = Instant::now();
    let refused =
        lookup_counted(&COUNTED, "api.github.com", 443, public).map_err(|error| error.kind());
    assert_eq!(refused, Err(std::io::ErrorKind::TimedOut));
    assert!(started.elapsed() < LOOKUP_TIME);
    drop(held);
    let answered = loop {
        match lookup_counted(&COUNTED, "api.github.com", 443, public) {
            Ok(found) => break found,
            Err(_) if started.elapsed() < LOOKUP_TIME * 2 => std::thread::yield_now(),
            Err(error) => panic!("{error}"),
        }
    };
    assert_eq!(answered, vec![IpAddr::from([140, 82, 112, 4])]);
}

/// A lookup refused at the cap never raises the count, even for a moment: with the count
/// at the cap, refusals racing on four threads never let it read past the cap, so a lookup
/// thread ending meanwhile never takes the count below what is alive.
#[test]
fn a_refused_lookup_never_raises_the_count_past_the_cap() {
    static COUNTED: AtomicUsize = AtomicUsize::new(LOOKUPS_MAX);
    static RAN: AtomicUsize = AtomicUsize::new(0);
    let callers: Vec<_> = (0..4)
        .map(|_| {
            std::thread::spawn(|| {
                for _ in 0..20_000 {
                    let refused = lookup_counted(&COUNTED, "api.github.com", 443, |_, _| {
                        RAN.fetch_add(1, Ordering::SeqCst);
                        Ok(Vec::new())
                    });
                    assert_eq!(
                        refused.map_err(|error| error.kind()),
                        Err(std::io::ErrorKind::TimedOut)
                    );
                }
            })
        })
        .collect();
    let mut highest = COUNTED.load(Ordering::SeqCst);
    while !callers.iter().all(|caller| caller.is_finished()) {
        highest = highest.max(COUNTED.load(Ordering::SeqCst));
    }
    for caller in callers {
        caller.join().unwrap();
    }
    assert_eq!(highest, LOOKUPS_MAX);
    assert_eq!(COUNTED.load(Ordering::SeqCst), LOOKUPS_MAX);
    assert_eq!(RAN.load(Ordering::SeqCst), 0);
}

/// The secret the loopback row sends: it must reach the server and nowhere else.
#[cfg(unix)]
const LOOPBACK_MARKER: &str = "sk-h1-loopback-3e9a0c51d27b84f6";

/// Answers one HTTP request on a loopback listener with `200 {}` and hands back the
/// request head it read. Input: the listener. Output: the head's lines, or the read error.
#[cfg(unix)]
fn answer_once(listener: std::net::TcpListener) -> std::io::Result<Vec<String>> {
    let (mut stream, _) = kernel_processes::spawn_gate::accept_tcp_std(&listener)?;
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    let mut head = Vec::new();
    let mut byte = [0_u8; 1];
    while !head.ends_with(b"\r\n\r\n") && head.len() < 64 * 1024 {
        if stream.read(&mut byte)? == 0 {
            break;
        }
        head.push(byte[0]);
    }
    stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}")?;
    Ok(String::from_utf8_lossy(&head)
        .split("\r\n")
        .map(str::to_owned)
        .collect())
}

#[cfg(unix)]
#[test]
fn a_secret_header_reaches_a_loopback_server_and_never_argv_env_or_logs() {
    let listener = kernel_processes::spawn_gate::bind_tcp_std("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (done, heard) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = done.send(answer_once(listener).map_err(|error| error.kind()));
    });
    let host_key = format!("127.0.0.1:{port}");
    let hosts: &'static [&'static str] =
        Box::leak(vec![&*Box::leak(host_key.clone().into_boxed_str())].into_boxed_slice());
    let table: &'static [(&'static str, &'static [&'static str])] =
        Box::leak(vec![("local", hosts)].into_boxed_slice());
    let scopes = Scopes::new(&[("local", "local")]).unwrap();
    let handles = Mutex::new(Handles::new());
    let secrets = Secrets::for_request(
        &Unopened,
        "dev.crazyagent.e0123456789ab",
        &scopes,
        &handles,
        None,
    );
    let key = secrets
        .hold(
            "local",
            SecretString::new(LOOPBACK_MARKER.as_bytes().to_vec()).unwrap(),
            std::slice::from_ref(&host_key),
        )
        .unwrap();
    let rules = CaptureRules::new(&[]).unwrap();
    let egress = Curl::with_hosts(table);
    let requests = Requests::new(&secrets, &egress, &rules);
    use kernel_security::net::{SecretHeader, SecretHeaderField};
    let request = |names: &[SecretHeader]| Request {
        method: Method::Get,
        url: format!("http://127.0.0.1:{port}/v1"),
        headers: Vec::new(),
        bearer: None,
        form: Vec::new(),
        secret_form: Vec::new(),
        secret_headers: names
            .iter()
            .map(|&name| SecretHeaderField { name, secret: key })
            .collect(),
        json: None,
        reply_headers: Vec::new(),
        capture: Vec::new(),
    };
    let reply = requests
        .request("local", request(&[SecretHeader::XApiKey]))
        .expect("the loopback request was answered");
    let head = heard
        .recv_timeout(Duration::from_secs(30))
        .expect("the loopback server was reached")
        .expect("the loopback server read the request head");
    let expected = format!("x-api-key: {LOOPBACK_MARKER}");
    assert!(
        head.iter().filter(|line| **line == expected).count() == 1,
        "the server read no single x-api-key line"
    );
    assert_eq!(
        head.iter()
            .filter(|line| line.contains(LOOPBACK_MARKER))
            .count(),
        1
    );
    assert_eq!(
        (reply.status, reply.body.as_slice()),
        (200, b"{}".as_slice())
    );
    assert!(!format!("{reply:?}").contains(LOOPBACK_MARKER));
    let command = curl(true);
    let argv: Vec<String> = command
        .get_args()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    assert!(argv.iter().all(|arg| !arg.contains(LOOPBACK_MARKER)));
    assert!(
        argv.iter()
            .all(|arg| !arg.to_ascii_lowercase().contains("x-api-key"))
    );
    let env: Vec<(String, Option<String>)> = command
        .get_envs()
        .map(|(name, value)| {
            (
                name.to_string_lossy().into_owned(),
                value.map(|value| value.to_string_lossy().into_owned()),
            )
        })
        .collect();
    assert_eq!(env, [("PATH".to_owned(), Some("/usr/bin:/bin".to_owned()))]);
    let refused = requests.request(
        "local",
        request(&[SecretHeader::XApiKey, SecretHeader::XApiKey]),
    );
    assert_eq!(refused, Err(StoreError::code("net_header_duplicate")));
    assert!(!format!("{refused:?}").contains(LOOPBACK_MARKER));
}

#[expect(clippy::disallowed_methods, reason = "a test fixture")]
#[test]
fn a_redirect_is_answered_and_never_followed() {
    use std::io::{Read, Write};
    let first = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let second = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    second.set_nonblocking(true).unwrap();
    let from = first.local_addr().unwrap().port();
    let to = second.local_addr().unwrap().port();
    let serving = std::thread::spawn(move || {
        let (mut stream, _) = first.accept().unwrap();
        let mut request = [0; 4096];
        let read = stream.read(&mut request).unwrap();
        assert!(read > 0);
        write!(
            stream,
            "HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:{to}/\r\n\
             Content-Length: 0\r\nConnection: close\r\n\r\n"
        )
        .unwrap();
    });
    let listed: &'static str = Box::leak(format!("127.0.0.1:{from}").into_boxed_str());
    let hosts: &'static [&'static str] = Box::leak(Box::new([listed]));
    let table: &'static [(&str, &[&str])] = Box::leak(Box::new([("github", hosts)]));
    let egress = Curl::with_hosts(table);
    let scopes = Scopes::new(&[("github", "github")]).unwrap();
    let handles = Mutex::new(Handles::new());
    let secrets = Secrets::for_request(
        &Unopened,
        "dev.crazyagent.e0123456789ab",
        &scopes,
        &handles,
        None,
    );
    let rules = CaptureRules::new(&[]).unwrap();
    let reply = Requests::new(&secrets, &egress, &rules)
        .request(
            "github",
            Request {
                method: Method::Get,
                url: format!("http://127.0.0.1:{from}/"),
                headers: Vec::new(),
                bearer: None,
                form: Vec::new(),
                secret_form: Vec::new(),
                secret_headers: Vec::new(),
                json: None,
                reply_headers: Vec::new(),
                capture: Vec::new(),
            },
        )
        .unwrap();
    serving.join().unwrap();
    assert_eq!(reply.status, 302);
    assert_eq!(
        second.accept().map(drop).unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

#[test]
fn an_exchange_without_curl_says_curl_is_missing() {
    let none = tempfile::tempdir().unwrap();
    let command = Command::new(none.path().join("curl"));
    let refused = exchange(command, b"config".to_vec()).err().unwrap();
    assert_eq!(refused, ExchangeError::NoCurl);
    assert_eq!(net_code(refused), "curl_missing");
}
