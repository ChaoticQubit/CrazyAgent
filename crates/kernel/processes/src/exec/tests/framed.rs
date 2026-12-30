use super::*;
use crate::exec::framed::{EMPTY_WITHIN, emptied, judged, on_terminal, reason};
use crazyagent_win_sandbox::frames::{self, CELLS_MAX, Frame, INPUT_BYTES_MAX};
use crazyagent_win_sandbox::profile::BoundaryProfile;
use crazyagent_win_sandbox::request::{BROKEN_EXIT, REFUSED_EXIT, parse};
use std::ffi::OsString;

const PROFILE: &str = r"C:\p\a.profile";
const PROGRAM: &str = r"C:\bin\tool.exe";
const SIZE: Size = Size { rows: 25, cols: 80 };
const BROKEN: &str = "crazyagent-win-boundary: agent ended: its input broke";
const CHANGED: &str =
    "crazyagent-win-boundary: the access list of C:\\p changed while it was guarded";

/// Plays the start helper and its program: says each frame it is sent, and does what is typed.
/// Typed words: `both` writes to its stderr, `code:N` ends with that code, `broken` ends as the
/// helper does for a broken frame, `lock:PATH` starts a child that holds a lock.
pub(super) fn stand_in(mut out: impl Write) -> ! {
    let mut input = std::io::stdin().lock();
    let mut below = Vec::new();
    loop {
        let said = match frames::next(&mut input) {
            Ok(Some(Frame::Input(typed))) => {
                let word = String::from_utf8_lossy(&typed).into_owned();
                match word.split_once(':').unwrap_or((&word, "")) {
                    ("broken", _) => {
                        eprintln!("{BROKEN}");
                        std::process::exit(i32::from(BROKEN_EXIT));
                    }
                    ("code", code) => {
                        eprintln!("{CHANGED}");
                        std::process::exit(code.parse().unwrap());
                    }
                    ("lock", path) => {
                        let hold = &mut child(&format!("hold:{path}"));
                        below.push(crate::spawn_gate::spawn(hold.stdin(Stdio::null())).unwrap());
                        continue;
                    }
                    ("both", _) => {
                        eprintln!("{CHANGED}");
                        "both".to_owned()
                    }
                    _ if typed.len() > 64 => format!("{} bytes", typed.len()),
                    _ => word,
                }
            }
            Ok(Some(Frame::Resize(size))) => format!("size {size}"),
            Ok(None) => "input over".to_owned(),
            Err(reason) => format!("broken frame: {reason}"),
        };
        let over = said == "input over";
        writeln!(out, "[{said}]").unwrap();
        out.flush().unwrap();
        if over {
            std::process::exit(0);
        }
    }
}

/// Starts the stand-in as a terminal run on Windows starts the start helper.
fn framed(runs: &Runs, owner: Owner) -> RunId {
    let started = runs.started(owner, |threads| {
        launch(
            &mut child("framed"),
            &Streams::Framed,
            runs.contain,
            threads,
        )
    });
    let run = started.expect("the stand-in starts");
    waited_for(runs, owner, run, MARK);
    run
}

#[test]
fn a_terminal_runs_keys_and_sizes_reach_the_helper_as_frames_in_order() {
    let runs = Runs::default();
    let owner = Owner(1);
    let run = framed(&runs, owner);
    runs.write(owner, run, b"ls\r").unwrap();
    waited_for(&runs, owner, run, b"[ls\r]");
    assert_eq!(runs.resize(owner, run, 40, 100), Ok(()));
    waited_for(&runs, owner, run, b"[size 100x40]");
    for (rows, cols) in [(0, 80), (24, 0), (SIZE_MAX + 1, 80), (24, SIZE_MAX + 1)] {
        assert_eq!(runs.resize(owner, run, rows, cols), Err(SIZE_INVALID));
    }
    assert_eq!(runs.resize(Owner(2), run, 40, 100), Err(RUN_UNKNOWN));
    runs.write(owner, run, b"more").unwrap();
    let all = waited_for(&runs, owner, run, b"[more]");
    assert_eq!(&all[after_mark(&all)..], b"[ls\r]\n[size 100x40]\n[more]\n");
    runs.stop(owner, run).unwrap();
}

