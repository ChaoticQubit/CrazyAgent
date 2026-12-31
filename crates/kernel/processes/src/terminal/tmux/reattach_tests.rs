use super::*;
use crate::terminal::tmux::test_seams::{test_confinement, test_hooks};

/// Ends a row's tmux server when the row ends, passed or failed.
struct Ended {
    tmux: PathBuf,
    socket: PathBuf,
}

impl Drop for Ended {
    fn drop(&mut self) {
        let _ = crate::spawn_gate::status(
            Command::new(&self.tmux)
                .arg("-S")
                .arg(&self.socket)
                .arg("kill-server")
                .env_clear()
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null()),
        );
    }
}

/// A host on a fresh private folder under `home`, with the guard that ends its server.
/// Input: the row's home folder. Output: the host, the guard and the folder.
fn host_in(home: &Path) -> (Tmux, Ended, PathBuf) {
    let folder = home.join("terminal");
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&folder)
        .unwrap();
    let tmux = installed(home).expect("tmux is required for this test");
    let host = Tmux::open(
        Some(tmux.clone()),
        &folder,
        test_confinement(),
        test_hooks(),
    );
    let ended = Ended {
        tmux,
        socket: host.socket(),
    };
    (host, ended, folder)
}

/// A second host on the folder of a live server, as after an engine restart, reattaches
/// with the variables a lead's environment set still on the server.
#[test]
fn a_reattach_to_a_live_server_keeps_the_lead_environment() {
    let home = tempfile::tempdir().unwrap();
    let (first, _ended, folder) = host_in(home.path());
    let control = first.control().unwrap();
    control.run("set-environment -g LEAD_ONLY kept").unwrap();
    let again = Tmux::open(
        first.executable.clone(),
        &folder,
        test_confinement(),
        test_hooks(),
    );
    let shown = again.control().unwrap().run("show-environment -g").unwrap();
    assert_eq!(variable_names(&shown), ["LEAD_ONLY"]);
}

/// A server the engine did not start, holding a planted variable, is emptied on the first
/// connect, and a server started again after it ended is emptied again.
#[test]
fn a_server_no_connect_emptied_is_emptied_on_connect_and_after_a_restart() {
    let home = tempfile::tempdir().unwrap();
    let (host, ended, folder) = host_in(home.path());
    let planted = crate::spawn_gate::status(
        Command::new(&ended.tmux)
            .args(["-u", "-f", "/dev/null", "-S"])
            .arg(&ended.socket)
            .args(["new-session", "-d", "-s", SESSION, "-n", HOLDER, "cat"])
            .env_clear()
            .env("PATH", SERVER_PATH)
            .env("PLANTED_TOKEN", "planted")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
    )
    .unwrap();
    assert!(planted.success());
    let control = host.control().unwrap();
    assert!(variable_names(&control.run("show-environment -g").unwrap()).is_empty());
    control.run("kill-server").ok();
    drop(control);
    let restarted = Tmux::open(
        host.executable.clone(),
        &folder,
        test_confinement(),
        test_hooks(),
    );
    let shown = restarted
        .control()
        .unwrap()
        .run("show-environment -g")
        .unwrap();
    assert!(variable_names(&shown).is_empty());
}

/// A tmux client a row stops, so its server, once told to end, waits for it and goes on
/// ending. It is killed when the row ends.
struct Stopped(Child);

