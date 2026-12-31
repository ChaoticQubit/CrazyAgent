use alacritty_terminal::event::EventListener;
use alacritty_terminal::grid::{Charsets, Dimensions};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{Term, TermMode};
use alacritty_terminal::vte::ansi::{
    Attr, CharsetIndex, ClearMode, CursorShape, CursorStyle, Handler, Hyperlink, KeyboardModes,
    KeyboardModesApplyBehavior, LineClearMode, Mode, ModifyOtherKeys, NamedMode, NamedPrivateMode,
    PrivateMode, Processor, Rgb, ScpCharPath, ScpUpdateMode, StandardCharset, TabulationClearMode,
    Timeout, cursor_icon::CursorIcon,
};
use std::time::{Duration, Instant};
use unicode_width::UnicodeWidthChar;

/// The most zero-width characters one cell keeps; more are dropped. The longest cluster of a
/// real script, a Tibetan stack, has 8, and the flag of a region such as Scotland has 6.
pub const ZERO_WIDTH_MAX: usize = 8;

/// How long a string sequence may be before the output that follows is read as text again.
pub const STRING_BYTES_MAX: usize = 4 << 20;

/// The most bytes of one OSC the parser is given. The longest ones with an effect here set
/// colours, 7 in one sequence, and take under 200 bytes.
const OSC_BYTES_MAX: usize = 1 << 10;

/// The most bytes given to the parser between two looks at the work done.
const PART_BYTES: usize = 512;

/// The most sequences that start in one of those parts.
const PART_SEQUENCES: usize = 8;

/// How many cells moved or cleared take as long as one character drawn.
const CELLS_A_CHARACTER: usize = 4;

/// The most bytes of one character.
const CHARACTER_BYTES_MAX: usize = 4;

const ESC: u8 = 0x1b;
const BELL: u8 = 0x07;
const CANCEL: u8 = 0x18;
const SUBSTITUTE: u8 = 0x1a;

/// Where the output stands, as far as the length of a string sequence asks.
#[derive(Clone, Copy, Default)]
enum At {
    #[default]
    Text,
    Escape,
    /// Inside an OSC, with the bytes the parser holds of it. A bell ends it too.
    Osc(usize),
    /// Inside an OSC that is too long. The parser has left it and is given none of the rest.
    Dropped(usize),
    /// Inside a DCS, SOS, PM or APC, of which the parser holds nothing.
    Other(usize),
}

/// Where a part of the output ends, and whether that is where a string passed its bound.
struct Cut {
    end: usize,
    past: bool,
}

impl At {
    /// Reads one part on: up to the first byte that takes a string past its bound, or before
    /// the escape that follows [`PART_SEQUENCES`] others, or [`PART_BYTES`]. Input: the next
    /// bytes. Output: where the part ends, the state then being at the bytes before it. A part
    /// ends inside a character only where the bytes do. The rest of that character is a part of
    /// its own, since the parser forgets what it is given after such a rest in the same call.
    #[inline]
    fn part(&mut self, bytes: &[u8]) -> Cut {
        let cut = |end, past| Cut { end, past };
        let mut most = bytes.len().min(PART_BYTES);
        if matches!(self, At::Text) {
            let inside = |byte: &&u8| continues(**byte);
            let rest = bytes[..most].iter().take_while(inside).count();
            if rest > 0 {
                return cut(rest, false);
            }
        }
        if most < bytes.len() {
            let back = (0..CHARACTER_BYTES_MAX).find(|back| !continues(bytes[most - back]));
            most -= back.unwrap_or(0);
        }
        let bytes = &bytes[..most];
        let mut escapes = 0;
        let mut at = 0;
        while at < bytes.len() {
            if matches!(self, At::Text) {
                match escape_in(&bytes[at..]) {
                    Some(text) => at += text,
                    None => break,
                }
            }
            if bytes[at] == ESC {
                if escapes == PART_SEQUENCES {
                    return cut(at, false);
                }
                escapes += 1;
            }
            *self = match (*self, bytes[at]) {
                (_, ESC) => At::Escape,
                (At::Text, _) | (_, CANCEL | SUBSTITUTE) => At::Text,
                (At::Escape, b']') => At::Osc(0),
                (At::Escape, b'P' | b'X' | b'^' | b'_') => At::Other(0),
                (At::Escape, 0x00..=0x1f | 0x7f..) => At::Escape,
                (At::Escape, _) => At::Text,
                (At::Osc(_), BELL) => At::Text,
                (At::Osc(OSC_BYTES_MAX) | At::Other(STRING_BYTES_MAX) | At::Dropped(_), _) => {
                    return cut(at, true);
                }
                (At::Osc(held), _) => At::Osc(held + 1),
                (At::Other(held), _) => At::Other(held + 1),
            };
            at += 1;
        }
        cut(bytes.len(), false)
    }
}

