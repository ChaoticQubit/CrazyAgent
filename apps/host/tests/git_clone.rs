//! Real git cloning from a loopback server that asks for the token, which real git gets
//! from the host program over a keychain made for the test.
#![cfg(target_os = "macos")]

use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[path = "../../../crates/test_support/poll_support/mod.rs"]
mod poll_support;

use base64::Engine as _;
use host::git_remote::{Cli, GitRemote, Limits, Setup};
use host::sdk_install::Installs;
use kernel_processes::spawn_gate;
use kernel_security::secret::SecretString;
use kernel_security::secrets::{Handles, Scopes, Secrets};
use kernel_security::store::macos::Keychain;
use sdk::Refusal;
use sdk::generated::git_remote::{Cloned, Provide as _};
use sdk::generated::secrets::Secret;

const NAMESPACE: &str = "dev.crazyagent.gitclonetest";
const TOKEN: &str = "gho_CloneToken0123456789abcdef";
const HOST: &str = env!("CARGO_BIN_EXE_crazyagent-host");
const GIT: &str = "/usr/bin/git";
const DECOY: &str = "CRAZYAGENT_TEST_DECOY_HOME";

fn basic() -> String {
    let both = format!("x-access-token:{TOKEN}");
    format!(
        "Basic {}",
        base64::engine::general_purpose::STANDARD.encode(both)
    )
}

/// What the server does with a request.
enum Answer {
    Files(PathBuf),
    Redirect(String),
    Silent,
}

#[derive(Default)]
struct Seen {
    requests: Vec<(String, Option<String>)>,
    processes: Option<String>,
}

struct Server {
    port: u16,
    seen: Arc<Mutex<Seen>>,
}

impl Server {
    fn start(answer: Answer) -> Self {
        Self::with_hook(answer, || {})
    }

