//! Every character a program writes reaches the screen, wherever its output is cut. What must
//! be shown is what the standard library decodes of the uncut output.

#[path = "../src/pane/bound.rs"]
#[allow(dead_code)]
mod bound;

use alacritty_terminal::event::VoidListener;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::term::{Config, Term};
use bound::Bounded;
use std::time::Instant;
use unicode_width::UnicodeWidthChar;

/// The most bytes given to the parser at once, which a longer message is split into.
const PART: usize = 512;

const COLUMNS: usize = 100;
const LINES: usize = 6;

struct Size;

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        LINES
    }

    fn screen_lines(&self) -> usize {
        LINES
    }

    fn columns(&self) -> usize {
        COLUMNS
    }
}

struct Screen {
    term: Term<VoidListener>,
    parser: Bounded,
}

impl Screen {
    fn new() -> Screen {
        Screen {
            term: Term::new(Config::default(), &Size, VoidListener),
            parser: Bounded::default(),
        }
    }

    fn feed(&mut self, bytes: &[u8]) {
        self.parser.advance(&mut self.term, bytes);
    }

    fn text(&self) -> String {
        let top = Line(-(self.term.grid().history_size() as i32));
        let last = Point::new(Line(LINES as i32 - 1), Column(COLUMNS - 1));
        trimmed(&self.term.bounds_to_string(Point::new(top, Column(0)), last))
    }
}

/// The lines without the blanks around them, since a line feed alone keeps the column.
fn trimmed(text: &str) -> String {
    let lines: Vec<&str> = text.trim_end().lines().map(str::trim).collect();
    lines.join("\n")
}

/// What the standard library makes of bytes that no sequence interrupts, without the control
/// characters U+0080 to U+009F, which draw nothing. A lone byte of those values is one too.
fn decoded(bytes: &[u8]) -> String {
    let mut text = String::new();
    for chunk in bytes.utf8_chunks() {
        text.extend(
            chunk
                .valid()
                .chars()
                .filter(|c| *c == '\n' || !c.is_control()),
        );
        if !matches!(chunk.invalid(), [] | [0x80..=0x9f]) {
            text.push(char::REPLACEMENT_CHARACTER);
        }
    }
    text
}

/// The same bytes without a last character that is not finished, which waits for its rest.
fn finished(bytes: &[u8]) -> &[u8] {
    let last = bytes
        .utf8_chunks()
        .last()
        .map_or(&[][..], |chunk| chunk.invalid());
    match std::str::from_utf8(last) {
        Err(error) if error.error_len().is_none() => &bytes[..bytes.len() - last.len()],
        _ => bytes,
    }
}

const TEXTS: [(&str, &[u8]); 9] = [
    ("Russian", "Он не хотел идти\nв дом, но я позвал его.".as_bytes()),
    ("French", "Il a été élevé à être\nréservé à l'école déjà évoquée.".as_bytes()),
    ("Greek", "Η γλώσσα είναι\nζωντανή και όμορφη.".as_bytes()),
    ("Chinese", "模型写下的每个字\n都要显示出来。".as_bytes()),
    (
        "emoji",
        "\u{1f469}\u{200d}\u{1f469}\u{200d}\u{1f467}x\u{1f3f3}\u{fe0f}\u{200d}\u{1f308}\n\u{1f44d}\u{1f3fd}!".as_bytes(),
    ),
    ("marks", "e\u{301}\u{302}o\u{308} \u{5e9}\u{5bc}\u{5c1}\n\u{e01}\u{e34}\u{e48}.".as_bytes()),
    (
        "invalid bytes",
        b"a\xffb\xc3(c\xe2\x82d\xf0\x9f\x98e\xf0\x9f\n\xa0\xa1\xed\xa0\x80\xc0\xafz\x85.",
    ),
    ("line feeds", "é\né\n模\n\u{1f600}\nя\nя\n\nя.".as_bytes()),
    ("one after another", "éa\u{e9}\u{44f}b模c\u{1f600}d\u{e9}".as_bytes()),
];

#[test]
fn output_cut_at_any_byte_shows_every_character() {
    for (name, text) in TEXTS {
        let want = trimmed(&decoded(text));
        for first in 0..=text.len() {
            for second in first..=text.len() {
                let mut screen = Screen::new();
                screen.feed(&text[..first]);
                let begun = decoded(finished(&text[..first]));
                assert_eq!(screen.text(), trimmed(&begun), "{name} up to {first}");
                screen.feed(&text[first..second]);
                screen.feed(&text[second..]);
                assert_eq!(screen.text(), want, "{name} cut at {first} and {second}");
            }
        }
        for each in 1..=4 {
            let mut screen = Screen::new();
            for piece in text.chunks(each) {
                screen.feed(piece);
            }
            assert_eq!(screen.text(), want, "{name} in pieces of {each}");
        }
    }
}

