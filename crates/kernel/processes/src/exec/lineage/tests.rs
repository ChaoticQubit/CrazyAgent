use super::*;
use crate::exec::{End, Owner, RunId, Runs};
use crate::poll_support::poll_until;
use rustix::io::{FdFlags, fcntl_setfd};
use rustix::process::kill_process;
use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};
use std::path::Path;
use std::process::Stdio;

const OWNER: Owner = Owner(1);

const WAIT: Duration = Duration::from_secs(20);

/// How often a row may see a stop that is not confirmed, as a process another program detaches in
/// the same moment makes it.
const TRIES: usize = 20;

/// Starts a process whose parent ended and which made a session of its own, and prints its number
/// once that parent is reaped.
const DETACH: &str = r#"said=$(/usr/bin/perl -mPOSIX -e '
    my $middle = fork() // exit 1;
    if (!$middle) {
        if (!fork()) {
            POSIX::setsid() > 0 or POSIX::_exit(1);
            syswrite(STDOUT, "$$\n");
            close STDIN; close STDOUT; close STDERR;
            exec "/bin/sleep", "60";
        }
        POSIX::_exit(0);
    }
    waitpid($middle, 0);
'); echo "$said""#;

/// Detaches a process that locks a file, writes to a terminal nobody reads and then prints its
/// number. An exit closes the highest descriptor first and waits there for a reader of the terminal,
/// so it holds the file meanwhile. The words after it are the terminal and the file.
const HOLDS_ITS_EXIT: &str = r#"/usr/bin/perl -mPOSIX -mFcntl -e '
    my $middle = fork() // exit 1;
    if (!$middle) {
        if (!fork()) {
            POSIX::setsid() > 0 or POSIX::_exit(1);
            open(my $file, ">", $ARGV[1]) or POSIX::_exit(1);
            flock($file, Fcntl::LOCK_EX()) or POSIX::_exit(1);
            sysopen(my $terminal, $ARGV[0], Fcntl::O_RDWR() | Fcntl::O_NOCTTY()) or POSIX::_exit(1);
            syswrite($terminal, "unread");
            syswrite(STDOUT, "$$\n");
            sleep 60;
        }
        POSIX::_exit(0);
    }
    waitpid($middle, 0);
'"#;

/// A process a row detached, ended on drop by its own birth.
struct Detached {
    pid: i32,
    unique: u64,
}

impl Detached {
    fn of(said: &str) -> Self {
        let pid = said.trim().parse().expect("a number");
        let unique = birth(pid).expect("it is running").ids.unique;
        Self { pid, unique }
    }

    fn all_printed(runs: &Runs, run: RunId, count: usize) -> Vec<Self> {
        let mut said = String::new();
        assert!(poll_until(Instant::now() + WAIT, || {
            let read = runs.read(OWNER, run, 0).expect("a run").data;
            said = String::from_utf8(read).expect("numbers");
            said.matches('\n').count() == count
        }));
        said.lines().map(Self::of).collect()
    }

    fn printed(runs: &Runs, run: RunId) -> Self {
        Self::all_printed(runs, run, 1).pop().expect("one")
    }

    fn born(&self) -> Option<Birth> {
        birth(self.pid).filter(|born| born.ids.unique == self.unique && !born.ended)
    }
}

impl Drop for Detached {
    fn drop(&mut self) {
        if let Some(born) = self.born() {
            let _ = signal_born(self.pid, &born, Signal::KILL.as_raw());
        }
    }
}

fn started(runs: &Runs, script: &str) -> RunId {
    let mut command = Command::new("/bin/sh");
    command.args(["-c", script]);
    runs.start(OWNER, &mut command, Path::new("/bin/sh"), true)
        .expect("started")
}

/// Runs a row until its stop is confirmed.
fn confirmed(mut stopped: impl FnMut(&Runs) -> End) {
    let whole = (0..TRIES).any(|_| stopped(&Runs::contained(followed)) == End::Whole);
    assert!(whole, "no stop of {TRIES} was confirmed");
}

