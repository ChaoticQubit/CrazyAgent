mod bound;
mod drawn;

use super::codec;
#[cfg(any(test, target_os = "linux"))]
use super::event::MouseKind;
use super::screen::GridSize;
use crate::host::Ending;
use alacritty_terminal::event::{Event, EventListener};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::{Config, Term, TermMode};
use bound::Bounded;
pub use bound::{Step, ZERO_WIDTH_MAX};
use drawn::Drawn;
use kernel_processes::terminal::paste_keys;
use kernel_processes::terminal::{INPUT_BYTES_MAX, PASTE_BYTES_MAX, SIZE_MAX, SIZE_MIN};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// The largest pane side accepted, in cells: the engine transport's own bound.
pub const GRID_MAX: usize = SIZE_MAX as usize;

/// The smallest pane side accepted, in cells.
pub const GRID_MIN: usize = SIZE_MIN as usize;

const _: () = assert!(GRID_MAX == 1000 && GRID_MIN == 2);

/// The code a copy answers when the pane has nothing to copy: no terminal yet, or no
/// selection, or only blank cells.
pub const COPY_EMPTY: &str = "native_terminal_copy_empty";

/// The xterm modifier bits a named key carries: Shift, Alt (Option) and Control.
pub const SHIFT: u8 = 1;
pub const ALT: u8 = 2;
pub const CONTROL: u8 = 4;

/// A key with no text of its own; `F` is a function key, 1 to 12.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Named {
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    Insert,
    Delete,
    F(u8),
}

/// The bytes a named key sends, as the xterm panel sends them: with modifiers a CSI with
/// the modifier parameter, else by the pane's cursor-key mode. Inputs: the key, its
/// modifier bits and whether the pane asked for application cursor keys. Output: bytes.
pub fn named_bytes(key: Named, mods: u8, app_cursor: bool) -> Vec<u8> {
    assert!(mods <= SHIFT | ALT | CONTROL);
    let m = mods + 1;
    let letter = |c: char| match (mods, app_cursor) {
        (0, true) => format!("\x1bO{c}"),
        (0, false) => format!("\x1b[{c}"),
        _ => format!("\x1b[1;{m}{c}"),
    };
    let tilde = |n: u8, with: bool| match with {
        true => format!("\x1b[{n};{m}~"),
        false => format!("\x1b[{n}~"),
    };
    let text = match key {
        Named::Up => letter('A'),
        Named::Down => letter('B'),
        Named::Right => letter('C'),
        Named::Left => letter('D'),
        Named::Home => letter('H'),
        Named::End => letter('F'),
        Named::PageUp => tilde(5, mods & CONTROL != 0),
        Named::PageDown => tilde(6, mods & CONTROL != 0),
        Named::Insert => tilde(2, false),
        Named::Delete => tilde(3, mods != 0),
        Named::F(n @ 1..=4) => {
            let c = char::from(b'P' + n - 1);
            if mods == 0 {
                format!("\x1bO{c}")
            } else {
                format!("\x1b[1;{m}{c}")
            }
        }
        Named::F(n @ 5..=12) => tilde(
            [15, 17, 18, 19, 20, 21, 23, 24][usize::from(n - 5)],
            mods != 0,
        ),
        Named::F(n) => unreachable!("function key F{n} out of 1 to 12"),
    };
    assert!(text.len() >= 3);
    assert!(text.starts_with('\x1b'));
    text.into_bytes()
}

/// Makes each run of carriage returns and line feeds one space, as the xterm panel's seed
/// does for an app without bracketed paste. Input: the text. Output: the text with no line
/// break, never longer.
fn flat_lines(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut breaking = false;
    for c in text.chars() {
        let line_break = c == '\r' || c == '\n';
        if line_break && !breaking {
            out.push(' ');
        }
        if !line_break {
            out.push(c);
        }
        breaking = line_break;
    }
    assert!(out.len() <= text.len());
    assert!(!out.contains(['\r', '\n']));
    out
}

