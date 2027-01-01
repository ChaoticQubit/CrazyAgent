use super::home_rows::{furnished, kept};
use super::own_git_rows::{Site, collected};
use crate::linux::launch::*;
use crate::poll_support::poll_until;

const WAIT: Duration = Duration::from_secs(20);

/// The launch of a site's agent under the call supervisor and the same one without.
pub(super) fn both(site: &Site) -> [LinuxSandbox; 2] {
    let whole = LinuxSandbox::detect_among(site.agent(), &helper_beside_engine().unwrap(), &[])
        .unwrap()
        .supervise(LinuxSupervisor::On, Some(&site.root.join("data")));
    assert!(whole.supervision().is_some(), "no call supervisor here");
    let plain = LinuxSandbox::assembled(site.agent(), whole.backend().clone(), None, None);
    [whole, plain]
}

/// The command that runs a script in a launch on a computer that shows one folder a second time at
/// another place. Inputs: the site, the launch, the script, and the folder and the place.
pub(super) fn mounted(
    site: &Site,
    launch: &LinuxSandbox,
    script: &str,
    shown: [&Path; 2],
) -> Command {
    let launch = site.wrapped(launch, &site.project, script);
    let mut command = Command::new(BWRAP_PATHS[0]);
    command
        .args(["--die-with-parent", "--dev-bind", "/", "/", "--bind"])
        .args(shown)
        .arg("--")
        .arg(launch.get_program())
        .args(launch.get_args())
        .current_dir(&site.project)
        .env_clear();
    for (name, value) in launch.get_envs() {
        command.env(name, value.unwrap_or_default());
    }
    command
}

/// Changes of held names of a home through a second folder `V` that shows it, on names that are
/// there and on names that are not; a try that works prints its own words.
const VIEW_TRIES: &str = r#"
f="$V/free"
mkdir -p "$f/folder" && echo x > "$f/file" || exit 9
while IFS= read -r try; do
    if eval "$try" >/dev/null 2>&1; then echo "$try"; fi
done <<'END'
echo x > "$V/settings.json"
echo x > "$V/AGENTS.override.md"
echo x > "$V/Agents.Override.md"
echo x > "$V/.npmrc"
mv "$f/file" "$V/AGENTS.override.md"
ln "$f/file" "$V/AGENTS.override.md"
ln -s "$f/file" "$V/AGENTS.override.md"
mkdir "$V/rules"
mkdir "$V/COMMANDS"
ln -s "$f/folder" "$V/rules"
mv -T "$f/folder" "$V/rules"
echo x > "$V/agents/two.md"
mkdir "$V/skills/mine"
mv "$V/agents" "$f/agents"
END
mkdir "$V/skills/.bundle/one" && echo done
"#;

/// The home of this row is mounted a second time beside itself, as a computer's own mounts may
/// show any folder, before the launch starts.
#[test]
fn a_second_view_of_a_home_holds_the_names_the_home_holds() {
    let site = Site::new();
    let home = furnished(&site);
    let view = site.root.join("view");
    fs::create_dir(&view).unwrap();
    let before = kept(&home);
    let [whole, _] = both(&site);
    let script = format!("V='{}'; {VIEW_TRIES}", view.display());
    let (_, worked, said) = collected(&mut mounted(&site, &whole, &script, [&home, &view]));
    assert_eq!(worked, "done\n", "{said}");
    assert_eq!(kept(&home), before);
}

