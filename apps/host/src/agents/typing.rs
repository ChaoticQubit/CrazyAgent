//! Types a text into a harness's own screen as one bracketed paste and then Enter, and a
//! started agent's task so: once, when the screen takes a paste and shows the input box.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use kernel_processes::exec::{
    INPUT_FULL, INPUT_QUEUED_BYTES_MAX, KEPT_BYTES_MAX, OUTPUT_MOVED, Owner, RunId, Runs, Size,
    WRITE_BYTES_MAX,
};

use super::live_box::{self, Drawn, Holds};
use super::{RECORDS_FOLDER, TASK_BYTES_MAX};

/// The terminal a started agent gets until a view gives it its own size.
pub(super) const SIZE: Size = Size {
    rows: 30,
    cols: 100,
};

/// How long a harness has to show its input box.
pub(super) const READY_WITHIN: Duration = Duration::from_secs(60);

/// What an agent's record says when its task stayed untyped.
pub(super) const UNSENT: &str = "The task was not typed, because the program did not show \
     it was ready for it in time.";

/// What it says when the task went in and was not seen to be sent.
pub(super) const HELD: &str = "The task was pasted into the program's terminal and may not have \
     been sent, because the program may be asking something.";

const LOOK: Duration = Duration::from_millis(100);
const QUIET: Duration = Duration::from_secs(1);
/// The rest before Enter, with the text in the box all the while, so Enter is not read as part
/// of the paste. Codex takes an Enter that comes right after a typed key for a line break.
const SETTLE: Duration = Duration::from_millis(500);

/// How long the program has to show the pasted text in its input box, and after Enter to have
/// it out of there.
const ENTER_WITHIN: Duration = Duration::from_secs(5);
const ENTER_AGAIN: Duration = Duration::from_millis(50);

const PASTE_START: &str = "\x1b[200~";
const PASTE_END: &str = "\x1b[201~";
/// Typed once the box shows a text. A harness opens a list for a `/`, `@` or `$` word at the
/// cursor, from which Enter picks an entry instead of sending; a space closes it, and both
/// harnesses send the text without the space.
const LIST_CLOSED: &[u8] = b" ";
const ENTER: &[u8] = b"\r";

const _: () = {
    let paste = TASK_BYTES_MAX + PASTE_START.len() + PASTE_END.len() + LIST_CLOSED.len();
    assert!(paste <= WRITE_BYTES_MAX && paste <= INPUT_QUEUED_BYTES_MAX);
};

/// The file that says an agent's task stayed untyped, in the records folder. Inputs: the
/// host's state folder and the id of an agent held. Output: its path.
pub(super) fn note_file(state_root: &Path, id: &str) -> PathBuf {
    state_root.join(RECORDS_FOLDER).join(format!("{id}.unsent"))
}

/// Whether an agent's last run was left without its task. Inputs: the host's state folder and
/// the id of an agent held.
pub(super) fn is_unsent(state_root: &Path, id: &str) -> bool {
    note_file(state_root, id).is_file()
}

/// The bytes that put a text into a program, without its Enter: one paste for a program that
/// takes pastes, else one line in which no line break or tab is left to press a key. Inputs:
/// the text and whether the program takes pastes. Output: none when nothing is left to type.
pub(super) fn keys(text: &str, pastes: bool) -> Option<Vec<u8>> {
    if pastes { paste(text) } else { one_line(text) }
}

/// The bytes of one paste of a text. Every control character but tab and line breaks is
/// dropped, so no text can end the paste, and line breaks become carriage returns, as a
/// terminal sends them. Input: the text. Output: the bytes, or none when nothing is left.
fn paste(text: &str) -> Option<Vec<u8>> {
    let kept: String = text
        .chars()
        .filter(|each| matches!(each, '\t' | '\n' | '\r') || !each.is_control())
        .collect();
    if kept.trim().is_empty() {
        return None;
    }
    let kept = kept.replace("\r\n", "\r").replace('\n', "\r");
    assert!(!kept.contains('\x1b') && !kept.contains('\u{9b}'));
    Some([PASTE_START, &kept, PASTE_END].concat().into_bytes())
}

/// A text as one line with nothing in it that presses a key, for a program that would read a
/// line break as Enter. Input: the text. Output: the bytes, or none when nothing is left.
fn one_line(text: &str) -> Option<Vec<u8>> {
    let flat = text.replace("\r\n", " ").replace(char::is_control, " ");
    let line = flat.trim();
    (!line.is_empty()).then(|| line.as_bytes().to_vec())
}

/// Whether a screen takes a task: its program turned bracketed paste on and shows its input
/// box. Inputs: whether the harness is Codex and the screen.
fn ready(codex: bool, screen: &vt100::Screen) -> bool {
    screen.bracketed_paste()
        && live_box::started(codex, screen)
        && live_box::holds(codex, screen, false).is_some()
}

