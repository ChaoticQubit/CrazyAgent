use super::*;
use crate::editor::git_shim::{Hold, Reach, Reached};
use crate::layout::HOST_HOOKS;
use std::io::Read;
use std::os::unix::fs::PermissionsExt;

/// A stand-in editor server: it listens on its `--port`, starts one child in its group and
/// one in a session of its own, writes their ids and what it could read of the host's state
/// into its data folder, and prints its token. It listens only once no file named `hold` is in
/// that folder, gives its port up when asked for `/lose`, and listens anew under the same
/// descriptor number when asked for `/swap`, writing both numbers into `swapped`.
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
put("leader", $$); put("port", $arg{"--port"}); put("level", $ENV{CRAZYAGENT_IDE_ACCESS});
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
select(undef, undef, undef, 0.02) while -e "$data/hold";
my $server = IO::Socket::INET->new(LocalAddr => "127.0.0.1", LocalPort => $arg{"--port"}, Listen => 8, ReuseAddr => 1) or die;
while (my $client = $server->accept) {
    my ($lose, $swap) = (0, 0);
    while (my $line = <$client>) {
        $lose = 1 if $line =~ m{^GET /lose}; $swap = 1 if $line =~ m{^GET /swap};
        last if $line eq "\r\n";
    }
    if ($swap) {
        my $before = fileno($server);
        close $server;
        $server = IO::Socket::INET->new(LocalAddr => "127.0.0.1", LocalPort => $arg{"--port"}, Listen => 8, ReuseAddr => 1) or die;
        put("swapped", "$before " . fileno($server));
    }
    print $client "HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok";
    if ($lose) { close $server; close $client; sleep 60; exit 0 }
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
        (hide::SERVER, ""),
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
        self.starting_within(idle, Duration::from_secs(20))
    }

    fn starting_within(&self, idle: Duration, start: Duration) -> Arc<Servers> {
        let timing = Timing {
            idle,
            start,
            grace: Duration::from_millis(500),
        };
        Arc::new(Servers::new(&self.state, &HOST_HOOKS, timing))
    }

    fn open(&self, servers: &Arc<Servers>) -> Result<Info, &'static str> {
        open(servers, &self.launch)
    }

    fn folder(&self) -> PathBuf {
        self.state.join("ide/project/p1")
    }

    /// Keeps the next server from listening until the returned file is gone.
    fn hold(&self) -> PathBuf {
        let hold = self.folder().join("server-data/hold");
        fs::create_dir_all(hold.parent().unwrap()).unwrap();
        fs::write(&hold, "").unwrap();
        hold
    }

    /// Waits until a server at a level runs and is about to listen.
    fn started_at(&self, level: &str) -> bool {
        let file = self.folder().join("server-data/level");
        soon(|| fs::read_to_string(&file).is_ok_and(|found| found == level))
    }

    fn data(&self, name: &str) -> String {
        fs::read_to_string(self.folder().join("server-data").join(name)).unwrap()
    }

    fn pid(&self, name: &str) -> Pid {
        Pid::from_raw(self.data(name).parse().unwrap()).unwrap()
    }
}

/// Opens an editor whose records say what its launch says.
fn open(servers: &Arc<Servers>, launch: &Launch) -> Result<Info, &'static str> {
    servers.open(launch, &|| Ok((launch.policy, launch.root.clone())))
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

fn soon(check: impl FnMut() -> bool) -> bool {
    crate::poll_support::poll_until(Instant::now() + Duration::from_secs(10), check)
}

fn gone(pid: Pid) -> bool {
    soon(|| !runs(pid))
}