#[test]
fn a_long_message_shows_every_character_wherever_a_part_of_it_ends() {
    for (name, text) in TEXTS {
        let mut long = text.repeat(3 * PART / text.len() + 2);
        long.push(b'.');
        for before in 0..=text.len() {
            let all = [&b"-".repeat(before), long.as_slice()].concat();
            let mut screen = Screen::new();
            screen.feed(&all);
            assert_eq!(
                screen.text(),
                trimmed(&decoded(&all)),
                "{name} after {before}"
            );
        }
    }
}

#[test]
fn a_part_of_a_long_message_ends_between_two_characters() {
    for (name, text) in TEXTS
        .into_iter()
        .filter(|(name, _)| *name != "invalid bytes")
    {
        let long = text.repeat(2 * PART / text.len() + 1);
        for from in 0..4 {
            let bytes = &long[from..];
            let start = bytes
                .iter()
                .take_while(|byte| **byte & 0xc0 == 0x80)
                .count();
            let bytes = &bytes[start..];
            let mut screen = Screen::new();
            let now = Instant::now();
            let step = screen
                .parser
                .advance_some(&mut screen.term, bytes, 1, usize::MAX, now);
            assert!(step.read > PART - 4 && step.read <= PART, "{name}");
            assert!(std::str::from_utf8(&bytes[..step.read]).is_ok(), "{name}");
        }
    }
}

#[test]
fn an_unfinished_character_is_shown_as_unknown_once_something_else_follows() {
    for (cut, held) in [
        ("é", 1),
        ("模", 1),
        ("模", 2),
        ("\u{1f600}", 1),
        ("\u{1f600}", 3),
    ] {
        for (next, shown) in [
            ("x", "\u{fffd}x"),
            ("\nx", "\u{fffd}\nx"),
            ("\x1b[1mx", "\u{fffd}x"),
            ("é", "\u{fffd}é"),
            ("\x1b]0;t\x07x", "\u{fffd}x"),
            ("\x1bcx", "x"),
        ] {
            let mut screen = Screen::new();
            screen.feed(b"ab");
            screen.feed(&cut.as_bytes()[..held]);
            assert_eq!(screen.text(), "ab", "{cut} {held} waits");
            screen.feed(next.as_bytes());
            let want = if next.contains("\x1bc") { "" } else { "ab" };
            assert_eq!(
                screen.text(),
                format!("{want}{shown}"),
                "{cut} {held} {next:?}"
            );
        }
        let mut screen = Screen::new();
        screen.feed(b"ab");
        screen.feed(&cut.as_bytes()[..held]);
        screen.parser.break_off(&mut screen.term);
        assert_eq!(screen.text(), "ab\u{fffd}", "{cut} {held} at the end");
        screen.parser.break_off(&mut screen.term);
        screen.feed(&cut.as_bytes()[..held]);
        screen.feed(&cut.as_bytes()[held..]);
        assert_eq!(screen.text(), format!("ab\u{fffd}{cut}"));
    }
}

/// Numbers that look random and are the same in every run.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 20) as usize % sides
    }
}

#[test]
fn random_output_in_random_messages_shows_every_character() {
    let mut dice = Dice(0x9e37_79b9_7f4a_7c15);
    let mut screen = Screen::new();
    for round in 0..20_000 {
        let mut bytes = b"\x1b[H\x1b[2J\x1b[3J".to_vec();
        let mut want = String::new();
        for _ in 0..1 + dice.roll(4) {
            let mut run = Vec::new();
            for _ in 0..dice.roll(8) {
                let (_, text) = TEXTS[dice.roll(TEXTS.len())];
                let from = dice.roll(text.len());
                run.extend(&text[from..from + dice.roll(text.len() - from) + 1]);
                match dice.roll(8) {
                    0 => run.push(b'\n'),
                    1 => run.push(0x80 | dice.roll(128) as u8),
                    2 => run.extend(b"plain".repeat(dice.roll(80))),
                    _ => {}
                }
            }
            want += &decoded(&run);
            bytes.extend(run);
            bytes.extend(
                [&b"\x1b[31m"[..], b"\x1b(B", b"\x1b]0;\xd0t\x07", b"\x1b[m"][dice.roll(4)],
            );
        }
        let mut rest = bytes.as_slice();
        while !rest.is_empty() {
            let cut = 1 + dice.roll(rest.len().min(700));
            let most = 1 + dice.roll(900);
            let step = screen.parser.advance_some(
                &mut screen.term,
                &rest[..cut],
                most,
                usize::MAX,
                Instant::now(),
            );
            assert!(step.read > 0);
            rest = &rest[step.read..];
        }
        let wide = |text: &str| {
            let zero = |c: char| c != '\n' && c.width() == Some(0);
            trimmed(&text.replace(zero, ""))
        };
        assert_eq!(wide(&screen.text()), wide(&want), "round {round}");
    }
}