/// One input to a native view from its host. Cells are column and line on the visible
/// screen; `option` is the Option key, which forces a local selection while the pane reads
/// the mouse; `clicks` is the click count, which selects a word on 2 and a line on 3. Text
/// is at most `INPUT_BYTES_MAX` bytes (the host splits longer typing).
#[derive(Debug, PartialEq)]
pub enum Input {
    Text(Vec<u8>),
    Key {
        key: Named,
        mods: u8,
    },
    Wheel {
        lines: i32,
        cell: (usize, usize),
    },
    Press {
        cell: (usize, usize),
        option: bool,
        clicks: u8,
    },
    Drag {
        cell: (usize, usize),
        option: bool,
    },
    Release {
        cell: (usize, usize),
        option: bool,
    },
    #[cfg(any(test, target_os = "linux"))]
    Middle {
        kind: MouseKind,
        cell: (usize, usize),
    },
    Paste {
        text: String,
    },
}

/// What one input asks of the host: bytes for the agent (`wheel` when only the wheel made
/// them, which the engine never counts as the owner typing), a paste of the owner's text, a
/// change to the local screen only, or nothing.
#[derive(Debug, PartialEq)]
pub enum Action {
    Input { bytes: Vec<u8>, wheel: bool },
    Paste { text: String },
    Local,
    Nothing,
}

/// The longest a synchronized update keeps its unfinished screen from being drawn.
pub const UPDATE_WAIT: Duration = Duration::from_millis(150);

/// The most bytes of answers to a program's queries held between two sends.
pub const REPLY_BYTES_MAX: usize = 4096;

/// What ends the answer to a window command and no other answer.
const WINDOW_ANSWER: char = 't';

/// The terminal's listener. It keeps only the answers to the queries a program asks of its
/// terminal (cursor position, device attributes, modes). A program's requests to write or
/// read the clipboard, or to change or read the window, are dropped here. Its titles and
/// links are dropped before the terminal.
#[derive(Clone, Debug, Default)]
pub struct Replies(Arc<Mutex<Vec<u8>>>);

impl EventListener for Replies {
    fn send_event(&self, event: Event) {
        let Event::PtyWrite(text) = event else {
            return;
        };
        if text.ends_with(WINDOW_ANSWER) {
            return;
        }
        let mut held = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if held.len() + text.len() <= REPLY_BYTES_MAX {
            held.extend_from_slice(text.as_bytes());
        }
    }
}

/// One native view's mirror of its agent's pane: the terminal fed by the attach and then by
/// live output, its local selection and scrollback, and whether its own keys go through.
pub struct Pane {
    term: Option<Term<Replies>>,
    parser: Bounded,
    pub dirty: bool,
    drawn: Drawn,
    button_down: bool,
    keys: bool,
    typing: bool,
    replies: Replies,
}

/// What a terminal says on screen when the host gives no more of it, and what to do. Input: the
/// host's code, which is not shown.
fn stopped(code: &str) -> &'static str {
    match code {
        "terminal_unknown" | "exec_run_unknown" => {
            "this terminal has ended. Close it and open a new one to go on"
        }
        _ => "this terminal stopped working. Close it and open it again",
    }
}

impl Pane {
    /// A mirror with no terminal until its attach comes, its keys on or off from the start,
    /// so no input before a later keys call can type. Input: whether its keys go through.
    /// Output: the pane.
    pub fn new(keys: bool) -> Pane {
        let pane = Pane {
            term: None,
            parser: Bounded::default(),
            dirty: false,
            drawn: Drawn::default(),
            button_down: false,
            keys,
            typing: true,
            replies: Replies::default(),
        };
        assert!(!pane.ready());
        assert_eq!(pane.keys, keys);
        pane
    }

    /// Whether the attach came, so output and input apply.
    pub fn ready(&self) -> bool {
        self.term.is_some()
    }

    /// The terminal, once attached, for drawing and reading.
    pub fn term(&self) -> Option<&Term<Replies>> {
        self.term.as_ref()
    }

    /// The terminal while its cells are those of the last frame, for what reads that frame later.
    /// Output: it, or none once they changed and before the first frame.
    #[cfg(any(test, target_os = "linux"))]
    pub fn as_drawn(&self) -> Option<&Term<Replies>> {
        self.term().filter(|_| matches!(self.drawn, Drawn::Now))
    }