fn ask(info: &Info, path: &str) -> String {
    let token = fs::read_to_string(&info.token_file).unwrap();
    let mut stream =
        kernel_processes::spawn_gate::connect_tcp_std((Ipv4Addr::LOCALHOST, info.port)).unwrap();
    write!(
        stream,
        "GET {path}?tkn={token} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\n\r\n",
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
    let info = place.open(&servers).unwrap();
    let (grouped, escaped) = (place.pid("grouped"), place.pid("escaped"));
    let _left = [Reaped(grouped), Reaped(escaped)];
    assert_eq!(
        rustix::process::getpgid(Some(escaped)),
        Ok(escaped),
        "the child left the server's group"
    );
    assert!(ask(&info, "/x").ends_with("ok"));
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
    let first = place.open(&servers).unwrap();
    let server = place.pid("grouped");
    assert_eq!(place.open(&servers), Ok(first.clone()));
    assert_eq!(place.pid("grouped"), server);
    let root = place.launch.root.clone();
    let mut saved = place.launch.policy;
    assert_eq!(servers.touch("p1", Some((saved, &root)), true), Ok(true));
    saved.hooks = true;
    assert_eq!(servers.touch("p1", Some((saved, &root)), true), Ok(false));
    assert!(gone(server));
    place.launch.policy = saved;
    let second = place.open(&servers).unwrap();
    assert_eq!(second.port, first.port, "the page keeps its origin");
    let server = place.pid("grouped");
    assert_eq!(servers.touch("p1", None, true), Ok(false));
    assert!(gone(server));
}

#[test]
fn an_untouched_editor_stops_and_a_closed_host_starts_none() {
    let place = place(AgentAccess::Sandboxed);
    let servers = place.servers(Duration::from_millis(300));
    place.open(&servers).unwrap();
    let (grouped, escaped) = (place.pid("grouped"), place.pid("escaped"));
    let _left = [Reaped(grouped), Reaped(escaped)];
    assert!(gone(grouped) && gone(escaped));
    assert!(soon(|| servers.running().is_empty()));
    servers.close();
    assert_eq!(place.open(&servers), Err("editor_closed"));
}

#[test]
fn an_editor_that_is_kept_closed_opens_once_no_hold_is_left() {
    let place = place(AgentAccess::Sandboxed);
    let servers = place.servers(Duration::from_secs(60));
    place.open(&servers).unwrap();
    let own = servers.keep_closed(Some("p1"));
    assert!(place.open(&servers).is_err(), "one that ran is not taken");
    assert_eq!(servers.leave(Some("p1")), Ok(()));
    let all = servers.keep_closed(None);
    let other = servers.keep_closed(Some("p2"));
    assert_eq!(place.open(&servers), Err("projects_moving"));
    drop(own);
    assert_eq!(place.open(&servers), Err("projects_moving"));
    drop(all);
    assert!(place.open(&servers).is_ok(), "only p2 is kept closed");
    assert!(servers.kept_closed("p2") && !servers.kept_closed("p1"));
    drop(other);
}

#[test]
fn dropping_the_host_leaves_no_editor_process() {
    for access in [AgentAccess::Sandboxed, AgentAccess::Full] {
        let place = place(access);
        let servers = place.servers(Duration::from_secs(60));
        let info = place.open(&servers).unwrap();
        let (leader, grouped, escaped) = (
            place.pid("leader"),
            place.pid("grouped"),
            place.pid("escaped"),
        );
        let _left = [Reaped(leader), Reaped(grouped), Reaped(escaped)];
        drop(servers);
        assert!(gone(leader) && gone(grouped), "{access:?}");
        assert!(gone(escaped), "{access:?}");
        assert!(soon(|| !info.token_file.exists()));
    }
}

/// A process another program detaches in the same moment makes a stop say it cannot tell, so the row
/// asks again until one is confirmed.
#[test]
fn at_full_access_a_process_that_left_the_group_ends_too_or_the_stop_says_it_cannot_tell() {
    let confirmed = (0..10).any(|_| {
        let place = place(AgentAccess::Full);
        let servers = place.servers(Duration::from_secs(60));
        place.open(&servers).unwrap();
        let (grouped, escaped) = (place.pid("grouped"), place.pid("escaped"));
        let _left = [Reaped(grouped), Reaped(escaped)];
        assert_eq!(place.data("secret"), "read");
        let stopped = servers.stop("p1");
        assert!([Ok(()), Err(STOP_UNCONFIRMED)].contains(&stopped));
        assert!(stopped.is_err() || !servers.unconfirmed("p1"));
        let left = servers.leave(Some("p1"));
        assert!(stopped.is_err() || left.is_ok());
        assert!(left.is_err() || gone(grouped) && gone(escaped));
        left.is_ok() && servers.leave(None).is_ok()
    });
    assert!(confirmed, "no stop was confirmed");
}

/// Keeps that a stop of a project's Full access editor was not confirmed. Inputs: the editors, the
/// project and what asks again.
pub(crate) fn unconfirm(servers: &Servers, project: &str, ends: Box<dyn Containment>) {
    let left = Left {
        processes: Vec::new(),
        group: None,
        ask: Some(Ask::Followed(Some(ends))),
        under: None,
    };
    let _ = servers.ended(project, Err(left));
}

/// What tells that something is left only once it may, and says when it is asked.
struct Waiting {
    asked: std::sync::mpsc::Sender<()>,
    may: Arc<Mutex<std::sync::mpsc::Receiver<()>>>,
}

impl Containment for Waiting {
    fn end(self: Box<Self>) -> Result<(), &'static str> {
        Err("it runs")
    }

    fn end_or_keep(self: Box<Self>) -> Result<(), kernel_processes::exec::Unconfirmed> {
        let _ = self.asked.send(());
        let _ = locked(&self.may).recv_timeout(Duration::from_secs(60));
        Err(("it runs", Some(self)))
    }
}

