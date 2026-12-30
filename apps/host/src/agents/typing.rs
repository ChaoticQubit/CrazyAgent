//! Types a started agent's task into its harness's own screen: once, as one bracketed
//! paste and then Enter, when the screen takes a paste and shows the input box.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use kernel_processes::exec::{
    INPUT_FULL, INPUT_QUEUED_BYTES_MAX, Owner, RunId, Runs, Size, WRITE_BYTES_MAX,
};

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

/// The screen the output is drawn on to be read, larger than any view, so a view's own size
/// wraps nothing on it.
pub(super) const ROWS: u16 = 200;
const COLS: u16 = 500;

const LOOK: Duration = Duration::from_millis(100);
const QUIET: Duration = Duration::from_secs(1);
/// The rest between the paste and Enter, so Enter is not read as part of the paste.
pub(super) const SETTLE: Duration = Duration::from_millis(500);

/// The rows at the end of a screen that hold Codex's lines under its input box, a long model
/// and folder line wrapped.
const CODEX_FOOT_ROWS: usize = 4;
/// Claude Code's line under its input box, idle and at work, without its spaces.
const BROKEN_FOOTERS: [&str; 2] = [
    "bypasspermissionson(shift+tabtocycle)",
    "bypasspermissionson(shift+tabtocycle)\u{b7}esctointerrupt",
];

const PASTE_START: &str = "\x1b[200~";
const PASTE_END: &str = "\x1b[201~";
pub(super) const ENTER: &[u8] = b"\r";

const _: () = {
    let paste = TASK_BYTES_MAX + PASTE_START.len() + PASTE_END.len();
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

/// The bytes of one paste of a text. Every control character but tab and line breaks is
/// dropped, so no text can end the paste, and line breaks become carriage returns, as a
/// terminal sends them. Input: the text. Output: the bytes, or none when nothing is left.
pub(super) fn paste(text: &str) -> Option<Vec<u8>> {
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
pub(super) fn one_line(text: &str) -> Option<Vec<u8>> {
    let flat = text.replace("\r\n", " ").replace(char::is_control, " ");
    let line = flat.trim();
    (!line.is_empty()).then(|| line.as_bytes().to_vec())
}

/// A terminal's output drawn on a screen to be read. Input: the output.
pub(super) fn drawn(output: &[u8]) -> vt100::Parser {
    let mut screen = vt100::Parser::new(ROWS, COLS, 1);
    screen.process(output);
    screen
}

/// Whether rows have left the top of a drawn screen. Input: the screen.
pub(super) fn scrolled(screen: &mut vt100::Parser) -> bool {
    screen.set_scrollback(1);
    let gone = screen.screen().scrollback() > 0;
    screen.set_scrollback(0);
    gone
}

/// Whether a row of a screen shows anything.
pub(super) fn shown(row: &&str) -> bool {
    !row.trim().is_empty()
}

/// Where Claude Code's line under its input box starts: the last row that shows anything, when
/// it says permissions are bypassed, or the row a narrow terminal broke that exact line at. The
/// same words higher up are only words. Input: the rows of a screen.
pub(super) fn footer(rows: &[&str]) -> Option<usize> {
    let last = rows.iter().rposition(shown)?;
    let words = |row: &&str| {
        let row = row.trim_start_matches(|each: char| !each.is_alphanumeric());
        row.starts_with("bypass permissions on")
    };
    if words(&rows[last]) {
        return Some(last);
    }
    let first = rows[..last].iter().rposition(words)?;
    let line: String = rows[first..=last].concat();
    let line: String = line
        .trim_start_matches(|each: char| !each.is_alphanumeric())
        .split_whitespace()
        .collect();
    BROKEN_FOOTERS.contains(&line.as_str()).then_some(first)
}

/// Whether a screen takes a task: its program turned bracketed paste on and the lines under its
/// input box end the screen. A question shown in the box's place ends it otherwise. Codex draws a box before it
/// asks about the folder, so its box counts only with the model and folder line it gets once
/// it has started, and a narrow screen leaves the shortcuts out of the line under it. Inputs:
/// whether the harness is Codex and the screen.
pub(super) fn ready(codex: bool, screen: &vt100::Screen) -> bool {
    if !screen.bracketed_paste() {
        return false;
    }
    let text = screen.contents();
    let rows: Vec<&str> = text.lines().collect();
    if codex {
        codex_box(&rows)
    } else {
        footer(&rows).is_some()
    }
}

/// Whether the lines under Codex's input box end a screen. Input: the rows of the screen.
pub(super) fn codex_box(rows: &[&str]) -> bool {
    let foot = || {
        rows.iter()
            .rev()
            .filter(|row| shown(row))
            .take(CODEX_FOOT_ROWS)
    };
    let boxed = foot().next().is_some_and(|last| {
        last.contains("? for shortcuts") || last.contains("\u{2190} for agents")
    });
    boxed && foot().any(|row| row.contains(" \u{b7} /") || row.contains(" \u{b7} ~"))
}

/// One task waiting for the run it is for. It names no agent, only that run.
pub(super) struct Typing {
    pub(super) runs: Arc<Runs>,
    pub(super) owner: Owner,
    pub(super) run: RunId,
    pub(super) codex: bool,
    pub(super) keys: Vec<u8>,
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
            unsent(&note);
        }
    }

    fn wait(self) {
        let deadline = Instant::now() + self.within;
        let mut screen = vt100::Parser::new(ROWS, COLS, 0);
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
                screen.process(&read.data);
                heard = Instant::now();
            } else if heard.elapsed() >= QUIET && ready(self.codex, screen.screen()) {
                return self.send(deadline);
            }
            if Instant::now() >= deadline {
                return unsent(&self.note);
            }
            thread::sleep(LOOK);
        }
    }

    fn send(&self, deadline: Instant) {
        while let Err(code) = self.runs.write(self.owner, self.run, &self.keys) {
            if code != INPUT_FULL {
                return;
            }
            if Instant::now() >= deadline {
                return unsent(&self.note);
            }
            thread::sleep(LOOK);
        }
        thread::sleep(SETTLE);
        let _ = self.runs.write(self.owner, self.run, ENTER);
    }
}

