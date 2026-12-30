//! A stand-in for GitHub's git server on this computer: git's own `http-backend` behind a
//! loopback socket that asks for the token, with ways to answer badly.

use std::io::{Read as _, Write as _};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};

use base64::Engine as _;
use kernel_processes::spawn_gate;

pub(crate) const TOKEN: &str = "gho_PushCanary0123456789abcdef";
const GIT: &str = "/usr/bin/git";
const HEAD_BYTES_MAX: usize = 16_384;

/// What the server does with a request that brings the token.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    /// Answers as git's own server.
    Serve,
    /// Never answers.
    Silent,
    /// Answers 200 with bytes that are not git's.
    Garbage,
    /// Sends the caller to another address.
    Redirect(String),
    /// Refuses with 403.
    Refuse,
    /// Hangs up in the middle of the pushed bytes, before git sees any.
    DropAsked,
    /// Lets git take the push, then hangs up in the middle of the answer.
    DropAnswer,
}

/// One request: its method and target, and its authorization.
#[derive(Clone, Debug)]
pub(crate) struct Asked {
    pub(crate) auth: Option<String>,
}

struct Shared {
    root: PathBuf,
    mode: Mutex<Mode>,
    asked: Mutex<Vec<Asked>>,
    processes: Mutex<String>,
}

pub(crate) struct GitServer {
    port: u16,
    shared: Arc<Shared>,
}

pub(crate) fn basic() -> String {
    let both = format!("x-access-token:{TOKEN}");
    let coded = base64::engine::general_purpose::STANDARD.encode(both);
    format!("Basic {coded}")
}

/// The words of a credential helper that reads the token from a file only this test has, so
/// the token is in no argument. Input: a folder. Output: the helper as git takes it.
pub(crate) fn helper(folder: &Path) -> String {
    let token = folder.join("token");
    std::fs::write(&token, TOKEN).unwrap();
    let script = folder.join("helper");
    let text = format!(
        "#!/bin/sh\ntest \"$1\" = get || exit 0\necho username=x-access-token\nprintf 'password='\ncat '{}'\necho\n",
        token.display()
    );
    std::fs::write(&script, text).unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();
    format!("!'{}'", script.display())
}

pub(crate) fn git(folder: &Path, args: &[&str]) -> String {
    let ran = spawn_gate::output(
        Command::new(GIT)
            .args(args)
            .current_dir(folder)
            .env_clear()
            .env("HOME", folder)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_AUTHOR_NAME", "Test")
            .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
            .env("GIT_COMMITTER_NAME", "Test")
            .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped()),
    )
    .unwrap();
    assert!(
        ran.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&ran.stderr)
    );
    String::from_utf8(ran.stdout).unwrap().trim().to_owned()
}