fn kin_of(process: &Detached) -> Option<Kin> {
    locked(&shared().seen).kin.get(&process.unique).cloned()
}

fn shared() -> &'static Lineages {
    Lineages::shared().expect("a queue")
}

/// Waits until a look has seen all that every run started so far.
fn settled() {
    assert!(poll_until(Instant::now() + WAIT, || {
        let seen = locked(&shared().seen);
        !seen.runs.is_empty() && seen.runs.values().all(|run| !run.stirred)
    }));
}

#[test]
fn a_stop_ends_every_process_a_run_detached() {
    let many = format!("for each in 1 2 3 4 5 6 7 8 9 10; do {DETACH}\ndone; read -r go");
    confirmed(|runs| {
        let run = started(runs, &many);
        let detached = Detached::all_printed(runs, run, 10);
        let end = runs.kill(OWNER, run).expect("a run");
        let left = detached.iter().any(|process| process.born().is_some());
        assert!(!left || end == End::Unconfirmed, "{end:?}");
        end
    });
}

#[test]
fn a_confirmed_stop_left_no_file_held_by_a_process_it_ended() {
    let folder = tempfile::tempdir().expect("a folder");
    let path = folder.path().join("locked");
    let unread = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY).expect("a terminal");
    fcntl_setfd(&unread, FdFlags::CLOEXEC).expect("kept from every child");
    grantpt(&unread).expect("granted");
    unlockpt(&unread).expect("unlocked");
    let terminal = ptsname(&unread, Vec::new()).expect("its name");
    let terminal = terminal.to_str().expect("text");
    let holds = format!(
        "{HOLDS_ITS_EXIT} '{terminal}' '{}'; read -r go",
        path.display()
    );
    confirmed(|runs| {
        let run = started(runs, &holds);
        let _detached = Detached::printed(runs, run);
        let file = std::fs::File::open(&path).expect("there");
        assert!(file.try_lock().is_err(), "it does not hold the file");
        let end = runs.kill(OWNER, run).expect("a run");
        assert!(
            file.try_lock().is_ok() || end == End::Unconfirmed,
            "{end:?}"
        );
        end
    });
}

#[test]
fn a_process_whose_parent_no_look_saw_is_left_alone_and_the_stop_is_not_confirmed() {
    let runs = Runs::contained(followed);
    let run = started(&runs, &format!("read -r go; {DETACH}\nread -r go"));
    settled();
    let unseen = locked(&shared().seen);
    runs.write(OWNER, run, b"go\n").expect("written");
    let detached = Detached::printed(&runs, run);
    drop(unseen);
    assert_eq!(runs.kill(OWNER, run), Ok(End::Unconfirmed));
    assert!(detached.born().is_some(), "it was signalled");
}

#[test]
fn a_process_another_program_detached_neither_ends_nor_holds_a_stop_up() {
    confirmed(|runs| {
        let run = started(runs, "read -r go");
        settled();
        let mut other = Command::new("/bin/sh");
        other.args(["-c", DETACH]).stdout(Stdio::piped());
        let other = spawn_gate::collected(&mut other).expect("ran");
        let detached = Detached::of(&String::from_utf8(other.stdout).expect("a number"));
        let end = runs.kill(OWNER, run).expect("a run");
        assert!(detached.born().is_some(), "it was signalled");
        end
    });
}