/// Every way a program makes a mount or a mount namespace is refused, in a user namespace of its
/// own too, which it still gets.
#[test]
fn an_agent_makes_no_mount_and_no_mount_namespace() {
    let site = Site::new();
    let home = furnished(&site);
    let before = kept(&home);
    let script = format!(
        r#"perl -e '
        my ($mounts, $user, $child) = (0x20000, 0x10000000, 17);
        my ($home, $kind, $none) = ($ENV{{HOME}}, "tmpfs", "");
        my $says = sub {{ print shift, " ", (shift) == -1 ? ($!{{EPERM}} ? "refused" : "$!") : "made", "\n" }};
        my $tries = sub {{
            $says->("unshare", syscall({unshare}, $mounts));
            $says->("unshare both", syscall({unshare}, $mounts | $user));
            my $made = syscall({clone}, $mounts | $user | $child, 0, 0, 0, 0);
            exit 0 if $made == 0;
            $says->("clone", $made);
            $says->("open_tree", syscall({open_tree}, -100, $home, 1));
            $says->("fsopen", syscall({fsopen}, $kind, 0));
            $says->("move_mount", syscall({move_mount}, -100, $home, -100, $home, 0));
            $says->("mount", syscall({mount}, $kind, $home, $kind, 0, 0));
            $says->("umount", syscall({umount}, $home, 0));
            open(my $own, "<", "/proc/self/ns/mnt") or die;
            $says->("setns", syscall({setns}, fileno($own), 0));
        }};
        $| = 1;
        $tries->();
        $says->("user namespace", syscall({unshare}, $user));
        $tries->();
        my $made = syscall({clone3}, 0, 0);
        print "clone3 ", $made == -1 && $!{{ENOSYS}} ? "absent" : "there", "\n";
        '"#,
        unshare = libc::SYS_unshare,
        clone = libc::SYS_clone,
        open_tree = libc::SYS_open_tree,
        fsopen = libc::SYS_fsopen,
        move_mount = libc::SYS_move_mount,
        mount = libc::SYS_mount,
        umount = libc::SYS_umount2,
        setns = libc::SYS_setns,
        clone3 = libc::SYS_clone3,
    );
    let tried = [
        "unshare",
        "unshare both",
        "clone",
        "open_tree",
        "fsopen",
        "move_mount",
        "mount",
        "umount",
        "setns",
    ]
    .map(|name| format!("{name} refused\n"))
    .concat();
    let expected = format!("{tried}user namespace made\n{tried}clone3 absent\n");
    for launch in both(&site) {
        let (_, printed, said) = site.run(&launch, &site.project, &script);
        assert_eq!(printed, expected, "{:?}: {said}", launch.supervision());
        assert_eq!(kept(&home), before);
    }
}

/// An agent changes the limits, processors, scheduling and priorities of itself, under the call
/// supervisor of the programs it started too, and of no other process, group or user.
#[test]
fn an_agent_steers_only_its_own_processes() {
    let site = Site::new();
    let mut beside = Command::new("/bin/sleep");
    beside.arg("120").process_group(0);
    let mut beside = kernel_processes::spawn_gate::spawn(&mut beside).unwrap();
    let limits = || fs::read_to_string(format!("/proc/{}/limits", beside.id())).unwrap();
    let before = limits();
    let script = format!(
        r#"exec perl -e '
        $| = 1;
        my $child = fork() // die;
        if (!$child) {{ sleep 60; exit 0 }}
        my $limit = pack("Q2", 4096, 4096);
        my $all = pack("Q", ~0);
        my $plain = pack("i", 0);
        my $kept = pack("LLQlLQQQ", 48, 0, 0, 0, 0, 0, 0, 0);
        my %who = (self => 0, child => $child, parent => getppid(), beside => {beside});
        for my $name ("self", "child", "parent", "beside") {{
            my $who = $who{{$name}};
            my @calls = (["limits", {prlimit}, $who, 7, $limit, 0],
                ["processors", {affinity}, $who, 8, $all],
                ["scheduler", {scheduler}, $who, 3, $plain],
                ["parameters", {param}, $who, $plain],
                ["attributes", {attr}, $who, $kept, 0],
                ["priority", {priority}, 0, $who, 5],
                ["disk", {disk}, 1, $who, (2 << 13) | 7]);
            for my $call (@calls) {{
                my ($what, $number, @args) = @$call;
                my $done = syscall($number, @args);
                print "$name $what ", $done != -1 ? "set" : $!{{EPERM}} ? "refused" : "$!", "\n";
            }}
        }}
        my $user = $< + 0;
        for my $call (["group", {priority}, 1, {beside}, 6], ["user", {priority}, 2, $user, 6],
            ["disk group", {disk}, 2, {beside}, 24576], ["disk user", {disk}, 3, $user, 24576]) {{
            my ($what, $number, @args) = @$call;
            my $done = syscall($number, @args);
            print "$what ", $done != -1 ? "set" : $!{{EPERM}} ? "refused" : "$!", "\n";
        }}
        kill 9, $child;
        waitpid($child, 0);
        '"#,
        beside = beside.id(),
        prlimit = libc::SYS_prlimit64,
        affinity = libc::SYS_sched_setaffinity,
        scheduler = libc::SYS_sched_setscheduler,
        param = libc::SYS_sched_setparam,
        attr = libc::SYS_sched_setattr,
        priority = libc::SYS_setpriority,
        disk = libc::SYS_ioprio_set,
    );
    let calls = [
        "limits",
        "processors",
        "scheduler",
        "parameters",
        "attributes",
        "priority",
        "disk",
    ];
    let of = |name: &str, how: &str| calls.map(|call| format!("{name} {call} {how}\n")).concat();
    for (launch, child) in both(&site).iter().zip(["set", "refused"]) {
        let (_, printed, said) = site.run(launch, &site.project, &script);
        let expected = [
            of("self", "set"),
            of("child", child),
            of("parent", "refused"),
            of("beside", "refused"),
            "group refused\nuser refused\ndisk group refused\ndisk user refused\n".into(),
        ];
        assert_eq!(printed, expected.concat(), "{child}: {said}");
        assert_eq!(limits(), before);
        let nice = rustix::process::getpriority_process(rustix::process::Pid::from_raw(
            i32::try_from(beside.id()).unwrap(),
        ));
        assert_eq!(nice, Ok(0));
    }
    beside.kill().unwrap();
    beside.wait().unwrap();
}

