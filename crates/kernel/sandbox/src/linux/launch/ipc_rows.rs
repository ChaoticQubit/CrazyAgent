use super::guard_rows::both;
use super::own_git_rows::{Site, collected};
use crate::linux::launch::*;

/// The launch of a site's agent in bubblewrap's namespaces under the call supervisor and the same
/// one without, then the one on bubblewrap alone.
fn nested(site: &Site) -> [(&'static str, LinuxSandbox); 3] {
    let helper = helper_beside_engine().unwrap();
    let bwraps: Vec<&Path> = BWRAP_PATHS.iter().map(Path::new).collect();
    let whole = LinuxSandbox::detect_among(site.agent(), &helper, &bwraps)
        .unwrap()
        .supervise(LinuxSupervisor::On, Some(&site.root.join("data")));
    assert!(whole.supervision().is_some(), "no call supervisor here");
    let LinuxBackend::Nested { bwrap, helper } = whole.backend().clone() else {
        panic!("no nest here: {:?}", whole.backend());
    };
    let alone = LinuxSandbox::assembled(site.agent(), whole.backend().clone(), None, None);
    let bubblewrap = LinuxBackend::Bubblewrap { bwrap, helper };
    [
        ("nested, supervised", whole),
        ("nested", alone),
        (
            "bubblewrap",
            LinuxSandbox::assembled(site.agent(), bubblewrap, None, None),
        ),
    ]
}

/// The launch of a site's agent under the Landlock helper alone, with the call supervisor and
/// without.
fn landlocked(site: &Site) -> [(&'static str, LinuxSandbox); 2] {
    let [whole, plain] = both(site);
    [("supervised", whole), ("plain", plain)]
}

/// A script that makes system calls with arguments none of them acts on and prints for each its
/// name and whether this kernel has it. Input: each call's name, number and arguments in Perl,
/// where `$none` is an empty text and `$room` is 256 zero bytes.
fn asking(calls: &[(&str, libc::c_long, &str)]) -> String {
    let tries: Vec<String> = calls
        .iter()
        .map(|(name, number, args)| format!(r#"["{name}", {number}, {args}]"#))
        .collect();
    format!(
        r#"perl -e '
        my ($none, $room) = ("", "\0" x 256);
        for my $try ({}) {{
            my ($name, $number, @args) = @$try;
            my $done = syscall($number, @args);
            print "$name ", $done == -1 && $!{{ENOSYS}} ? "absent" : "there", "\n";
        }}'"#,
        tries.join(", ")
    )
}

/// What [`asking`] prints when every call gets one answer. Inputs: the calls and the answer.
fn all(calls: &[(&str, libc::c_long, &str)], answer: &str) -> String {
    let lines = calls
        .iter()
        .map(|(name, _, _)| format!("{name} {answer}\n"));
    lines.collect()
}

/// What a script prints outside every sandbox.
fn outside(script: &str) -> String {
    let (ended, printed, said) = collected(Command::new("/bin/bash").args(["-c", script]));
    assert!(ended, "{printed}{said}");
    printed
}

/// Every launch is told that the kernel has no keyring, which outside is there, and git still keeps
/// a sign-in in a file and finds it again.
#[test]
fn an_agent_reaches_no_kernel_key_and_keeps_a_sign_in_in_a_file() {
    let site = Site::new();
    let calls = [
        ("add_key", libc::SYS_add_key, "$none, $none, 0, 0, -3"),
        ("request_key", libc::SYS_request_key, "$none, $none, 0, 0"),
        ("keyctl", libc::SYS_keyctl, "0, -4, 0"),
    ];
    let asked = asking(&calls);
    assert_eq!(outside(&asked), all(&calls, "there"));
    let signs = r#"
        keep() { git -c credential.helper="store --file=$TMPDIR/signs" credential "$1"; }
        printf 'protocol=https\nhost=row.invalid\nusername=row\npassword=word\n\n' | keep approve
        printf 'protocol=https\nhost=row.invalid\n\n' | keep fill | grep password"#;
    let script = format!("{asked}\n{signs}");
    let expected = all(&calls, "absent") + "password=word\n";
    for (name, launch) in landlocked(&site).into_iter().chain(nested(&site)) {
        let (_, printed, said) = site.run(&launch, &site.project, &script);
        assert_eq!(printed, expected, "{name}: {said}");
    }
}

/// Two programs that share a lock and a piece of memory by name, as Python's own modules do.
const SHARING: &str = r#"python3 -c '
from multiprocessing import get_context, shared_memory
fork = get_context("fork")
def other(lock, name):
    with lock:
        seen = shared_memory.SharedMemory(name=name)
        seen.buf[1] = seen.buf[0] + 1
        seen.close()
lock = fork.Lock()
own = shared_memory.SharedMemory(create=True, size=16)
own.buf[0] = 6
child = fork.Process(target=other, args=(lock, own.name))
child.start()
child.join()
print("shared", own.buf[1])
own.close()
own.unlink()
'"#;

/// An agent in namespaces of its own sees none of the shared memory of the programs outside and
/// leaves none there, and its own programs share memory in every launch.
#[test]
fn a_nested_agent_has_a_shared_memory_folder_of_its_own() {
    let site = Site::new();
    let beside = tempfile::Builder::new()
        .prefix("crazyagent-row-")
        .tempfile_in("/dev/shm")
        .unwrap();
    let left = beside.path().with_extension("own");
    let script = format!(
        "ls -A /dev/shm; echo mine > '{0}' && cat '{0}' && rm '{0}'\n{SHARING}\necho x > '{0}'",
        left.display()
    );
    for (name, launch) in nested(&site) {
        let (_, printed, said) = site.run(&launch, &site.project, &script);
        assert_eq!(printed, "mine\nshared 7\n", "{name}: {said}");
        assert!(!left.exists(), "{name}");
    }
    for (name, launch) in landlocked(&site) {
        let (_, printed, said) = site.run(&launch, &site.project, SHARING);
        assert_eq!(printed, "shared 7\n", "{name}: {said}");
    }
}
