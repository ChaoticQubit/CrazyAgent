//! Reaching a remote over https, against servers of this Mac alone.

use std::io::{Read as _, Write as _};
use std::net::TcpListener;
use std::path::Path;
use std::process::{Child, Command, Stdio};

use kernel_processes::spawn_gate::{accept_tcp_std, bind_tcp_std};

use super::super::editor::address::address;
use super::Case;

/// An https server that gives one answer to one request, and what ends it.
struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Starts a server. Inputs: a folder for its certificate and what it answers. Output: the
/// server, which listens, and its port.
fn answers(folder: &Path, answer: &str) -> (Server, u16) {
    let (cert, key) = (folder.join("cert.pem"), folder.join("key.pem"));
    let made = Command::new("openssl")
        .args(["req", "-x509", "-newkey", "rsa:2048", "-nodes"])
        .args(["-days", "2", "-subj", "/CN=127.0.0.1", "-keyout"])
        .arg(&key)
        .arg("-out")
        .arg(&cert)
        .stderr(Stdio::null())
        .status();
    assert!(made.unwrap().success(), "a certificate");
    let free = bind_tcp_std(("127.0.0.1", 0)).unwrap();
    let port = free.local_addr().unwrap().port();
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
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    input.write_all(answer.as_bytes()).unwrap();
    std::mem::forget(input);
    let mut said = Vec::new();
    let output = child.stdout.as_mut().unwrap();
    while !said.ends_with(b"ACCEPT") {
        let mut byte = [0];
        output.read_exact(&mut byte).expect("a server that listens");
        said.push(byte[0]);
    }
    (Server(child), port)
}

/// Whether anyone came to a port.
fn came(listener: &TcpListener) -> bool {
    accept_tcp_std(listener).is_ok()
}

