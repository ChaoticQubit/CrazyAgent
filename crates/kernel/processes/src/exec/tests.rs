use super::*;
use crate::poll_support::poll_until;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

mod follow;
mod framed;

/// Names the mode a re-entered test binary runs as the child of an exec row.
const CHILD: &str = "CRAZYAGENT_EXEC_CHILD";

/// The full name of the ignored row the child runs as.
const HELPER: &str = "exec::tests::child_process";

/// What the child writes first, after the test harness's own header, so a row reads the
/// child's bytes from the end of it.
const MARK: &[u8] = b"<exec-child>\n";

/// What the `say` child writes after the mark, before it exits 3.
const SAID: &[u8] = b"one\ntwo\nthree\n";

/// The longest a row waits for a child to start, write and end.
const WAIT: Duration = Duration::from_secs(60);

/// The test binary this row runs in, by its full path. Output: the path.
fn me() -> PathBuf {
    std::env::current_exe().unwrap()
}

/// A command that re-enters this test binary as the child of an exec row. Input: the mode,
/// such as `say` or `flood:4096`. Output: the command, with no stdio set.
fn child(mode: &str) -> Command {
    let mut command = Command::new(me());
    command
        .args([
            "--exact",
            HELPER,
            "--ignored",
            "--test-threads",
            "1",
            "--nocapture",
        ])
        .env(CHILD, mode);
    command
}

/// Starts a child of `mode` for `owner` where confinement is not required. Inputs: the
/// table, the owner and the mode. Output: the run.
fn started(runs: &Runs, owner: Owner, mode: &str) -> RunId {
    runs.start(owner, &mut child(mode), &me(), false)
        .unwrap_or_else(|code| panic!("start {mode}: {code}"))
}

/// Starts a child of `mode` as [`started`] does, with its stderr kept apart.
fn started_apart(runs: &Runs, owner: Owner, mode: &str) -> Apart {
    runs.start_apart(owner, &mut child(mode), &me(), false)
        .unwrap_or_else(|code| panic!("start {mode}: {code}"))
}

/// Reads a run from 0 until it ends, following `next` and waiting while nothing is new.
/// Inputs: the table, the owner and the run. Output: every byte read in order, and the last
/// read, which says ended.
fn drained(runs: &Runs, owner: Owner, run: RunId) -> (Vec<u8>, Output) {
    let mut all = Vec::new();
    let mut from = 0;
    let mut last = None;
    let ended = poll_until(Instant::now() + WAIT, || {
        loop {
            let read = runs.read(owner, run, from).unwrap();
            assert!(read.data.len() <= READ_BYTES_MAX);
            assert_eq!(read.next, from + read.dropped + read.data.len() as u64);
            from = read.next;
            all.extend_from_slice(&read.data);
            let ended = read.ended;
            let empty = read.data.is_empty();
            last = Some(read);
            if ended {
                return true;
            }
            if empty {
                return false;
            }
        }
    });
    assert!(ended, "the run did not end within {WAIT:?}");
    (all, last.unwrap())
}

/// Waits until a run's output holds `text`. Inputs: the table, the owner, the run and the
/// text. Output: every byte read so far.
fn waited_for(runs: &Runs, owner: Owner, run: RunId, text: &[u8]) -> Vec<u8> {
    let mut all = Vec::new();
    let mut from = 0;
    let seen = poll_until(Instant::now() + WAIT, || {
        let read = runs.read(owner, run, from).unwrap();
        from = read.next;
        all.extend_from_slice(&read.data);
        all.windows(text.len()).any(|window| window == text)
    });
    assert!(
        seen,
        "the run never wrote {:?}",
        String::from_utf8_lossy(text)
    );
    all
}

/// Where the child's own bytes start: just past the mark. Input: the output from 0.
/// Output: the offset.
fn after_mark(all: &[u8]) -> usize {
    all.windows(MARK.len())
        .position(|window| window == MARK)
        .expect("the child wrote its mark")
        + MARK.len()
}

/// The byte a `flood` child writes at offset `at` of its flood. Input: the offset.
/// Output: the byte.
fn flood_byte(at: usize) -> u8 {
    (at % 251) as u8
}

/// Whether the file at `path` can be locked now, that is, no live process holds it.
/// Input: the path, which must exist. Output: true once it is free.
fn lock_free(path: &Path) -> bool {
    let file = std::fs::File::open(path).unwrap();
    file.try_lock().is_ok()
}

/// Whether a live process holds the file at `path` locked. Input: the path, which may not
/// exist yet. Output: true while some process holds it.
fn lock_held(path: &Path) -> bool {
    std::fs::File::open(path).is_ok_and(|file| file.try_lock().is_err())
}

/// The finished `pids` line a child wrote, wherever on its line the words start. Input: the
/// output read. Output: the numbers after `pids `, or none until that line ends.
#[cfg(unix)]
fn pids_line(all: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(all);
    let (_, rest) = text.split_once("pids ")?;
    let (line, _) = rest.split_once('\n')?;
    Some(line.to_owned())
}

/// The process numbers a `group` or `leave` child named on its `pids` line. Input: the
/// output read. Output: the child's and the grandchild's numbers.
#[cfg(unix)]
fn named_pids(all: &[u8]) -> Vec<rustix::process::Pid> {
    let pids: Vec<rustix::process::Pid> = pids_line(all)
        .expect("the child named its pids")
        .split(' ')
        .map(|pid| rustix::process::Pid::from_raw(pid.parse().unwrap()).unwrap())
        .collect();
    assert_eq!(pids.len(), 2);
    pids
}

/// Waits until a run's output holds `held` and, on Unix, a finished `pids` line. Inputs: the
/// table, the owner and the run. Output: every byte read so far.
fn waited_for_held_and_pids(runs: &Runs, owner: Owner, run: RunId) -> Vec<u8> {
    let mut all = Vec::new();
    let mut from = 0;
    let seen = poll_until(Instant::now() + WAIT, || {
        let read = runs.read(owner, run, from).unwrap();
        from = read.next;
        all.extend_from_slice(&read.data);
        let held = all.windows(5).any(|window| window == b"held\n");
        #[cfg(unix)]
        let named = pids_line(&all).is_some();
        #[cfg(not(unix))]
        let named = true;
        held && named
    });
    assert!(seen, "the run never wrote held and its pids");
    all
}

/// Waits until no process has the number `pid`. Input: the number. Output: none; panics
/// when it is still there after `WAIT`.
#[cfg(unix)]
fn gone(pid: rustix::process::Pid) {
    assert!(
        poll_until(Instant::now() + WAIT, || {
            rustix::process::test_kill_process(pid) == Err(rustix::io::Errno::SRCH)
        }),
        "process {pid:?} is still there"
    );
}

/// A child writes a known sequence and exits 3: reading until `ended` gives the bytes in
/// order, `next` equals their length and the exit code is 3.
#[test]
fn a_pipe_run_reads_its_output_and_exit_code_in_order() {
    let runs = Runs::default();
    let owner = Owner(1);
    let run = started(&runs, owner, "say");
    let (all, last) = drained(&runs, owner, run);
    assert_eq!(&all[after_mark(&all)..], SAID);
    assert_eq!(last.next, all.len() as u64);
    assert_eq!(last.dropped, 0);
    assert!(last.ended);
    assert_eq!(last.exit_code, Some(3));
}