    /// Takes the attach: makes the terminal at the pane's size; the screen and modes follow
    /// as output. A second attach starts over. Inputs: the columns and rows. Output: whether
    /// the size was inside the bounds.
    pub fn on_attached(&mut self, columns: u16, rows: u16) -> bool {
        let (columns, lines) = (usize::from(columns), usize::from(rows));
        let fits =
            (GRID_MIN..=GRID_MAX).contains(&columns) && (GRID_MIN..=GRID_MAX).contains(&lines);
        if !fits {
            return false;
        }
        let size = GridSize { columns, lines };
        let replies = self.replies.clone();
        self.term = Some(Term::new(Config::default(), &size, replies));
        self.parser = Bounded::default();
        self.drawn = Drawn::default();
        self.button_down = false;
        self.dirty = true;
        assert!(self.ready());
        assert_eq!(
            self.term.as_ref().map(|t| (t.columns(), t.screen_lines())),
            Some((columns, lines))
        );
        true
    }

    /// Feeds output into the terminal. Input: the bytes. Output: whether the terminal took
    /// them (none before the attach).
    pub fn on_output(&mut self, bytes: &[u8]) -> bool {
        self.before_change();
        let Some(term) = self.term.as_mut() else {
            return false;
        };
        self.parser.advance(term, bytes);
        self.dirty = true;
        true
    }

    /// Feeds output into the terminal until the work is done, and leaves it to the caller to
    /// mark the pane for a redraw. Inputs: the bytes, the work, the work after which the end of
    /// a synchronized update ends the call too, and the time. Output: how far it read, all of
    /// it before the attach.
    pub fn read_some(&mut self, bytes: &[u8], most: usize, frame: usize, now: Instant) -> Step {
        self.before_change();
        match self.term.as_mut() {
            Some(term) => self.parser.advance_some(term, bytes, most, frame, now),
            None => Step {
                read: bytes.len(),
                work: 0,
            },
        }
    }

    /// Notes that the screen was drawn as it is now.
    pub fn drew(&mut self) {
        self.dirty = false;
        self.drawn = Drawn::Now;
        self.parser.drew();
    }

    /// Keeps what a copy takes until the next frame. It comes before each change of the cells or
    /// of the scroll, and only the first after a frame does any work.
    fn before_change(&mut self) {
        if let Some(term) = self.term.as_ref() {
            self.drawn.before_change(term);
        }
    }

    /// How long the screen still waits to be drawn, since the program is inside a synchronized
    /// update and it is not whole yet: up to [`UPDATE_WAIT`] after the first start of an update
    /// that was not drawn. Input: the time. Output: the wait, none to draw now.
    pub fn held_for(&self, now: Instant) -> Option<Duration> {
        let lasted = now.saturating_duration_since(self.parser.updating()?);
        UPDATE_WAIT
            .checked_sub(lasted)
            .filter(|left| !left.is_zero())
    }

    /// Whether [`Self::held_for`] has a wait. Input: the time.
    pub fn held(&self, now: Instant) -> bool {
        self.held_for(now).is_some()
    }

    /// Takes the answers the terminal owes its program since the last call. A view whose
    /// keys are off owes nothing, since its program no longer reads.
    pub fn take_replies(&mut self) -> Vec<u8> {
        let mut held = self
            .replies
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let taken = std::mem::take(&mut *held);
        if self.keys { taken } else { Vec::new() }
    }

    fn break_off(&mut self) {
        self.before_change();
        if let Some(term) = self.term.as_mut() {
            self.parser.break_off(term);
        }
    }

    /// Says on screen that output was lost: the half read sequence is forgotten, the colours
    /// reset and a line names how many bytes are missing. Input: the count.
    pub fn on_dropped(&mut self, dropped: u64) {
        self.break_off();
        let line = format!("\x1b[0m\r\n[{dropped} bytes of earlier output were dropped]\r\n");
        self.on_output(line.as_bytes());
    }

