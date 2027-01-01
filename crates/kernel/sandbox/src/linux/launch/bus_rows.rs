use super::own_git_rows::{Site, collected};
use crate::linux::launch::*;
use rustix::net::{AddressFamily, RecvFlags, SocketAddrUnix, SocketFlags, SocketType};
use std::io::{BufRead, BufReader};
use std::os::fd::OwnedFd;
use std::process::Child;

/// Every launch of a site's agent on one network: under the Landlock helper alone and in
/// bubblewrap's namespaces, each with the call supervisor and without, and on bubblewrap alone where
/// the network is off, the only one it holds. Inputs: the site, the network and the sockets setting.
/// Output: each launch with its name.
fn launches(
    site: &Site,
    network: &SandboxNetwork,
    sockets: LinuxSockets,
) -> Vec<(&'static str, LinuxSandbox)> {
    let agent = || site.agent_on(network.clone()).limit_sockets(sockets);
    let helper = helper_beside_engine().unwrap();
    let data = site.root.join("data");
    let detected = |bwraps: &[&Path]| {
        let launch = LinuxSandbox::detect_among(agent(), &helper, bwraps).unwrap();
        let launch = launch.supervise(LinuxSupervisor::On, Some(&data));
        assert!(launch.supervision().is_some(), "no call supervisor here");
        launch
    };
    let landlock = detected(&[]);
    let bwraps: Vec<&Path> = BWRAP_PATHS.iter().map(Path::new).collect();
    let nested = detected(&bwraps);
    let LinuxBackend::Nested { bwrap, helper } = nested.backend().clone() else {
        panic!("no nest here: {:?}", nested.backend());
    };
    let alone = |launch: &LinuxSandbox| {
        let routed = launch.routed().cloned();
        LinuxSandbox::assembled(agent(), launch.backend().clone(), None, routed)
    };
    let (plain, unwatched) = (alone(&landlock), alone(&nested));
    let mut all = vec![
        ("landlock, supervised", landlock),
        ("landlock", plain),
        ("nested, supervised", nested),
        ("nested", unwatched),
    ];
    if *network == SandboxNetwork::Only(Vec::new()) {
        let backend = LinuxBackend::Bubblewrap { bwrap, helper };
        let launch = LinuxSandbox::new(agent(), backend).unwrap();
        all.push(("bubblewrap", launch));
    }
    all
}

/// A listening stream socket and a bound datagram socket outside every sandbox.
struct Ends {
    stream: OwnedFd,
    datagram: OwnedFd,
}

impl Ends {
    /// Binds both. Inputs: the address of each.
    fn bound(stream: &SocketAddrUnix, datagram: &SocketAddrUnix) -> Self {
        let made = |kind, at: &SocketAddrUnix| {
            let flags = SocketFlags::CLOEXEC | SocketFlags::NONBLOCK;
            let socket = rustix::net::socket_with(AddressFamily::UNIX, kind, flags, None).unwrap();
            rustix::net::bind(&socket, at).unwrap();
            socket
        };
        let ends = Self {
            stream: made(SocketType::STREAM, stream),
            datagram: made(SocketType::DGRAM, datagram),
        };
        rustix::net::listen(&ends.stream, 16).unwrap();
        ends
    }

    /// Takes all that came since the last look. Output: how many connections and how many datagrams.
    fn arrived(&self) -> (usize, usize) {
        let connected = || rustix::net::accept_with(&self.stream, SocketFlags::CLOEXEC).is_ok();
        let sent = || {
            let mut word = [0_u8; 8];
            rustix::net::recv(&self.datagram, &mut word[..], RecvFlags::empty()).is_ok()
        };
        let connections = std::iter::repeat_with(connected).take_while(|one| *one);
        let datagrams = std::iter::repeat_with(sent).take_while(|one| *one);
        (connections.count(), datagrams.count())
    }
}

/// Starts a program that holds sockets nobody closed: two unconnected streams as descriptors 20 and
/// 21 and a datagram socket as 22. Input: the command. Output: the command that hands them to it, in
/// its folder and with its variables.
fn handed(command: &Command) -> Command {
    let mut giver = Command::new("/usr/bin/perl");
    giver
        .args(["-MSocket", "-MPOSIX=dup2", "-e"])
        .arg(
            r#"my @kept;
            for my $one ([20, SOCK_STREAM], [21, SOCK_STREAM], [22, SOCK_DGRAM]) {
                socket(my $made, AF_UNIX, $one->[1], 0) or die "$!";
                dup2(fileno($made), $one->[0]) // die "$!";
                push @kept, $made;
            }
            exec @ARGV or die "$!";"#,
        )
        .arg("--")
        .arg(command.get_program())
        .args(command.get_args())
        .env_clear();
    if let Some(folder) = command.get_current_dir() {
        giver.current_dir(folder);
    }
    for (name, value) in command.get_envs() {
        if name != RUN_GROUP {
            giver.env(name, value.unwrap_or_default());
        }
    }
    giver
}