/// Whether a byte is one after the first of a character of several bytes.
fn continues(byte: u8) -> bool {
    byte & 0xc0 == 0x80
}

/// Where the first escape of the bytes is, or none. Eight bytes are read at a time.
#[inline]
fn escape_in(bytes: &[u8]) -> Option<usize> {
    const ONES: u64 = u64::from_le_bytes([1; 8]);
    let (words, tail) = bytes.as_chunks::<8>();
    for (at, word) in words.iter().enumerate() {
        let other = u64::from_le_bytes(*word) ^ (ONES * ESC as u64);
        let found = other.wrapping_sub(ONES) & !other & (ONES << 7);
        if found != 0 {
            return Some(at * 8 + found.trailing_zeros() as usize / 8);
        }
    }
    let at = tail.iter().position(|byte| *byte == ESC)?;
    Some(words.len() * 8 + at)
}

/// The parser holds no output back during a synchronized update; the view holds its frame.
#[derive(Default)]
struct Unheld;

impl Timeout for Unheld {
    fn set_timeout(&mut self, _: Duration) {}

    fn clear_timeout(&mut self) {}

    fn pending_timeout(&self) -> bool {
        false
    }
}

/// How far a call read: the bytes, and the work they took, one for each byte read and each
/// character drawn, two for one that is not ASCII, and one for each [`CELLS_A_CHARACTER`]
/// cells moved or cleared.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Step {
    pub read: usize,
    pub work: usize,
}

/// The synchronized update the output is in, and since when a start of one was not drawn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Update {
    /// In none, and every one before was drawn.
    #[default]
    None,
    /// In one. `first` is the first start that was not drawn, or the start of this one, and
    /// `drawn` whether the screen was drawn since.
    Open { first: Instant, drawn: bool },
    /// In none, and the screen was not drawn since the one that started then.
    Undrawn { first: Instant },
}

impl Update {
    fn start(&mut self, now: Instant) {
        *self = match *self {
            Update::None => Update::Open {
                first: now,
                drawn: false,
            },
            Update::Undrawn { first } => Update::Open {
                first,
                drawn: false,
            },
            open => open,
        };
    }

    fn end(&mut self) {
        *self = match *self {
            Update::Open {
                first,
                drawn: false,
            } => Update::Undrawn { first },
            Update::Open { drawn: true, .. } => Update::None,
            none => none,
        };
    }

    fn drew(&mut self) {
        *self = match *self {
            Update::Open { first, .. } => Update::Open { first, drawn: true },
            _ => Update::None,
        };
    }

    fn since(self) -> Option<Instant> {
        match self {
            Update::Open { first, .. } => Some(first),
            _ => None,
        }
    }
}

/// A terminal output parser with a fixed bound on what a program can make it and its screen
/// hold. Titles and links never reach the screen, a cell keeps [`ZERO_WIDTH_MAX`] marks, and
/// the rest of a string sequence that is too long is skipped up to its end. One that does not
/// end within [`STRING_BYTES_MAX`] is forgotten and what follows is read afresh. The 8-bit
/// forms start no string here, as the parser takes none of them.
#[derive(Default)]
pub struct Bounded {
    parser: Processor<Unheld>,
    at: At,
    update: Update,
}

impl Bounded {
    /// Feeds all of an output to the screen. Inputs: the terminal and the bytes, cut anywhere.
    pub fn advance<L: EventListener>(&mut self, term: &mut Term<L>, bytes: &[u8]) {
        let step = self.advance_some(term, bytes, usize::MAX, usize::MAX, Instant::now());
        assert_eq!(step.read, bytes.len());
    }