/// A child writes to its stdout and its stderr by turns. A run with one stream gives both in the
/// order they were written; with its stderr apart, each stream has its own bytes in order.
#[test]
fn a_stderr_kept_apart_is_no_part_of_the_output_and_one_stream_keeps_both_in_order() {
    let runs = Runs::default();
    let owner = Owner(1);
    let one = started(&runs, owner, "both:0");
    let (all, last) = drained(&runs, owner, one);
    assert_eq!(
        &all[after_mark(&all)..],
        b"one\nwarning: a\ntwo\nwarning: b\nthree\n"
    );
    assert_eq!(last.exit_code, Some(3));
    let apart = started_apart(&runs, owner, "both:0");
    let (all, last) = drained(&runs, owner, apart.id());
    assert_eq!(&all[after_mark(&all)..], SAID);
    assert_eq!(last.exit_code, Some(3));
    let said = Said {
        data: b"warning: a\nwarning: b\n".to_vec(),
        whole: true,
    };
    assert_eq!(runs.said(owner, apart), Ok(said));
    assert_eq!(runs.said(Owner(2), apart), Err(RUN_UNKNOWN));
    runs.stop(owner, apart.id()).unwrap();
    assert_eq!(runs.said(owner, apart), Err(RUN_UNKNOWN));
}

/// A child writes far more to its stderr than a pipe or the ring holds, between two lines of its
/// output, and nobody reads it: the run still ends with its code and its whole output, and the
/// newest bytes of the stderr are told as not all of it.
#[test]
fn a_flooded_stderr_neither_holds_up_the_run_nor_takes_from_its_output() {
    let runs = Runs::default();
    let owner = Owner(1);
    let flood = SAID_BYTES_MAX * 8;
    let apart = started_apart(&runs, owner, &format!("both:{flood}"));
    let (all, last) = drained(&runs, owner, apart.id());
    assert_eq!(&all[after_mark(&all)..], SAID);
    assert_eq!((last.dropped, last.exit_code), (0, Some(3)));
    let said = runs.said(owner, apart).unwrap();
    assert!(!said.whole);
    assert_eq!(said.data.len(), SAID_BYTES_MAX);
    assert!(said.data.ends_with(b"warning: b\n"));
    let first = flood + b"warning: b\n".len() - SAID_BYTES_MAX;
    let floods = said.data.iter().take(SAID_BYTES_MAX - 11).enumerate();
    for (at, byte) in floods {
        assert_eq!(*byte, flood_byte(first + at), "kept byte {at}");
    }
}

/// A read from a position inside the output returns only the bytes after it.
#[test]
fn a_read_from_a_position_returns_only_what_follows_it() {
    let runs = Runs::default();
    let owner = Owner(1);
    let run = started(&runs, owner, "say");
    let (all, _) = drained(&runs, owner, run);
    let from = after_mark(&all) + b"one\n".len();
    let read = runs.read(owner, run, from as u64).unwrap();
    assert_eq!(read.data, b"two\nthree\n");
    assert_eq!(read.next, all.len() as u64);
    assert_eq!(read.dropped, 0);
    assert!(read.ended);
    assert_eq!(
        runs.read(owner, run, all.len() as u64 + 1).unwrap_err(),
        POSITION_INVALID
    );
}

/// A child writes past the kept bound: a read from 0 counts the lost bytes exactly and
/// resumes at the oldest kept byte, which is the flood byte at that offset.
#[test]
fn output_past_the_kept_bound_is_counted_as_dropped_and_reading_resumes_at_the_oldest_kept_byte() {
    let runs = Runs::default();
    let owner = Owner(1);
    let probe = started(&runs, owner, "say");
    let (said, _) = drained(&runs, owner, probe);
    let head = after_mark(&said);
    let flood = KEPT_BYTES_MAX + 4096;
    let run = started(&runs, owner, &format!("flood:{flood}"));
    let (_, last) = drained(&runs, owner, run);
    let total = (head + flood) as u64;
    assert_eq!(last.next, total);
    let read = runs.read(owner, run, 0).unwrap();
    let dropped = total - KEPT_BYTES_MAX as u64;
    assert_eq!(read.dropped, dropped);
    assert_eq!(read.data.len(), READ_BYTES_MAX);
    assert_eq!(read.next, dropped + READ_BYTES_MAX as u64);
    let first = dropped as usize - head;
    for (at, byte) in read.data.iter().enumerate() {
        assert_eq!(*byte, flood_byte(first + at), "kept byte {at}");
    }
}

/// One read returns at most the read bound, and the next read goes on from where it ended.
#[test]
fn a_read_returns_at_most_the_read_bound() {
    let runs = Runs::default();
    let owner = Owner(1);
    let run = started(&runs, owner, &format!("flood:{}", READ_BYTES_MAX * 3));
    let (all, last) = drained(&runs, owner, run);
    assert_eq!(last.next, all.len() as u64);
    let first = runs.read(owner, run, 0).unwrap();
    assert_eq!(first.data.len(), READ_BYTES_MAX);
    assert_eq!(first.next, READ_BYTES_MAX as u64);
    assert!(!first.ended);
    let second = runs.read(owner, run, first.next).unwrap();
    assert_eq!(second.data.len(), READ_BYTES_MAX);
    assert_eq!(&second.data[..], &all[READ_BYTES_MAX..READ_BYTES_MAX * 2]);
}

/// Bytes written reach the child's input, and an empty write ends that input, so a child
/// that echoes its input until the end exits 0.
#[test]
fn a_write_reaches_the_run_input_and_an_empty_write_ends_it() {
    let runs = Runs::default();
    let owner = Owner(1);
    let run = started(&runs, owner, "echo");
    runs.write(owner, run, b"ping\n").unwrap();
    runs.write(owner, run, b"").unwrap();
    assert_eq!(runs.write(owner, run, b"late").unwrap_err(), INPUT_CLOSED);
    let (all, last) = drained(&runs, owner, run);
    assert_eq!(&all[after_mark(&all)..], b"ping\n");
    assert_eq!(last.exit_code, Some(0));
}

#[test]
fn a_write_tied_to_what_was_read_queues_nothing_once_more_was_printed() {
    let runs = Runs::default();
    let owner = Owner(1);
    let run = started(&runs, owner, "echo");
    let seen = waited_for(&runs, owner, run, MARK).len() as u64;
    let early = runs.write_if_unmoved(owner, run, seen - 1, b"early");
    assert_eq!(early, Err(OUTPUT_MOVED));
    runs.write_if_unmoved(owner, run, seen, b"ping").unwrap();
    runs.write(owner, run, b"").unwrap();
    let (all, _) = drained(&runs, owner, run);
    assert_eq!(&all[after_mark(&all)..], b"ping");
}

/// The child starts a grandchild that holds a file lock. Stopping the run ends both, the
/// lock comes free, on Unix both process numbers are gone, and the id is then unknown.
/// What the `bound` child writes once Linux ends it with the thread that forked it.
#[cfg(target_os = "linux")]
const BOUND: &[u8] = b"bound\n";

/// The longest a row looks whether a run ends that must go on.
#[cfg(target_os = "linux")]
const STAYS: Duration = Duration::from_millis(500);

/// A run that Linux ends with the thread that forked it, as the sandbox helper asks for, goes on
/// once the thread that asked for the run has ended.
#[cfg(target_os = "linux")]
#[test]
fn a_run_outlives_the_thread_that_started_it() {
    let (runs, owner) = (Runs::default(), Owner(1));
    for apart in [false, true] {
        let run = std::thread::scope(|scope| {
            let start = scope.spawn(|| {
                let run = match apart {
                    false => started(&runs, owner, "bound"),
                    true => started_apart(&runs, owner, "bound").id(),
                };
                waited_for(&runs, owner, run, BOUND);
                run
            });
            start.join().unwrap()
        });
        let ended = || runs.read(owner, run, 0).unwrap().ended;
        assert!(!poll_until(Instant::now() + STAYS, ended), "apart {apart}");
        runs.write(owner, run, b"still here\n").unwrap();
        runs.write(owner, run, b"").unwrap();
        let (all, last) = drained(&runs, owner, run);
        assert!(all.ends_with(b"bound\nstill here\n"), "apart {apart}");
        assert_eq!(last.exit_code, Some(0), "apart {apart}");
    }
}