#[test]
fn a_process_in_a_session_another_program_leads_holds_no_stop_up() {
    let mut other = Command::new("/usr/bin/perl");
    other.args(["-mPOSIX", "-e"]).arg(
        r#"$| = 1; POSIX::setsid() > 0 or exit 1; print "here\n"; <STDIN>;
        my $middle = fork() // exit 1;
        if (!$middle) { my $left = fork(); print "$left\n" if $left; sleep 60 if !$left; exit 0 }
        waitpid($middle, 0); print "reaped\n"; <STDIN>"#,
    );
    other.stdin(Stdio::piped()).stdout(Stdio::piped());
    let mut other = spawn_gate::spawn(&mut other).expect("a leader of a session");
    let mut said = std::io::BufReader::new(other.stdout.take().expect("its output"));
    let mut stdin = other.stdin.take().expect("its input");
    let mut line = |text: &mut String| std::io::BufRead::read_line(&mut said, text).expect("said");
    line(&mut String::new());
    let runs = Runs::contained(followed);
    let run = started(&runs, "read -r go; /usr/bin/true; echo; read -r go");
    settled();
    let unseen = locked(&shared().seen);
    std::io::Write::write_all(&mut stdin, b"go\n").expect("told");
    let mut number = String::new();
    line(&mut number);
    line(&mut String::new());
    let left = Detached::of(&number);
    runs.write(OWNER, run, b"go\n").expect("written");
    assert!(poll_until(Instant::now() + WAIT, || {
        !runs.read(OWNER, run, 0).expect("a run").data.is_empty()
    }));
    drop(unseen);
    locked(&shared().seen).look(&shared().forks).expect("seen");
    assert_eq!(kin_of(&left), Some(Kin::Other));
    let _ = runs.kill(OWNER, run);
    assert!(left.born().is_some(), "it was signalled");
    drop(stdin);
    other.wait().expect("reaped");
}

#[test]
fn a_stop_ends_only_what_its_own_run_detached() {
    let script = format!("{DETACH}\nread -r go");
    confirmed(|runs| {
        let (one, two) = (started(runs, &script), started(runs, &script));
        let (of_one, of_two) = (Detached::printed(runs, one), Detached::printed(runs, two));
        let end = runs.kill(OWNER, one).expect("a run");
        assert!(of_two.born().is_some(), "it was signalled");
        assert!(of_one.born().is_none() || end == End::Unconfirmed);
        end
    });
}

#[test]
fn a_leader_a_look_took_for_another_programs_process_is_followed_with_its_children() {
    let mut leader = Command::new("/bin/sh");
    leader.args(["-c", "sleep 60 & echo; wait"]);
    let mut leader = spawn_gate::spawn(leader.stdout(Stdio::piped())).expect("a leader");
    let mut line = [0_u8; 1];
    std::io::Read::read_exact(leader.stdout.as_mut().expect("its output"), &mut line)
        .expect("it started a process");
    let lineages = shared();
    locked(&lineages.seen).look(&lineages.forks).expect("seen");
    let run = lineages.begin(&leader).expect("a run");
    let mut seen = locked(&lineages.seen);
    seen.look(&lineages.forks).expect("seen");
    let mut running = seen.running(run);
    drop(seen);
    running.retain(|(_, _, sure)| *sure);
    assert_eq!(running.len(), 2, "{running:?}");
    assert!([Ok(()), Err(UNSURE)].contains(&lineages.end(run, END_TIME)));
    assert!(
        running.iter().all(|(pid, born, _)| {
            birth(*pid).is_none_or(|now| now.ended || now.ids != born.ids)
        })
    );
    leader.wait().expect("reaped");
}

#[test]
fn a_run_that_cannot_be_followed_is_never_said_to_have_ended_whole() {
    let unfollowed: crate::exec::Spawn =
        |command| Ok((spawn_gate::spawn(command)?, Some(Box::new(Lineage(None)))));
    let runs = Runs::contained(unfollowed);
    let run = started(&runs, "read -r go");
    assert_eq!(runs.kill(OWNER, run), Ok(End::Unconfirmed));
}