    /// Feeds output to the screen until the work is done, which the last sequence read may
    /// pass. An unfinished character at the end of the bytes waits for the next call. Inputs: the
    /// terminal, the bytes, cut anywhere, the work, the work after which the end of a
    /// synchronized update ends the call too, and the time. Output: how far it read.
    pub fn advance_some<L: EventListener>(
        &mut self,
        term: &mut Term<L>,
        bytes: &[u8],
        most: usize,
        frame: usize,
        now: Instant,
    ) -> Step {
        let mut step = Step::default();
        while step.read < bytes.len() && step.work < most {
            let mut rest = &bytes[step.read..];
            if let At::Dropped(held) = self.at {
                rest = self.skip(held, rest);
            }
            let from = bytes.len() - rest.len();
            let Cut { end, past } = self.at.part(rest);
            let updating = self.updating().is_some();
            let mut kept = Kept {
                term: &mut *term,
                run: None,
                work: from + end - step.read,
                update: self.update,
                now,
            };
            self.parser.advance(&mut kept, &rest[..end]);
            if past && matches!(self.at, At::Osc(_)) {
                self.parser.advance(&mut kept, &[CANCEL]);
            }
            kept.run_out();
            self.update = kept.update;
            step.work = step.work.saturating_add(kept.work);
            step.read = from + end;
            match self.at {
                At::Osc(held) if past => self.at = At::Dropped(held),
                _ if past => self.start_over(),
                _ => {}
            }
            if updating && self.updating().is_none() && step.work >= frame {
                break;
            }
        }
        assert!(step.read <= bytes.len());
        step
    }

    /// Since when the output is inside a synchronized update, whose screen is not whole yet. One
    /// that starts before the screen was drawn counts from the start of the ones before it.
    pub fn updating(&self) -> Option<Instant> {
        self.update.since()
    }

    /// Notes that the screen was drawn as it is now.
    pub fn drew(&mut self) {
        self.update.drew();
    }

    /// Passes over the rest of an OSC that is too long. Inputs: how much of the OSC was read
    /// and the next bytes. Output: the bytes after its end, none while it goes on.
    fn skip<'b>(&mut self, held: usize, bytes: &'b [u8]) -> &'b [u8] {
        let ends = |byte: &u8| matches!(*byte, ESC | BELL | CANCEL | SUBSTITUTE);
        let end = bytes.iter().position(ends).unwrap_or(bytes.len());
        let read = end.min(STRING_BYTES_MAX - held);
        let rest = &bytes[read..];
        if rest.is_empty() {
            self.at = At::Dropped(held + read);
        } else if read < end {
            self.start_over();
        } else {
            self.at = At::Text;
            return if rest[0] == ESC { rest } else { &rest[1..] };
        }
        rest
    }

    /// Ends what the output is in the middle of, as what follows is not its rest: an unfinished
    /// character is shown as unknown, a sequence is forgotten and an update is over. Input: the
    /// terminal.
    pub fn break_off<L: EventListener>(&mut self, term: &mut Term<L>) {
        if matches!(self.at, At::Text) {
            let mut kept = Kept {
                term,
                run: None,
                work: 0,
                update: self.update,
                now: Instant::now(),
            };
            self.parser.advance(&mut kept, &[CANCEL]);
            kept.run_out();
        }
        self.update.end();
        self.start_over();
    }

    /// Forgets the sequence the output is in.
    fn start_over(&mut self) {
        *self = Bounded {
            update: self.update,
            ..Bounded::default()
        };
    }
}

/// The terminal without what the app has no use for and a program could fill memory with,
/// and with the work of what it is asked counted. In insert mode a run of one character is
/// kept until the run ends, so the rest of its line moves once and not once for each.
struct Kept<'a, L> {
    term: &'a mut Term<L>,
    run: Option<(char, usize)>,
    work: usize,
    update: Update,
    now: Instant,
}