    /// Says on screen why the program no longer answers, and turns the view's typing off.
    /// Input: the reason. Output: the fixed code a page is told.
    pub fn on_ended(&mut self, ending: &Ending) -> String {
        let (code, words) = match ending {
            Ending::Exited(Some(exit)) => (
                "terminal_ended".to_owned(),
                format!("the program ended with code {exit}"),
            ),
            Ending::Exited(None) => ("terminal_ended".to_owned(), "the program ended".to_owned()),
            Ending::Lost => (
                "terminal_connection_lost".to_owned(),
                "the connection to the app's service was lost".to_owned(),
            ),
            Ending::Refused(code) => {
                eprintln!("native_terminal_stopped code={code}");
                (code.clone(), stopped(code).to_owned())
            }
        };
        self.break_off();
        self.on_output(format!("\x1b[0m\r\n[{words}]\r\n").as_bytes());
        self.set_keys(false);
        code
    }

    /// The bytes one paste types: control characters other than tab and line break removed,
    /// line breaks as Enter, and the whole wrapped as a paste when the program asked for that.
    /// Input: the text.
    pub fn paste_bytes(&self, text: &str) -> Vec<u8> {
        let keys = paste_keys(text);
        let bracketed = self
            .term
            .as_ref()
            .is_some_and(|t| t.mode().contains(TermMode::BRACKETED_PASTE));
        if !bracketed || keys.is_empty() {
            return keys;
        }
        [b"\x1b[200~".as_slice(), &keys, b"\x1b[201~"].concat()
    }

    /// Turns the view's own keys on or off; off, it still scrolls and selects locally but
    /// asks for no bytes and no paste. Input: whether keys go through.
    pub fn set_keys(&mut self, on: bool) {
        self.keys = on;
        if !on {
            self.button_down = false;
        }
        assert_eq!(self.keys, on);
    }

    /// Whether the pane reads the mouse, so a plain drag goes to the agent.
    pub fn mouse_mode(&self) -> bool {
        self.term
            .as_ref()
            .is_some_and(|t| t.mode().intersects(TermMode::MOUSE_MODE))
    }

    /// Whether the view is scrolled off the bottom of its output.
    pub fn behind(&self) -> bool {
        self.term
            .as_ref()
            .is_some_and(|t| t.grid().display_offset() > 0)
    }

    /// Whether the pane holds a selection of at least one cell, blank or not, or the last frame
    /// showed one with text; the empty selection a plain click leaves is none. Output: the
    /// answer.
    #[cfg(any(test, windows))]
    pub fn has_selection(&self) -> bool {
        let selection = self.term.as_ref().and_then(|term| term.selection.as_ref());
        matches!(self.drawn, Drawn::Before(Ok(_)))
            || selection.is_some_and(|selection| !selection.is_empty())
    }

    /// Drops the local selection, as the copy chord off a Mac does once it copied, and marks
    /// the pane for a redraw when there was one. A selection no frame showed stays, since a copy
    /// took nothing of it.
    #[cfg(any(test, windows))]
    pub fn clear_selection(&mut self) {
        if matches!(self.drawn, Drawn::Unseen) {
            return;
        }
        if !matches!(self.drawn, Drawn::Now) {
            self.drawn = Drawn::Before(Err(COPY_EMPTY));
        }
        let dropped = self.term.as_mut().and_then(|term| term.selection.take());
        self.dirty |= dropped.is_some();
    }

    /// Selects the whole output the view holds, as Cmd-A does. Output: whether there was a
    /// terminal to select in.
    #[cfg(any(target_os = "macos", test))]
    pub fn select_all(&mut self) -> bool {
        let Some(term) = self.term.as_mut() else {
            return false;
        };
        let top = Point::new(Line(-(term.grid().history_size() as i32)), Column(0));
        let bottom = Point::new(
            Line(term.screen_lines() as i32 - 1),
            Column(term.columns() - 1),
        );
        let mut all = Selection::new(SelectionType::Lines, top, Side::Left);
        all.update(bottom, Side::Right);
        term.selection = Some(all);
        self.drawn.picked();
        self.dirty = true;
        assert!(term.selection.is_some());
        true
    }

    /// Scrolls back to the bottom of the output. Output: whether it moved.
    pub fn jump(&mut self) -> bool {
        let moved = self.behind();
        self.snap_bottom();
        assert!(!self.behind());
        moved
    }