#[test]
fn stop_ends_the_whole_group_and_the_run_is_then_unknown() {
    let folder = tempfile::tempdir().unwrap();
    let held = folder.path().join("held");
    let runs = Runs::default();
    let owner = Owner(1);
    let run = started(&runs, owner, &format!("group:{}", held.display()));
    let all = waited_for_held_and_pids(&runs, owner, run);
    assert!(!lock_free(&held), "the grandchild holds its lock");
    let started_at = Instant::now();
    runs.stop(owner, run).unwrap();
    assert!(started_at.elapsed() < Duration::from_secs(1));
    assert!(
        poll_until(Instant::now() + WAIT, || lock_free(&held)),
        "the grandchild outlived the stop"
    );
    #[cfg(unix)]
    named_pids(&all).into_iter().for_each(gone);
    #[cfg(not(unix))]
    drop(all);
    assert_eq!(runs.read(owner, run, 0).unwrap_err(), RUN_UNKNOWN);
    assert_eq!(runs.write(owner, run, b"x").unwrap_err(), RUN_UNKNOWN);
    assert_eq!(runs.stop(owner, run).unwrap_err(), RUN_UNKNOWN);
}

/// A pipe run has no terminal, so a resize is refused as not a terminal.
#[test]
fn resize_of_a_pipe_run_is_refused_as_not_a_terminal() {
    let runs = Runs::default();
    let owner = Owner(1);
    let run = started(&runs, owner, "say");
    assert_eq!(runs.resize(owner, run, 24, 80).unwrap_err(), NOT_TERMINAL);
    drained(&runs, owner, run);
    assert_eq!(runs.resize(owner, run, 24, 80).unwrap_err(), NOT_TERMINAL);
}

/// Where confinement is required, a command whose program is not the launcher is refused
/// and nothing starts: the marker its child would write stays absent. The launcher itself
/// as the program starts and writes it.
#[test]
fn an_unconfined_command_is_refused_where_confinement_is_required_and_nothing_spawns() {
    let folder = tempfile::tempdir().unwrap();
    let marker = folder.path().join("marker");
    let launcher = folder.path().join("launcher");
    let runs = Runs::default();
    let owner = Owner(1);
    #[cfg(target_os = "macos")]
    let before = crate::spawn_gate::spawned();
    let mut command = child(&format!("marker:{}", marker.display()));
    assert_eq!(
        runs.start(owner, &mut command, &launcher, true)
            .unwrap_err(),
        NOT_CONFINED
    );
    assert_eq!(
        runs.start_apart(owner, &mut command, &launcher, true)
            .unwrap_err(),
        NOT_CONFINED
    );
    #[cfg(target_os = "macos")]
    assert_eq!(crate::spawn_gate::spawned(), before);
    let run = runs.start(owner, &mut command, &me(), true).unwrap();
    #[cfg(target_os = "macos")]
    assert_eq!(crate::spawn_gate::spawned(), before + 1);
    let (_, last) = drained(&runs, owner, run);
    assert_eq!(last.exit_code, Some(0));
    assert!(marker.exists(), "the confined start ran its child");
    let mut refused = child(&format!("marker:{}", folder.path().join("never").display()));
    assert_eq!(
        runs.start(owner, &mut refused, &launcher, true)
            .unwrap_err(),
        NOT_CONFINED
    );
    assert!(!folder.path().join("never").exists());
}

/// Every call on another owner's run answers exactly as a call on an id that never was,
/// and the run stays its owner's.
#[test]
fn another_owner_cannot_read_write_or_stop_a_run() {
    let runs = Runs::default();
    let owner = Owner(1);
    let other = Owner(2);
    let run = started(&runs, owner, "hold");
    let never = RunId(u64::MAX);
    assert_eq!(runs.read(other, run, 0), runs.read(other, never, 0));
    assert_eq!(runs.read(other, run, 0).unwrap_err(), RUN_UNKNOWN);
    assert_eq!(runs.write(other, run, b"x"), runs.write(other, never, b"x"));
    assert_eq!(runs.write(other, run, b"x").unwrap_err(), RUN_UNKNOWN);
    assert_eq!(
        runs.resize(other, run, 24, 80),
        runs.resize(other, never, 24, 80)
    );
    assert_eq!(runs.resize(other, run, 24, 80).unwrap_err(), RUN_UNKNOWN);
    assert_eq!(runs.stop(other, run), runs.stop(other, never));
    assert_eq!(runs.stop(other, run).unwrap_err(), RUN_UNKNOWN);
    waited_for(&runs, owner, run, b"held\n");
    runs.stop(owner, run).unwrap();
}

/// An owner at its bound with an ended run evicts only its own oldest ended run. A table
/// full of other owners' ended runs refuses a newcomer and evicts none of them.
#[test]
fn a_full_owner_evicts_only_its_own_oldest_ended_run_and_never_another_owners() {
    let runs = Runs::default();
    let owner = Owner(1);
    let other = Owner(2);
    let kept = started(&runs, other, "hold");
    let mine: Vec<RunId> = (0..RUNS_PER_OWNER_MAX)
        .map(|_| {
            let run = started(&runs, owner, "say");
            drained(&runs, owner, run);
            run
        })
        .collect();
    let newest = started(&runs, owner, "say");
    assert_eq!(runs.read(owner, mine[0], 0).unwrap_err(), RUN_UNKNOWN);
    for run in &mine[1..] {
        assert!(runs.read(owner, *run, 0).is_ok());
    }
    assert!(runs.read(other, kept, 0).is_ok());
    drained(&runs, owner, newest);
    runs.stop(other, kept).unwrap();
    let owners: Vec<Owner> = (10..10 + (RUNS_MAX / RUNS_PER_OWNER_MAX) as u64 - 1)
        .map(Owner)
        .collect();
    let filled: Vec<(Owner, RunId)> = owners
        .iter()
        .flat_map(|owner| (0..RUNS_PER_OWNER_MAX).map(move |_| *owner))
        .map(|owner| {
            let run = started(&runs, owner, "say");
            drained(&runs, owner, run);
            (owner, run)
        })
        .collect();
    assert_eq!(
        runs.start(Owner(99), &mut child("say"), &me(), false)
            .unwrap_err(),
        RUNS_FULL
    );
    for (owner, run) in filled {
        assert!(runs.read(owner, run, 0).is_ok());
    }
}

/// An owner holding its bound of live runs is refused, and so is a newcomer while the
/// table holds its bound of live runs; neither refusal starts a process.
#[test]
fn start_is_refused_when_the_owner_or_the_table_holds_only_live_runs() {
    let runs = Runs::default();
    let owners: Vec<Owner> = (1..=(RUNS_MAX / RUNS_PER_OWNER_MAX) as u64)
        .map(Owner)
        .collect();
    let live: Vec<(Owner, RunId)> = owners
        .iter()
        .flat_map(|owner| (0..RUNS_PER_OWNER_MAX).map(move |_| *owner))
        .map(|owner| (owner, started(&runs, owner, "hold")))
        .collect();
    assert_eq!(live.len(), RUNS_MAX);
    #[cfg(target_os = "macos")]
    let before = crate::spawn_gate::spawned();
    assert_eq!(
        runs.start(owners[0], &mut child("say"), &me(), false)
            .unwrap_err(),
        RUNS_FULL
    );
    assert_eq!(
        runs.start(Owner(99), &mut child("say"), &me(), false)
            .unwrap_err(),
        RUNS_FULL
    );
    #[cfg(target_os = "macos")]
    assert_eq!(crate::spawn_gate::spawned(), before);
    for (owner, run) in live {
        runs.stop(owner, run).unwrap();
    }
}