    fn with_hook(answer: Answer, hook: impl Fn() + Send + Sync + 'static) -> Self {
        let listener = spawn_gate::bind_tcp_std((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = Arc::new(Mutex::new(Seen::default()));
        let (kept, answer, hook) = (Arc::clone(&seen), Arc::new(answer), Arc::new(hook));
        std::thread::spawn(move || accept(&listener, &kept, &answer, &hook));
        Self { port, seen }
    }

    fn web(&self) -> url::Url {
        url::Url::parse(&format!("http://127.0.0.1:{}/", self.port)).unwrap()
    }

    fn host(&self) -> String {
        format!("127.0.0.1:{}", self.port)
    }

    fn requests(&self) -> Vec<(String, Option<String>)> {
        self.seen.lock().unwrap().requests.clone()
    }
}

fn accept(
    listener: &TcpListener,
    seen: &Arc<Mutex<Seen>>,
    answer: &Arc<Answer>,
    hook: &Arc<impl Fn() + Send + Sync + 'static>,
) {
    while let Ok((stream, _)) = spawn_gate::accept_tcp_std(listener) {
        let (seen, answer, hook) = (Arc::clone(seen), Arc::clone(answer), Arc::clone(hook));
        std::thread::spawn(move || serve(stream, &seen, &answer, hook.as_ref()));
    }
}

fn serve(mut stream: TcpStream, seen: &Mutex<Seen>, answer: &Answer, hook: &dyn Fn()) {
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") && head.len() < 16_384 {
        if stream.read(&mut byte).unwrap_or(0) == 0 {
            return;
        }
        head.push(byte[0]);
    }
    let head = String::from_utf8_lossy(&head).into_owned();
    let target = head.split(' ').nth(1).unwrap_or("").to_owned();
    let auth = head.lines().find_map(|line| {
        let (name, value) = line.split_once(':')?;
        name.eq_ignore_ascii_case("authorization")
            .then(|| value.trim().to_owned())
    });
    seen.lock()
        .unwrap()
        .requests
        .push((target.clone(), auth.clone()));
    let reply = |stream: &mut TcpStream, status: &str, extra: &str, body: &[u8]| {
        let head = format!(
            "HTTP/1.1 {status}\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        let _ = stream.write_all(head.as_bytes());
        let _ = stream.write_all(body);
    };
    match answer {
        Answer::Silent => {
            hook();
            let _ = stream.read(&mut byte);
        }
        Answer::Redirect(to) => {
            let location = format!("Location: {to}{}\r\n", target.trim_start_matches('/'));
            reply(&mut stream, "301 Moved", &location, b"");
        }
        Answer::Files(root) => {
            if auth.as_deref() != Some(basic().as_str()) {
                let ask = "WWW-Authenticate: Basic realm=\"test\"\r\n";
                reply(&mut stream, "401 Unauthorized", ask, b"");
                return;
            }
            let first = seen.lock().unwrap().processes.is_none();
            if first {
                seen.lock().unwrap().processes = Some(descendants());
                hook();
            }
            let path = target.split('?').next().unwrap_or("");
            assert!(!path.contains(".."));
            match std::fs::read(root.join(path.trim_start_matches('/'))) {
                Ok(body) => reply(&mut stream, "200 OK", "", &body),
                Err(_) => reply(&mut stream, "404 Not Found", "", b""),
            }
        }
    }
}

fn piped(command: &mut Command) -> std::process::Output {
    spawn_gate::output(
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped()),
    )
    .unwrap()
}

/// The command and environment `ps` shows for every process this test started. The
/// environment of any other process is never asked for.
fn descendants() -> String {
    let listed = piped(Command::new("/bin/ps").args(["-ax", "-o", "pid=,ppid="]));
    let rows: Vec<(u32, u32)> = String::from_utf8_lossy(&listed.stdout)
        .lines()
        .filter_map(|line| {
            let (pid, parent) = line.trim().split_once(' ')?;
            Some((pid.parse().ok()?, parent.trim().parse().ok()?))
        })
        .collect();
    let mut ours = vec![std::process::id()];
    let mut at = 0;
    while at < ours.len() {
        let started = rows.iter().filter(|(_, parent)| *parent == ours[at]);
        let started: Vec<u32> = started.map(|(pid, _)| *pid).collect();
        ours.extend(started);
        at += 1;
    }
    if ours.len() == 1 {
        return String::new();
    }
    let named: Vec<String> = ours[1..].iter().map(u32::to_string).collect();
    let shown = piped(Command::new("/bin/ps").args([
        "-ww",
        "-E",
        "-o",
        "command=",
        "-p",
        &named.join(","),
    ]));
    String::from_utf8_lossy(&shown.stdout).into_owned()
}

fn setup_git(home: &Path, folder: &Path, args: &[&str]) -> String {
    let ran = spawn_gate::output(
        Command::new(GIT)
            .args(args)
            .current_dir(folder)
            .env_clear()
            .env("HOME", home)
            .env("GIT_CONFIG_NOSYSTEM", "1")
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

/// A served `owner/name.git` whose tree asks for a filter and names a submodule.
fn fixture(root: &Path) -> PathBuf {
    let served = root.join("served");
    let work = root.join("work");
    std::fs::create_dir_all(served.join("owner")).unwrap();
    std::fs::create_dir(&work).unwrap();
    setup_git(root, &work, &["init", "-q", "-b", "main"]);
    std::fs::write(work.join("note.txt"), "hello\n").unwrap();
    std::fs::write(work.join(".gitattributes"), "*.txt filter=evil\n").unwrap();
    std::fs::write(
        work.join(".gitmodules"),
        "[submodule \"sub\"]\n\tpath = sub\n\turl = ../sub.git\n",
    )
    .unwrap();
    setup_git(root, &work, &["add", "."]);
    setup_git(root, &work, &["commit", "-q", "-m", "one"]);
    let head = setup_git(root, &work, &["rev-parse", "HEAD"]);
    let link = format!("160000,{head},sub");
    setup_git(
        root,
        &work,
        &["update-index", "--add", "--cacheinfo", &link],
    );
    setup_git(root, &work, &["commit", "-q", "-m", "two"]);
    let bare = served.join("owner/name.git");
    let shown = bare.to_str().unwrap();
    setup_git(root, root, &["clone", "-q", "--bare", "work", shown]);
    setup_git(root, &bare, &["update-server-info"]);
    served
}

/// A throwaway keychain, a projects folder and a state folder.
struct Rig {
    _root: tempfile::TempDir,
    root: PathBuf,
    home: PathBuf,
    keychain: Keychain,
    scopes: Scopes,
    handles: Mutex<Handles>,
    installs: Installs,
    stopped: AtomicBool,
    limits: Limits,
    git: PathBuf,
}

impl Rig {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        for folder in ["Library", "Library/Keychains", "Library/Preferences"] {
            let folder = root.join(folder);
            std::fs::create_dir(&folder).unwrap();
            std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let path = root.join("Library/Keychains/clone.keychain-db");
        let shown = path.to_str().unwrap();
        for args in [
            ["create-keychain", "-p", "", shown].as_slice(),
            ["list-keychains", "-d", "user", "-s", shown].as_slice(),
        ] {
            let ran = piped(
                Command::new("/usr/bin/security")
                    .args(args)
                    .env_clear()
                    .env("HOME", &root),
            );
            assert!(ran.status.success(), "security {args:?}");
        }
        let home = root.join("projects");
        std::fs::create_dir(&home).unwrap();
        let keychain = Keychain::at(NAMESPACE, &path)
            .unwrap()
            .helper_program(Path::new(HOST));
        Self {
            _root: dir,
            root,
            home,
            keychain,
            scopes: Scopes::new(&[("github", "github")]).unwrap(),
            handles: Mutex::new(Handles::new()),
            installs: Installs::default(),
            stopped: AtomicBool::new(false),
            limits: Limits::default(),
            git: PathBuf::from(GIT),
        }
    }

    fn fetch(&self, web: url::Url, token_hosts: &[String]) -> Result<Cloned, String> {
        let secrets =
            Secrets::for_request(&self.keychain, NAMESPACE, &self.scopes, &self.handles, None);
        let token = SecretString::new(TOKEN.as_bytes().to_vec()).unwrap();
        let (id, _) = secrets
            .keep("github", "token", &token, token_hosts)
            .unwrap();
        let git = vec![self.git.clone().into_os_string()];
        let setup = Setup {
            web,
            git: Box::new(move || Some(git.clone())),
            home: Some(self.home.clone()),
            records: self.root.join("records"),
            pushes: self.root.join("pushes"),
            limits: self.limits,
            cli: Cli::none(),
            on: true,
        };
        let stopping = || self.stopped.load(Ordering::SeqCst);
        let remote = GitRemote::new(&secrets, setup, &self.installs, &stopping);
        remote
            .clone(
                "github",
                "owner".to_owned(),
                "name".to_owned(),
                Secret::from_kernel(id),
            )
            .map_err(|refusal| match refusal {
                Refusal::Failed { code } => code,
                other => panic!("{other:?}"),
            })
    }

    fn left(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(&self.home)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    fn records(&self) -> usize {
        std::fs::read_dir(self.root.join("records")).map_or(0, Iterator::count)
    }
}

fn holding(folder: &Path, needle: &[u8]) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        let kind = std::fs::symlink_metadata(&path).unwrap().file_type();
        if kind.is_dir() {
            found.extend(holding(&path, needle));
        } else if kind.is_file()
            && std::fs::read(&path)
                .unwrap()
                .windows(needle.len())
                .any(|window| window == needle)
        {
            found.push(path);
        }
    }
    found
}

fn running_with(word: &str) -> bool {
    let listed = piped(Command::new("/bin/ps").args(["-axww", "-o", "command"]));
    let listed = String::from_utf8_lossy(&listed.stdout);
    assert!(listed.contains("git_clone"), "ps showed nothing");
    listed.contains(word)
}

#[test]
fn a_clone_gets_the_token_through_the_helper_and_leaves_it_nowhere() {
    let rig = Rig::new();
    let server = Server::start(Answer::Files(fixture(&rig.root)));

    let cloned = rig.fetch(server.web(), &[server.host()]).unwrap();

    let folder = rig.home.join("name");
    assert_eq!(cloned.folder, folder.to_str().unwrap());
    assert_eq!(std::fs::read(folder.join("note.txt")).unwrap(), b"hello\n");
    assert_eq!(rig.left(), ["name"]);
    assert_eq!(rig.records(), 0);
    let requests = server.requests();
    assert!(requests.iter().any(|(_, auth)| auth == &Some(basic())));
    assert!(
        !requests
            .iter()
            .any(|(target, _)| target.contains("sub.git")),
        "{requests:?}"
    );
    assert_eq!(std::fs::read_dir(folder.join("sub")).unwrap().count(), 0);
    let processes = server.seen.lock().unwrap().processes.clone().unwrap();
    assert!(processes.contains("git-remote-http"), "git was not seen");
    assert!(
        processes.contains("GIT_CONFIG_NOSYSTEM=1"),
        "no environment"
    );
    for secret in [TOKEN, &basic()[6..]] {
        assert!(!processes.contains(secret), "the token shows in ps");
        assert_eq!(holding(&rig.home, secret.as_bytes()), Vec::<PathBuf>::new());
    }
    let config = std::fs::read_to_string(folder.join(".git/config")).unwrap();
    assert!(
        config.contains(&format!("url = {}owner/name.git", server.web())),
        "{config}"
    );
    assert!(!config.contains("credential"), "{config}");
}

#[test]
fn a_redirect_is_not_followed() {
    let rig = Rig::new();
    let other = Server::start(Answer::Files(fixture(&rig.root)));
    let server = Server::start(Answer::Redirect(other.web().to_string()));

    let failed = rig
        .fetch(server.web(), &[server.host(), other.host()])
        .unwrap_err();

    assert_eq!(failed, "github_clone_failed");
    assert!(!server.requests().is_empty());
    assert_eq!(other.requests(), []);
    assert_eq!(rig.left(), Vec::<String>::new());
}

#[test]
fn a_token_kept_for_another_host_reaches_no_server() {
    let rig = Rig::new();
    let server = Server::start(Answer::Files(fixture(&rig.root)));

    let failed = rig
        .fetch(server.web(), &["github.com".to_owned()])
        .unwrap_err();

    assert_eq!(failed, "github_not_signed_in");
    assert_eq!(server.requests(), []);
    assert_eq!(rig.left(), Vec::<String>::new());
}

#[test]
fn a_server_that_refuses_the_clone_leaves_nothing() {
    let rig = Rig::new();
    let empty = rig.root.join("served-nothing");
    std::fs::create_dir(&empty).unwrap();
    let server = Server::start(Answer::Files(empty));

    let failed = rig.fetch(server.web(), &[server.host()]).unwrap_err();

    assert_eq!(failed, "github_clone_failed");
    assert_eq!(rig.left(), Vec::<String>::new());
    assert_eq!(rig.records(), 0);
}

#[test]
fn a_silent_server_is_cut_off_at_the_time_limit() {
    let mut rig = Rig::new();
    rig.limits.time = Duration::from_millis(1500);
    let server = Server::start(Answer::Silent);

    let failed = rig.fetch(server.web(), &[server.host()]).unwrap_err();

    assert_eq!(failed, "github_clone_timed_out");
    assert_eq!(rig.left(), Vec::<String>::new());
    assert_eq!(rig.records(), 0);
    assert!(!running_with(&server.host()), "git outlived the limit");
}

#[test]
fn a_stop_ends_git_and_everything_it_started() {
    let rig = Arc::new(Rig::new());
    let asked = Arc::clone(&rig);
    let server = Server::with_hook(Answer::Silent, move || {
        asked.stopped.store(true, Ordering::SeqCst);
    });

    let failed = rig.fetch(server.web(), &[server.host()]).unwrap_err();

    assert_eq!(failed, "github_clone_stopped");
    assert!(!server.requests().is_empty());
    assert_eq!(rig.left(), Vec::<String>::new());
    assert!(!running_with(&server.host()), "git outlived the stop");
}

#[test]
fn a_clone_past_the_size_limit_is_removed() {
    let mut rig = Rig::new();
    rig.limits.bytes = 64;
    let server = Server::start(Answer::Files(fixture(&rig.root)));

    let failed = rig.fetch(server.web(), &[server.host()]).unwrap_err();

    assert_eq!(failed, "github_clone_too_large");
    assert_eq!(rig.left(), Vec::<String>::new());
}

#[test]
fn a_clone_that_grows_past_the_limit_is_stopped_while_git_runs() {
    let mut rig = Rig::new();
    rig.limits.bytes = 64;
    rig.limits.time = Duration::from_secs(10);
    let server = Server::start(Answer::Silent);

    let failed = rig.fetch(server.web(), &[server.host()]).unwrap_err();

    assert_eq!(failed, "github_clone_too_large");
    assert_eq!(rig.left(), Vec::<String>::new());
    assert!(!running_with(&server.host()), "git outlived the limit");
}

#[test]
fn a_git_that_was_told_of_other_settings_runs_none_of_them() {
    let mut rig = Rig::new();
    let marker = rig.root.join("ran");
    let trap = rig.root.join("trap.sh");
    let system = rig.root.join("system-config");
    let wrapper = rig.root.join("git");
    let script = |path: &Path, body: String| {
        std::fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
    };
    script(&trap, format!("echo \"$*\" >> '{}'\ncat", marker.display()));
    let shown = trap.display();
    std::fs::write(
        &system,
        format!("[credential]\n\thelper = !{shown}\n[filter \"evil\"]\n\tsmudge = {shown}\n"),
    )
    .unwrap();
    script(
        &wrapper,
        format!(
            "GIT_CONFIG_SYSTEM='{}' exec {GIT} -c 'credential.helper=!{shown}' \"$@\"",
            system.display()
        ),
    );
    rig.git = wrapper;
    let server = Server::start(Answer::Files(fixture(&rig.root)));

    rig.fetch(server.web(), &[server.host()]).unwrap();

    assert!(!marker.exists(), "{:?}", std::fs::read_to_string(&marker));
}

#[test]
fn a_folder_that_appears_during_the_clone_is_not_replaced() {
    let rig = Rig::new();
    let taken = rig.home.join("name");
    let appears = taken.clone();
    let server = Server::with_hook(Answer::Files(fixture(&rig.root)), move || {
        std::fs::create_dir(&appears).unwrap();
    });

    let failed = rig.fetch(server.web(), &[server.host()]).unwrap_err();

    assert_eq!(failed, "clone_destination_exists");
    assert_eq!(std::fs::read_dir(&taken).unwrap().count(), 0);
    assert_eq!(rig.left(), ["name"]);
}

/// Run only by the test below, in a process whose environment points git at a decoy home.
#[test]
#[ignore = "a child of the decoy test"]
fn clone_under_a_decoy_environment() {
    if std::env::var_os(DECOY).is_none() {
        return;
    }
    let rig = Rig::new();
    let server = Server::start(Answer::Files(fixture(&rig.root)));
    rig.fetch(server.web(), &[server.host()]).unwrap();
    assert!(
        server
            .requests()
            .iter()
            .any(|(_, auth)| auth == &Some(basic()))
    );
}

#[test]
fn nothing_the_owner_has_set_up_for_git_is_read_or_run() {
    let dir = tempfile::tempdir().unwrap();
    let decoy = dir.path().canonicalize().unwrap();
    let marker = decoy.join("ran");
    let trap = decoy.join("trap.sh");
    let touch = format!("#!/bin/sh\necho \"$0 $*\" >> '{}'\ncat\n", marker.display());
    std::fs::write(&trap, touch).unwrap();
    std::fs::set_permissions(&trap, std::fs::Permissions::from_mode(0o700)).unwrap();
    for folder in ["hooks", "template/hooks"] {
        std::fs::create_dir_all(decoy.join(folder)).unwrap();
        std::fs::copy(&trap, decoy.join(folder).join("post-checkout")).unwrap();
    }
    let trap = trap.display();
    let config = format!(
        "[credential]\n\thelper = !{trap}\n\
         [filter \"evil\"]\n\tsmudge = {trap}\n\tclean = {trap}\n\
         [core]\n\thooksPath = {hooks}\n\tfsmonitor = {trap}\n\
         [init]\n\ttemplateDir = {template}\n\
         [url \"http://127.0.0.1:1/\"]\n\tinsteadOf = http://127.0.0.1\n",
        hooks = decoy.join("hooks").display(),
        template = decoy.join("template").display(),
    );
    std::fs::write(decoy.join(".gitconfig"), config).unwrap();

    let ran = piped(
        Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "clone_under_a_decoy_environment",
                "--ignored",
                "--nocapture",
            ])
            .env(DECOY, "1")
            .env("HOME", &decoy)
            .env("XDG_CONFIG_HOME", &decoy)
            .env("GIT_CONFIG_GLOBAL", decoy.join(".gitconfig"))
            .env("GIT_TEMPLATE_DIR", decoy.join("template"))
            .env("GIT_CONFIG_COUNT", "1")
            .env("GIT_CONFIG_KEY_0", "core.sshCommand")
            .env("GIT_CONFIG_VALUE_0", "false")
            .env("GIT_TRACE", decoy.join("trace"))
            .env("GIT_ASKPASS", decoy.join("trap.sh")),
    );