/// What a terminal has printed from a position that is still kept, whether older output is
/// gone, and the position after it. Inputs: the runs, the run and the position.
///
/// # Errors
///
/// A code of the run.
pub(super) fn printed(
    runs: &Runs,
    (owner, run): (Owner, RunId),
    mut from: u64,
) -> Result<(Vec<u8>, bool, u64), &'static str> {
    let (mut printed, mut cut) = (Vec::new(), false);
    while printed.len() <= KEPT_BYTES_MAX {
        let read = runs.read(owner, run, from)?;
        if read.data.is_empty() {
            break;
        }
        cut |= read.dropped > 0;
        from = read.next;
        printed.extend(read.data);
    }
    Ok((printed, cut, from))
}

/// Sends a text that was just written: types a space that closes a list, and after a rest
/// Enter, then waits until the text left the box. Each key goes in only while the screen shows
/// text in the harness's input box and nothing was printed past what was looked at, so none
/// answers a question: it stands in the box's place. Inputs: the runs, the run, whether its
/// harness is Codex, the text, the screen before it and the position after that screen.
///
/// # Errors
///
/// `agents_message_held` when the box did not show the text in time, or
/// `agents_message_unconfirmed` when a key could not follow or the text stayed in the box.
pub(super) fn enter(
    runs: &Runs,
    at: (Owner, RunId),
    codex: bool,
    text: &str,
    mut drawn: Drawn,
    mut next: u64,
) -> Result<(), &'static str> {
    const UNSENT: &str = "agents_message_unconfirmed";
    let shell = text.starts_with(live_box::SHELL_MARK);
    let mut look = || -> Result<_, &'static str> {
        let (more, _, to) = printed(runs, at, next)?;
        drawn.add(&more);
        next = to;
        Ok((live_box::holds(codex, drawn.screen(), shell), to))
    };
    let deadline = Instant::now() + ENTER_WITHIN;
    for (key, rest) in [(LIST_CLOSED, Duration::ZERO), (ENTER, SETTLE)] {
        let mut shown: Option<Instant> = None;
        loop {
            let (holds, seen) = look().map_err(|_| UNSENT)?;
            let late = Instant::now() >= deadline;
            if holds != Some(Holds::Text) {
                shown = None;
            } else if shown.get_or_insert_with(Instant::now).elapsed() >= rest {
                match runs.write_if_unmoved(at.0, at.1, seen, key) {
                    Ok(()) => break,
                    Err(OUTPUT_MOVED) if !late => continue,
                    Err(INPUT_FULL) if !late => {}
                    Err(_) => return Err(UNSENT),
                }
            }
            if late {
                return Err("agents_message_held");
            }
            thread::sleep(ENTER_AGAIN);
        }
    }
    let deadline = Instant::now() + ENTER_WITHIN;
    while matches!(look(), Ok((Some(Holds::Text), _))) {
        if Instant::now() >= deadline {
            return Err(UNSENT);
        }
        thread::sleep(ENTER_AGAIN);
    }
    Ok(())
}

/// One task waiting for the run it is for. It names no agent, only that run.
pub(super) struct Typing {
    pub(super) runs: Arc<Runs>,
    pub(super) owner: Owner,
    pub(super) run: RunId,
    pub(super) codex: bool,
    pub(super) task: String,
    pub(super) note: PathBuf,
    pub(super) within: Duration,
}

impl Typing {
    /// Waits on a thread of its own, then types. Nothing is kept on disk to type later, so a
    /// host that ends here types nothing, and a run that ends or is stopped gets nothing.
    pub(super) fn begin(self) {
        let note = self.note.clone();
        let spawned = thread::Builder::new()
            .name("agent-task".to_owned())
            .spawn(move || self.wait());
        if spawned.is_err() {
            unsent(&note, UNSENT);
        }
    }

    fn wait(self) {
        let deadline = Instant::now() + self.within;
        let mut drawn = Drawn::new(&[]);
        let (mut from, mut heard) = (0, Instant::now());
        loop {
            let Ok(read) = self.runs.read(self.owner, self.run, from) else {
                return;
            };
            if read.ended {
                return;
            }
            from = read.next;
            if !read.data.is_empty() {
                drawn.add(&read.data);
                heard = Instant::now();
            } else if heard.elapsed() >= QUIET && ready(self.codex, drawn.screen()) {
                return self.send(deadline, drawn, from);
            }
            if Instant::now() >= deadline {
                return unsent(&self.note, UNSENT);
            }
            thread::sleep(LOOK);
        }
    }