/// Once the child has exited, a write is refused as ended.
#[test]
fn a_write_after_the_exit_is_refused_as_ended() {
    let runs = Runs::default();
    let owner = Owner(1);
    let run = started(&runs, owner, "say");
    drained(&runs, owner, run);
    assert_eq!(runs.write(owner, run, b"x").unwrap_err(), RUN_ENDED);
}

/// A child that never reads its input fills the queue: every call returns within a second
/// and the write that no longer fits is refused whole as input full. A write over the write
/// bound is refused as too large and queues nothing: an echo child then echoes only what
/// came after it.
#[test]
fn a_child_that_never_reads_input_fills_the_queue_and_the_write_is_refused_without_blocking() {
    let runs = Runs::default();
    let owner = Owner(1);
    let run = started(&runs, owner, "hold");
    waited_for(&runs, owner, run, b"held\n");
    let chunk = vec![b'x'; WRITE_BYTES_MAX];
    let mut refused = None;
    for _ in 0..64 {
        let at = Instant::now();
        let wrote = runs.write(owner, run, &chunk);
        assert!(at.elapsed() < Duration::from_secs(1));
        if let Err(code) = wrote {
            refused = Some(code);
            break;
        }
    }
    assert_eq!(refused, Some(INPUT_FULL));
    let at = Instant::now();
    assert!(runs.read(owner, run, 0).is_ok());
    runs.stop(owner, run).unwrap();
    assert!(at.elapsed() < Duration::from_secs(1));
    let echo = started(&runs, owner, "echo");
    assert_eq!(
        runs.write(owner, echo, &vec![b'x'; WRITE_BYTES_MAX + 1])
            .unwrap_err(),
        WRITE_TOO_LARGE
    );
    runs.write(owner, echo, b"ok").unwrap();
    runs.write(owner, echo, b"").unwrap();
    let (all, _) = drained(&runs, owner, echo);
    assert_eq!(&all[after_mark(&all)..], b"ok");
}

/// The child starts a grandchild that holds a file lock, then exits with no stop. Once the
/// run reads ended, the grandchild has ended too: its lock is free and, on Unix, neither
/// process number is there.
#[test]
fn a_leftover_in_the_group_ends_when_the_leader_exits() {
    let folder = tempfile::tempdir().unwrap();
    let held = folder.path().join("held");
    let runs = Runs::default();
    let owner = Owner(1);
    let run = started(&runs, owner, &format!("leave:{}", held.display()));
    let (all, last) = drained(&runs, owner, run);
    assert!(last.ended);
    assert_eq!(last.exit_code, Some(0));
    assert!(
        poll_until(Instant::now() + WAIT, || lock_free(&held)),
        "the grandchild outlived its leader"
    );
    #[cfg(unix)]
    named_pids(&all).into_iter().for_each(gone);
    #[cfg(not(unix))]
    drop(all);
}

/// Every refusal code and every bound has its published value, so a rename that every
/// other row would follow through the constants still fails here.
#[test]
fn the_refusal_codes_and_bounds_are_the_published_values() {
    assert_eq!(NOT_CONFINED, "exec_not_confined");
    assert_eq!(POSITION_INVALID, "exec_position_invalid");
    assert_eq!(INPUT_FULL, "exec_input_full");
    assert_eq!(INPUT_CLOSED, "exec_input_closed");
    assert_eq!(WRITE_TOO_LARGE, "exec_write_too_large");
    assert_eq!(OUTPUT_MOVED, "exec_output_moved");
    assert_eq!(RUN_ENDED, "exec_run_ended");
    assert_eq!(NOT_TERMINAL, "exec_not_terminal");
    assert_eq!(RUN_UNKNOWN, "exec_run_unknown");
    assert_eq!(RUNS_FULL, "exec_runs_full");
    assert_eq!(SPAWN_FAILED, "exec_spawn_failed");
    assert_eq!(RUNS_MAX, 32);
    assert_eq!(RUNS_PER_OWNER_MAX, 8);
    assert_eq!(KEPT_BYTES_MAX, 1024 * 1024);
    assert_eq!(SAID_BYTES_MAX, 256 * 1024);
    assert_eq!(READ_BYTES_MAX, 64 * 1024);
    assert_eq!(WRITE_BYTES_MAX, 64 * 1024);
    assert_eq!(INPUT_QUEUED_BYTES_MAX, 64 * 1024);
}

/// A program that does not exist is refused as a failed spawn more times than the owner
/// may hold runs, so each failed start frees its slot, and a real start then succeeds.
#[test]
fn a_program_that_cannot_spawn_is_refused_and_frees_its_slot() {
    let folder = tempfile::tempdir().unwrap();
    let missing = folder.path().join("missing");
    let runs = Runs::default();
    let owner = Owner(1);
    for _ in 0..=RUNS_PER_OWNER_MAX {
        assert_eq!(
            runs.start(owner, &mut Command::new(&missing), &me(), false)
                .unwrap_err(),
            SPAWN_FAILED
        );
    }
    let run = started(&runs, owner, "say");
    let (_, last) = drained(&runs, owner, run);
    assert_eq!(last.exit_code, Some(3));
}

/// The grandchild an `escape` child left in its own process group, killed by its number when
/// the row ends, so a failed assert never leaves it behind.
#[cfg(unix)]
struct Escaped(rustix::process::Pid);

#[cfg(unix)]
impl Drop for Escaped {
    fn drop(&mut self) {
        let _ = rustix::process::kill_process(self.0, rustix::process::Signal::KILL);
    }
}

/// Starts an `escape` child whose leader exits once `exit_at` exists, and reads the number
/// of the grandchild it left in its own group. Inputs: the table, the owner and the path.
/// Output: the run and the grandchild's guard.
#[cfg(unix)]
fn escaped(runs: &Runs, owner: Owner, exit_at: &Path) -> (RunId, Escaped) {
    let run = started(runs, owner, &format!("escape:{}", exit_at.display()));
    (run, left_by(runs, owner, run))
}

/// The guard of the grandchild an `escape` child names. Inputs: the table, the owner and the run.
#[cfg(unix)]
fn left_by(runs: &Runs, owner: Owner, run: RunId) -> Escaped {
    let mut all = Vec::new();
    let mut from = 0;
    let named = poll_until(Instant::now() + WAIT, || {
        let read = runs.read(owner, run, from).unwrap();
        from = read.next;
        all.extend_from_slice(&read.data);
        pids_line(&all).is_some()
    });
    assert!(named, "the escape child never named its pids");
    let pids = named_pids(&all);
    Escaped(pids[1])
}

/// Writes input until the queue is full after the writer moved bytes into the pipe, which
/// nothing reads, so the writer waits for room in the pipe. Inputs: the table, the owner and
/// the run. Output: none; panics when the queue is not full within `WAIT`.
#[cfg(unix)]
fn input_filled(runs: &Runs, owner: Owner, run: RunId) {
    let chunk = vec![b'x'; WRITE_BYTES_MAX];
    let mut accepted = 0;
    let filled = poll_until(Instant::now() + WAIT, || {
        match runs.write(owner, run, &chunk) {
            Ok(()) => {
                accepted += chunk.len();
                false
            }
            Err(code) => {
                assert_eq!(code, INPUT_FULL);
                accepted > INPUT_QUEUED_BYTES_MAX
            }
        }
    });
    assert!(filled, "the input never filled past the queue");
}