impl<L: EventListener> Kept<'_, L> {
    /// Whether the cell a zero-width character would go to has all it may keep.
    fn full(&self) -> bool {
        let grid = self.term.grid();
        let point = grid.cursor.point;
        let back = usize::from(!grid.cursor.input_needs_wrap);
        let row = &grid[point.line];
        let mut column = point.column - back.min(point.column.0);
        if row[column].flags.contains(Flags::WIDE_CHAR_SPACER) {
            column -= 1.min(column.0);
        }
        let marks = row[column].zerowidth().map_or(0, <[char]>::len);
        assert!(marks <= ZERO_WIDTH_MAX);
        marks == ZERO_WIDTH_MAX
    }

    fn worked(&mut self, lines: usize) {
        self.work += lines * self.term.columns() / CELLS_A_CHARACTER;
    }

    /// Draws a printable ASCII character as the terminal does where nothing but its own cell
    /// changes, which is most of all output. Output: whether that was so.
    #[inline]
    fn drawn(&mut self, c: char) -> bool {
        let columns = self.term.columns();
        let grid = self.term.grid_mut();
        let cursor = &grid.cursor;
        let point = cursor.point;
        let next = point.column + 1;
        if c.is_ascii_control()
            || cursor.input_needs_wrap
            || next >= columns
            || cursor.charsets != Charsets::default()
        {
            return false;
        }
        let template = &cursor.template;
        let (fg, bg, flags, extra) = (template.fg, template.bg, template.flags, &template.extra);
        if extra.is_some() {
            return false;
        }
        let cell = grid.cursor_cell();
        if cell
            .flags
            .intersects(Flags::WIDE_CHAR | Flags::WIDE_CHAR_SPACER)
        {
            return false;
        }
        (cell.c, cell.fg, cell.bg, cell.flags, cell.extra) = (c, fg, bg, flags, None);
        grid.cursor.point.column = next;
        true
    }

    /// Counts the work of clearing the screen. A line of history is only freed, which takes a
    /// quarter of the time. Input: whether the history goes too.
    fn cleared(&mut self, history: bool) {
        let kept = if history { self.term.history_size() } else { 0 };
        self.worked(self.term.screen_lines() + kept / 4);
    }

    /// Takes a character in insert mode, which a run of the same one waits for.
    #[cold]
    fn input_moving(&mut self, c: char) {
        match &mut self.run {
            Some((held, count)) if *held == c => *count += 1,
            _ => {
                self.run_out();
                match c.width() {
                    Some(0) if self.full() => {}
                    Some(0) | None => self.term.input(c),
                    Some(_) => self.run = Some((c, 1)),
                }
            }
        }
    }

    #[inline]
    fn run_out(&mut self) {
        if let Some((c, count)) = self.run.take() {
            self.insert(c, count);
        }
    }

    /// Draws a run of one character in insert mode. The lines it fills lose all they held, so
    /// only the line it ends in is moved, by the whole of what the run puts there. Inputs: the
    /// character, one or two cells wide, and how often.
    #[cold]
    fn insert(&mut self, c: char, count: usize) {
        let columns = self.term.columns();
        let width = c.width().unwrap_or(1).max(1);
        let cursor = &self.term.grid().cursor;
        let wraps = self.term.mode().contains(TermMode::LINE_WRAP);
        let here = match cursor.input_needs_wrap {
            true => 0,
            false => (columns - cursor.point.column.0) / width,
        };
        let last = match count > here {
            true if wraps => (count - here - 1) % (columns / width) + 1,
            true => 1,
            false => count,
        };
        assert!(last >= 1 && last <= count && last * width <= columns);
        self.overwrite(c, count - last);
        self.term.input(c);
        if last > 1 {
            self.term.insert_blank((last - 1) * width);
            self.overwrite(c, last - 1);
        }
        self.worked(1 + count * width / columns);
    }

    fn overwrite(&mut self, c: char, count: usize) {
        self.term.unset_mode(NamedMode::Insert.into());
        for _ in 0..count {
            self.term.input(c);
        }
        self.term.set_mode(NamedMode::Insert.into());
    }
}

/// Hands what is asked on to the terminal. The number before a group is how many lines of
/// cells one of its calls may move or clear, `screen` for the whole screen.
macro_rules! passed_on {
    ($($lines:tt { $($name:ident($($arg:ident: $kind:ty),*);)* })*) => {
        $($(#[inline]
        fn $name(&mut self, $($arg: $kind),*) {
            self.run_out();
            passed_on!(@work self $lines);
            self.term.$name($($arg),*);
        })*)*
    };
    (@work $kept:ident 0) => {};
    (@work $kept:ident 1) => { $kept.worked(1) };
    (@work $kept:ident screen) => { $kept.worked($kept.term.screen_lines()) };
}

/// Whether a private mode clears or swaps the screen when it is set or unset.
fn clears(mode: PrivateMode) -> bool {
    matches!(
        mode,
        PrivateMode::Named(
            NamedPrivateMode::ColumnMode | NamedPrivateMode::SwapScreenAndSetRestoreCursor
        )
    )
}