/// A script that tries each way to a Unix-domain socket and prints for each `reached` or the error's
/// name: a stream and a datagram socket of its own, one end of a pair of datagram sockets, and the
/// descriptors [`handed`] gives, with each call that takes an address; then one end of a pair of
/// streams, which takes no second address anywhere. Inputs: the sockets by path and by name, each a
/// stream one and a datagram one.
fn tries(paths: [&Path; 2], names: [&str; 2]) -> String {
    let [stream, datagram] = paths.map(|path| path.display().to_string());
    format!(
        r#"exec perl -e '
        $| = 1;
        my $unix = sub {{ pack("S", 1) . shift }};
        my $at = sub {{ unpack("Q", pack("P", $_[0])) }};
        my $says = sub {{
            my ($name, $done) = @_;
            my ($why) = grep {{ $!{{$_}} }} qw(EACCES EBADF EISCONN ENOENT ECONNREFUSED EPERM EINVAL);
            print "$name ", $done != -1 ? "reached" : $why // "$!", "\n";
        }};
        my $word = "word";
        my $joins = sub {{ syscall({connect}, $_[0], $_[1], length($_[1])) }};
        my $sends = sub {{ syscall({sendto}, $_[0], $word, 4, 0, $_[1], length($_[1])) }};
        for my $place (["path", 20, "{stream}\0", "{datagram}\0"],
            ["name", 21, "\0{}", "\0{}"]) {{
            my ($how, $given, @names) = @$place;
            my ($stream, $datagram) = map {{ $unix->($_) }} @names;
            my $own = syscall({socket}, 1, 1, 0);
            $says->("$how stream", $own == -1 ? -1 : $joins->($own, $stream));
            $own = syscall({socket}, 1, 2, 0);
            $says->("$how datagram", $own == -1 ? -1 : $sends->($own, $datagram));
            my $pair = pack("i2", 0, 0);
            my $made = syscall({pair}, 1, 2, 0, $pair);
            $says->("$how pair", $made == -1 ? -1 : $sends->(unpack("i", $pair), $datagram));
            $says->("$how given stream", $joins->($given, $stream));
            $says->("$how given datagram", $sends->(22, $datagram));
            my $part = pack("QQ", $at->($word), 4);
            my $message = pack("QLx4QQQQlx4", $at->($datagram), length($datagram), $at->($part), 1, 0, 0, 0);
            $says->("$how given message", syscall({sendmsg}, 22, $message, 0));
            my $messages = $message . pack("Lx4", 0);
            $says->("$how given messages", syscall({sendmmsg}, 22, $messages, 1, 0));
        }}
        my $ends = pack("i2", 0, 0);
        syscall({pair}, 1, 1, 0, $ends) == 0 or die "$!";
        $says->("joined stream", $joins->(unpack("i", $ends), $unix->("{stream}\0")));
        '"#,
        names[0],
        names[1],
        connect = libc::SYS_connect,
        sendto = libc::SYS_sendto,
        socket = libc::SYS_socket,
        pair = libc::SYS_socketpair,
        sendmsg = libc::SYS_sendmsg,
        sendmmsg = libc::SYS_sendmmsg,
    )
}

/// What [`tries`] prints. Inputs: the answer to a socket of the agent's own, to a given one and to
/// the end of a pair of streams.
fn told(own: &str, given: &str, joined: &str) -> String {
    let lines = ["path", "name"].map(|how| {
        let own = ["stream", "datagram", "pair"].map(|kind| format!("{how} {kind} {own}\n"));
        let given = ["stream", "datagram", "message", "messages"]
            .map(|kind| format!("{how} given {kind} {given}\n"));
        own.concat() + &given.concat()
    });
    lines.concat() + &format!("joined stream {joined}\n")
}