/// Waits until none of the table's run threads is alive. Inputs: the table and the instant
/// to stop at. Output: none; panics when a thread is still alive then.
#[cfg(unix)]
fn threads_ended(runs: &Runs, until: Instant) {
    assert!(
        poll_until(until, || runs.live_threads() == 0),
        "{} run threads are still alive",
        runs.live_threads()
    );
}

/// A leader that exits while a grandchild in its own group holds the output and never
/// writes: the run still ends, and its threads end with it.
#[cfg(unix)]
#[test]
fn an_escaped_descendant_holding_the_output_does_not_keep_the_reader_after_the_run_ends() {
    let folder = tempfile::tempdir().unwrap();
    let exit_at = folder.path().join("exit");
    std::fs::write(&exit_at, b"").unwrap();
    let runs = Runs::default();
    let owner = Owner(1);
    let (run, escaped) = escaped(&runs, owner, &exit_at);
    let (_, last) = drained(&runs, owner, run);
    assert!(last.ended);
    assert_eq!(last.exit_code, Some(0));
    threads_ended(&runs, Instant::now() + DRAIN_TIME + WAIT);
    let pid = escaped.0;
    drop(escaped);
    gone(pid);
}

/// As the row above, for a run whose stderr is apart, which the grandchild holds too: the run
/// ends, and so do its threads, the one that reads the stderr among them.
#[cfg(unix)]
#[test]
fn an_escaped_descendant_holding_a_stderr_apart_does_not_keep_the_run_open() {
    let folder = tempfile::tempdir().unwrap();
    let exit_at = folder.path().join("exit");
    std::fs::write(&exit_at, b"").unwrap();
    let runs = Runs::default();
    let owner = Owner(1);
    let apart = started_apart(&runs, owner, &format!("escape:{}", exit_at.display()));
    let escaped = left_by(&runs, owner, apart.id());
    let (_, last) = drained(&runs, owner, apart.id());
    assert_eq!((last.ended, last.exit_code), (true, Some(0)));
    assert_eq!(runs.said(owner, apart).unwrap().data, b"");
    threads_ended(&runs, Instant::now() + DRAIN_TIME + WAIT);
    let pid = escaped.0;
    drop(escaped);
    gone(pid);
}

/// Stopping a run whose writer waits on a full input, while a grandchild in its own group
/// holds both pipes, ends every thread of the run, and the run is unknown after.
#[cfg(unix)]
#[test]
fn stop_ends_the_reader_and_the_writer_while_an_escaped_descendant_holds_both_pipes() {
    let folder = tempfile::tempdir().unwrap();
    let exit_at = folder.path().join("never");
    let runs = Runs::default();
    let owner = Owner(1);
    let (run, escaped) = escaped(&runs, owner, &exit_at);
    input_filled(&runs, owner, run);
    runs.stop(owner, run).unwrap();
    threads_ended(&runs, Instant::now() + WAIT);
    assert_eq!(runs.read(owner, run, 0).unwrap_err(), RUN_UNKNOWN);
    let pid = escaped.0;
    drop(escaped);
    gone(pid);
}

/// A writer waiting on a full input that a grandchild in its own group holds ends once the
/// leader exits and the run ends.
#[cfg(unix)]
#[test]
fn a_writer_blocked_on_a_full_input_ends_when_the_run_exits() {
    let folder = tempfile::tempdir().unwrap();
    let exit_at = folder.path().join("exit");
    let runs = Runs::default();
    let owner = Owner(1);
    let (run, escaped) = escaped(&runs, owner, &exit_at);
    input_filled(&runs, owner, run);
    std::fs::write(&exit_at, b"").unwrap();
    let (_, last) = drained(&runs, owner, run);
    assert!(last.ended);
    threads_ended(&runs, Instant::now() + WAIT);
    let pid = escaped.0;
    drop(escaped);
    gone(pid);
}

/// A leader that exits leaves a grandchild that moved to a process group of its own: once
/// the run reads ended, the grandchild has ended too, with no kill from the row.
#[cfg(target_os = "macos")]
#[test]
fn an_escaped_descendant_ends_when_the_run_ends() {
    let folder = tempfile::tempdir().unwrap();
    let exit_at = folder.path().join("exit");
    std::fs::write(&exit_at, b"").unwrap();
    let runs = Runs::default();
    let owner = Owner(1);
    let (run, escaped) = escaped(&runs, owner, &exit_at);
    let (_, last) = drained(&runs, owner, run);
    assert!(last.ended);
    assert_eq!(last.exit_code, Some(0));
    gone(escaped.0);
}

/// Stopping a run while its leader still lives ends a grandchild that moved to a process
/// group of its own, with no kill from the row.
#[cfg(target_os = "macos")]
#[test]
fn stop_ends_an_escaped_descendant_while_the_leader_lives() {
    let folder = tempfile::tempdir().unwrap();
    let exit_at = folder.path().join("never");
    let runs = Runs::default();
    let owner = Owner(1);
    let (run, escaped) = escaped(&runs, owner, &exit_at);
    runs.stop(owner, run).unwrap();
    assert_eq!(runs.read(owner, run, 0).unwrap_err(), RUN_UNKNOWN);
    gone(escaped.0);
}

