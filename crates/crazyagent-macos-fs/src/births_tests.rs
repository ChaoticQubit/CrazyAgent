use super::{Birth, Forks, birth, by_token, signal_born, signal_by_number};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::fd::{FromRawFd, OwnedFd};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const TAG: u64 = 77;

/// Locks a file and writes to the terminal on its input, which nobody reads, then says that it did.
/// An exit closes the highest descriptor first and waits there for a reader of the terminal, so it
/// holds the file meanwhile.
const HOLDS_ITS_EXIT: &str = r#"
    open(my $file, ">", $ARGV[0]) or exit 1;
    flock($file, 2) or exit 1;
    open(my $terminal, ">&", STDIN) or exit 1;
    close STDIN;
    syswrite($terminal, "unread");
    syswrite(STDOUT, "x");
    sleep 60;"#;

fn waiting(script: &str) -> (Child, i32) {
    let child = Command::new("/bin/sh")
        .args(["-c", script])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("a child");
    let pid = i32::try_from(child.id()).expect("a pid");
    (child, pid)
}

fn until(mut holds: impl FnMut() -> bool) {
    let limit = Instant::now() + Duration::from_secs(10);
    while !holds() {
        assert!(Instant::now() < limit, "it took too long");
        std::thread::yield_now();
    }
}

#[test]
fn a_birth_stays_readable_until_the_process_is_reaped() {
    let (mut child, pid) = waiting("read -r go");
    let own = birth(std::process::id().cast_signed()).expect("this process was born");
    let born = birth(pid).expect("the child was born");
    assert_eq!((born.ids.forked_from, born.ended), (own.ids.unique, false));
    drop(child.stdin.take());
    until(|| birth(pid).is_some_and(|now| now.ended));
    assert_eq!(birth(pid).expect("not reaped").ids, born.ids);
    child.wait().expect("reaped");
    assert!(birth(pid).is_none_or(|now| now.ids != born.ids));
}

/// Opens a pseudo-terminal. Output: its master side, which no child inherits, and its other side.
#[allow(unsafe_code)]
fn terminal() -> (OwnedFd, OwnedFd) {
    let (mut master, mut slave) = (-1, -1);
    let none = std::ptr::null_mut();
    // SAFETY: both numbers are locals that outlive the call, and the other arguments may be null.
    let opened = unsafe {
        libc::openpty(
            &raw mut master,
            &raw mut slave,
            none,
            none.cast(),
            none.cast(),
        )
    };
    assert_eq!(opened, 0, "{}", std::io::Error::last_os_error());
    // SAFETY: the call takes two numbers and no memory.
    assert_eq!(unsafe { libc::ioctl(master, libc::FIOCLEX) }, 0);
    // SAFETY: the kernel just made both descriptors and nothing else holds them.
    unsafe { (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) }
}

#[test]
fn a_process_has_not_ended_while_its_exit_still_holds_a_file() {
    let folder = tempfile::tempdir().expect("a folder");
    let path = folder.path().join("locked");
    let (_unread, slave) = terminal();
    let mut child = Command::new("/usr/bin/perl")
        .args(["-e", HOLDS_ITS_EXIT])
        .arg(&path)
        .stdin(slave)
        .stdout(Stdio::piped())
        .spawn()
        .expect("a child");
    let pid = i32::try_from(child.id()).expect("a pid");
    let stdout = child.stdout.as_mut().expect("its output");
    stdout
        .read_exact(&mut [0_u8; 1])
        .expect("it holds the file");
    let born = birth(pid).expect("it runs");
    let file = std::fs::File::open(&path).expect("there");
    assert!(file.try_lock().is_err(), "it does not hold the file");
    signal_born(pid, &born, libc::SIGKILL).expect("its own birth");
    until(|| birth(pid).is_some_and(|now| now.ended));
    file.try_lock().expect("a process that ended holds no file");
    child.wait().expect("reaped");
}

#[test]
fn a_process_handed_to_launchd_keeps_the_version_of_the_parent_that_started_it() {
    let launchd = birth(1).expect("launchd");
    let (mut child, _) = waiting(
        r#"exec /usr/bin/perl -e '
            fork() // exit 1 and exit 0;
            select(undef, undef, undef, 0.002) until getppid() == 1;
            syswrite(STDOUT, "$$\n");
            exec "/bin/sleep", "60";
        '"#,
    );
    child.wait().expect("reaped");
    let mut line = String::new();
    let mut stdout = BufReader::new(child.stdout.take().expect("its output"));
    stdout.read_line(&mut line).expect("a line");
    let pid = line.trim().parse().expect("a number");
    until(|| birth(pid).is_some_and(|born| born.ids.forked_from == launchd.ids.unique));
    let born = birth(pid).expect("it runs");
    signal_born(pid, &born, libc::SIGKILL).expect("its own birth");
    assert!(!born.started_by(&launchd));
}

#[test]
fn a_signal_reaches_only_the_process_its_birth_was_read_from() {
    assert!(by_token().is_some(), "this macOS has the call");
    for signal in [signal_born, signal_by_number] {
        let (mut child, pid) = waiting("echo; read -r go");
        let mut line = [0_u8; 1];
        let stdout = child.stdout.as_mut().expect("its output");
        stdout.read_exact(&mut line).expect("it runs its script");
        let born = birth(pid).expect("the child was born");
        let other = Birth {
            version: born.version + 1,
            ..born
        };
        let refused = signal(pid, &other, libc::SIGKILL).expect_err("another process");
        assert_eq!(refused.raw_os_error(), Some(libc::ESRCH));
        assert_eq!(child.try_wait().expect("a child"), None);
        signal(pid, &born, libc::SIGKILL).expect("its own birth");
        child.wait().expect("reaped");
    }
}

#[test]
fn a_followed_process_that_ends_at_once_still_tells_it_started_another() {
    let forks = Forks::new().expect("a queue");
    for (script, told) in [
        ("read -r go; /usr/bin/true; exit 3", &[TAG][..]),
        ("read -r go", &[]),
    ] {
        let (mut child, pid) = waiting(script);
        forks.follow(pid, TAG).expect("followed");
        assert_eq!(forks.taken().expect("no event"), []);
        let mut stdin = child.stdin.take().expect("its input");
        stdin.write_all(b"go\n").expect("told");
        child.wait().expect("reaped");
        assert_eq!(forks.taken().expect("its events"), told);
        assert_eq!(forks.taken().expect("taken once"), []);
        let gone = forks.follow(pid, TAG).expect_err("it ended");
        assert_eq!(gone.raw_os_error(), Some(libc::ESRCH));
    }
}
