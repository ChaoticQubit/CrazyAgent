use crazyagent_win_sandbox::request::REFUSED_EXIT;
use std::io::{PipeReader, PipeWriter, Write, pipe};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

const REFUSED: Option<i32> = Some(REFUSED_EXIT as i32);
/// The longest the helper may take to end when nobody takes its last line.
const LONGEST: Duration = Duration::from_secs(20);
const TIMES: usize = 50;

/// The helper with nothing it could start, which it says on its error output before it ends.
fn helper() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_crazyagent-win-boundary"));
    command.stdin(Stdio::null()).stdout(Stdio::null());
    command
}

/// A pipe that takes nothing more, with a write that waits for room. Output: both ends.
fn full() -> (PipeReader, PipeWriter) {
    let (unread, output) = pipe().unwrap();
    let mut filler = output.try_clone().unwrap();
    let (wrote, written) = mpsc::channel();
    std::thread::spawn(move || {
        while filler.write_all(&[b'.'; 512]).is_ok() {
            if wrote.send(()).is_err() {
                return;
            }
        }
    });
    while written.recv_timeout(Duration::from_secs(1)).is_ok() {}
    (unread, output)
}

#[test]
fn the_last_line_is_whole_when_somebody_reads_it() {
    for _ in 0..TIMES {
        let done = helper().output().unwrap();
        let errors = String::from_utf8(done.stderr).unwrap();
        assert_eq!(done.status.code(), REFUSED);
        assert!(errors.starts_with("crazyagent-win-boundary: "), "{errors}");
        assert!(errors.ends_with('\n'), "{errors}");
        assert_eq!(errors.lines().count(), 1, "{errors}");
    }
}

#[test]
fn the_exit_code_is_right_when_nobody_can_read_the_last_line() {
    let (reader, output) = pipe().unwrap();
    drop(reader);
    let status = helper().stderr(output).status().unwrap();
    assert_eq!(status.code(), REFUSED);
}

#[test]
fn the_helper_ends_when_its_error_output_takes_nothing_more() {
    let (unread, output) = full();
    let mut running = helper().stderr(output).spawn().unwrap();
    let (tells, told) = mpsc::channel();
    let waits = std::thread::spawn(move || tells.send(running.wait().unwrap().code()));
    let code = told.recv_timeout(LONGEST);
    drop(unread);
    waits.join().unwrap().unwrap();
    assert_eq!(code, Ok(REFUSED));
}