/// The child process of the exec rows: re-entered from this test binary with its mode in
/// `CHILD`, it writes the mark, then acts out the mode and exits before the harness writes
/// more. Modes: `say`, `both:N`, `flood:N`, `paced:N`, `echo`, `hold` or `hold:LOCK`, `group:LOCK`,
/// `leave:LOCK`, `marker:PATH`, `framed`, on Unix `escape:PATH` and, on Linux, `bound`.
#[test]
#[ignore = "run only by the exec rows as their child process"]
fn child_process() {
    let Ok(mode) = std::env::var(CHILD) else {
        return;
    };
    let (kind, arg) = mode.split_once(':').unwrap_or((mode.as_str(), ""));
    let mut out = std::io::stdout().lock();
    out.write_all(MARK).unwrap();
    out.flush().unwrap();
    match kind {
        "say" => {
            out.write_all(SAID).unwrap();
            out.flush().unwrap();
            std::process::exit(3);
        }
        "both" => {
            let flood: Vec<u8> = (0..arg.parse().unwrap()).map(flood_byte).collect();
            let mut err = std::io::stderr().lock();
            let first: &[u8] = if flood.is_empty() {
                b"warning: a\n"
            } else {
                &flood
            };
            for (line, warning) in [("one\n", first), ("two\n", b"warning: b\n")] {
                out.write_all(line.as_bytes()).unwrap();
                out.flush().unwrap();
                err.write_all(warning).unwrap();
            }
            out.write_all(b"three\n").unwrap();
            out.flush().unwrap();
            std::process::exit(3);
        }
        "flood" => {
            let bytes: usize = arg.parse().unwrap();
            let flood: Vec<u8> = (0..bytes).map(flood_byte).collect();
            out.write_all(&flood).unwrap();
            out.flush().unwrap();
            std::process::exit(0);
        }
        "paced" => {
            let flood: Vec<u8> = (0..arg.parse().unwrap()).map(flood_byte).collect();
            out.write_all(&flood).unwrap();
            out.flush().unwrap();
            for _ in std::io::stdin().lock().bytes() {
                out.write_all(&flood[..CHUNK_BYTES]).unwrap();
                out.flush().unwrap();
            }
            std::process::exit(0);
        }
        #[cfg(target_os = "linux")]
        "bound" => {
            let kill = Some(rustix::process::Signal::KILL);
            rustix::process::set_parent_process_death_signal(kill).unwrap();
            out.write_all(BOUND).unwrap();
            out.flush().unwrap();
            let mut input = Vec::new();
            std::io::stdin().lock().read_to_end(&mut input).unwrap();
            out.write_all(&input).unwrap();
            out.flush().unwrap();
            std::process::exit(0);
        }
        "echo" => {
            let mut input = Vec::new();
            std::io::stdin().lock().read_to_end(&mut input).unwrap();
            out.write_all(&input).unwrap();
            out.flush().unwrap();
            std::process::exit(0);
        }
        "hold" => {
            let _lock = (!arg.is_empty()).then(|| {
                let file = std::fs::File::create(arg).unwrap();
                file.lock().unwrap();
                file
            });
            out.write_all(b"held\n").unwrap();
            out.flush().unwrap();
            drop(out);
            loop {
                std::thread::park();
            }
        }
        "group" => {
            let mut grandchild =
                crate::spawn_gate::spawn(&mut child(&format!("hold:{arg}"))).unwrap();
            let line = format!("\npids {} {}\n", std::process::id(), grandchild.id());
            out.write_all(line.as_bytes()).unwrap();
            out.flush().unwrap();
            drop(out);
            let _ = grandchild.wait();
            loop {
                std::thread::park();
            }
        }
        "leave" => {
            let grandchild = crate::spawn_gate::spawn(&mut child(&format!("hold:{arg}"))).unwrap();
            let path = Path::new(arg);
            assert!(poll_until(Instant::now() + WAIT, || lock_held(path)));
            let line = format!("\npids {} {}\n", std::process::id(), grandchild.id());
            out.write_all(line.as_bytes()).unwrap();
            out.flush().unwrap();
            std::process::exit(0);
        }
        #[cfg(unix)]
        "escape" => {
            use std::os::unix::process::CommandExt;
            let mut hold = child("hold");
            hold.process_group(0);
            let mut grandchild = crate::spawn_gate::spawn(&mut hold).unwrap();
            let line = format!("\npids {} {}\n", std::process::id(), grandchild.id());
            out.write_all(line.as_bytes()).unwrap();
            out.flush().unwrap();
            drop(out);
            if poll_until(Instant::now() + WAIT, || Path::new(arg).exists()) {
                std::process::exit(0);
            }
            let _ = grandchild.wait();
            loop {
                std::thread::park();
            }
        }
        "framed" => framed::stand_in(out),
        "marker" => {
            std::fs::write(arg, b"ran").unwrap();
            std::process::exit(0);
        }
        other => panic!("unknown exec child mode {other}"),
    }
}

#[cfg(unix)]
#[test]
fn a_terminal_run_is_its_childs_controlling_terminal_and_takes_a_new_size() {
    use std::time::{Duration, Instant};

    let runs = Runs::default();
    let owner = Owner(1);
    let shell = std::path::Path::new("/bin/sh");
    let [perl, rest @ ..] = TERMINAL_SHIM;
    let launcher = std::path::Path::new(perl);
    let mut command = std::process::Command::new(perl);
    command.args(rest).arg(shell);
    command.env_clear().env("PATH", "/usr/bin:/bin").args([
        "-c",
        "trap 'echo resized' WINCH; test -t 0 && stty size </dev/tty; read -r line; stty size; echo got $line",
    ]);
    let size = Size { rows: 24, cols: 80 };
    let id = runs
        .start_terminal(owner, &mut command, launcher, true, size)
        .expect("started");
    let seen = |text: &str| {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let out = runs.read(owner, id, 0).expect("read");
            let all = String::from_utf8_lossy(&out.data).into_owned();
            if all.contains(text) {
                return all;
            }
            assert!(Instant::now() < deadline, "no {text:?} in {all:?}");
            std::thread::yield_now();
        }
    };
    seen("24 80");
    assert_eq!(runs.resize(owner, id, 0, 80), Err(SIZE_INVALID));
    assert_eq!(runs.resize(owner, id, 24, SIZE_MAX + 1), Err(SIZE_INVALID));
    assert_eq!(runs.resize(Owner(2), id, 30, 90), Err(RUN_UNKNOWN));
    runs.resize(owner, id, 30, 90).expect("resized");
    runs.write(owner, id, b"hello\r").expect("written");
    let all = seen("got hello");
    assert!(all.contains("resized"), "{all:?}");
    assert!(all.contains("30 90"), "{all:?}");
    runs.stop(owner, id).expect("stopped");
}

/// The program starts from a process that leads no group, and its shim reads its parent's group as
/// 0, as in a process namespace which that group's leader is outside of.
#[cfg(unix)]
#[test]
fn a_program_whose_parents_group_is_out_of_sight_gets_the_terminal() {
    let runs = Runs::default();
    let owner = Owner(1);
    let [perl, modules, rest @ ..] = TERMINAL_SHIM;
    let shell = Path::new("/bin/sh");
    let mut command = Command::new(shell);
    command.env_clear().env("PATH", "/usr/bin:/bin");
    command
        .args(["-c", "\"$@\"; exit $?", "sh", perl, modules, "-e"])
        .arg("BEGIN { *CORE::GLOBAL::getpgrp = sub { 0 } }")
        .args(rest)
        .args(["/bin/sh", "-c"])
        .arg(
            "trap 'echo interrupted; exit' INT; stty size </dev/tty; while :; do sleep 0.05; done",
        );
    let size = Size { rows: 24, cols: 80 };
    let id = runs
        .start_terminal(owner, &mut command, shell, true, size)
        .expect("started");
    waited_for(&runs, owner, id, b"24 80");
    runs.write(owner, id, b"\x03").expect("written");
    waited_for(&runs, owner, id, b"interrupted");
    runs.stop(owner, id).expect("stopped");
}

/// A containment that never confirms.
struct Unconfirming;

impl Containment for Unconfirming {
    fn end(self: Box<Self>) -> Result<(), &'static str> {
        Err("still_running")
    }
}

fn unconfirming(
    command: &mut Command,
) -> std::io::Result<(std::process::Child, Option<Box<dyn Containment>>)> {
    let child = crate::spawn_gate::spawn(command)?;
    Ok((child, Some(Box::new(Unconfirming))))
}

/// A containment that confirms at once.
struct Confirming;

impl Containment for Confirming {
    fn end(self: Box<Self>) -> Result<(), &'static str> {
        Ok(())
    }
}

fn confirming(
    command: &mut Command,
) -> std::io::Result<(std::process::Child, Option<Box<dyn Containment>>)> {
    let child = crate::spawn_gate::spawn(command)?;
    Ok((child, Some(Box::new(Confirming))))
}

/// A run whose job does not empty is asked about until it does, and no longer once its table ends it.
#[test]
fn a_job_is_looked_at_until_it_is_empty_or_the_run_is_stopped() {
    let runs = Runs::default();
    let owner = Owner(1);
    let id = started(&runs, owner, "echo");
    let run = runs.found(owner, id).expect("a run");
    let mut asked = 0;
    until_empty(&run, || {
        asked += 1;
        asked == 3
    });
    assert_eq!(asked, 3);
    let (began, begun) = std::sync::mpsc::channel();
    let waits = std::thread::spawn(move || {
        until_empty(&run, || {
            let _ = began.send(());
            false
        });
    });
    begun.recv().expect("it asks");
    runs.stop(owner, id).expect("stopped");
    waits.join().expect("the stop ends the wait");
}