#[test]
fn a_server_that_sends_git_to_another_is_not_followed() {
    for allowed in ["", "all", "server"] {
        let case = Case::following();
        let other = bind_tcp_std(("127.0.0.1", 0)).unwrap();
        other.set_nonblocking(true).unwrap();
        let there = other.local_addr().unwrap();
        let answer = format!(
            "HTTP/1.1 302 Found\r\nLocation: https://{there}/repo.git/info/refs?service=git-upload-pack\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        );
        let (_server, port) = answers(&case.home(), &answer);
        let address = format!("https://127.0.0.1:{port}");
        let follow = match allowed {
            "all" => "[http]\n\tfollowRedirects = true\n".to_owned(),
            "server" => format!("[http \"{address}/\"]\n\tfollowRedirects = true\n"),
            _ => String::new(),
        };
        case.settings(&format!("[http]\n\tsslVerify = false\n{follow}"));
        case.git(&[
            "config",
            "remote.origin.url",
            &format!("{address}/repo.git"),
        ]);

        case.allows(&format!("{address}/repo.git"));
        let left = case.reaches_until("fetch", &|| came(&other)).0.unwrap();

        assert!(!came(&other), "{allowed}");
        assert_eq!(left.code, 128);
        assert!(
            left.said.contains("sends git to another address"),
            "{}",
            left.said
        );
    }
}

#[test]
fn a_helper_for_another_server_does_not_stop_this_one() {
    let unclear = "helper = \"!f() { :; }; f\"";
    let case = Case::following();
    let ssh =
        format!("[credential]\n\t{unclear}\n[credential \"https://a.invalid\"]\n\t{unclear}\n");
    case.settings(&ssh);
    assert_eq!(case.reaches("fetch").0.unwrap().code, 0);

    let missing = "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
    let (_server, port) = answers(&case.home(), missing);
    let address = format!("https://127.0.0.1:{port}");
    let remote = format!("{address}/repo.git");
    case.git(&["config", "remote.origin.url", &remote]);
    let with = |helped: &str| {
        let text = format!("[http]\n\tsslVerify = false\n[credential{helped}]\n\t{unclear}\n");
        case.settings(&text);
        case.reaches("fetch").0
    };
    for helped in ["", &format!(" \"{address}\""), " \"https://\""] {
        let refused = with(helped).unwrap_err();
        assert!(refused.contains("one plain command"), "{refused}");
    }
    case.allows(&remote);
    let left = with(" \"https://a.invalid\"").unwrap();
    assert_eq!(left.code, 128);
    assert!(left.said.contains("not found"), "{}", left.said);
}

#[test]
fn a_helper_named_by_a_bare_word_is_none_in_the_folder_of_the_git_that_signs_in() {
    let case = Case::following();
    let asks = "HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"x\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
    let (_server, port) = answers(&case.home(), asks);
    let remote = format!("https://127.0.0.1:{port}/repo.git");
    case.settings("[http]\n\tsslVerify = false\n[credential]\n\thelper = !sh h\n");
    case.git(&["config", "remote.origin.url", &remote]);
    case.allows(&remote);
    let ((left, _), ran) = case.fetches_among_planted();
    assert_ne!(left.unwrap().code, 0);
    assert!(!ran);
}

/// Whether git asks a helper that is set for one address when it signs in to another.
fn git_asks(case: &Case, setting: &str, to: &str) -> bool {
    let helper = "!f() { echo username=u; echo password=p; }; f";
    let mut child = Command::new("/usr/bin/git")
        .arg("-c")
        .arg(format!("credential.{setting}.helper={helper}"))
        .args(["credential", "fill"])
        .env_clear()
        .env("HOME", case.home())
        .env("PATH", "/usr/bin:/bin")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_ASKPASS", "")
        .current_dir(case.home())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    writeln!(input, "url={to}\n").unwrap();
    drop(input);
    let out = child.wait_with_output().unwrap();
    String::from_utf8(out.stdout)
        .unwrap()
        .contains("password=p")
}

#[test]
fn a_helper_is_for_the_addresses_git_asks_it_for() {
    let case = Case::new();
    let (mut asked, mut open) = (0, 0);
    for to in [
        "https://far.invalid/a/repo.git",
        "https://o@far.invalid:8443/a/repo.git",
        "https://far.invalid:443/a/repo.git",
        "https://o%6f@far.invalid/a%20b/repo.git",
    ] {
        for setting in [
            "https://far.invalid",
            "HTTPS://FAR.invalid",
            "https://far.invalid/",
            "http://far.invalid",
            "https://far.invalid:443",
            "https://far.invalid:444",
            "https://far.invalid:8443",
            "https://o@far.invalid",
            "https://o@far.invalid:8443",
            "https://p@far.invalid:8443",
            "https://o:x@far.invalid:8443",
            "https://o%6f@far.invalid",
            "https://oo@far.invalid",
            "https://far.invalid/a",
            "https://far.invalid/a/",
            "https://far.invalid/a/rep",
            "https://far.invalid/a/repo.git",
            "https://far.invalid/A",
            "https://far.invalid/b",
            "https://far.invalid/%61",
            "https://far.invalid/x/../a",
            "https://far.invalid/a b",
            "https://*.invalid",
            "https://*",
            "https://f*.invalid",
            "https://*.*",
            "https://",
            "far.invalid",
            "FAR.invalid",
            "far.invalid:443",
            "far.invalid:8443",
            "o@far.invalid",
            "o@far.invalid:8443",
            "far.invalid/a",
            "far.invalid/a/repo.git",
            "far%2einvalid",
            "https://far%2einvalid",
            "a.invalid",
            "https://a.invalid",
            "https://far.invalid.a.invalid",
            "https://a.far.invalid",
            "invalid",
        ] {
            let git = git_asks(&case, setting, to);
            let host = address(to).unwrap().signs_in_by(setting);
            let unclear = [to, setting]
                .iter()
                .any(|text| text.contains(['%', ' ']) || text.contains("/."));
            assert!(
                git == host || (unclear && host),
                "{setting} for {to}: {git}"
            );
            asked += u32::from(git);
            open += u32::from(git != host);
        }
    }
    assert!(asked >= 40, "{asked}");
    assert!(open <= 20, "{open}");
    let ssh = address("ssh://git@far.invalid/a/repo.git").unwrap();
    assert!(!ssh.signs_in_by("far.invalid"));
}

#[test]
fn a_helper_is_for_an_address_however_its_slashes_are_written() {
    let case = Case::new();
    for path in [
        "/a/repo.git/",
        "/a/repo.git",
        "/a/repo.git//",
        "//a/repo.git",
        "/a//repo.git",
        "/a//repo.git/",
        "/a/",
        "//",
    ] {
        let to = format!("https://far.invalid{path}");
        for tail in [
            "",
            "/",
            "//",
            "/a",
            "/a/",
            "/a//",
            "//a",
            "/a/repo.git",
            "/a/repo.git/",
            "/a/repo.git//",
            "//a/repo.git",
            "/a//repo.git",
        ] {
            for scheme in ["https://", ""] {
                let setting = format!("{scheme}far.invalid{tail}");
                let git = git_asks(&case, &setting, &to);
                let host = address(&to).unwrap().signs_in_by(&setting);
                let open = !scheme.is_empty() && tail.contains("//");
                assert!(git == host || (open && host), "{setting} for {to}: {git}");
            }
        }
    }
}
