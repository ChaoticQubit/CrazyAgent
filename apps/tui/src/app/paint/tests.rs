use std::cell::RefCell;
use std::collections::{BTreeSet, VecDeque};
use std::time::{Duration, Instant};

use alacritty_terminal::event::VoidListener;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line as Row};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{Config, Term, TermMode};
use alacritty_terminal::vte::ansi::Processor;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::Line;

use super::*;
use crate::app::screen::{fact, spelled};
use crate::app::sheet::{Asked, Sheet, sheet_width};
use crate::glyphs::UNICODE;
use crate::keys::Key;
use crate::modal::draw_lines;
use crate::theme::{Appearance, Colors, Depth, Theme};

struct Cells(u16, u16);

impl Dimensions for Cells {
    fn total_lines(&self) -> usize {
        usize::from(self.1)
    }
    fn screen_lines(&self) -> usize {
        usize::from(self.1)
    }
    fn columns(&self) -> usize {
        usize::from(self.0)
    }
}

/// How a terminal draws some characters: each is replaced by one of another width.
type Drawn = fn(char) -> char;

const AS_COUNTED: Drawn = |c| c;
const WIDER: Drawn = |c| if matches!(c, 'é' | '─') { '漢' } else { c };
const NARROWER: Drawn = |c| if matches!(c, '漢' | '😀') { 'é' } else { c };
const DROPPED: Drawn = |c| if c == 'α' { '\u{301}' } else { c };

/// A terminal of another width table than the app's.
struct Screen {
    term: Term<VoidListener>,
    parser: Processor,
    drawn: Drawn,
    painter: Painter<Vec<u8>>,
    before: Buffer,
}

impl Screen {
    fn new(width: u16, height: u16, drawn: Drawn) -> Self {
        Self {
            term: Term::new(Config::default(), &Cells(width, height), VoidListener),
            parser: Processor::new(),
            drawn,
            painter: Painter::new(Vec::new()),
            before: Buffer::empty(Rect::new(0, 0, width, height)),
        }
    }

    /// Draws one frame as the app does. Output: the bytes the terminal read.
    fn show(&mut self, lines: &[Line<'static>]) -> String {
        let area = self.before.area;
        let mut next = Buffer::empty(area);
        draw_lines(&mut next, area, lines, &UNICODE);
        let changed = self.before.diff(&next);
        self.painter.draw(changed.into_iter()).unwrap();
        self.before = next;
        let sent = String::from_utf8(std::mem::take(&mut self.painter.out)).unwrap();
        let read: String = sent.chars().map(self.drawn).collect();
        self.parser.advance(&mut self.term, read.as_bytes());
        sent
    }

    /// The plain letters on the screen, row by row.
    fn rows(&self) -> Vec<String> {
        let (width, height) = (self.term.columns(), self.term.screen_lines());
        let grid = self.term.grid();
        (0..height)
            .map(|y| {
                let row = &grid[Row(i32::try_from(y).unwrap())];
                let cells = (0..width).map(|x| &row[Column(x)]);
                let whole = cells.filter(|cell| !cell.flags.contains(Flags::WIDE_CHAR_SPACER));
                plain(whole.map(|cell| cell.c))
            })
            .collect()
    }

    /// The plain letters the app meant to show, row by row.
    fn meant(&self) -> Vec<String> {
        let rows = self
            .before
            .content
            .chunks(usize::from(self.before.area.width));
        rows.map(|row| plain(row.iter().flat_map(|cell| cell.symbol().chars())))
            .collect()
    }
}

fn plain(letters: impl Iterator<Item = char>) -> String {
    letters.filter(char::is_ascii_graphic).collect()
}

fn lines(texts: &[&str]) -> Vec<Line<'static>> {
    let owned = texts.iter().map(|text| (*text).to_owned());
    owned.map(Line::raw).collect()
}

#[test]
fn every_word_of_a_sheet_is_on_the_screen_before_a_yes_counts_whatever_the_widths() {
    let theme = Theme::new(Depth::NoColor, Colors::Dark, Appearance::Dark);
    let words: Vec<String> = (0..120).map(|at| format!("w{at:03}")).collect();
    let text: String = words
        .iter()
        .map(|word| format!("éé─{word}漢α😀éα{word} "))
        .collect();
    for drawn in [AS_COUNTED, WIDER, NARROWER, DROPPED] {
        for (width, height) in [(20, 9), (31, 10), (60, 14), (80, 24), (200, 50)] {
            let mut screen = Screen::new(width, height, drawn);
            let old = "old words ".repeat(20);
            screen.show(&lines(&vec![old.as_str(); usize::from(height)]));
            let (mut sheet, mut now) = (Sheet::default(), Instant::now());
            let mut found = BTreeSet::new();
            for page in 0.. {
                assert!(page < 200, "{width}x{height}");
                let rows = fact("Text", &spelled(&text), sheet_width(width));
                let asked = Asked {
                    needed: rows.len(),
                    rows,
                    keys: "y confirms.",
                };
                let laid = sheet.lay((width, height), asked, &theme, now);
                screen.show(&laid);
                assert_eq!(screen.rows(), screen.meant(), "{width}x{height} at {page}");
                let all = screen.rows().concat();
                found.extend(words.iter().filter(|word| all.contains(*word)).cloned());
                now += Duration::from_secs(1);
                if sheet.answers(now) {
                    break;
                }
                sheet.turn(&Key::PageDown);
            }
            assert_eq!(found.len(), words.len(), "{width}x{height}");
        }
    }
}