impl<L: EventListener> Handler for Kept<'_, L> {
    #[inline]
    fn input(&mut self, c: char) {
        self.work += 1;
        if self.term.mode().contains(TermMode::INSERT) {
            return self.input_moving(c);
        }
        if c.is_ascii() {
            if !self.drawn(c) {
                self.term.input(c);
            }
        } else {
            self.work += 1;
            if c.width() != Some(0) || !self.full() {
                self.term.input(c);
            }
        }
    }

    fn set_title(&mut self, _: Option<String>) {}

    fn push_title(&mut self) {}

    fn pop_title(&mut self) {}

    fn set_hyperlink(&mut self, _: Option<Hyperlink>) {}

    /// Goes back tab by tab and stops where none is left, however many are asked for.
    fn move_backward_tabs(&mut self, count: u16) {
        self.run_out();
        self.worked(1);
        for _ in 0..count {
            let column = self.term.grid().cursor.point.column;
            self.term.move_backward_tabs(1);
            if self.term.grid().cursor.point.column == column {
                break;
            }
        }
    }

    fn clear_screen(&mut self, mode: ClearMode) {
        self.run_out();
        self.cleared(matches!(mode, ClearMode::Saved));
        self.term.clear_screen(mode);
    }

    fn reset_state(&mut self) {
        self.run_out();
        self.cleared(true);
        self.update.end();
        self.term.reset_state();
    }

    fn set_private_mode(&mut self, mode: PrivateMode) {
        self.run_out();
        if clears(mode) {
            self.worked(self.term.screen_lines());
        }
        if mode == NamedPrivateMode::SyncUpdate.into() {
            self.update.start(self.now);
        }
        self.term.set_private_mode(mode);
    }

    fn unset_private_mode(&mut self, mode: PrivateMode) {
        self.run_out();
        if clears(mode) {
            self.worked(self.term.screen_lines());
        }
        if mode == NamedPrivateMode::SyncUpdate.into() {
            self.update.end();
        }
        self.term.unset_private_mode(mode);
    }

    passed_on! {
        0 {
            set_cursor_style(style: Option<CursorStyle>);
            set_cursor_shape(shape: CursorShape);
            goto(line: i32, column: usize);
            goto_line(line: i32);
            goto_col(column: usize);
            move_up(rows: usize);
            move_down(rows: usize);
            identify_terminal(intermediate: Option<char>);
            device_status(report: usize);
            move_forward(columns: usize);
            move_backward(columns: usize);
            move_down_and_cr(rows: usize);
            move_up_and_cr(rows: usize);
            backspace();
            carriage_return();
            bell();
            substitute();
            set_horizontal_tabstop();
            save_cursor_position();
            restore_cursor_position();
            terminal_attribute(attribute: Attr);
            set_mode(mode: Mode);
            unset_mode(mode: Mode);
            report_mode(mode: Mode);
            report_private_mode(mode: PrivateMode);
            set_scrolling_region(top: usize, bottom: Option<usize>);
            set_keypad_application_mode();
            unset_keypad_application_mode();
            set_active_charset(index: CharsetIndex);
            configure_charset(index: CharsetIndex, charset: StandardCharset);
            set_color(index: usize, color: Rgb);
            dynamic_color_sequence(prefix: String, index: usize, terminator: &str);
            reset_color(index: usize);
            clipboard_store(clipboard: u8, text: &[u8]);
            clipboard_load(clipboard: u8, terminator: &str);
            text_area_size_pixels();
            text_area_size_chars();
            report_keyboard_mode();
            push_keyboard_mode(mode: KeyboardModes);
            pop_keyboard_modes(count: u16);
            set_keyboard_mode(mode: KeyboardModes, how: KeyboardModesApplyBehavior);
            set_modify_other_keys(mode: ModifyOtherKeys);
            report_modify_other_keys();
            set_scp(path: ScpCharPath, update: ScpUpdateMode);
            set_mouse_cursor_icon(icon: CursorIcon);
        }
        1 {
            insert_blank(count: usize);
            put_tab(count: u16);
            linefeed();
            newline();
            reverse_index();
            erase_chars(count: usize);
            delete_chars(count: usize);
            move_forward_tabs(count: u16);
            clear_line(mode: LineClearMode);
            clear_tabs(mode: TabulationClearMode);
            set_tabs(interval: u16);
        }
        screen {
            scroll_up(rows: usize);
            scroll_down(rows: usize);
            insert_blank_lines(count: usize);
            delete_lines(count: usize);
            decaln();
        }
    }
}