/// Leaves the note that a task stayed untyped, whole or not at all. Input: the note's path.
fn unsent(note: &Path) {
    let next = note.with_extension("unsent.new");
    if fs::write(&next, UNSENT)
        .and_then(|()| fs::rename(&next, note))
        .is_err()
    {
        eprintln!("agent_record_unwritten file={}", note.display());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pasted(text: &str) -> String {
        String::from_utf8(paste(text).expect("keys")).expect("text")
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
        unsent(&note);
        assert_eq!(fs::read_to_string(&note).unwrap(), UNSENT);
        assert_eq!(fs::read_to_string(&before).unwrap(), "old");
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 2);
    }

    #[test]
    fn printed_words_of_a_live_screen_never_take_a_task() {
        let dialog = " Do you trust this folder?\r\n \u{276f} 1. Yes\r\n\r\n Enter to confirm";
        let claude = "  bypass permissions on (shift+tab to cycle)";
        let codex = "  model default \u{b7} /copy\r\n  ? for shortcuts";
        for (is_codex, printed) in [(false, claude), (true, codex)] {
            let mut parser = vt100::Parser::new(ROWS, COLS, 0);
            let screen = format!("\x1b[?2004h{printed}\r\n\r\n{dialog}");
            parser.process(screen.as_bytes());
            assert!(!ready(is_codex, parser.screen()), "{is_codex}");
        }
    }

    #[test]
    fn a_screen_takes_a_task_only_with_paste_on_and_its_input_box_shown() {
        let takes = |codex: bool, output: &str| {
            let mut parser = vt100::Parser::new(ROWS, COLS, 0);
            parser.process(output.as_bytes());
            ready(codex, parser.screen())
        };
        let claude = "  bypass permissions on (shift+tab to cycle)";
        let codex = "  model default \u{b7} /copy\r\n  ? for shortcuts";
        let starting = "\x1b[?2004h\u{203a} Ask Codex to do anything\r\n  ? for shortcuts";
        let narrow = "  model default \u{b7} /private/tmp/\r\n  a/b\r\n  \u{2190} for agents \u{26a0} 2 warnings";
        assert!(!takes(true, starting));
        for (is_codex, shown) in [(false, claude), (true, codex), (true, narrow)] {
            assert!(!takes(is_codex, shown));
            assert!(takes(is_codex, &format!("\x1b[?2004h{shown}")));
            assert!(!takes(is_codex, &format!("\x1b[?2004h{shown}\x1b[?2004l")));
            assert!(!takes(
                is_codex,
                &format!("\x1b[?2004h{shown}\x1b[2J\x1b[H1. Yes")
            ));
            assert!(!takes(
                is_codex,
                "\x1b[?2004hDo you trust this folder?\r\n\u{276f} 1. Yes"
            ));
        }
    }
}