#[test]
fn a_run_says_what_is_known_of_its_processes_however_it_ended() {
    let alone = if cfg!(unix) { End::Untold } else { End::Whole };
    for (runs, known) in [
        (Runs::contained(confirming), End::Whole),
        (Runs::contained(unconfirming), End::Unconfirmed),
        (Runs::default(), alone),
    ] {
        let owner = Owner(1);
        let killed = started(&runs, owner, "echo");
        assert_eq!(runs.end(owner, killed), Ok(End::Open));
        let end = runs.kill(owner, killed).expect("a run");
        assert_eq!(end, known);
        assert!(runs.read(owner, killed, 0).is_ok(), "it stays readable");
        assert_eq!(runs.end(owner, killed), Ok(end));
        assert_eq!(runs.kill(owner, killed), Ok(end));
        let ended = started(&runs, owner, "say");
        drained(&runs, owner, ended);
        let end = runs.end(owner, ended).expect("a run");
        assert_eq!(end, known);
        assert_eq!(runs.end(Owner(2), ended), Err(RUN_UNKNOWN));
        assert_eq!(runs.kill(Owner(2), ended), Err(RUN_UNKNOWN));
    }
}

#[test]
fn a_stop_of_a_run_not_confirmed_ended_is_refused() {
    let runs = Runs::contained(unconfirming);
    let owner = Owner(1);
    let running = started(&runs, owner, "say");
    assert_eq!(runs.stop(owner, running), Err(CLEANUP_UNCONFIRMED));
    let ended = started(&runs, owner, "say");
    drained(&runs, owner, ended);
    assert_eq!(runs.stop(owner, ended), Err(CLEANUP_UNCONFIRMED));
    assert_eq!(runs.stop(owner, ended), Err(RUN_UNKNOWN));
}

#[test]
fn a_run_not_confirmed_ended_keeps_what_it_is_given_until_it_is_gone() {
    let runs = Runs::contained(unconfirming);
    let owner = Owner(1);
    let kept = Arc::new(());
    let holders = || Arc::strong_count(&kept);
    let running = started(&runs, owner, "echo");
    let give = |run| runs.keep_while_running(owner, run, kept.clone());
    give(running).expect("a run");
    assert_eq!(runs.kill(owner, running), Ok(End::Unconfirmed));
    drained(&runs, owner, running);
    assert_eq!(holders(), 2, "kept past the leader's end");
    let ended = started(&runs, owner, "say");
    drained(&runs, owner, ended);
    give(ended).expect("a run");
    assert_eq!(holders(), 3, "kept by a run that ended unconfirmed");
    for run in [running, ended] {
        assert_eq!(runs.stop(owner, run), Err(CLEANUP_UNCONFIRMED));
    }
    assert!(poll_until(Instant::now() + WAIT, || holders() == 1));
}

/// How often the table asked a [`Telling`] what it had done.
#[cfg(target_os = "macos")]
static ASKED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// A containment that counts how often it is asked what it did.
#[cfg(target_os = "macos")]
struct Telling;

#[cfg(target_os = "macos")]
impl Containment for Telling {
    fn end(self: Box<Self>) -> Result<(), &'static str> {
        Ok(())
    }

    fn told(&mut self) -> String {
        ASKED.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        " told".to_owned()
    }
}

/// A run that a signal ended asks its containment what it had done, once, however early the
/// signal came; a run that exited by itself does not.
#[cfg(target_os = "macos")]
#[test]
fn a_run_a_signal_ended_asks_its_containment_what_it_did() {
    let runs = Runs::contained(|command| {
        let child = crate::spawn_gate::spawn(command)?;
        Ok((child, Some(Box::new(Telling))))
    });
    let owner = Owner(1);
    for (script, asked) in [
        ("exit 3", 0),
        ("/bin/sleep 0.3; kill -KILL $$", 1),
        ("kill -KILL $$", 2),
    ] {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", script]);
        let run = runs
            .start(owner, &mut command, Path::new("/bin/sh"), true)
            .expect("started");
        drained(&runs, owner, run);
        let seen = ASKED.load(std::sync::atomic::Ordering::SeqCst);
        assert_eq!(seen, asked, "{script}");
    }
}

/// A run whose table ended its containment while the leader still ran says so, so that signal
/// does not read as one from outside.
#[cfg(target_os = "macos")]
#[test]
fn a_run_its_table_ended_first_says_so() {
    let runs = Runs::contained(unconfirming);
    let owner = Owner(1);
    let mut command = Command::new("/bin/sleep");
    command.arg("60");
    let id = runs
        .start(owner, &mut command, Path::new("/bin/sleep"), true)
        .expect("started");
    let run = runs.found(owner, id).expect("the run");
    let mut life = locked(&run.life);
    noted(&mut life);
    assert_eq!(life.reason, "");
    end_group(&mut life);
    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    assert!(poll_until(until, || {
        noted(&mut life);
        !life.reason.is_empty()
    }));
    assert!(life.reason.starts_with(" sender="), "{}", life.reason);
    assert!(life.reason.ends_with(ENDED_FIRST), "{}", life.reason);
}

/// Runs a shell that says `done` after a moment and exits 3. Input: the table. Output: what
/// it printed and the last read.
#[cfg(unix)]
fn slow_run(runs: &Runs) -> (Vec<u8>, Output) {
    let mut command = Command::new("/bin/sh");
    command.args(["-c", "/bin/sleep 0.4; echo done; exit 3"]);
    let owner = Owner(1);
    let run = runs
        .start(owner, &mut command, Path::new("/bin/sh"), true)
        .expect("started");
    drained(runs, owner, run)
}

/// A run whose watch fails while its leader is alive is not ended: it prints what it has to
/// print and its exit code is read.
#[cfg(unix)]
#[test]
fn a_run_outlives_a_failed_watch() {
    use crate::exit_wait::{Heard, tests::hooks};
    use rustix::io::Errno;
    let runs = Runs::default();
    let watched = |case: &str| {
        let (all, last) = slow_run(&runs);
        assert_eq!(all, b"done\n", "{case}");
        assert_eq!(last.exit_code, Some(3), "{case}");
    };
    hooks::fail_poll(Some(Errno::INVAL));
    watched("poll");
    hooks::fail_poll(None);
    #[cfg(target_os = "linux")]
    hooks::refuse_pidfd(Some(Errno::PERM));
    hooks::answer(Some(Heard::Failed));
    watched("waiter");
    hooks::answer(None);
    #[cfg(target_os = "linux")]
    hooks::refuse_pidfd(None);
}

/// Lets the leader of a run that waits for a file exit, and takes its status before the run
/// can. Inputs: the table, the owner, the run and the file.
#[cfg(unix)]
fn status_taken(runs: &Runs, owner: Owner, run: RunId, release: &Path) {
    use rustix::process::{Pid, WaitId, WaitIdOptions, waitid};
    let run = runs.found(owner, run).expect("the run");
    let life = locked(&run.life);
    std::fs::write(release, b"").unwrap();
    let leader = Pid::from_raw(i32::try_from(life.group).unwrap()).unwrap();
    waitid(WaitId::Pid(leader), WaitIdOptions::EXITED).expect("its status is taken");
}

/// Each way a run can end reads as its own value: a code, a signal by its number, and a
/// leader whose status someone else took.
#[cfg(unix)]
#[test]
fn every_way_a_run_ends_has_its_own_value() {
    let folder = tempfile::tempdir().unwrap();
    let release = folder.path().join("release");
    let runs = Runs::default();
    let owner = Owner(1);
    let shell = |script: &str| {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", script, "sh"]).arg(&release);
        runs.start(owner, &mut command, Path::new("/bin/sh"), true)
            .expect("started")
    };
    for (script, ending) in [
        ("exit 3", Ending::Code(3)),
        ("kill -TERM $$", Ending::Signal(15)),
        ("kill -KILL $$", Ending::Signal(9)),
    ] {
        let (_, last) = drained(&runs, owner, shell(script));
        assert_eq!(last.ending, Some(ending), "{script}");
        assert_eq!(last.exit_code, ending.code(), "{script}");
    }
    let taken = shell("while [ ! -e \"$1\" ]; do :; done");
    status_taken(&runs, owner, taken, &release);
    let (_, last) = drained(&runs, owner, taken);
    let gone = rustix::io::Errno::CHILD.raw_os_error();
    assert_eq!(last.ending, Some(Ending::ReapFailed(gone)));
    assert_eq!(last.exit_code, None);
}