#[test]
fn an_empty_write_ends_the_typing_and_not_the_size_changes() {
    let runs = Runs::default();
    let owner = Owner(1);
    let run = framed(&runs, owner);
    runs.write(owner, run, b"last").unwrap();
    runs.write(owner, run, b"").unwrap();
    waited_for(&runs, owner, run, b"[last]");
    assert_eq!(runs.write(owner, run, b"x"), Err(INPUT_CLOSED));
    runs.resize(owner, run, 9, 40).unwrap();
    let all = waited_for(&runs, owner, run, b"[size 40x9]");
    assert!(!String::from_utf8_lossy(&all).contains("input over"));
    runs.stop(owner, run).unwrap();
}

#[test]
fn a_full_write_goes_out_in_frames_the_helper_takes_and_no_call_waits_for_it() {
    let runs = Runs::default();
    let owner = Owner(1);
    let run = framed(&runs, owner);
    runs.write(owner, run, &[b'x'; WRITE_BYTES_MAX]).unwrap();
    let part = format!("[{INPUT_BYTES_MAX} bytes]\n");
    let whole = part.repeat(WRITE_BYTES_MAX / INPUT_BYTES_MAX);
    waited_for(&runs, owner, run, whole.as_bytes());
    runs.stop(owner, run).unwrap();
    let mut queue = Queue::default();
    queue.bytes.extend([b'y'; INPUT_BYTES_MAX + 1]);
    queue.size = Some(SIZE);
    assert_eq!(
        queue.taken(true),
        Some(b"s\x04\x00\x50\x00\x19\x00".to_vec())
    );
    let first = queue.taken(true).expect("the first part");
    assert_eq!(first.len(), frames::HEAD_BYTES + INPUT_BYTES_MAX);
    assert_eq!(queue.taken(true), Some(b"i\x01\x00y".to_vec()));
    assert_eq!(queue.taken(true), None);
}

/// A run whose helper reads nothing still answers every call at once.
#[test]
fn a_helper_that_reads_nothing_holds_no_call_up() {
    let runs = Runs::default();
    let owner = Owner(1);
    let run = runs
        .started(owner, |threads| {
            launch(&mut child("hold"), &Streams::Framed, None, threads)
        })
        .unwrap();
    waited_for(&runs, owner, run, b"held\n");
    let at = Instant::now();
    let filled = (0..64).any(|_| {
        runs.write(owner, run, &[b'x'; WRITE_BYTES_MAX]) == Err(INPUT_FULL)
            && runs.resize(owner, run, 30, 90) == Ok(())
    });
    assert!(filled, "the queue never filled");
    assert!(runs.read(owner, run, 0).is_ok());
    runs.stop(owner, run).unwrap();
    assert!(at.elapsed() < Duration::from_secs(5));
}

#[test]
fn what_the_helper_says_is_no_part_of_the_screen_and_its_codes_are_not_taken_on_trust() {
    let runs = Runs::default();
    let owner = Owner(1);
    let ended = |word: &str| {
        let run = framed(&runs, owner);
        runs.write(owner, run, b"both").unwrap();
        waited_for(&runs, owner, run, b"[both]");
        assert_eq!(runs.helper_reason(owner, run), Ok(None), "it still runs");
        runs.write(owner, run, word.as_bytes()).unwrap();
        let (all, last) = drained(&runs, owner, run);
        let shown = String::from_utf8_lossy(&all[after_mark(&all)..]).into_owned();
        assert_eq!(shown, "[both]\n", "{word}");
        assert_eq!(runs.helper_reason(Owner(2), run), Err(RUN_UNKNOWN));
        (last.ending, last.exit_code, runs.helper_reason(owner, run))
    };
    for code in [i32::from(BROKEN_EXIT), i32::from(REFUSED_EXIT), 0] {
        let by_the_program = (Some(Ending::Code(code)), Some(code), Ok(None));
        assert_eq!(ended(&format!("code:{code}")), by_the_program);
    }
    let said = Ok(Some("agent ended: its input broke".to_owned()));
    let by_the_helper = Some(Ending::Helper(i32::from(BROKEN_EXIT)));
    assert_eq!(ended("broken"), (by_the_helper, None, said));
    let pipe = started(&runs, owner, "say");
    assert_eq!(runs.helper_reason(owner, pipe), Err(NOT_TERMINAL));
}