impl Drop for Stopped {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Sends one signal to a process the row started. Input: the pid and the signal.
fn signal(pid: u32, signal: rustix::process::Signal) {
    let pid = rustix::process::Pid::from_raw(i32::try_from(pid).unwrap()).unwrap();
    rustix::process::kill_process(pid, signal).unwrap();
}

/// Tells a row's server to end and returns once it closes every new connection. The caller
/// stopped one of its clients first, so it goes on ending. Input: the guard of the server.
fn begin_end(ended: &Ended) {
    let told = crate::spawn_gate::status(
        Command::new(&ended.tmux)
            .arg("-S")
            .arg(&ended.socket)
            .arg("kill-server")
            .env_clear()
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
    )
    .unwrap();
    assert!(told.success());
    until_ending(&ended.socket);
}

/// Returns once the server at a socket closes every new connection, which macOS also shows by
/// refusing a read timeout on one. Input: the socket.
fn until_ending(socket: &Path) {
    let until = Instant::now() + REPLY_TIME;
    loop {
        let mut probe = crate::spawn_gate::connect_unix_std(socket).unwrap();
        let closed = probe
            .set_read_timeout(Some(Duration::from_millis(100)))
            .is_err();
        if closed || matches!(probe.read(&mut [0; 1]), Ok(0)) {
            return;
        }
        assert!(Instant::now() < until, "the server is ending");
    }
}

/// Attaches a client to a row's server and stops it. Input: the guard of the server.
/// Output: the client.
fn stopped_client(ended: &Ended) -> Stopped {
    let mut client = Stopped(
        crate::spawn_gate::spawn(
            Command::new(&ended.tmux)
                .arg("-S")
                .arg(&ended.socket)
                .args(["-C", "attach", "-t", SESSION])
                .env_clear()
                .env("PATH", SERVER_PATH)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null()),
        )
        .unwrap(),
    );
    let mut attached = [0; 1];
    let output = client.0.stdout.as_mut().unwrap();
    output.read_exact(&mut attached).unwrap();
    signal(client.0.id(), rustix::process::Signal::STOP);
    client
}

/// Starts a server under `home` and leaves it ending: it takes connections and closes them
/// until its stopped client goes on. Input: the row's home folder. Output: the client, the
/// guard, the terminal folder and the server's pid.
fn ending_server(home: &Path) -> (Stopped, Ended, PathBuf, u32) {
    let (host, ended, folder) = host_in(home);
    drop(host.control().unwrap());
    let server = host.server_pid().expect("the server listens");
    let client = stopped_client(&ended);
    begin_end(&ended);
    (client, ended, folder, server)
}

/// Writes a program that runs tmux and, once `drops` of its runs ended, lets the stopped
/// client go on, so the server ends only after it closed that many connects. Input: the
/// row's home folder, the real tmux, the count, the client and what each later run does
/// first. Output: a host on `folder` that runs the program.
fn releasing_host(
    home: &Path,
    ended: &Ended,
    folder: &Path,
    drops: usize,
    client: &Stopped,
    later: &str,
) -> Tmux {
    let program = home.join("tmux-releasing");
    let counts = home.join("run");
    std::fs::write(
        &program,
        format!(
            "#!/bin/sh\n[ -d '{counts}{drops}' ] && {{ {later}; }}\n'{tmux}' \"$@\"\nn=1\nwhile ! mkdir \"{counts}$n\" 2>/dev/null; do n=$((n+1)); done\n[ $n = {drops} ] && kill -CONT {pid}\n",
            counts = counts.display(),
            tmux = ended.tmux.display(),
            pid = client.0.id(),
        ),
    )
    .unwrap();
    std::fs::set_permissions(
        &program,
        std::os::unix::fs::PermissionsExt::from_mode(0o755),
    )
    .unwrap();
    Tmux::open(Some(program), folder, test_confinement(), test_hooks())
}

/// The pid of the server a control client talks to. Input: the client. Output: the pid.
fn pid_of(control: &Control) -> u32 {
    let lines = control
        .run("display-message -p '#{pid}'")
        .expect("the server answers");
    String::from_utf8_lossy(&lines[0]).trim().parse().unwrap()
}

/// A connect whose client an ending server closes waits for that server's end, then starts
/// a new one with an empty environment.
#[test]
fn a_connect_an_ending_server_closed_starts_a_new_server_once_it_ended() {
    let home = tempfile::tempdir().unwrap();
    let (client, ended, folder, server) = ending_server(home.path());
    let host = releasing_host(home.path(), &ended, &folder, 1, &client, ":");
    let control = host.control().unwrap();
    assert!(
        home.path().join("run1").is_dir(),
        "the server closed a first"
    );
    assert_ne!(pid_of(&control), server);
    assert!(variable_names(&control.run("show-environment -g").unwrap()).is_empty());
}

