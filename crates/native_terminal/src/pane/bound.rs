use alacritty_terminal::event::EventListener;
use alacritty_terminal::term::Term;
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::vte::ansi::{
    Attr, CharsetIndex, ClearMode, CursorShape, CursorStyle, Handler, Hyperlink, KeyboardModes,
    KeyboardModesApplyBehavior, LineClearMode, Mode, ModifyOtherKeys, PrivateMode, Processor, Rgb,
    ScpCharPath, ScpUpdateMode, StandardCharset, TabulationClearMode, cursor_icon::CursorIcon,
};
use unicode_width::UnicodeWidthChar;

/// The most zero-width characters one cell keeps; more are dropped. The longest cluster of a
/// real script, a Tibetan stack, has 8, and the flag of a region such as Scotland has 6.
pub const ZERO_WIDTH_MAX: usize = 8;

/// How long a string sequence may be before the output that follows is read as text again.
pub const STRING_BYTES_MAX: usize = 4 << 20;

/// The most bytes of one OSC the parser is given. The longest ones with an effect here set
/// colours, 7 in one sequence, and take under 200 bytes.
const OSC_BYTES_MAX: usize = 1 << 10;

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

impl At {
    /// Reads on. Input: the next bytes. Output: where the first byte is that takes a string
    /// past its bound, the state then being at the bytes before it, or none.
    fn past(&mut self, bytes: &[u8]) -> Option<usize> {
        let mut at = 0;
        while at < bytes.len() {
            if matches!(self, At::Text) {
                at += escape_in(&bytes[at..])?;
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
                    return Some(at);
                }
                (At::Osc(held), _) => At::Osc(held + 1),
                (At::Other(held), _) => At::Other(held + 1),
            };
            at += 1;
        }
        None
    }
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

/// A terminal output parser with a fixed bound on what a program can make it and its screen
/// hold. Titles and links never reach the screen, a cell keeps [`ZERO_WIDTH_MAX`] marks, and
/// the rest of a string sequence that is too long is skipped up to its end. One that does not
/// end within [`STRING_BYTES_MAX`] is forgotten and what follows is read afresh. The 8-bit
/// forms start no string here, as the parser takes none of them.
#[derive(Default)]
pub struct Bounded {
    parser: Processor,
    at: At,
}

impl Bounded {
    /// Feeds output to the screen. Inputs: the terminal and the bytes, cut anywhere.
    pub fn advance<L: EventListener>(&mut self, term: &mut Term<L>, mut bytes: &[u8]) {
        let mut kept = Kept(term);
        loop {
            if let At::Dropped(held) = self.at {
                bytes = self.skip(&mut kept, held, bytes);
            }
            let Some(past) = self.at.past(bytes) else {
                return self.parser.advance(&mut kept, bytes);
            };
            self.parser.advance(&mut kept, &bytes[..past]);
            if let At::Osc(held) = self.at {
                self.parser.advance(&mut kept, &[CANCEL]);
                self.at = At::Dropped(held);
            } else {
                self.start_over(&mut kept);
            }
            bytes = &bytes[past..];
        }
    }

    /// Passes over the rest of an OSC that is too long. Inputs: the terminal, how much of the
    /// OSC was read and the next bytes. Output: the bytes after its end, none while it goes on.
    fn skip<'b, L: EventListener>(
        &mut self,
        kept: &mut Kept<'_, L>,
        held: usize,
        bytes: &'b [u8],
    ) -> &'b [u8] {
        let ends = |byte: &u8| matches!(*byte, ESC | BELL | CANCEL | SUBSTITUTE);
        let end = bytes.iter().position(ends).unwrap_or(bytes.len());
        let read = end.min(STRING_BYTES_MAX - held);
        let rest = &bytes[read..];
        if rest.is_empty() {
            self.at = At::Dropped(held + read);
        } else if read < end {
            self.start_over(kept);
        } else {
            self.at = At::Text;
            return if rest[0] == ESC { rest } else { &rest[1..] };
        }
        rest
    }

    /// Forgets the sequence the output is in and shows what a synchronized update held back.
    fn start_over<L: EventListener>(&mut self, kept: &mut Kept<'_, L>) {
        if self.parser.sync_bytes_count() > 0 {
            self.parser.stop_sync(kept);
        }
        *self = Bounded::default();
    }
}

/// The terminal without what the app has no use for and a program could fill memory with.
struct Kept<'a, L>(&'a mut Term<L>);

impl<L: EventListener> Kept<'_, L> {
    /// Whether the cell a zero-width character would go to has all it may keep.
    fn full(&self) -> bool {
        let grid = self.0.grid();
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
}

macro_rules! passed_on {
    ($($name:ident($($arg:ident: $kind:ty),*);)*) => {
        $(#[inline]
        fn $name(&mut self, $($arg: $kind),*) {
            self.0.$name($($arg),*);
        })*
    };
}

impl<L: EventListener> Handler for Kept<'_, L> {
    #[inline]
    fn input(&mut self, c: char) {
        if c.is_ascii() || c.width() != Some(0) || !self.full() {
            self.0.input(c);
        }
    }

    fn set_title(&mut self, _: Option<String>) {}

    fn push_title(&mut self) {}

    fn pop_title(&mut self) {}

    fn set_hyperlink(&mut self, _: Option<Hyperlink>) {}

    passed_on! {
        set_cursor_style(style: Option<CursorStyle>);
        set_cursor_shape(shape: CursorShape);
        goto(line: i32, column: usize);
        goto_line(line: i32);
        goto_col(column: usize);
        insert_blank(count: usize);
        move_up(rows: usize);
        move_down(rows: usize);
        identify_terminal(intermediate: Option<char>);
        device_status(report: usize);
        move_forward(columns: usize);
        move_backward(columns: usize);
        move_down_and_cr(rows: usize);
        move_up_and_cr(rows: usize);
        put_tab(count: u16);
        backspace();
        carriage_return();
        linefeed();
        bell();
        substitute();
        newline();
        set_horizontal_tabstop();
        scroll_up(rows: usize);
        scroll_down(rows: usize);
        insert_blank_lines(count: usize);
        delete_lines(count: usize);
        erase_chars(count: usize);
        delete_chars(count: usize);
        move_backward_tabs(count: u16);
        move_forward_tabs(count: u16);
        save_cursor_position();
        restore_cursor_position();
        clear_line(mode: LineClearMode);
        clear_screen(mode: ClearMode);
        clear_tabs(mode: TabulationClearMode);
        set_tabs(interval: u16);
        reset_state();
        reverse_index();
        terminal_attribute(attribute: Attr);
        set_mode(mode: Mode);
        unset_mode(mode: Mode);
        report_mode(mode: Mode);
        set_private_mode(mode: PrivateMode);
        unset_private_mode(mode: PrivateMode);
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
        decaln();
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
}