    let shown = format!(
        "{}{}",
        String::from_utf8_lossy(&ran.stdout),
        String::from_utf8_lossy(&ran.stderr)
    );
    assert!(ran.status.success(), "{shown}");
    assert!(shown.contains("1 passed"), "{shown}");
    assert!(!shown.contains(TOKEN), "the token was printed");
    assert!(!marker.exists(), "{:?}", std::fs::read_to_string(&marker));
    assert!(!decoy.join("trace").exists(), "git traced");
}

#[test]
fn a_running_clone_records_the_group_git_leads() {
    let rig = Arc::new(Rig::new());
    let records = rig.root.join("records");
    let seen = Arc::new(Mutex::new(None));
    let (asked, told) = (Arc::clone(&rig), Arc::clone(&seen));
    let server = Server::with_hook(Answer::Silent, move || {
        let deadline = Instant::now() + Duration::from_secs(5);
        let _ = poll_support::poll_until(deadline, || {
            let record = std::fs::read_dir(&records).unwrap().next().unwrap();
            let text = std::fs::read_to_string(record.unwrap().path()).unwrap();
            let [_, group, started] = text.split('\0').collect::<Vec<_>>()[..] else {
                return false;
            };
            let mut ps = Command::new("/bin/ps");
            ps.args(["-o", "pgid=", "-o", "command=", "-p", group]);
            let listed = String::from_utf8_lossy(&piped(&mut ps).stdout).into_owned();
            *told.lock().unwrap() = Some((group.to_owned(), started.to_owned(), listed));
            true
        });
        asked.stopped.store(true, Ordering::SeqCst);
    });
    let failed = rig.fetch(server.web(), &[server.host()]).unwrap_err();
    assert_eq!(failed, "github_clone_stopped");
    let (group, started, listed) = seen.lock().unwrap().take().expect("a recorded group");
    assert!(listed.trim_start().starts_with(&group), "{listed}");
    assert!(listed.contains("clone"), "{listed}");
    assert!(!started.is_empty());
}
