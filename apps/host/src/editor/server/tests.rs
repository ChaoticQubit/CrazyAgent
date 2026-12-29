use super::*;
use crate::layout::HOST_HOOKS;
use std::io::Read;
use std::os::unix::fs::PermissionsExt;

/// A stand-in editor server: it listens on its `--port`, starts one child in its group and
/// one in a session of its own, writes their ids and what it could read of the host's state
/// into its data folder, and prints its token.
const STAND_IN: &str = r#"
use strict; use warnings; use POSIX (); use IO::Socket::INET;
my %arg; for my $i (0 .. $#ARGV) { $arg{$ARGV[$i]} = $ARGV[$i + 1] // "" if $ARGV[$i] =~ /^--/ }
my $data = $arg{"--server-data-dir"};
sub put { open(my $out, ">", "$data/$_[0]") or die; print $out $_[1]; close $out }
for my $name (qw(grouped escaped)) {
    my $pid = fork() // die;
    if (!$pid) {
        POSIX::setsid() if $name eq "escaped";
        close STDOUT; close STDERR;
        sleep 60; exit 0;
    }
    put($name, $pid);
}
my $read = open(my $in, "<", "$data/../../../../secret") ? "read" : "denied";
put("secret", $read);
put("socket", $ENV{"CRAZYAGENT_IDE_SOCKET"} // "");
if (my $path = $ENV{"CRAZYAGENT_IDE_SOCKET"}) {
    require IO::Socket::UNIX;
    open($in, "<", $ENV{"CRAZYAGENT_IDE_CAPABILITY_FILE"}) or die; my $capability = <$in>;
    my $host = IO::Socket::UNIX->new(Peer => $path) or die;
    my $call = '{"name":"ide.session","args":{}}';
    print $host "CAI1\0", pack("H*", $capability), pack("N", length $call), $call;
    local $/; put("bridge", substr(<$host>, 4));
}
open($in, "<", $arg{"--connection-token-file"}) or die; my $token = <$in>;
print "Web UI available at http://127.0.0.1/?tkn=$token\n"; STDOUT->flush();
my $server = IO::Socket::INET->new(LocalAddr => "127.0.0.1", LocalPort => $arg{"--port"}, Listen => 8, ReuseAddr => 1) or die;
while (my $client = $server->accept) {
    while (my $line = <$client>) { last if $line eq "\r\n" }
    print $client "HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok";
    close $client;
}
"#;

struct Place {
    _held: tempfile::TempDir,
    state: PathBuf,
    launch: Launch,
}

fn place(access: AgentAccess) -> Place {
    let held = tempfile::tempdir().unwrap();
    let top = fs::canonicalize(held.path()).unwrap();
    let (state, root, build) = (
        top.join("state"),
        top.join("project"),
        top.join("state/build"),
    );
    for folder in [&state, &root, &build.join("bin"), &build.join("out")] {
        fs::create_dir_all(folder).unwrap();
    }
    fs::create_dir_all(build.join(proxy::PRE)).unwrap();
    fs::write(state.join("secret"), "host state").unwrap();
    let launcher = "#!/bin/sh\nexec /usr/bin/perl \"$(dirname \"$0\")/../stand-in.pl\" \"$@\"\n";
    for (name, text) in [
        (LAUNCHER, launcher),
        ("node", ""),
        (SERVER_MAIN, ""),
        ("stand-in.pl", STAND_IN),
    ] {
        fs::write(build.join(name), text).unwrap();
    }
    let mode = fs::Permissions::from_mode(0o755);
    fs::set_permissions(build.join(LAUNCHER), mode).unwrap();
    let launch = Launch {
        project: "p1".into(),
        root,
        build,
        policy: Policy {
            access,
            network: AgentNetwork::None,
            hooks: false,
            agent_files: IdeAgentFiles::AllowAll,
        },
        agents: Vec::new(),
    };
    Place {
        _held: held,
        state,
        launch,
    }
}

impl Place {
    fn servers(&self, idle: Duration) -> Arc<Servers> {
        let timing = Timing {
            idle,
            start: Duration::from_secs(20),
            grace: Duration::from_millis(500),
        };
        Arc::new(Servers::new(&self.state, &HOST_HOOKS, timing))
    }

    fn data(&self, name: &str) -> String {
        let folder = self.state.join("ide/project/p1/server-data");
        fs::read_to_string(folder.join(name)).unwrap()
    }

    fn pid(&self, name: &str) -> Pid {
        Pid::from_raw(self.data(name).parse().unwrap()).unwrap()
    }
}

/// Ends a process a failed row would leave.
struct Reaped(Pid);

impl Drop for Reaped {
    fn drop(&mut self) {
        let _ = rustix::process::kill_process(self.0, Signal::KILL);
    }
}

fn runs(pid: Pid) -> bool {
    rustix::process::test_kill_process(pid).is_ok()
}

fn gone(pid: Pid) -> bool {
    crate::poll_support::poll_until(Instant::now() + Duration::from_secs(10), || !runs(pid))
}

fn ask(info: &Info) -> String {
    let token = fs::read_to_string(&info.token_file).unwrap();
    let mut stream =
        kernel_processes::spawn_gate::connect_tcp_std((Ipv4Addr::LOCALHOST, info.port)).unwrap();
    write!(
        stream,
        "GET /x HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nCookie: vscode-tkn={token}\r\n\r\n",
        info.port
    )
    .unwrap();
    let mut reply = String::new();
    stream.read_to_string(&mut reply).unwrap();
    reply
}

#[test]
fn a_child_that_calls_setsid_is_gone_after_stop() {
    let place = place(AgentAccess::Sandboxed);
    let servers = place.servers(Duration::from_secs(60));
    let info = servers.open(&place.launch).unwrap();
    let (grouped, escaped) = (place.pid("grouped"), place.pid("escaped"));
    let _left = [Reaped(grouped), Reaped(escaped)];
    assert_eq!(
        rustix::process::getpgid(Some(escaped)),
        Ok(escaped),
        "the child left the server's group"
    );
    assert!(ask(&info).ends_with("ok"));
    assert_eq!(place.data("secret"), "denied");
    assert_eq!(servers.running(), ["p1"]);

    assert_eq!(servers.stop("p1"), Ok(()));

    assert!(gone(grouped) && gone(escaped));
    assert!(!info.token_file.exists());
    assert!(
        kernel_processes::spawn_gate::connect_tcp_std((Ipv4Addr::LOCALHOST, info.port)).is_err()
    );
    let log = fs::read_to_string(info.token_file.with_file_name("server.log")).unwrap();
    assert!(log.contains("tkn=<redacted>"), "{log}");
}

#[test]
fn an_open_reuses_the_server_until_the_saved_policy_changes() {
    let mut place = place(AgentAccess::Sandboxed);
    let servers = place.servers(Duration::from_secs(60));
    let first = servers.open(&place.launch).unwrap();
    let server = place.pid("grouped");
    assert_eq!(servers.open(&place.launch), Ok(first.clone()));
    assert_eq!(place.pid("grouped"), server);
    let root = place.launch.root.clone();
    let mut saved = place.launch.policy;
    assert_eq!(servers.touch("p1", Some((saved, &root)), true), Ok(true));
    saved.hooks = true;
    assert_eq!(servers.touch("p1", Some((saved, &root)), true), Ok(false));
    assert!(gone(server));
    place.launch.policy = saved;
    let second = servers.open(&place.launch).unwrap();
    assert_eq!(second.port, first.port, "the page keeps its origin");
    let server = place.pid("grouped");
    assert_eq!(servers.touch("p1", None, true), Ok(false));
    assert!(gone(server));
}

#[test]
fn an_untouched_editor_stops_and_a_closed_host_starts_none() {
    let place = place(AgentAccess::Sandboxed);
    let servers = place.servers(Duration::from_millis(300));
    servers.open(&place.launch).unwrap();
    let (grouped, escaped) = (place.pid("grouped"), place.pid("escaped"));
    let _left = [Reaped(grouped), Reaped(escaped)];
    assert!(gone(grouped) && gone(escaped));
    assert!(crate::poll_support::poll_until(
        Instant::now() + Duration::from_secs(10),
        || servers.running().is_empty()
    ));
    servers.close();
    assert_eq!(servers.open(&place.launch), Err("editor_closed"));
}

#[test]
fn dropping_the_host_leaves_no_editor_process() {
    let place = place(AgentAccess::Sandboxed);
    let servers = place.servers(Duration::from_secs(60));
    let info = servers.open(&place.launch).unwrap();
    let escaped = place.pid("escaped");
    let _left = Reaped(escaped);
    drop(servers);
    assert!(gone(escaped));
    assert!(!info.token_file.exists());
}

#[test]
fn at_full_access_a_process_that_left_the_group_is_reported() {
    let place = place(AgentAccess::Full);
    let servers = place.servers(Duration::from_secs(60));
    servers.open(&place.launch).unwrap();
    let (grouped, escaped) = (place.pid("grouped"), place.pid("escaped"));
    let _left = [Reaped(grouped), Reaped(escaped)];
    assert_eq!(place.data("secret"), "read");
    assert_eq!(servers.stop("p1"), Err(STOP_UNCONFIRMED));
    assert!(servers.unconfirmed("p1"));
    assert!(gone(grouped));
    assert!(runs(escaped));
}

#[test]
fn a_build_that_never_listens_leaves_nothing_running() {
    let place = place(AgentAccess::Sandboxed);
    let silent = "#!/bin/sh\necho $$ > \"$PWD/launcher\"\nexit 3\n";
    fs::write(place.launch.build.join(LAUNCHER), silent).unwrap();
    let servers = place.servers(Duration::from_secs(60));
    assert_eq!(servers.open(&place.launch), Err("editor_server_exited"));
    assert!(servers.running().is_empty());
    let mut other = place.launch.clone();
    other.project = "../up".into();
    assert_eq!(servers.open(&other), Err("editor_project_invalid"));
}

#[test]
fn a_full_access_server_an_earlier_host_left_is_ended_by_its_record() {
    let mut place = place(AgentAccess::Full);
    let folder = place.state.join("ide/project/p1");
    fs::create_dir_all(&folder).unwrap();
    let data = folder.join("server-data");
    let mut left = Command::new("/bin/sh")
        .args(["-c", "sleep 60; :"])
        .arg(&data)
        .process_group(0)
        .spawn()
        .unwrap();
    let mut other = Command::new("/bin/sleep")
        .arg("60")
        .process_group(0)
        .spawn()
        .unwrap();
    place.launch.project = "p2".into();
    let second = place.state.join("ide/project/p2");
    fs::create_dir_all(&second).unwrap();
    fs::write(folder.join(PID_FILE), format!("{}\n", left.id())).unwrap();
    fs::write(second.join(PID_FILE), format!("{}\n", other.id())).unwrap();

    place.servers(Duration::from_secs(60)).sweep_left();

    let ended = left.wait().unwrap();
    let kept = other.try_wait().unwrap().is_none();
    let _ = other.kill();
    let _ = other.wait();
    assert!(!ended.success() && kept);
}

/// An editor with no agents behind its bridge.
struct NoAgents;

impl crate::editor::bridge::Agents for NoAgents {
    fn listed(&self, _: &str) -> Result<Vec<sdk::generated::agents::Agent>, String> {
        Ok(Vec::new())
    }

    fn sent(&self, _: &str, _: String) -> Result<(), String> {
        Err("agents_not_running".into())
    }
}

#[test]
fn a_confined_editor_reaches_its_bridge_and_a_stop_removes_it() {
    let place = place(AgentAccess::Sandboxed);
    let timing = Timing {
        idle: Duration::from_secs(60),
        start: Duration::from_secs(20),
        grace: Duration::from_millis(500),
    };
    let servers = Servers::new(&place.state, &HOST_HOOKS, timing);
    let servers = Arc::new(servers.with_bridge(Arc::new(NoAgents)));
    servers.open(&place.launch).unwrap();
    let reply = place.data("bridge");
    assert!(reply.contains(r#""kind":"ok""#), "{reply}");
    let socket = PathBuf::from(place.data("socket"));
    let capability = place.state.join("ide/project/p1/capability");
    assert!(socket.exists() && !capability.exists());
    servers.stop("p1").unwrap();
    assert!(!socket.exists());
}

#[test]
fn an_editor_with_no_bridge_is_told_of_none() {
    let place = place(AgentAccess::Sandboxed);
    let servers = place.servers(Duration::from_secs(60));
    servers.open(&place.launch).unwrap();
    assert_eq!(place.data("socket"), "");
    assert!(!place.state.join("ide/project/p1/capability").exists());
    servers.stop("p1").unwrap();
}