#[test]
fn a_run_not_confirmed_to_have_ended_is_named_and_asked_again_until_it_has() {
    let (mut leader, run) = led(&format!("read -r go; {DETACH}\nread -r go"), &[]);
    settled();
    let unseen = locked(&shared().seen);
    std::io::Write::write_all(leader.stdin.as_mut().expect("its input"), b"go\n").expect("told");
    let detached = Detached::of(&line_of(&mut leader));
    drop(unseen);
    let asked = Box::new(Lineage(Some(run))).end_or_keep();
    let Err((UNSURE, Some(mut kept))) = asked else {
        panic!("{:?}", asked.map_err(|(cause, _)| cause));
    };
    let number = format!("(process {})", detached.pid);
    assert!(kept.named().iter().any(|name| name.ends_with(&number)));
    drop(detached);
    let confirmed = (0..TRIES).any(|_| {
        let again: Box<dyn Containment> = Box::new(Lineage(None));
        match std::mem::replace(&mut kept, again).end_or_keep() {
            Ok(()) => true,
            Err((_, next)) => {
                kept = next.expect("it can be asked again");
                false
            }
        }
    });
    assert!(confirmed, "the end was never confirmed");
    assert!(!locked(&shared().seen).runs.contains_key(&run));
    reaped(leader);
}

#[test]
fn a_run_nobody_asks_of_any_more_is_not_followed_on() {
    let (leader, run) = led("read -r go", &[]);
    let lineage = Lineage(Some(run));
    assert!(locked(&shared().seen).runs.contains_key(&run));
    drop(lineage);
    assert!(!locked(&shared().seen).runs.contains_key(&run));
    reaped(leader);
}

#[test]
fn a_run_with_a_process_the_kernel_did_not_follow_ends_once_that_one_is_gone() {
    let (leader, run) = led("read -r go", &[]);
    let mut seen = locked(&shared().seen);
    let followed = seen.runs.get_mut(&run).expect("a run");
    assert!(followed.unfollowed.is_empty() && followed.unfollowed.insert(run));
    drop(seen);
    let wait = Duration::from_millis(50);
    assert_eq!(shared().asked(run, wait), Err(LEFT), "it may start another");
    reaped(leader);
    assert!((0..TRIES).any(|_| shared().asked(run, END_TIME).is_ok()));
}

#[test]
fn a_process_still_there_when_the_time_is_over_is_told() {
    let mut leader = spawn_gate::spawn(Command::new("/bin/sleep").arg("60")).expect("a leader");
    let lineages = shared();
    let run = lineages.begin(&leader).expect("a run");
    assert_eq!(lineages.end(run, Duration::ZERO), Err(LEFT));
    assert!(!locked(&lineages.seen).runs.contains_key(&run));
    let _ = kill_process(Pid::from_child(&leader), Signal::KILL);
    leader.wait().expect("reaped");
}

/// Starts a shell with its input and output piped and follows it. Inputs: what it runs and the
/// words after it.
fn led(script: &str, words: &[&str]) -> (Child, u64) {
    let lineages = shared();
    let mut leader = Command::new("/bin/sh");
    leader.args(["-c", script]).args(words);
    leader.stdin(Stdio::piped()).stdout(Stdio::piped());
    locked(&lineages.seen).look(&lineages.forks).expect("seen");
    let leader = spawn_gate::spawn(&mut leader).expect("a leader");
    let run = lineages.begin(&leader).expect("a run");
    (leader, run)
}

/// The next line of a leader's output, read byte by byte so none of the one after it is lost.
fn line_of(leader: &mut Child) -> String {
    let out = leader.stdout.as_mut().expect("its output");
    let mut line = Vec::new();
    while line.last() != Some(&b'\n') {
        let mut next = [0_u8; 1];
        std::io::Read::read_exact(out, &mut next).expect("a line");
        line.extend(next);
    }
    String::from_utf8(line).expect("text")
}

fn reaped(mut leader: Child) {
    let _ = leader.kill();
    leader.wait().expect("reaped");
}

/// Starts one process after another, each in a session of its own and ended once it started the
/// next, while the second file is there, and writes to the first one: an x a process and an e from
/// the last one.
const CHAIN: &str = r#"open(my $told, ">>", $ARGV[0]) or exit 1;
    for (1 .. 50_000) {
        last if !-e $ARGV[1];
        my $next = fork();
        POSIX::_exit(0) if $next || !defined $next;
        POSIX::setsid();
        syswrite($told, "x");
    }
    syswrite($told, "e");"#;