    fn app_cursor(&self) -> bool {
        self.term
            .as_ref()
            .is_some_and(|t| t.mode().contains(TermMode::APP_CURSOR))
    }

    /// Whether a click goes to the program instead of selecting. Input: whether Option or Shift
    /// is held. Output: the answer.
    pub fn reads_mouse(&self, option: bool) -> bool {
        self.keys && self.typing && !option && self.mouse_mode()
    }
}

impl Pane {
    /// Applies one input, as the xterm panel does: keys and text ask for bytes; the wheel asks
    /// for reports when the pane reads the mouse, for one arrow on the alternate screen, else
    /// scrolls locally, and reaches the agent even with keys off; presses and drags ask for
    /// reports only with keys on, else select locally; the middle button asks for reports as they
    /// do, else for nothing; a paste asks for the owner's text
    /// unchanged. Input: the input. Output: what the host must do.
    pub fn apply(&mut self, input: Input) -> Action {
        if !self.ready() {
            return Action::Nothing;
        }
        let owner = matches!(
            input,
            Input::Text(_) | Input::Key { .. } | Input::Paste { .. }
        );
        let action = match input {
            Input::Text(bytes) => self.typed(bytes),
            Input::Key { key, mods } => self.key(key, mods),
            Input::Wheel { lines, cell } => self.wheel(lines, cell),
            Input::Press {
                cell,
                option,
                clicks,
            } => self.button(true, cell, option, clicks),
            Input::Release { cell, option } => self.button(false, cell, option, 1),
            Input::Drag { cell, option } => self.drag(cell, option),
            #[cfg(any(test, target_os = "linux"))]
            Input::Middle { kind, cell } => self.middle(kind, cell),
            Input::Paste { text } => self.paste(text),
        };
        if owner && !self.typing && matches!(action, Action::Input { .. } | Action::Paste { .. }) {
            return Action::Nothing;
        }
        if let Action::Input { bytes, .. } = &action {
            assert!(!bytes.is_empty() && bytes.len() <= INPUT_BYTES_MAX);
        }
        action
    }

    fn scroll(&mut self, by: Scroll) {
        self.before_change();
        if let Some(term) = self.term.as_mut() {
            term.scroll_display(by);
        }
        self.dirty = true;
    }

    fn snap_bottom(&mut self) {
        if self.behind() {
            self.scroll(Scroll::Bottom);
        }
    }

    fn typed(&mut self, bytes: Vec<u8>) -> Action {
        assert!(bytes.len() <= INPUT_BYTES_MAX);
        if !self.keys || bytes.is_empty() {
            return Action::Nothing;
        }
        self.snap_bottom();
        Action::Input {
            bytes,
            wheel: false,
        }
    }

    fn key(&mut self, key: Named, mods: u8) -> Action {
        let page = matches!(key, Named::PageUp | Named::PageDown) && mods & SHIFT != 0;
        if !page {
            return self.typed(named_bytes(key, mods, self.app_cursor()));
        }
        let Some(term) = self.term.as_ref() else {
            return Action::Nothing;
        };
        let rows = i32::try_from(term.screen_lines() - 1).unwrap_or(1).max(1);
        let lines = if key == Named::PageUp { rows } else { -rows };
        let before = term.grid().display_offset();
        let after = codec::scroll_clamp(before, lines, term.grid().history_size());
        self.scroll(Scroll::Delta(after as i32 - before as i32));
        Action::Local
    }

    /// Says whether the owner's own keys, paste and mouse reach the program. Off, the view
    /// still scrolls, selects and answers the program. Input: whether they do.
    pub fn set_typing(&mut self, on: bool) {
        self.typing = on;
    }