#[test]
fn what_is_being_asked_of_is_not_told_to_have_ended_meanwhile() {
    let place = place(AgentAccess::Full);
    let servers = place.servers(Duration::from_secs(60));
    let (asked, begun) = std::sync::mpsc::channel();
    let (let_go, may) = std::sync::mpsc::channel();
    let may = Arc::new(Mutex::new(may));
    unconfirm(&servers, "p1", Box::new(Waiting { asked, may }));
    std::thread::scope(|scope| {
        scope.spawn(|| servers.asked_again());
        begun.recv().unwrap();
        let others = [
            scope.spawn(|| servers.leave(Some("p1")).is_err()),
            scope.spawn(|| servers.leave(None).is_err()),
        ];
        let told =
            crate::poll_support::poll_until(Instant::now() + Duration::from_millis(300), || {
                others.iter().any(|other| other.is_finished())
            });
        drop(let_go);
        assert!(!told, "a call answered before the ask was over");
        assert!(others.into_iter().all(|other| other.join().unwrap()));
    });
}

/// Ends the warden of a confined run, which would end everything in its sandbox: the one process
/// that the run's first one started and that leads a session of its own, as the row's own do not.
/// Inputs: the run's first process and the row's.
pub(crate) fn end_warden(leader: i32, others: &[i32]) {
    let leader = crazyagent_macos_fs::process_ids(leader).expect("it runs");
    let leads = |pid: i32| {
        let pid = Pid::from_raw(pid);
        rustix::process::getsid(pid).ok() == pid
    };
    let pids = crazyagent_macos_fs::all_pids().expect("the processes");
    let wardens: Vec<_> = pids
        .into_iter()
        .filter_map(|pid| Some((pid, crazyagent_macos_fs::birth(pid)?)))
        .filter(|(pid, born)| born.ids.forked_from == leader.unique && leads(*pid))
        .filter(|(pid, _)| !others.contains(pid))
        .collect();
    let [(pid, born)] = wardens.as_slice() else {
        panic!("{wardens:?}");
    };
    crazyagent_macos_fs::signal_born(*pid, born, Signal::KILL.as_raw()).expect("its warden");
}