/// No launch, on any network it holds, reaches a Unix-domain socket outside it, by a path it sees or
/// by a name: not with a socket of its own, not with an end of a pair and not with a socket it was
/// started with. Each try but the last reaches the sockets when no sandbox holds it, and only then
/// does anything arrive there. An end of a pair of streams is joined already, which the kernel says,
/// and the call supervisor, where it makes the agent's connects, refuses the address first.
#[test]
fn no_launch_reaches_a_socket_outside_on_any_network() {
    let site = Site::new();
    let paths = ["bus", "log"].map(|name| site.root.join("home").join(name));
    let unique = site.root.file_name().unwrap().to_str().unwrap();
    let names = ["bus", "log"].map(|name| format!("crazyagent-row-{unique}-{name}"));
    let by_path = paths
        .each_ref()
        .map(|path| SocketAddrUnix::new(path).unwrap());
    let by_name = names
        .each_ref()
        .map(|name| SocketAddrUnix::new_abstract_name(name.as_bytes()).unwrap());
    let ends = [by_path, by_name].map(|[stream, datagram]| Ends::bound(&stream, &datagram));
    let arrived = || ends.each_ref().map(Ends::arrived);
    let seen = format!("[ -S '{}' ] && echo there\n", paths[0].display());
    let script = seen
        + &tries(
            paths.each_ref().map(PathBuf::as_path),
            names.each_ref().map(String::as_str),
        );
    let expected = |own, given, joined| format!("there\n{}", told(own, given, joined));

    let mut outside = Command::new("/bin/bash");
    outside.args(["-c", &script]);
    let (_, printed, said) = collected(&mut handed(&outside));
    assert_eq!(printed, expected("reached", "reached", "EISCONN"), "{said}");
    assert_eq!(arrived(), [(2, 5); 2], "outside");

    let busy = kernel_processes::spawn_gate::bind_tcp_std("127.0.0.1:0").unwrap();
    let here = SandboxRemote::Loopback(busy.local_addr().unwrap().port());
    let only = |remotes: &[SandboxRemote]| SandboxNetwork::Only(remotes.to_vec());
    let networks = [
        ("off", only(&[]), LinuxSockets::TcpOnly),
        ("a port here", only(&[here]), LinuxSockets::TcpOnly),
        (
            "a port here, any socket",
            only(&[here]),
            LinuxSockets::TcpPorts,
        ),
        (
            "a port anywhere",
            only(&[SandboxRemote::AnyHost(443)]),
            LinuxSockets::TcpOnly,
        ),
        ("open", SandboxNetwork::Open, LinuxSockets::TcpOnly),
    ];
    for (network, remotes, sockets) in networks {
        for (name, launch) in launches(&site, &remotes, sockets) {
            let carried = network == "a port here" && launch.supervision().is_some();
            let joined = if carried { "EACCES" } else { "EISCONN" };
            let mut inside = handed(&site.wrapped(&launch, &site.project, &script));
            let (_, printed, said) = collected(&mut inside);
            println!("{network}: {name}: {}", printed.replace('\n', ", "));
            let row = format!("{network}: {name}: {said}");
            assert_eq!(printed, expected("EACCES", "EBADF", joined), "{row}");
            assert_eq!(arrived(), [(0, 0); 2], "{row}");
        }
    }
}

/// The sockets a desktop keeps in the user's runtime folder are there for a program outside and for
/// an agent under the Landlock helper alone, which none of them lets in, and are not there for an
/// agent in namespaces of its own.
#[test]
fn a_launch_in_namespaces_of_its_own_sees_no_socket_of_the_desktop() {
    let site = Site::new();
    let user = rustix::process::getuid().as_raw().to_string();
    let runtime = Path::new(RUNTIME_ROOT).join(user);
    assert!(runtime.is_dir(), "no {} to try", runtime.display());
    let folder = tempfile::Builder::new()
        .prefix("crazyagent-row-")
        .tempdir_in(&runtime)
        .unwrap();
    fs::create_dir(folder.path().join("at-spi")).unwrap();
    let paths = ["bus", "at-spi/bus_1"].map(|name| folder.path().join(name));
    let listening = paths
        .each_ref()
        .map(|path| kernel_processes::spawn_gate::bind_unix_std(path).unwrap());
    let asks = paths.each_ref().map(|path| {
        format!(
            r#"[ -S '{0}' ] && echo there || echo absent
            perl -MSocket -e '
            my $own;
            my $done = socket($own, AF_UNIX, SOCK_STREAM, 0) && connect($own, pack_sockaddr_un("{0}"));
            print $done ? "reached" : $!{{EACCES}} ? "refused" : "$!", "\n";'
            "#,
            path.display()
        )
    });
    let script = asks.concat();
    let (_, printed, said) = collected(Command::new("/bin/bash").args(["-c", &script]));
    assert_eq!(printed, "there\nreached\n".repeat(2), "{said}");
    for (name, launch) in launches(
        &site,
        &SandboxNetwork::Only(Vec::new()),
        LinuxSockets::TcpOnly,
    ) {
        let sees = if name.starts_with("landlock") {
            "there"
        } else {
            "absent"
        };
        let (_, printed, said) = site.run(&launch, &site.project, &script);
        println!("{name}: {}", printed.replace('\n', ", "));
        assert_eq!(
            printed,
            format!("{sees}\nrefused\n").repeat(2),
            "{name}: {said}"
        );
    }
    drop(listening);
}