#[test]
fn a_stop_of_a_terminal_run_ends_what_its_program_started() {
    let folder = tempfile::tempdir().unwrap();
    let held = folder.path().join("held");
    let runs = Runs::default();
    let owner = Owner(1);
    let run = framed(&runs, owner);
    let word = format!("lock:{}", held.display());
    runs.write(owner, run, word.as_bytes()).unwrap();
    assert!(poll_until(Instant::now() + WAIT, || lock_held(&held)));
    runs.stop(owner, run).unwrap();
    assert!(poll_until(Instant::now() + WAIT, || lock_free(&held)));
    assert!(poll_until(Instant::now() + WAIT, || runs.live_threads() == 0));
}

/// The command a confined launch on Windows is: the start helper, its profile and the program.
fn launched(words: &[&str]) -> Command {
    let mut command = Command::new(r"C:\app\crazyagent-win-boundary.exe");
    command.args(words).env("TERM", "xterm-256color");
    command.env_remove("SECRET").current_dir("folder");
    command
}

#[test]
fn a_terminal_launch_asks_the_helper_for_its_size_and_hands_on_only_what_was_set() {
    let plain = launched(&["--profile", PROFILE, "--", PROGRAM, "--terminal", "a b", ""]);
    let asked = on_terminal(&plain, SIZE).unwrap();
    assert_eq!(asked.get_program(), plain.get_program());
    assert_eq!(asked.get_current_dir(), plain.get_current_dir());
    let set: Vec<_> = asked
        .get_envs()
        .filter(|(_, value)| value.is_some())
        .collect();
    assert_eq!(set.len(), 1);
    assert_eq!(set[0].0, "TERM");
    #[cfg(unix)]
    assert!(format!("{asked:?}").contains("env -i"), "{asked:?}");
    let words: Vec<OsString> = asked.get_args().map(OsString::from).collect();
    let request = parse(words).unwrap();
    let size = request.terminal.expect("a terminal");
    assert_eq!((size.cols(), size.rows()), (SIZE.cols, SIZE.rows));
    assert_eq!(request.program, PROGRAM);
    assert_eq!(request.args, ["--terminal", "a b", ""].map(OsString::from));
    assert_eq!(CELLS_MAX, SIZE_MAX);
}

#[test]
fn a_command_that_is_no_start_through_the_helper_gets_no_terminal() {
    for words in [
        &[][..],
        &["--profile", PROFILE],
        &["--profile", PROFILE, "--"],
        &["--profile", PROFILE, PROGRAM, "--"],
        &["--policy", PROFILE, "--", PROGRAM],
        &["/C", "echo", "--", "hi"],
        &["--profile", PROFILE, "--terminal", "9x9", "--", PROGRAM],
    ] {
        let refused = on_terminal(&launched(words), SIZE).err();
        assert_eq!(refused, Some(NOT_CONFINED), "{words:?}");
    }
}

