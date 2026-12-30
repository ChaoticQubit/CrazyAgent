//! Reaching a remote over https, against servers of this Mac alone.

use std::io::{Read as _, Write as _};
use std::net::TcpListener;
use std::path::Path;
use std::process::{Child, Command, Stdio};

use kernel_processes::spawn_gate::{accept_tcp_std, bind_tcp_std};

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