/// The words a log line uses for each ending.
#[test]
fn an_ending_is_named_in_plain_words() {
    for (ending, words) in [
        (Ending::Code(128), "code=128"),
        (Ending::Signal(9), "signal=9"),
        (Ending::ReapFailed(10), "reap_failed errno=10"),
        (Ending::WatchFailed(22), "watch_failed errno=22"),
        (Ending::Helper(125), "helper code=125"),
    ] {
        assert_eq!(ending.to_string(), words);
    }
}

/// A run nothing can wait for is ended, and says that its watch failed.
#[cfg(unix)]
#[test]
fn a_run_that_cannot_be_watched_says_so() {
    use crate::exit_wait::tests::hooks;
    use rustix::io::Errno;
    hooks::fail_poll(Some(Errno::INVAL));
    hooks::fail_look(Some(Errno::PERM));
    let runs = Runs::default();
    let (all, last) = slow_run(&runs);
    hooks::fail_poll(None);
    hooks::fail_look(None);
    assert_eq!(all, b"");
    let failed = Ending::WatchFailed(Errno::PERM.raw_os_error());
    assert_eq!(last.ending, Some(failed));
    assert_eq!(last.exit_code, None);
}

/// A run whose leader was not seen to end is never known to have ended whole, whatever its
/// containment confirmed, and a stop of it is not refused for that.
#[cfg(unix)]
#[test]
fn a_run_not_seen_to_end_is_not_confirmed_ended() {
    use crate::exit_wait::tests::hooks;
    use rustix::io::Errno;
    let runs = Runs::contained(confirming);
    let owner = Owner(1);
    let shell = |script: &str, file: &Path| {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", script, "sh"]).arg(file);
        runs.start(owner, &mut command, Path::new("/bin/sh"), true)
            .expect("started")
    };
    let told = |run: RunId, ending: Ending| {
        assert_eq!(drained(&runs, owner, run).1.ending, Some(ending));
        assert_eq!(runs.end(owner, run), Ok(End::Untold), "{ending}");
        assert_eq!(runs.kill(owner, run), Ok(End::Untold), "{ending}");
        assert_eq!(runs.stop(owner, run), Ok(()), "{ending}");
    };
    let folder = tempfile::tempdir().unwrap();
    let release = folder.path().join("release");
    let taken = shell("while [ ! -e \"$1\" ]; do :; done", &release);
    status_taken(&runs, owner, taken, &release);
    told(taken, Ending::ReapFailed(Errno::CHILD.raw_os_error()));
    hooks::fail_poll(Some(Errno::INVAL));
    hooks::fail_look(Some(Errno::PERM));
    let unwatched = shell("/bin/sleep 5", &release);
    hooks::fail_poll(None);
    hooks::fail_look(None);
    told(unwatched, Ending::WatchFailed(Errno::PERM.raw_os_error()));
}

/// Starts a shell script as a run that is not confined. Inputs: the table, the owner and the
/// script. Output: the run.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn scripted(runs: &Runs, owner: Owner, script: &str) -> RunId {
    let shell = Path::new("/bin/sh");
    let mut command = Command::new(shell);
    command.args(["-c", script]);
    runs.start(owner, &mut command, shell, false)
        .expect("started")
}

#[cfg(unix)]
#[test]
fn only_a_limit_on_a_process_that_ended_may_be_left_unset() {
    use rustix::io::Errno;
    assert_eq!(memory::limited(Ok(())), Ok(()));
    assert_eq!(memory::limited(Err(Errno::SRCH)), Ok(()));
    for refused in [Errno::PERM, Errno::INVAL, Errno::NOSYS] {
        assert_eq!(memory::limited(Err(refused)), Err(memory::MEMORY_UNLIMITED));
    }
}

#[cfg(target_os = "macos")]
#[test]
fn a_run_with_a_process_whose_memory_cannot_be_read_holds_too_much() {
    let runs = Runs::default();
    let owner = Owner(7);
    let id = scripted(&runs, owner, "/usr/bin/top -l 0 -s 1 >/dev/null & wait");
    let over = poll_until(Instant::now() + WAIT, || {
        runs.holds_over(owner, id, u64::MAX) == Ok(true)
    });
    assert_eq!(runs.stop(owner, id), Ok(()));
    assert!(over, "a run that cannot be measured went on");
}

#[cfg(target_os = "macos")]
#[test]
fn only_a_process_that_is_not_there_holds_nothing_and_not_for_long() {
    use rustix::io::Errno;
    let now = Instant::now();
    let mut unfound = None;
    assert!(!memory::over(Ok(Some(7)), 7, &mut unfound, now));
    assert!(memory::over(Ok(Some(8)), 7, &mut unfound, now));
    for error in [Errno::PERM, Errno::INVAL, Errno::NOMEM] {
        assert!(
            memory::over(Err(error.into()), 7, &mut unfound, now),
            "{error}"
        );
    }
    let before = memory::UNFOUND_MAX - Duration::from_millis(1);
    assert!(!memory::over(Ok(None), 7, &mut unfound, now));
    assert!(!memory::over(Ok(None), 7, &mut unfound, now + before));
    assert!(memory::over(
        Ok(None),
        7,
        &mut unfound,
        now + memory::UNFOUND_MAX
    ));
    assert!(!memory::over(
        Ok(Some(1)),
        7,
        &mut unfound,
        now + memory::UNFOUND_MAX
    ));
    assert_eq!(unfound, None);
}

/// A run whose leader exits before the wait for its exit begins is no run that holds too much.
#[cfg(target_os = "macos")]
#[test]
fn a_run_that_ends_as_it_starts_does_not_hold_too_much() {
    use crate::exit_wait::tests::hooks;
    let runs = Runs::default();
    let owner = Owner(9);
    hooks::exits_first(true);
    for _ in 0..200 {
        let id = scripted(&runs, owner, "exit 0");
        for _ in 0..20 {
            assert_eq!(runs.holds_over(owner, id, 1 << 30), Ok(false));
        }
        let (_, last) = drained(&runs, owner, id);
        assert_eq!(last.ending, Some(Ending::Code(0)));
    }
    hooks::exits_first(false);
}

#[cfg(target_os = "linux")]
#[test]
fn a_run_whose_memory_limit_is_refused_says_so() {
    let runs = Runs::default();
    let owner = Owner(8);
    let script = "ulimit -d 1048576 && echo lowered-$(ulimit -S -d)-$(ulimit -H -d); sleep 60";
    let id = scripted(&runs, owner, script);
    let told =
        || String::from_utf8_lossy(&runs.read(owner, id, 0).expect("read").data).into_owned();
    let lowered = poll_until(Instant::now() + WAIT, || {
        told().contains("lowered-1048576-1048576")
    });
    assert!(lowered, "the limit was not lowered: {:?}", told());
    let set = runs.limit_memory(owner, id, 2 << 30);
    assert_eq!(runs.stop(owner, id), Ok(()));
    assert_eq!(
        set,
        Err(memory::MEMORY_UNLIMITED),
        "raising a hard limit needs rights over it: {:?}",
        rustix::process::geteuid()
    );
}