#[test]
fn a_confined_editor_ends_whole_without_its_warden_or_is_asked_again_until_it_has() {
    for told in [true, false] {
        let place = place(AgentAccess::Sandboxed);
        let servers = place.servers(Duration::from_secs(60));
        place.open(&servers).unwrap();
        let [leader, grouped, escaped] =
            ["leader", "grouped", "escaped"].map(|name| place.pid(name));
        let _left = [Reaped(leader), Reaped(grouped), Reaped(escaped)];
        end_warden(
            leader.as_raw_nonzero().get(),
            &[escaped.as_raw_nonzero().get()],
        );
        let data = place.folder().join("server-data");
        let aside = place.folder().join("aside");
        if !told {
            fs::rename(&data, &aside).unwrap();
            fs::write(&data, "").unwrap();
            assert_eq!(servers.stop("p1"), Err(STOP_UNCONFIRMED));
            assert!(!gone(escaped), "nothing could tell of it");
            assert!(servers.unconfirmed("p1"));
            let left = vec![("p1".to_owned(), Vec::new())];
            assert_eq!(servers.leave(Some("p1")), Err(left.clone()));
            assert_eq!(servers.leave(None), Err(left));
            assert_eq!(servers.touch("p1", None, true), Err(STOP_UNCONFIRMED));
            fs::remove_file(&data).unwrap();
            fs::rename(&aside, &data).unwrap();
        } else {
            assert_eq!(servers.stop("p1"), Ok(()));
        }
        assert_eq!(servers.leave(Some("p1")), Ok(()), "told {told}");
        assert!(gone(leader) && gone(grouped) && gone(escaped));
        assert!(!servers.unconfirmed("p1"));
        assert_eq!(servers.touch("p1", None, true), Ok(false));
    }
}

#[test]
fn a_server_that_never_listens_is_ended_with_its_children() {
    let place = place(AgentAccess::Sandboxed);
    place.hold();
    let servers = place.starting_within(Duration::from_secs(60), Duration::from_secs(2));
    assert_eq!(place.open(&servers), Err("editor_server_start_timeout"));
    for name in ["leader", "grouped", "escaped"] {
        let _left = Reaped(place.pid(name));
        assert!(gone(place.pid(name)), "{name}");
    }
    assert!(!place.folder().join("token").exists());
    assert!(servers.running().is_empty());
}

#[test]
fn a_server_that_exits_or_a_project_name_that_climbs_opens_nothing() {
    let place = place(AgentAccess::Sandboxed);
    fs::write(place.launch.build.join(LAUNCHER), "#!/bin/sh\nexit 3\n").unwrap();
    let servers = place.servers(Duration::from_secs(60));
    assert_eq!(place.open(&servers), Err("editor_server_exited"));
    assert!(servers.running().is_empty());
    let mut other = place.launch.clone();
    other.project = "../up".into();
    assert_eq!(open(&servers, &other), Err("editor_project_invalid"));
}

#[test]
fn an_open_starts_at_the_level_saved_once_it_holds_the_project() {
    let mut place = place(AgentAccess::Sandboxed);
    let servers = place.servers(Duration::from_secs(60));
    let lowered = place.launch.policy;
    let root = place.launch.root.clone();
    place.launch.policy.access = AgentAccess::Full;
    let held = Cell::new(false);
    let opened = servers.open(&place.launch, &|| {
        held.set(servers.running() == ["p1"]);
        Ok((lowered, root.clone()))
    });
    assert!(opened.is_ok());
    assert_eq!(place.data("level"), "sandboxed");
    assert!(held.get(), "the level was read before the project was held");
    assert_eq!(
        servers.open(&place.launch, &|| Err("project_unknown")),
        Err("project_unknown")
    );
    assert!(servers.running().is_empty());
}