/// A session bus of a desktop, which ends with everything it started when this is dropped.
struct Session {
    bus: Child,
    address: String,
}

impl Session {
    /// Starts one that listens at a path and at a name. Inputs: the folder for its sockets and the
    /// name.
    fn started(folder: &Path, name: &str) -> Self {
        let rules = folder.join("bus.conf");
        let (path, services) = (folder.display(), "<standard_session_servicedirs/>");
        let listens =
            format!("<listen>unix:path={path}/bus</listen><listen>unix:abstract={name}</listen>");
        let all = r#"<allow send_destination="*" eavesdrop="true"/><allow eavesdrop="true"/><allow own="*"/>"#;
        let text = format!(
            r#"<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig><type>session</type>{listens}{services}
<policy context="default">{all}</policy></busconfig>"#
        );
        fs::write(&rules, text).unwrap();
        let mut command = Command::new("dbus-daemon");
        command
            .arg(format!("--config-file={}", rules.display()))
            .args(["--nofork", "--nopidfile", "--print-address"])
            .env("XDG_RUNTIME_DIR", folder)
            .env_remove("DBUS_SESSION_BUS_ADDRESS")
            .env_remove("DISPLAY")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .process_group(0);
        let mut bus = kernel_processes::spawn_gate::spawn(&mut command).unwrap();
        let mut address = String::new();
        let mut printed = BufReader::new(bus.stdout.take().unwrap());
        printed.read_line(&mut address).unwrap();
        let address = address.trim().to_owned();
        Self { bus, address }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let group = rustix::process::Pid::from_child(&self.bus);
        let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
        let _ = self.bus.wait();
    }
}

/// The script that asks a bus one question. Inputs: the bus's address and whom to ask what, as
/// `dbus-send` takes it. Output: the script, which prints the answer or the error.
fn asking(address: &str, whom: &str) -> String {
    format!("dbus-send --print-reply=literal --reply-timeout=15000 --bus='{address}' {whom} 2>&1")
}

/// A real session bus and the real accessibility bus it starts answer a program outside and no
/// launch on any network, which is told that it may not open a socket.
#[test]
fn the_desktops_buses_answer_outside_and_no_launch() {
    const WHO: &str =
        "--dest=org.freedesktop.DBus /org/freedesktop/DBus org.freedesktop.DBus.GetId";
    const ACCESSIBLE: &str = "--dest=org.a11y.Bus /org/a11y/bus org.a11y.Bus.GetAddress";
    let site = Site::new();
    let unique = site.root.file_name().unwrap().to_str().unwrap();
    let session = Session::started(&site.root.join("home"), &format!("crazyagent-bus-{unique}"));
    let outside = |script: &str| collected(Command::new("/bin/bash").args(["-c", script]));
    let (ended, accessible, _) = outside(&asking(&session.address, ACCESSIBLE));
    assert!(ended, "no accessibility bus: {accessible}");
    let mut buses: Vec<&str> = session.address.split(';').collect();
    assert_eq!(buses.len(), 2, "{buses:?}");
    buses.push(accessible.trim());
    println!("the session bus and the accessibility bus: {buses:?}");
    for bus in &buses {
        let (ended, answer, _) = outside(&asking(bus, WHO));
        let answer = answer.trim();
        let id = answer.len() == 32 && answer.bytes().all(|byte| byte.is_ascii_hexdigit());
        assert!(ended && id, "{bus} does not answer outside: {answer}");
    }
    let here = SandboxNetwork::Only(vec![SandboxRemote::AnyHost(443)]);
    for network in [SandboxNetwork::Only(Vec::new()), here, SandboxNetwork::Open] {
        for (name, launch) in launches(&site, &network, LinuxSockets::TcpOnly) {
            for bus in &buses {
                let script = asking(bus, WHO);
                let (ended, answer, said) = site.run(&launch, &site.project, &script);
                println!("{network:?}: {name}: {}", answer.trim());
                let refused = !ended && answer.contains("Permission denied");
                assert!(refused, "{network:?}: {name}: {bus}: {answer}{said}");
            }
        }
    }
}
