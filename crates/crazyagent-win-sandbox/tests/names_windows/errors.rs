use super::agent_windows::{Agent, user_folder};
use super::{FAILING, FIRST, PATIENCE, ROLE, created, exit_within, own, printed, show};
use crazyagent_win_sandbox::request::{BROKEN_EXIT, PIPES_FLAG};
use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// The longest a program that is to be ended is waited for, in milliseconds.
const ENDING: u32 = 20_000;
/// The longest the helper may take in all, in milliseconds.
const LONGEST: u32 = 60_000;

/// Starts the program whose first act is a pipe. Output: what became of it.
fn started() -> String {
    match created(&std::env::var(FIRST).unwrap(), 0, None) {
        Ok((process, ..)) => format!("{:?}", exit_within(&process, ENDING)),
        Err(code) => format!("not made, error {code}"),
    }
}

/// In the box: fills the error output it shares with the helper until nobody takes more, starts a
/// program the helper ends and names there, and ends itself.
pub fn flood() {
    let (wrote, written) = mpsc::channel();
    std::thread::spawn(move || {
        while std::io::stderr().write_all(&[b'.'; 512]).is_ok() {
            wrote.send(()).unwrap();
        }
    });
    while written.recv_timeout(Duration::from_secs(1)).is_ok() {}
    println!("STARTED {}", started());
    std::process::exit(0);
}

/// In the box: starts two programs, one after the other.
pub fn start_two() {
    for _ in 0..2 {
        println!("STARTED {}", started());
    }
}

/// An agent in one role whose helper fails for the first-pipe program in one way and has an error
/// output of its own.
fn refusing(agent: &Agent, role: &str, failing: &str) -> Command {
    let args = ["plays_a_role", "--exact", "--nocapture"];
    let program = own(agent);
    let mut command = agent.command_with(&[PIPES_FLAG], program.to_str().unwrap(), &args);
    command
        .env(ROLE, role)
        .env(FIRST, super::first(agent))
        .env(FAILING, failing)
        .env(PATIENCE, "300")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command
}

fn ended(said: &str) -> usize {
    let started = said
        .lines()
        .filter_map(|line| line.strip_prefix("STARTED "));
    started
        .filter(|end| end.starts_with("Some(1)") || end.starts_with("not made"))
        .count()
}

/// The helper ends soon after its agent, with the right code, although its error output is full,
/// nobody reads it and it was about to name a program there or to say why it ended the box.
#[test]
fn a_full_error_output_does_not_keep_the_helper() {
    let top = user_folder();
    let agent = super::agent("floods", top.path());
    for (failing, right, count) in [("refused", 0, 1), ("lost", i32::from(BROKEN_EXIT), 0)] {
        let began = Instant::now();
        let mut helper = refusing(&agent, "floods", failing).spawn().unwrap();
        let code = exit_within(&helper, LONGEST).map(u32::cast_signed);
        let took = began.elapsed().as_millis();
        if code.is_none() {
            helper.kill().unwrap();
        }
        let done = helper.wait_with_output().unwrap();
        let [said, errors] =
            [&done.stdout, &done.stderr].map(|bytes| String::from_utf8_lossy(bytes).into_owned());
        let dots = errors.matches('.').count();
        let words = errors.replace('.', "");
        show(&format!(
            "ERRORS full, {failing}: the helper ended with {code:?} in {took} ms, {dots} bytes unread \
             and {words:?}; {said}"
        ));
        assert_eq!(code, Some(right));
        assert!(dots >= 4096, "the error output was not full");
        assert_eq!(ended(&said), count);
    }
}

/// When nobody can read the helper's error output any more, it still ends every program that has no
/// pipe names, and its exit code is right.
#[test]
fn a_closed_error_output_does_not_stop_the_watch() {
    let top = user_folder();
    let agent = super::agent("unread", top.path());
    for (failing, right, count) in [("refused", 0, 2), ("lost", i32::from(BROKEN_EXIT), 0)] {
        let mut helper = refusing(&agent, "starts-two", failing).spawn().unwrap();
        drop(helper.stderr.take());
        let code = exit_within(&helper, LONGEST).map(u32::cast_signed);
        if code.is_none() {
            helper.kill().unwrap();
        }
        let said = printed(&helper.wait_with_output().unwrap());
        show(&format!("ERRORS closed, {failing}: {code:?} {said}"));
        assert_eq!((code, ended(&said)), (Some(right), count));
    }
}

/// An error output somebody reads gets every line whole: one for each program that was ended.
#[test]
fn an_error_output_somebody_reads_gets_every_line() {
    let top = user_folder();
    let agent = super::agent("read", top.path());
    let done = refusing(&agent, "starts-two", "refused").output().unwrap();
    let said = printed(&done);
    let errors = String::from_utf8_lossy(&done.stderr).into_owned();
    show(&format!("ERRORS read: {:?} {said} {errors}", done.status));
    assert!(done.status.success());
    assert_eq!(ended(&said), 2);
    let whole = |line: &&str| {
        line.starts_with("crazyagent-win-boundary: ended ")
            && line.contains("first-pipe.exe (process ")
            && line.ends_with("without them it would fail or hang")
    };
    assert_eq!(errors.lines().filter(whole).count(), 2);
    assert!(errors.ends_with('\n'));
}
