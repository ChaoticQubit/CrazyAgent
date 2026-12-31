use super::agent_windows::{Agent, user_folder};
use super::{FAILING, FIRST, PATIENCE, ROLE, created, exit_within, own, printed, show};
use crazyagent_win_sandbox::request::PIPES_FLAG;
use std::io::{Read, Write};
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

/// An agent in one role whose helper gives pipe names to it alone, with an error output of its own.
fn refusing(agent: &Agent, role: &str) -> Command {
    let args = ["plays_a_role", "--exact", "--nocapture"];
    let program = own(agent);
    let mut command = agent.command_with(&[PIPES_FLAG], program.to_str().unwrap(), &args);
    command
        .env(ROLE, role)
        .env(FIRST, super::first(agent))
        .env(FAILING, "refused")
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

/// The helper ends soon after its agent although its error output is full, nobody reads it and it
/// was about to name a program there.
#[test]
fn a_full_error_output_does_not_keep_the_helper() {
    let top = user_folder();
    let agent = super::agent("floods", top.path());
    let began = Instant::now();
    let mut helper = refusing(&agent, "floods").spawn().unwrap();
    let code = exit_within(&helper, LONGEST);
    let took = began.elapsed().as_millis();
    let mut errors = String::new();
    let (mut output, mut said) = (helper.stdout.take().unwrap(), String::new());
    let mut unread = helper.stderr.take().unwrap();
    unread.read_to_string(&mut errors).unwrap();
    output.read_to_string(&mut said).unwrap();
    helper.wait().unwrap();
    let dots = errors.matches('.').count();
    show(&format!(
        "ERRORS full: the helper ended with {code:?} in {took} ms, {dots} bytes unread; {said}"
    ));
    assert!(dots >= 4096, "the error output was not full");
    assert_eq!((ended(&said), code), (1, Some(0)));
}

/// When nobody can read the helper's error output any more, it still ends every program that has no
/// pipe names.
#[test]
fn a_closed_error_output_does_not_stop_the_watch() {
    let top = user_folder();
    let agent = super::agent("unread", top.path());
    let mut helper = refusing(&agent, "starts-two").spawn().unwrap();
    drop(helper.stderr.take());
    let done = helper.wait_with_output().unwrap();
    let said = printed(&done);
    show(&format!("ERRORS closed: {:?} {said}", done.status));
    assert!(done.status.success());
    assert_eq!(ended(&said), 2);
}