    fn send(&self, deadline: Instant, drawn: Drawn, next: u64) {
        let Some(keys) = keys(&self.task, true) else {
            return;
        };
        while let Err(code) = self.runs.write(self.owner, self.run, &keys) {
            if code != INPUT_FULL {
                return;
            }
            if Instant::now() >= deadline {
                return unsent(&self.note, UNSENT);
            }
            thread::sleep(LOOK);
        }
        let at = (self.owner, self.run);
        let sent = enter(&self.runs, at, self.codex, &self.task, drawn, next);
        let run = self.runs.read(self.owner, self.run, 0);
        if sent.is_err() && run.is_ok_and(|read| read.ending.is_none()) {
            unsent(&self.note, HELD);
        }
    }
}

/// Leaves the note that a task stayed unsent, whole or not at all. Inputs: the note's path and
/// what it says.
fn unsent(note: &Path, says: &str) {
    let next = note.with_extension("unsent.new");
    if fs::write(&next, says)
        .and_then(|()| fs::rename(&next, note))
        .is_err()
    {
        eprintln!("agent_record_unwritten file={}", note.display());
    }
}

#[cfg(test)]
mod tests {
    use super::super::live_box::tests::{CLAUDE, CODEX, recorded};
    use super::*;

    fn pasted(text: &str) -> String {
        String::from_utf8(keys(text, true).expect("keys")).expect("text")
    }

    #[test]
    fn a_task_is_one_paste_with_its_lines_and_wide_characters() {
        assert_eq!(
            pasted("one\ntwo\r\nthree\tfour \u{6f22}\u{5b57} \u{1f600}"),
            "\x1b[200~one\rtwo\rthree\tfour \u{6f22}\u{5b57} \u{1f600}\x1b[201~"
        );
    }

    #[test]
    fn no_text_ends_the_paste_or_presses_a_key() {
        let every: String = (0..=0x9f_u32).filter_map(char::from_u32).collect();
        let keys = pasted(&format!("a\x1b[201~b\u{9b}201~c\x03\x04{every}"));
        assert_eq!(keys.matches('\x1b').count(), 2);
        let inner = keys
            .strip_prefix(PASTE_START)
            .and_then(|keys| keys.strip_suffix(PASTE_END))
            .expect("one paste");
        assert!(
            inner
                .chars()
                .all(|each| each == '\t' || each == '\r' || !each.is_control())
        );
        assert!(inner.starts_with("a[201~b201~c"));
        assert_eq!(paste("\x07\x1b"), None);
    }

    #[test]
    fn the_note_of_an_untyped_task_is_put_in_place_whole() {
        let folder = tempfile::tempdir().unwrap();
        let note = folder.path().join("a.unsent");
        let before = folder.path().join("before");
        fs::write(&note, "old").unwrap();
        fs::hard_link(&note, &before).unwrap();
        unsent(&note, UNSENT);
        assert_eq!(fs::read_to_string(&note).unwrap(), UNSENT);
        assert_eq!(fs::read_to_string(&before).unwrap(), "old");
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 2);
    }

    fn takes(codex: bool, output: &[u8]) -> bool {
        ready(codex, Drawn::new(output).screen())
    }

    #[test]
    fn printed_words_of_a_live_screen_never_take_a_task() {
        let dialog = " Do you trust this folder?\r\n \u{276f} 1. Yes\r\n\r\n Enter to confirm";
        let claude = "  bypass permissions on (shift+tab to cycle)";
        let codex = "  model default \u{b7} /copy\r\n  ? for shortcuts";
        for (is_codex, printed) in [(false, claude), (true, codex)] {
            let screen = format!("\x1b[?2004h{printed}\r\n\r\n{dialog}");
            assert!(!takes(is_codex, screen.as_bytes()), "{is_codex}");
        }
    }

    #[test]
    fn a_screen_takes_a_task_only_with_paste_on_and_its_input_box_shown() {
        for (codex, harness) in [CLAUDE, CODEX] {
            let idle = recorded(harness, "idle");
            assert!(takes(codex, &idle), "{harness}");
            for after in ["\x1b[?2004l", "\x1b[2J\x1b[H1. Yes"] {
                let changed = [idle.as_slice(), after.as_bytes()].concat();
                assert!(!takes(codex, &changed), "{harness} {after:?}");
            }
        }
        assert!(!takes(true, &recorded(CODEX.1, "folder-question")));
    }

    #[test]
    fn codex_takes_no_task_before_its_model_and_folder_line() {
        let rule = "\u{2500}".repeat(8);
        let starting =
            format!("\x1b[?2004h{rule}\r\n\u{203a} Ask\r\n{rule}\r\n  ? for shortcuts\x1b[2;3H");
        assert!(!takes(true, starting.as_bytes()));
        let started = starting.replace("  ? for", "  model default \u{b7} /copy\r\n  ? for");
        assert!(takes(true, started.as_bytes()));
    }
}