/// Stops a run of several [`CHAIN`]s many times. Input: whether no look sees the chains start, so
/// that the run only may have started them. Output: how many stops were confirmed, and how many of
/// those while a chain went on.
fn chains_stopped(unseen: bool) -> (usize, usize) {
    const STOPS: usize = 25;
    let folder = tempfile::tempdir().expect("a folder");
    let script = r#"read -r go
        for each in 1 2 3 4; do /usr/bin/perl -mPOSIX -e "$0" "$1" "$2"; done; echo; read -r go"#;
    let (mut confirmed, mut wrong) = (0, 0);
    for stop in 0..STOPS {
        let [told, go] = ["told", "go"].map(|name| folder.path().join(format!("{name}{stop}")));
        std::fs::write(&go, "").expect("written");
        let words = [&told, &go].map(|path| path.to_str().expect("text"));
        let (mut leader, run) = led(script, &[CHAIN, words[0], words[1]]);
        settled();
        let held = unseen.then(|| locked(&shared().seen));
        std::io::Write::write_all(leader.stdin.as_mut().expect("its input"), b"go\n")
            .expect("told");
        line_of(&mut leader);
        drop(held);
        let end = shared().end(run, END_TIME);
        std::fs::remove_file(&go).expect("removed");
        let went_on = poll_until(Instant::now() + Duration::from_millis(100), || {
            std::fs::read(&told).is_ok_and(|said| said.contains(&b'e'))
        });
        confirmed += usize::from(end.is_ok());
        wrong += usize::from(end.is_ok() && went_on);
        reaped(leader);
    }
    (confirmed, wrong)
}

#[test]
fn a_stop_is_never_confirmed_while_processes_that_each_start_one_and_end_go_on() {
    let (confirmed, wrong) = chains_stopped(false);
    assert_eq!(wrong, 0, "of {confirmed} confirmed stops");
}

#[test]
fn a_stop_is_never_confirmed_while_unsure_processes_that_each_start_one_and_end_go_on() {
    let (confirmed, wrong) = chains_stopped(true);
    assert_eq!(wrong, 0, "of {confirmed} confirmed stops");
}

/// Starts two runs, of which a look took what the second one detached for a process the first one
/// may have started, before the second one was followed. Runs of other rows in this process may be
/// among those that may have started it. Output: both and the detached process.
fn mistaken() -> ([(Child, u64); 2], Detached) {
    let lineages = shared();
    let first = led("read -r go", &[]);
    let mut seen = locked(&lineages.seen);
    seen.look(&lineages.forks).expect("seen");
    let mut second = Command::new("/bin/sh");
    second.args(["-c", &format!("{DETACH}\nread -r go")]);
    second.stdin(Stdio::piped()).stdout(Stdio::piped());
    let mut second = spawn_gate::spawn(&mut second).expect("a leader");
    let detached = Detached::of(&line_of(&mut second));
    seen.runs.get_mut(&first.1).expect("a run").stirred = true;
    seen.look(&lineages.forks).expect("seen");
    drop(seen);
    let kin = kin_of(&detached);
    let mistaken = matches!(&kin, Some(Kin::Perhaps(of)) if of.contains(&first.1));
    assert!(mistaken, "{kin:?} of {first:?}");
    let run = lineages.begin(&second).expect("a run");
    ([first, (second, run)], detached)
}

#[test]
fn what_a_run_detached_before_it_was_followed_holds_its_stop_up() {
    let ([first, second], detached) = mistaken();
    let end = shared().end(second.1, END_TIME);
    assert!(end.is_err() || detached.born().is_none(), "{end:?}");
    let _ = shared().end(first.1, END_TIME);
    reaped(first.0);
    reaped(second.0);
}

#[test]
fn what_a_run_may_have_started_still_holds_its_stop_up_once_another_run_begins() {
    let ([first, second], detached) = mistaken();
    let end = shared().end(first.1, END_TIME);
    assert!(end.is_err() || detached.born().is_none(), "{end:?}");
    let _ = shared().end(second.1, END_TIME);
    reaped(first.0);
    reaped(second.0);
}