#[test]
fn a_save_that_changes_nothing_leaves_a_start_alone_and_a_stop_ends_it() {
    let place = place(AgentAccess::Sandboxed);
    let servers = place.servers(Duration::from_secs(60));
    let saved = Some((place.launch.policy, place.launch.root.as_path()));
    let hold = place.hold();
    std::thread::scope(|threads| {
        let opening = threads.spawn(|| place.open(&servers));
        assert!(place.started_at("sandboxed"));
        let first = place.pid("leader");
        assert_eq!(servers.touch("p1", saved, false), Ok(true));
        fs::remove_file(&hold).unwrap();
        assert!(opening.join().unwrap().is_ok());
        assert_eq!(place.pid("leader"), first);
    });
    assert_eq!(servers.stop("p1"), Ok(()));
    fs::remove_file(place.folder().join("server-data/level")).unwrap();
    place.hold();
    std::thread::scope(|threads| {
        let opening = threads.spawn(|| place.open(&servers));
        assert!(place.started_at("sandboxed"));
        assert_eq!(servers.stop("p1"), Ok(()));
        assert!(!runs(place.pid("leader")));
        assert_eq!(opening.join().unwrap(), Err(STOPPED));
    });
}

#[test]
fn a_removed_project_or_another_folder_stops_the_editor() {
    let place = place(AgentAccess::Sandboxed);
    let servers = place.servers(Duration::from_secs(60));
    let elsewhere = place.state.join("elsewhere");
    for saved in [None, Some((place.launch.policy, elsewhere.as_path()))] {
        place.open(&servers).unwrap();
        let leader = place.pid("leader");
        assert_eq!(servers.touch("p1", saved, false), Ok(false));
        assert!(!runs(leader), "{saved:?}");
        assert!(servers.running().is_empty());
    }
}

/// Asks for a launch's editor without waiting for it. Inputs: the editors and the launch.
fn begin(servers: &Arc<Servers>, launch: &Launch) -> Result<Answer, &'static str> {
    let (policy, root) = (launch.policy, launch.root.clone());
    servers.begin(launch.clone(), move || Ok((policy, root.clone())))
}

/// Waits until a start has ended with a running editor, and names its refusal otherwise.
fn comes_up(servers: &Servers, project: &str) {
    let ended = crate::poll_support::poll_until(Instant::now() + Duration::from_secs(90), || {
        servers.progress(project) != Progress::Starting
    });
    assert!(ended, "{project} is still starting");
    assert_eq!(servers.progress(project), Progress::Running, "{project}");
}

#[test]
fn a_running_editor_that_is_kept_closed_is_not_given_out() {
    let place = place(AgentAccess::Sandboxed);
    let servers = place.servers(Duration::from_secs(60));
    let info = place.open(&servers).unwrap();
    let given = Ok(Answer::Listening(info));
    for kept in [Some("p1"), None] {
        let hold = servers.keep_closed(kept);
        assert_eq!(begin(&servers, &place.launch), Err("projects_moving"));
        assert_eq!(servers.running(), ["p1"], "{kept:?} ends nothing");
        drop(hold);
        assert_eq!(begin(&servers, &place.launch), given, "{kept:?}");
    }
    let _other = servers.keep_closed(Some("p2"));
    assert_eq!(begin(&servers, &place.launch), given);
}

#[test]
fn of_nine_projects_opened_at_once_eight_run() {
    let place = place(AgentAccess::Sandboxed);
    let servers = place.starting_within(Duration::from_secs(600), Duration::from_secs(90));
    let launches: Vec<Launch> = (1..=9)
        .map(|number| Launch {
            project: format!("p{number}"),
            ..place.launch.clone()
        })
        .collect();
    let (ninth, first_eight) = launches.split_last().unwrap();
    for launch in first_eight {
        assert_eq!(begin(&servers, launch), Ok(Answer::Starting));
    }
    assert_eq!(begin(&servers, ninth), Err("editor_servers_full"));
    for launch in first_eight {
        comes_up(&servers, &launch.project);
    }
    assert_eq!(servers.running().len(), 8);
    let stopped = servers.stop(&first_eight[0].project);
    assert!(
        matches!(stopped, Ok(()) | Err(STOP_UNCONFIRMED)),
        "{stopped:?}"
    );
    assert_eq!(begin(&servers, ninth), Ok(Answer::Starting));
    comes_up(&servers, &ninth.project);
}