    /// A message the owner sent from the box beside the terminal: one paste, then Enter, each
    /// to be written by itself. Input: the text.
    ///
    /// # Errors
    ///
    /// As [`Pane::seed`], and `native_terminal_message_empty` for text that types nothing.
    pub fn message(&mut self, text: &str) -> Result<[Vec<u8>; 2], &'static str> {
        let empty = "native_terminal_message_empty";
        let Action::Paste { text } = self.seed(text)? else {
            return Err(empty);
        };
        let pasted = self.paste_bytes(&text);
        if pasted.is_empty() {
            return Err(empty);
        }
        Ok([pasted, b"\r".to_vec()])
    }

    /// Whether the program can be given text now.
    fn takes_text(&self) -> Result<(), &'static str> {
        if !self.ready() {
            return Err("native_terminal_view_unknown");
        }
        if !self.keys {
            return Err("native_terminal_keys_off");
        }
        Ok(())
    }

    /// Shows the latest output of a program that can be given text now.
    pub fn take_text(&mut self) -> Result<(), &'static str> {
        self.takes_text()?;
        self.snap_bottom();
        Ok(())
    }

    /// Takes a drafted message as the owner's paste, as the xterm panel's console seed does:
    /// only with keys on, and with each run of line breaks made one space unless the app reads
    /// pastes bracketed, since a bare line break would press Enter. Input: the text. Output:
    /// the paste, nothing for empty text, or a plain code.
    pub fn seed(&mut self, text: &str) -> Result<Action, &'static str> {
        self.takes_text()?;
        if text.len() > PASTE_BYTES_MAX {
            return Err("native_terminal_paste_too_large");
        }
        if text.is_empty() {
            return Ok(Action::Nothing);
        }
        let bracketed = self
            .term
            .as_ref()
            .is_some_and(|t| t.mode().contains(TermMode::BRACKETED_PASTE));
        let text = if bracketed {
            text.to_owned()
        } else {
            flat_lines(text)
        };
        self.snap_bottom();
        assert!(!text.is_empty() && text.len() <= PASTE_BYTES_MAX);
        assert!(bracketed || !text.contains(['\r', '\n']));
        Ok(Action::Paste { text })
    }

    fn paste(&mut self, text: String) -> Action {
        if !self.keys || text.is_empty() || text.len() > codec::COPY_BYTES_MAX {
            return Action::Nothing;
        }
        self.snap_bottom();
        assert!(!text.is_empty());
        Action::Paste { text }
    }

    fn clamp(&self, cell: (usize, usize)) -> Option<(usize, usize)> {
        let term = self.term.as_ref()?;
        Some((
            cell.0.min(term.columns() - 1),
            cell.1.min(term.screen_lines() - 1),
        ))
    }

    fn wheel(&mut self, lines: i32, cell: (usize, usize)) -> Action {
        let (Some(cell), Some(mode)) = (self.clamp(cell), self.term.as_ref().map(|t| *t.mode()))
        else {
            return Action::Nothing;
        };
        if lines == 0 {
            return Action::Nothing;
        }
        if self.mouse_mode() {
            let bytes = codec::sgr_wheel(lines > 0, cell.0, cell.1);
            return Action::Input { bytes, wheel: true };
        }
        if mode.contains(TermMode::ALT_SCREEN) {
            let key = if lines > 0 { Named::Up } else { Named::Down };
            let bytes = named_bytes(key, 0, mode.contains(TermMode::APP_CURSOR));
            return Action::Input { bytes, wheel: true };
        }
        let Some(term) = self.term.as_ref() else {
            return Action::Nothing;
        };
        let before = term.grid().display_offset();
        let after = codec::scroll_clamp(before, lines, term.grid().history_size());
        if after != before {
            self.scroll(Scroll::Delta(after as i32 - before as i32));
        }
        self.dirty = true;
        Action::Local
    }

    fn grid_point(&self, cell: (usize, usize)) -> Option<Point> {
        let term = self.term.as_ref()?;
        let (column, line) = self.clamp(cell)?;
        let offset = term.grid().display_offset() as i32;
        Some(Point::new(Line(line as i32 - offset), Column(column)))
    }

    fn button(&mut self, press: bool, cell: (usize, usize), option: bool, clicks: u8) -> Action {
        let Some(cell) = self.clamp(cell) else {
            return Action::Nothing;
        };
        self.button_down = press;
        if self.reads_mouse(option) {
            let bytes = codec::sgr_button(0, cell.0, cell.1, press);
            return Action::Input {
                bytes,
                wheel: false,
            };
        }
        if press {
            let point = self.grid_point(cell);
            if let (Some(point), Some(term)) = (point, self.term.as_mut()) {
                let kind = match clicks {
                    0 | 1 => SelectionType::Simple,
                    2 => SelectionType::Semantic,
                    _ => SelectionType::Lines,
                };
                term.selection = Some(Selection::new(kind, point, Side::Left));
                self.drawn.picked();
            }
            self.dirty = true;
        }
        assert_eq!(self.button_down, press);
        Action::Local
    }

    /// The middle button over a program that reads the mouse, which gets its moves only when it
    /// asked for those. Inputs: the kind and the cell. Output: the report, or nothing.
    #[cfg(any(test, target_os = "linux"))]
    fn middle(&self, kind: MouseKind, cell: (usize, usize)) -> Action {
        let moves = TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION;
        let told = self.term.as_ref().is_some_and(|term| {
            let moved = kind == MouseKind::Drag;
            self.reads_mouse(false) && (!moved || term.mode().intersects(moves))
        });
        let Some(cell) = self.clamp(cell).filter(|_| told) else {
            return Action::Nothing;
        };
        let code = if kind == MouseKind::Drag { 33 } else { 1 };
        Action::Input {
            bytes: codec::sgr_button(code, cell.0, cell.1, kind != MouseKind::Release),
            wheel: false,
        }
    }

    fn drag(&mut self, cell: (usize, usize), option: bool) -> Action {
        if !self.button_down {
            return Action::Nothing;
        }
        let Some(cell) = self.clamp(cell) else {
            return Action::Nothing;
        };
        if self.reads_mouse(option) {
            let bytes = codec::sgr_button(32, cell.0, cell.1, true);
            return Action::Input {
                bytes,
                wheel: false,
            };
        }
        let point = self.grid_point(cell);
        if let (Some(point), Some(selection)) =
            (point, self.term.as_mut().and_then(|t| t.selection.as_mut()))
        {
            selection.update(point, Side::Right);
            self.drawn.picked();
        }
        self.dirty = true;
        assert!(self.button_down);
        Action::Local
    }
}