/// Two hosts whose clients one ending server closed both get a control, on one new server.
#[test]
fn two_connects_an_ending_server_closed_share_one_new_server() {
    let home = tempfile::tempdir().unwrap();
    let (client, ended, folder, server) = ending_server(home.path());
    let hosts = [(); 2].map(|()| releasing_host(home.path(), &ended, &folder, 2, &client, ":"));
    let controls = std::thread::scope(|scope| {
        let connects = hosts
            .each_ref()
            .map(|host| scope.spawn(|| host.control().unwrap()));
        connects.map(|connect| connect.join().unwrap())
    });
    let servers = controls.each_ref().map(|control| pid_of(control));
    assert_eq!(servers[0], servers[1]);
    assert_ne!(servers[0], server);
}

/// A server that goes on ending is refused within the bound, at once when no start is
/// allowed, and keeps its socket: no second server binds it.
#[test]
fn a_server_that_never_finishes_ending_is_refused_within_the_bound() {
    let home = tempfile::tempdir().unwrap();
    let (_client, ended, folder, server) = ending_server(home.path());
    let bound = std::fs::symlink_metadata(&ended.socket).unwrap().ino();
    let host = Tmux::open(
        Some(ended.tmux.clone()),
        &folder,
        test_confinement(),
        test_hooks(),
    );
    let unavailable = Some("terminal_unavailable".to_owned());
    assert_eq!(
        host.control_with(false).err().map(|error| error.0),
        unavailable
    );
    let asked = Instant::now();
    assert_eq!(host.control().err().map(|error| error.0), unavailable);
    let took = asked.elapsed();
    assert!(took >= CLOSE_TIME && took < REPLY_TIME, "took {took:?}");
    assert_eq!(
        std::fs::symlink_metadata(&ended.socket).unwrap().ino(),
        bound
    );
    assert_eq!(
        rustix::process::test_kill_process(
            rustix::process::Pid::from_raw(i32::try_from(server).unwrap()).unwrap()
        ),
        Ok(())
    );
}

/// A new server that does not start after the old one ended is tried once, and a tmux that
/// starts none where none listened is not tried again.
#[test]
fn a_new_server_that_does_not_start_is_tried_once() {
    let home = tempfile::tempdir().unwrap();
    let (client, ended, folder, _) = ending_server(home.path());
    let tries = home.path().join("tries");
    let failing = format!("echo try >> '{}'; exit 1", tries.display());
    let host = releasing_host(home.path(), &ended, &folder, 1, &client, &failing);
    let tried = || std::fs::read_to_string(&tries).unwrap().lines().count();
    let refused = || host.control().err().map(|error| error.0);
    assert_eq!(refused(), Some("terminal_unavailable".to_owned()));
    assert_eq!(tried(), 1);
    assert_eq!(refused(), Some("terminal_unavailable".to_owned()));
    assert_eq!(tried(), 2);
}

/// An agent starts while the server its host holds a control on ends: the held client is
/// stopped, so it closes only after the start asked through it.
#[test]
fn an_agent_starts_when_the_held_server_ends_under_the_start() {
    let home = tempfile::tempdir().unwrap();
    let (host, ended, _) = host_in(home.path());
    let command = PaneCommand {
        argv: vec!["/bin/sleep".into(), "60".into()],
        cwd: home.path().to_path_buf(),
        env: Vec::new(),
    };
    let held = host.control().unwrap();
    let server = pid_of(&held);
    let client = held.child.lock().unwrap().as_ref().unwrap().id();
    signal(client, rustix::process::Signal::STOP);
    begin_end(&ended);
    let agent = AgentId::team(1).unwrap();
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let until = Instant::now() + REPLY_TIME;
            while held.state.lock().unwrap().pending.is_empty() && Instant::now() < until {
                std::thread::yield_now();
            }
            signal(client, rustix::process::Signal::CONT);
        });
        host.spawn(&agent, &command).unwrap();
    });
    assert_eq!(host.alive().unwrap(), vec![agent]);
    assert_ne!(pid_of(&host.control().unwrap()), server);
}