#[test]
fn a_letter_that_did_not_change_is_drawn_again_beside_one_that_did() {
    let mut screen = Screen::new(8, 2, WIDER);
    screen.show(&lines(&["a cd", "next"]));
    screen.show(&lines(&["aécd", "next"]));
    assert_eq!(screen.rows(), ["acd", "next"]);
}

#[test]
fn nothing_old_stays_under_a_character_drawn_narrower_or_not_at_all() {
    for (drawn, text) in [(NARROWER, "a漢b"), (DROPPED, "aαb")] {
        let mut screen = Screen::new(8, 1, drawn);
        screen.show(&lines(&["WXYZ"]));
        screen.show(&lines(&[text]));
        assert_eq!(screen.rows(), ["ab"], "{text}");
    }
}

#[test]
fn a_character_too_wide_for_the_last_cell_does_not_reach_the_next_row() {
    let mut screen = Screen::new(6, 3, WIDER);
    screen.show(&lines(&["one", "two", "three"]));
    screen.show(&lines(&["abcdeé", "two", "fghijé"]));
    assert_eq!(screen.rows(), ["abcde", "two", "fghij"]);
}

#[test]
fn lines_wrap_again_after_every_frame() {
    let mut screen = Screen::new(6, 1, AS_COUNTED);
    let sent = screen.show(&lines(&["one"]));
    assert!(sent.starts_with("\u{1b}[?7l"), "{sent:?}");
    assert!(sent.ends_with("\u{1b}[?7h"), "{sent:?}");
    assert!(screen.term.mode().contains(TermMode::LINE_WRAP));
    assert_eq!(screen.show(&lines(&["one"])), "", "nothing changed");
}

#[test]
fn a_terminal_is_asked_how_it_draws_and_no_answer_counts_as_uneven() {
    let asked = |answers: &[Option<(u16, u16)>]| {
        let mut left = answers.iter();
        let mut out = Vec::new();
        let nothing = || Ok(());
        let draws = ask_draws(&mut out, nothing, || {
            let answer = left.next().expect("no more questions than answers");
            answer.ok_or_else(|| io::ErrorKind::TimedOut.into())
        });
        assert!(String::from_utf8(out).unwrap().ends_with("\u{1b}[2J"));
        let Draws { narrow, joined } = draws.unwrap();
        (narrow, joined)
    };
    assert_eq!(asked(&[Some((6, 0)), Some((8, 0))]), (true, true));
    assert_eq!(asked(&[Some((12, 0)), Some((8, 0))]), (false, true));
    assert_eq!(asked(&[Some((6, 0)), Some((14, 0))]), (true, false));
    assert_eq!(asked(&[Some((6, 0)), Some((6, 0))]), (true, false));
    assert_eq!(asked(&[Some((2, 1)), Some((4, 1))]), (false, false));
    assert_eq!(asked(&[None]), (false, false));
}

#[test]
fn a_reply_that_waited_before_the_first_question_is_no_answer() {
    let waiting = RefCell::new(VecDeque::from([(1, 5), (1, 5)]));
    let mut answers = [(6, 0), (8, 0)].into_iter();
    let drop_waiting = || {
        waiting.borrow_mut().clear();
        Ok(())
    };
    let cursor = || {
        let mut waiting = waiting.borrow_mut();
        waiting.extend(answers.next());
        Ok(waiting.pop_front().expect("an answer"))
    };
    let draws = ask_draws(&mut Vec::new(), drop_waiting, cursor).unwrap();
    assert_eq!(draws, Draws::AS_COUNTED);
}

#[cfg(unix)]
#[test]
fn what_waits_in_a_terminals_input_is_dropped_and_what_comes_later_is_read() {
    use std::io::Read as _;
    use std::os::unix::fs::OpenOptionsExt as _;

    use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};
    use rustix::termios::{OptionalActions, tcgetattr, tcsetattr};

    let far = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY).unwrap();
    grantpt(&far).unwrap();
    unlockpt(&far).unwrap();
    let name = ptsname(&far, Vec::new()).unwrap().into_string().unwrap();
    let mut near = std::fs::File::options()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NOCTTY)
        .open(name)
        .unwrap();
    let mut raw = tcgetattr(&near).unwrap();
    raw.make_raw();
    tcsetattr(&near, OptionalActions::Now, &raw).unwrap();
    let mut far = std::fs::File::from(far);
    far.write_all(b"\x1b[5;1R\x1b[5;1R").unwrap();
    drop_waiting_in(&near).unwrap();
    far.write_all(b"\x1b[1;7R").unwrap();
    let mut read = [0; 32];
    let count = near.read(&mut read).unwrap();
    assert_eq!(&read[..count], b"\x1b[1;7R");
}