impl Pane {
    /// The text a copy takes: the selection as the last frame showed it, or the whole output the
    /// view holds (history and screen) as it is now. Input: whether to take the whole output.
    /// Output: the text, or a plain code when there is nothing to copy, when the selection was made
    /// over cells no frame showed yet, or when the text is over `COPY_BYTES_MAX`.
    pub fn copy(&self, output: bool) -> Result<String, &'static str> {
        let term = self.term.as_ref().ok_or(COPY_EMPTY)?;
        if !output {
            return self.drawn.copy(term);
        }
        let top = Point::new(Line(-(term.grid().history_size() as i32)), Column(0));
        let bottom = Point::new(
            Line(term.screen_lines() as i32 - 1),
            Column(term.columns() - 1),
        );
        let mut all = Selection::new(SelectionType::Lines, top, Side::Left);
        all.update(bottom, Side::Right);
        let range = all.to_range(term);
        drawn::within_bounds(range.map(|range| term.bounds_to_string(range.start, range.end)))
    }

    /// Fits the mirror to a grid, only when it changed; the host sends the size to the
    /// engine. Input: the grid. Output: the new size, or none when unchanged or before the
    /// attach.
    pub fn resize(&mut self, grid: (usize, usize)) -> Option<(u16, u16)> {
        assert!((GRID_MIN..=GRID_MAX).contains(&grid.0) && (GRID_MIN..=GRID_MAX).contains(&grid.1));
        let term = self.term.as_ref()?;
        if grid == (term.columns(), term.screen_lines()) {
            return None;
        }
        self.before_change();
        let term = self.term.as_mut()?;
        term.resize(GridSize {
            columns: grid.0,
            lines: grid.1,
        });
        self.dirty = true;
        let size = (u16::try_from(grid.0).ok()?, u16::try_from(grid.1).ok()?);
        assert_eq!((term.columns(), term.screen_lines()), grid);
        Some(size)
    }
}

#[cfg(test)]
#[path = "pane_tests.rs"]
mod tests;