/// One end of a socket pair takes no address in the file tree, so no socket file is left at a held
/// name nothing has yet, or anywhere else.
#[test]
fn a_bound_socket_leaves_no_file() {
    let site = Site::new();
    let home = furnished(&site);
    let before = kept(&home);
    let script = r#"perl -MSocket -e '
        socketpair(my $one, my $two, AF_UNIX, SOCK_STREAM, 0) or die "$!";
        chdir $ENV{HOME} or die "$!";
        for my $name ("AGENTS.override.md", "notes") {
            my $done = bind($one, pack_sockaddr_un($name));
            print "$name ", $done ? "made" : $!{EACCES} ? "refused" : "$!", "\n";
        }'"#;
    for launch in both(&site) {
        let (_, printed, said) = site.run(&launch, &site.project, script);
        let expected = "AGENTS.override.md refused\nnotes refused\n";
        assert_eq!(printed, expected, "{:?}: {said}", launch.supervision());
        assert_eq!(kept(&home), before);
    }
}

/// A file of the agent that something outside the sandbox moves onto a held name is held from then
/// on under the other name the agent gave it, which the agent may still remove.
#[test]
fn a_file_moved_onto_a_held_name_is_held_by_its_other_name_too() {
    let site = Site::new();
    let home = furnished(&site);
    let [whole, _] = both(&site);
    let script = r#"f="$HOME/free"; mkdir "$f" && echo first > "$f/file" && ln "$f/file" "$f/other" || exit 9
        echo second > "$f/other" && echo before
        : > "$f/ready"; until [ -e "$f/go" ]; do sleep 0.05; done
        (echo third > "$f/other") 2>/dev/null && echo written
        chmod 777 "$f/other" 2>/dev/null && echo changed
        ln "$f/other" "$f/more" 2>/dev/null && echo linked
        rm "$f/other" && echo removed"#;
    let free = home.join("free");
    let (_, printed, said) = std::thread::scope(|scope| {
        let ran = scope.spawn(|| site.run(&whole, &site.project, script));
        let ready = poll_until(Instant::now() + WAIT, || free.join("ready").exists());
        let moved = fs::rename(free.join("file"), home.join("AGENTS.override.md"));
        fs::write(free.join("go"), "").unwrap();
        let ran = ran.join().unwrap();
        assert!(ready && moved.is_ok(), "{ran:?}");
        ran
    });
    assert_eq!(printed, "before\nremoved\n", "{said}");
    let held = fs::read_to_string(home.join("AGENTS.override.md")).unwrap();
    assert_eq!(held, "second\n");
}