#[test]
fn a_taken_port_is_left_for_once_and_used_again_when_free() {
    let place = place(AgentAccess::Sandboxed);
    let other = kernel_processes::spawn_gate::bind_tcp_std((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = other.local_addr().unwrap().port();
    let record = place.folder().join(PORT_FILE);
    fs::create_dir_all(place.folder()).unwrap();
    fs::write(&record, format!("{port}\n")).unwrap();
    let servers = place.servers(Duration::from_secs(60));
    assert_ne!(place.open(&servers).unwrap().port, port);
    assert_eq!(fs::read_to_string(&record).unwrap(), format!("{port}\n"));
    servers.stop("p1").unwrap();
    drop(other);
    assert_eq!(place.open(&servers).unwrap().port, port);
}

#[test]
fn a_crashed_server_is_cleared_away_and_opens_again() {
    let place = place(AgentAccess::Sandboxed);
    let servers = place.servers(Duration::from_secs(60));
    let info = place.open(&servers).unwrap();
    let (leader, escaped) = (place.pid("leader"), place.pid("escaped"));
    let _left = Reaped(escaped);
    rustix::process::kill_process(leader, Signal::KILL).unwrap();
    assert!(soon(|| servers.running().is_empty()));
    assert!(gone(escaped));
    assert!(!info.token_file.exists());
    let again = place.open(&servers).unwrap();
    assert!(ask(&again, "/x").ends_with("ok"));
}

#[test]
fn another_process_on_the_servers_port_hears_nothing_and_the_editor_stops() {
    let place = place(AgentAccess::Sandboxed);
    let servers = place.servers(Duration::from_secs(60));
    let info = place.open(&servers).unwrap();
    let port: u16 = place.data("port").parse().unwrap();
    assert!(ask(&info, "/lose").ends_with("ok"));
    let mut taken = None;
    assert!(soon(|| {
        let bound = kernel_processes::spawn_gate::bind_tcp_std((Ipv4Addr::LOCALHOST, port));
        taken = bound.ok();
        taken.is_some()
    }));
    let reply = ask(&info, "/x");
    assert!(reply.starts_with("HTTP/1.1 502 "), "{reply}");
    let (mut heard, _) = kernel_processes::spawn_gate::accept_tcp_std(&taken.unwrap()).unwrap();
    let mut sent = Vec::new();
    heard.read_to_end(&mut sent).unwrap();
    assert_eq!(sent, b"");
    assert!(soon(|| servers.running().is_empty()));
}

#[test]
fn another_socket_under_the_same_descriptor_number_gets_no_token() {
    let place = place(AgentAccess::Sandboxed);
    let servers = place.servers(Duration::from_secs(60));
    let info = place.open(&servers).unwrap();
    assert!(ask(&info, "/swap").ends_with("ok"));
    let swapped = place.data("swapped");
    let (before, after) = swapped.split_once(' ').unwrap();
    assert_eq!(before, after, "the new listener has the old one's number");
    let reply = ask(&info, "/x");
    assert!(reply.starts_with("HTTP/1.1 502 "), "{reply}");
    assert!(soon(|| servers.running().is_empty()));
}

#[test]
fn a_stranger_on_the_port_before_the_server_listens_refuses_the_start_and_hears_nothing() {
    let place = place(AgentAccess::Sandboxed);
    let hold = place.hold();
    let servers = place.servers(Duration::from_secs(60));
    std::thread::scope(|scope| {
        let opening = scope.spawn(|| place.open(&servers));
        assert!(place.started_at("sandboxed"));
        let port: u16 = place.data("port").parse().unwrap();
        let stranger =
            kernel_processes::spawn_gate::bind_tcp_std((Ipv4Addr::LOCALHOST, port)).unwrap();
        fs::remove_file(&hold).unwrap();
        assert_eq!(
            opening.join().unwrap().err(),
            Some("editor_server_port_taken")
        );
        stranger.set_nonblocking(true).unwrap();
        while let Ok((mut heard, _)) = kernel_processes::spawn_gate::accept_tcp_std(&stranger) {
            heard.set_nonblocking(false).unwrap();
            let mut sent = Vec::new();
            heard.read_to_end(&mut sent).unwrap();
            assert_eq!(sent, b"");
        }
    });
    assert!(servers.running().is_empty());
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
    place.open(&servers).unwrap();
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
    place.open(&servers).unwrap();
    assert_eq!(place.data("socket"), "");
    assert!(!place.state.join("ide/project/p1/capability").exists());
    servers.stop("p1").unwrap();
}

#[test]
fn a_start_holds_only_the_shipped_extension_before_it_hands_out_the_capability() {
    let place = place(AgentAccess::Sandboxed);
    let extensions = place.folder().join("extensions");
    let planted = extensions.join("other.extension-1.0.0");
    fs::create_dir_all(&planted).unwrap();
    fs::write(planted.join("package.json"), "{}").unwrap();
    let timing = Timing {
        idle: Duration::from_secs(60),
        start: Duration::from_secs(20),
        grace: Duration::from_millis(500),
    };
    let servers = Servers::new(&place.state, &HOST_HOOKS, timing);
    let servers = Arc::new(servers.with_bridge(Arc::new(NoAgents)));
    place.open(&servers).unwrap();
    assert!(crate::editor::builtin::shipped(&extensions));
    servers.stop("p1").unwrap();

    fs::create_dir_all(planted.join("stuck")).unwrap();
    fs::write(planted.join("stuck/file"), "").unwrap();
    let mode = |bits| {
        let permissions = fs::Permissions::from_mode(bits);
        fs::set_permissions(planted.join("stuck"), permissions).unwrap();
    };
    mode(0o500);
    let refused = place.open(&servers).map(|_| ());
    mode(0o700);
    assert_eq!(refused, Err("editor_extension_unavailable"));
    assert!(!place.folder().join("capability").exists());
    assert!(servers.running().is_empty());
}

/// A host that has git for its editors.
struct HasGit;

impl OwnGit for HasGit {
    fn program(&self) -> Option<PathBuf> {
        Some("/usr/bin/git".into())
    }

    fn hold(&self, _: &str) -> Result<Box<dyn Hold>, String> {
        Err("no index".into())
    }

    fn reach(&self, _: &str, _: &Reach<'_>) -> Result<Reached, String> {
        Err("no remote".into())
    }
}

#[test]
fn an_editor_below_full_access_starts_the_hosts_program_as_its_git() {
    for (access, wanted) in [(AgentAccess::Sandboxed, true), (AgentAccess::Full, false)] {
        let place = place(access);
        let timing = Timing {
            idle: Duration::from_secs(60),
            start: Duration::from_secs(20),
            grace: Duration::from_millis(500),
        };
        let servers = Servers::new(&place.state, &HOST_HOOKS, timing);
        let servers = Arc::new(servers.with_git(Arc::new(HasGit)));
        place.open(&servers).unwrap();
        assert!(servers.stop("p1").is_ok() || !wanted);
        let machine = lock::machine_folder(&place.folder().join("server-data"));
        let settings = fs::read_to_string(machine.join("settings.json")).unwrap();
        assert_eq!(settings.contains("\"git.path\""), wanted, "{access:?}");
        assert_eq!(machine.join("git").exists(), wanted);
    }
}