#[test]
fn a_helpers_code_counts_only_with_its_own_last_words() {
    let (broken, refused) = (i32::from(BROKEN_EXIT), i32::from(REFUSED_EXIT));
    let start = "crazyagent-win-boundary: agent not started: could not start the agent";
    let both = format!("{CHANGED}\r\n{start}\r\n");
    let odd = format!("{start}\u{1b}]52;c;eA==\u{7}\u{202e}");
    let long = format!("{start}{}", "\u{e9}".repeat(2000));
    for (code, said, reads) in [
        (broken, BROKEN, true),
        (refused, start, true),
        (refused, both.as_str(), true),
        (
            refused,
            "crazyagent-win-boundary: something new to warn of\n",
            false,
        ),
        (refused, CHANGED, false),
        (refused, "", false),
        (refused, "agent not started: it lies\n", false),
        (broken, start, false),
        (0, BROKEN, false),
        (1, start, false),
    ] {
        let ending = if reads {
            Ending::Helper(code)
        } else {
            Ending::Code(code)
        };
        assert_eq!(
            judged(Ending::Code(code), said.as_bytes()),
            ending,
            "{code} {said}"
        );
        assert_eq!(
            reason(code, said.as_bytes()).is_some(),
            reads,
            "{code} {said}"
        );
    }
    let shown = reason(refused, odd.as_bytes()).unwrap();
    assert_eq!(
        shown,
        "agent not started: could not start the agent]52;c;eA=="
    );
    assert!(reason(refused, long.as_bytes()).unwrap().len() <= 1024);
    let unseen = Ending::WatchFailed(5);
    assert_eq!(judged(unseen, BROKEN.as_bytes()), unseen);
}

/// Every way the helper refuses a request or a profile before it starts anything is read as its
/// own refusal.
#[test]
fn the_helpers_own_refusals_are_known() {
    let words = |words: &[&str]| words.iter().map(OsString::from).collect::<Vec<_>>();
    let start = ["--profile", PROFILE, "--"];
    let many: Vec<&str> = [&start[..], &[PROGRAM], &["x"; 1100]].concat();
    let batch = [&start[..], &[r"C:\bin\tool.cmd"]].concat();
    let missing = std::env::temp_dir()
        .join("no-such-folder")
        .join("a.profile");
    let said = [
        parse(words(&["--profile"])).unwrap_err().to_owned(),
        parse(words(&many)).unwrap_err().to_owned(),
        parse(words(&batch)).unwrap_err().to_owned(),
        BoundaryProfile::load(&missing).unwrap_err().to_string(),
    ];
    for refusal in said {
        let line = format!("crazyagent-win-boundary: {refusal}\n");
        let read = reason(i32::from(REFUSED_EXIT), line.as_bytes());
        assert_eq!(read, Some(refusal));
    }
}

/// What a run is given to keep goes when the run's processes ended, not when its start returned.
#[test]
fn a_run_keeps_what_it_is_given_until_it_ended() {
    let runs = Runs::default();
    let owner = Owner(1);
    let run = framed(&runs, owner);
    let kept = std::sync::Arc::new(());
    let held = || std::sync::Arc::strong_count(&kept) > 1;
    let give = |owner, run| runs.keep_while_running(owner, run, kept.clone());
    assert_eq!(give(Owner(2), run), Err(RUN_UNKNOWN));
    assert!(!held());
    give(owner, run).unwrap();
    assert!(held());
    runs.write(owner, run, b"code:0").unwrap();
    drained(&runs, owner, run);
    assert!(!held(), "it ended");
    give(owner, run).unwrap();
    assert!(!held(), "a run that ended keeps nothing");
}

#[test]
fn a_run_is_let_go_only_once_nothing_of_it_runs_or_its_time_is_up() {
    let mut asked = 0;
    let third = || {
        asked += 1;
        Ok::<_, ()>(asked == 3)
    };
    assert!(emptied(third, EMPTY_WITHIN));
    assert_eq!(asked, 3);
    let mut once = 0;
    let never = || {
        once += 1;
        Ok::<_, ()>(false)
    };
    assert!(!emptied(never, Duration::ZERO));
    assert_eq!(once, 1);
    let at = Instant::now();
    assert!(!emptied(|| Ok::<_, ()>(false), Duration::from_millis(30)));
    assert!(at.elapsed() >= Duration::from_millis(30));
    assert!(
        !emptied(|| Err(()), EMPTY_WITHIN),
        "an unread job is not empty"
    );
}
