//! A terminal run on Windows. A start helper makes the terminal beside its container and draws it
//! on its output; what is typed and each new size go to its input as frames. The helper's own
//! words come on its stderr, which its program never holds.

use std::process::Command;
use std::time::{Duration, Instant};

use crazyagent_win_sandbox::frames::{self, CELLS_MAX, INPUT_BYTES_MAX};
use crazyagent_win_sandbox::request::{
    BROKEN_EXIT, PROFILE_FLAG, REFUSED_EXIT, SEPARATOR, TERMINAL_FLAG,
};

use super::{CHUNK_BYTES, Ending, NOT_CONFINED, SIZE_MAX, Size};

/// How long the processes of a run's job may take to end once the job was ended.
pub(super) const EMPTY_WITHIN: Duration = Duration::from_secs(5);
const LOOK: Duration = Duration::from_millis(5);

/// How each line of the helper starts, how its reason for ending a started program does, and how
/// its reasons for refusing a start do. Its warnings start in none of these ways.
const HELPER_SAYS: &str = "crazyagent-win-boundary: ";
const ENDED: &str = "agent ended: ";
const REFUSED: [&str; 6] = [
    "agent not started: ",
    "boundary profile refused",
    "usage: ",
    "the agent has more than ",
    "the program path is not ",
    "batch files are refused",
];
const REASON_BYTES_MAX: usize = 1024;

const _: () = assert!(CHUNK_BYTES <= INPUT_BYTES_MAX);
const _: () = assert!(SIZE_MAX == CELLS_MAX);

fn cells(size: Size) -> frames::Size {
    frames::Size::new(size.cols, size.rows).expect("a checked size fits a frame")
}

/// The frame of a new size. Input: a checked size.
pub(super) fn sized(size: Size) -> Vec<u8> {
    frames::resize(cells(size))
}

/// The frame of typed bytes. Input: 1 to [`CHUNK_BYTES`] of them.
pub(super) fn typed(bytes: &[u8]) -> Vec<u8> {
    frames::input(bytes).expect("a chunk fits a frame")
}

/// The launch that asks the start helper for a terminal. Its program gets the variables the
/// command sets and none of the host's. Inputs: a command that starts a program through the
/// helper, and a checked size. Output: the launch, or [`NOT_CONFINED`] for any other command.
pub(super) fn on_terminal(command: &Command, size: Size) -> Result<Command, &'static str> {
    let words: Vec<_> = command.get_args().collect();
    let [flag, profile, separator, program @ ..] = words.as_slice() else {
        return Err(NOT_CONFINED);
    };
    if *flag != PROFILE_FLAG || *separator != SEPARATOR || program.is_empty() {
        return Err(NOT_CONFINED);
    }
    let mut asked = Command::new(command.get_program());
    asked
        .args([flag, profile])
        .args([TERMINAL_FLAG, &cells(size).to_string(), SEPARATOR])
        .args(program)
        .env_clear();
    for (name, value) in command.get_envs() {
        if let Some(value) = value {
            asked.env(name, value);
        }
    }
    if let Some(folder) = command.get_current_dir() {
        asked.current_dir(folder);
    }
    Ok(asked)
}

/// Why the helper refused the start or ended the program. A program can end with the helper's
/// codes too, so a code counts only with the helper's own last line. Inputs: the exit code and
/// what the helper said. Output: the reason as one plain line, or none.
pub(super) fn reason(code: i32, said: &[u8]) -> Option<String> {
    let said = String::from_utf8_lossy(said);
    let last = said.lines().rfind(|line| !line.trim().is_empty())?;
    let reason = last.strip_prefix(HELPER_SAYS)?;
    let its_own = if code == i32::from(BROKEN_EXIT) {
        reason.starts_with(ENDED)
    } else {
        code == i32::from(REFUSED_EXIT) && REFUSED.iter().any(|way| reason.starts_with(way))
    };
    let hidden = |c: char| {
        c.is_control()
            || matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}')
    };
    its_own.then(|| {
        let mut plain: String = reason.chars().filter(|c| !hidden(*c)).collect();
        plain.truncate(plain.floor_char_boundary(REASON_BYTES_MAX));
        plain
    })
}

/// The ending of a terminal run. Inputs: how the helper ended and what it said.
pub(super) fn judged(ending: Ending, said: &[u8]) -> Ending {
    match ending {
        Ending::Code(code) if reason(code, said).is_some() => Ending::Helper(code),
        other => other,
    }
}

/// Asks until a run's processes have ended or the time is up, at least once. Inputs: the
/// question, which also ends them, and the time. Output: whether they have, false when that
/// cannot be read.
pub(super) fn emptied<E>(mut ended: impl FnMut() -> Result<bool, E>, within: Duration) -> bool {
    let until = Instant::now() + within;
    loop {
        match ended() {
            Ok(true) => return true,
            Err(_) => return false,
            Ok(false) if Instant::now() >= until => return false,
            Ok(false) => std::thread::sleep(LOOK),
        }
    }
}