/// A tmux that cannot run is refused without the wait for an end while the server lives on.
#[test]
fn a_tmux_that_cannot_run_is_refused_at_once_beside_a_live_server() {
    let home = tempfile::tempdir().unwrap();
    let (live, _ended, folder) = host_in(home.path());
    let server = pid_of(&live.control().unwrap());
    let broken = Tmux::open(
        Some("/usr/bin/false".into()),
        &folder,
        test_confinement(),
        test_hooks(),
    );
    let asked = Instant::now();
    assert_eq!(
        broken.control().err().map(|error| error.0),
        Some("terminal_unavailable".to_owned())
    );
    let took = asked.elapsed();
    assert!(took < CLOSE_TIME, "took {took:?}");
    assert_eq!(pid_of(&live.control().unwrap()), server);
}

/// A server that ends after it answered a connect's first question is started again.
#[test]
fn a_connect_whose_server_ends_after_its_first_answer_starts_a_new_server() {
    let home = tempfile::tempdir().unwrap();
    let (live, ended, folder) = host_in(home.path());
    let server = pid_of(&live.control().unwrap());
    let (program, once) = (home.path().join("tmux-ending"), home.path().join("once"));
    std::fs::write(
        &program,
        format!(
            "#!/bin/sh\nmkdir '{once}' 2>/dev/null || exec '{tmux}' \"$@\"\n'{tmux}' \"$@\" | while IFS= read -r line; do\nprintf '%s\\n' \"$line\"\ncase \"$line\" in *' end') '{tmux}' -S '{socket}' kill-server;; esac\ndone\n",
            once = once.display(),
            tmux = ended.tmux.display(),
            socket = ended.socket.display(),
        ),
    )
    .unwrap();
    std::fs::set_permissions(
        &program,
        std::os::unix::fs::PermissionsExt::from_mode(0o755),
    )
    .unwrap();
    let host = Tmux::open(Some(program), &folder, test_confinement(), test_hooks());
    let control = host.control().unwrap();
    assert!(once.is_dir(), "the first connect met the live server");
    assert_ne!(pid_of(&control), server);
    assert!(variable_names(&control.run("show-environment -g").unwrap()).is_empty());
}

/// An agent that starts while the host ends its last terminals gets a new server, which the
/// close neither waits on nor cuts off from its socket.
#[test]
fn an_agent_that_starts_while_the_host_closes_keeps_its_new_server() {
    let home = tempfile::tempdir().unwrap();
    let (first, ended, folder) = host_in(home.path());
    let server = pid_of(&first.control().unwrap());
    let client = stopped_client(&ended);
    let host = releasing_host(home.path(), &ended, &folder, 2, &client, ":");
    assert_eq!(pid_of(&host.control().unwrap()), server);
    drop(first);
    let command = PaneCommand {
        argv: vec!["/bin/sleep".into(), "60".into()],
        cwd: home.path().to_path_buf(),
        env: Vec::new(),
    };
    let agent = AgentId::team(1).unwrap();
    let closed = std::thread::scope(|scope| {
        let closing = scope.spawn(|| host.close(&[]).map_err(|error| error.0));
        until_ending(&ended.socket);
        host.spawn(&agent, &command).unwrap();
        closing.join().unwrap()
    });
    assert_eq!(closed, Ok(()));
    assert!(host.running(), "the new server keeps its socket");
    assert_eq!(host.alive().unwrap(), vec![agent]);
    assert_ne!(pid_of(&host.control().unwrap()), server);
}