impl GitServer {
    /// Serves the bare repositories under `root`.
    pub(crate) fn start(root: &Path) -> Self {
        let listener = spawn_gate::bind_tcp_std((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let shared = Arc::new(Shared {
            root: root.to_path_buf(),
            mode: Mutex::new(Mode::Serve),
            asked: Mutex::default(),
            processes: Mutex::default(),
        });
        let kept = Arc::clone(&shared);
        std::thread::spawn(move || accept(&listener, &kept));
        Self { port, shared }
    }

    pub(crate) fn answers(&self, mode: Mode) {
        *self.shared.mode.lock().unwrap() = mode;
    }

    pub(crate) fn web(&self) -> url::Url {
        url::Url::parse(&format!("http://127.0.0.1:{}/", self.port)).unwrap()
    }

    pub(crate) fn host(&self) -> String {
        format!("127.0.0.1:{}", self.port)
    }

    pub(crate) fn asked(&self) -> Vec<Asked> {
        self.shared.asked.lock().unwrap().clone()
    }

    /// The arguments and environments of the programs this test started, as they were while a
    /// request with the token was answered.
    pub(crate) fn processes(&self) -> String {
        self.shared.processes.lock().unwrap().clone()
    }

    /// Makes the empty bare repository `owner/name`.
    pub(crate) fn make(&self, full_name: &str) -> PathBuf {
        let bare = self.shared.root.join(format!("{full_name}.git"));
        std::fs::create_dir_all(&bare).unwrap();
        git(&bare, &["init", "-q", "--bare", "-b", "main"]);
        bare
    }
}

fn accept(listener: &TcpListener, shared: &Arc<Shared>) {
    while let Ok((stream, _)) = spawn_gate::accept_tcp_std(listener) {
        let shared = Arc::clone(shared);
        std::thread::spawn(move || serve(stream, &shared));
    }
}

fn header(head: &str, name: &str) -> Option<String> {
    head.lines().find_map(|line| {
        let (found, value) = line.split_once(':')?;
        found
            .eq_ignore_ascii_case(name)
            .then(|| value.trim().to_owned())
    })
}

fn answer(stream: &mut TcpStream, status: &str, extra: &str, body: &[u8]) {
    let length = body.len();
    let head = format!(
        "HTTP/1.1 {status}\r\n{extra}Content-Length: {length}\r\nConnection: close\r\n\r\n"
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(body);
}

fn serve(mut stream: TcpStream, shared: &Shared) {
    let mut head = Vec::new();
    let mut byte = [0_u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        if head.len() >= HEAD_BYTES_MAX || stream.read(&mut byte).unwrap_or(0) == 0 {
            return;
        }
        head.push(byte[0]);
    }
    let head = String::from_utf8_lossy(&head).into_owned();
    let line = head.lines().next().unwrap_or("").to_owned();
    let auth = header(&head, "authorization");
    let asked = Asked { auth: auth.clone() };
    shared.asked.lock().unwrap().push(asked);
    if auth.as_deref() != Some(basic().as_str()) {
        let ask = "WWW-Authenticate: Basic realm=\"test\"\r\n";
        answer(&mut stream, "401 Unauthorized", ask, b"");
        return;
    }
    shared.processes.lock().unwrap().push_str(&descendants());
    let pushing = line.starts_with("POST ");
    let mode = shared.mode.lock().unwrap().clone();
    match mode {
        Mode::Silent => {
            let _ = stream.read(&mut byte);
            return;
        }
        Mode::Garbage => {
            let kind = "Content-Type: application/x-git-receive-pack-advertisement\r\n";
            answer(&mut stream, "200 OK", kind, b"zzzz not git at all");
            return;
        }
        Mode::Redirect(to) => {
            let path = line.split(' ').nth(1).unwrap_or("/");
            let location = format!("Location: {to}{}\r\n", path.trim_start_matches('/'));
            answer(&mut stream, "301 Moved Permanently", &location, b"");
            return;
        }
        Mode::Refuse => {
            answer(&mut stream, "403 Forbidden", "", b"");
            return;
        }
        Mode::DropAsked if pushing => {
            let _ = stream.read(&mut byte);
            return;
        }
        Mode::Serve | Mode::DropAsked | Mode::DropAnswer => {}
    }
    let given = header(&head, "content-length").map_or(0, |text| text.parse().unwrap());
    assert!(header(&head, "transfer-encoding").is_none(), "{head}");
    let mut body = tempfile::tempfile().unwrap();
    std::io::copy(&mut (&stream).take(given), &mut body).unwrap();
    let (kind, reply) = backend(shared, &line, &head, body);
    if pushing && mode == Mode::DropAnswer {
        let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 4000\r\n\r\n00");
        return;
    }
    answer(&mut stream, &kind.0, &kind.1, &reply);
}

/// Runs git's own server program for one request. Output: the status with the content type,
/// and the body.
fn backend(
    shared: &Shared,
    line: &str,
    head: &str,
    mut body: std::fs::File,
) -> ((String, String), Vec<u8>) {
    std::io::Seek::rewind(&mut body).unwrap();
    let mut words = line.split(' ');
    let method = words.next().unwrap_or("");
    let target = words.next().unwrap_or("/");
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    assert!(!path.contains(".."));
    let mut run = Command::new(GIT);
    run.arg("http-backend")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_PROJECT_ROOT", &shared.root)
        .env("GIT_HTTP_EXPORT_ALL", "1")
        .env("REMOTE_USER", "owner")
        .env("REMOTE_ADDR", "127.0.0.1")
        .env("PATH_INFO", path)
        .env("QUERY_STRING", query)
        .env("REQUEST_METHOD", method);
    for (name, variable) in [
        ("content-type", "CONTENT_TYPE"),
        ("content-length", "CONTENT_LENGTH"),
        ("content-encoding", "HTTP_CONTENT_ENCODING"),
        ("git-protocol", "HTTP_GIT_PROTOCOL"),
    ] {
        if let Some(value) = header(head, name) {
            run.env(variable, value);
        }
    }
    let ran = spawn_gate::output(
        run.stdin(Stdio::from(body))
            .stdout(Stdio::piped())
            .stderr(Stdio::null()),
    )
    .unwrap();
    let out = ran.stdout;
    let end = out.windows(4).position(|four| four == b"\r\n\r\n");
    let end = end.expect("the server program ends its headers");
    let said = String::from_utf8_lossy(&out[..end]).into_owned();
    let status = header(&said, "status").unwrap_or_else(|| "200 OK".to_owned());
    let kind = header(&said, "content-type")
        .map(|kind| format!("Content-Type: {kind}\r\n"))
        .unwrap_or_default();
    ((status, kind), out[end + 4..].to_vec())
}

/// The arguments and environment of one process on a line of its own, as `/proc` gives
/// them. A process that has just started can show no environment yet, so it is read again
/// for a moment. Input: the process id. Output: the line, empty words for one that ended.
fn proc_words(pid: u32) -> String {
    let read = |name: &str| std::fs::read(format!("/proc/{pid}/{name}")).unwrap_or_default();
    let started = std::time::Instant::now();
    let command = read("cmdline");
    let mut environment = read("environ");
    while environment.is_empty()
        && !command.is_empty()
        && started.elapsed() < std::time::Duration::from_millis(200)
    {
        std::thread::yield_now();
        environment = read("environ");
    }
    let words = [command, environment].concat();
    format!("{}\n", String::from_utf8_lossy(&words).replace('\0', " "))
}

/// The command and environment `ps` shows for every process this test started, and for no
/// other.
fn descendants() -> String {
    let ps = |args: &[&str]| {
        let ran = spawn_gate::output(
            Command::new("/bin/ps")
                .args(args)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null()),
        );
        String::from_utf8_lossy(&ran.unwrap().stdout).into_owned()
    };
    let listed = ps(&["-ax", "-o", "pid=,ppid="]);
    let rows: Vec<(u32, u32)> = listed
        .lines()
        .filter_map(|line| {
            let (pid, parent) = line.trim().split_once(' ')?;
            Some((pid.parse().ok()?, parent.trim().parse().ok()?))
        })
        .collect();
    let mut ours = vec![std::process::id()];
    let mut at = 0;
    while at < ours.len() {
        let started: Vec<u32> = rows
            .iter()
            .filter(|(_, parent)| *parent == ours[at])
            .map(|(pid, _)| *pid)
            .collect();
        ours.extend(started);
        at += 1;
    }
    if ours.len() == 1 {
        return String::new();
    }
    if cfg!(target_os = "linux") {
        return ours[1..].iter().map(|pid| proc_words(*pid)).collect();
    }
    let named: Vec<String> = ours[1..].iter().map(u32::to_string).collect();
    ps(&["-ww", "-E", "-o", "command=", "-p", &named.join(",")])
}
