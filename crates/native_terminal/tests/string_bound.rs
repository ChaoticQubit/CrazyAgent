//! What a program can make the terminal hold through its output, and that nothing else of the
//! output is lost to those bounds.

#[path = "../src/pane/bound.rs"]
mod bound;

use alacritty_terminal::event::{Event, EventListener};
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::term::color::COUNT;
use alacritty_terminal::term::{Config, Osc52, Term};
use alacritty_terminal::vte::ansi::{Processor, StdSyncHandler};
use bound::{Bounded, STRING_BYTES_MAX, ZERO_WIDTH_MAX};
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);
static ALONE: Mutex<()> = Mutex::new(());

struct Counted;

// SAFETY: every call goes to the system allocator unchanged; only sizes are counted.
unsafe impl GlobalAlloc for Counted {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let live = LIVE.fetch_add(layout.size(), Ordering::SeqCst) + layout.size();
        PEAK.fetch_max(live, Ordering::SeqCst);
        // SAFETY: the caller's layout is passed on.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, at: *mut u8, layout: Layout) {
        LIVE.fetch_sub(layout.size(), Ordering::SeqCst);
        // SAFETY: `at` came from `alloc` above with this layout.
        unsafe { System.dealloc(at, layout) }
    }
}

#[global_allocator]
static HEAP: Counted = Counted;

/// The memory all but the test itself may take on top of what a pane starts with.
const SMALL: usize = 64 << 10;
const COLUMNS: usize = 40;

struct Size;

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        6
    }

    fn screen_lines(&self) -> usize {
        6
    }

    fn columns(&self) -> usize {
        COLUMNS
    }
}

/// Six lines of so many columns.
struct Wide(usize);

impl Dimensions for Wide {
    fn total_lines(&self) -> usize {
        6
    }

    fn screen_lines(&self) -> usize {
        6
    }

    fn columns(&self) -> usize {
        self.0
    }
}

#[derive(Clone, Default)]
struct Told(Arc<Mutex<Vec<String>>>);

impl EventListener for Told {
    fn send_event(&self, event: Event) {
        if !matches!(event, Event::Title(_) | Event::ResetTitle) {
            self.0.lock().unwrap().push(format!("{event:?}"));
        }
    }
}

struct Screen {
    term: Term<Told>,
    parser: Bounded,
    start: usize,
    _alone: MutexGuard<'static, ()>,
}

/// A screen of the default settings, with the memory counted from here on.
fn screen() -> Screen {
    let alone = ALONE.lock().unwrap_or_else(PoisonError::into_inner);
    let term = Term::new(Config::default(), &Size, Told::default());
    let parser = Bounded::default();
    let start = LIVE.load(Ordering::SeqCst);
    PEAK.store(start, Ordering::SeqCst);
    Screen {
        term,
        parser,
        start,
        _alone: alone,
    }
}

impl Screen {
    fn feed(&mut self, bytes: &[u8]) {
        self.parser.advance(&mut self.term, bytes);
    }

    fn fill(&mut self, byte: u8, bytes: usize, read: usize) {
        let part = vec![byte; read];
        for _ in 0..bytes / read {
            self.feed(&part);
        }
        self.feed(&part[..bytes % read]);
    }

    fn grew(&self) -> usize {
        PEAK.load(Ordering::SeqCst) - self.start
    }

    fn text(&self) -> String {
        let last = Point::new(Line(5), Column(COLUMNS - 1));
        let text = self
            .term
            .bounds_to_string(Point::new(Line(0), Column(0)), last);
        text.trim_end().to_owned()
    }
}

const STRINGS: [(&str, &str); 8] = [
    ("\x1b]0;", "\x07"),
    ("\x1b]52;c;", "\x1b\\"),
    ("\x1b\n]8;;http://", "\x07"),
    ("\x1b[?2026h\x1b]0;", "\x07"),
    ("\x1bP", "\x1b\\"),
    ("\x1bX", "\x1b\\"),
    ("\x1b^", "\x1b\\"),
    ("\x1b_", "\x1b\\"),
];

#[test]
fn a_string_that_never_ends_is_dropped_and_the_output_goes_on() {
    for read in [7, 1 << 16] {
        for (open, end) in STRINGS {
            let mut screen = screen();
            screen.feed(open.as_bytes());
            screen.fill(b'a', STRING_BYTES_MAX - 200, read);
            assert_eq!(screen.text(), "", "{open:?} is not drawn");
            assert!(screen.grew() < 4 << 20, "{open:?} {}", screen.grew());
            screen.fill(b'a', 1 << 17, read);
            screen.feed(format!("{end}after").as_bytes());
            assert!(screen.text().ends_with("aafter"), "{open:?} {read}");
        }
    }
}

#[test]
fn a_long_string_that_ends_is_neither_held_nor_drawn() {
    for (open, end) in STRINGS {
        for cancel in [end, "\x18", "\x1a"] {
            for bytes in [1, 1 << 9, 1 << 10, (1 << 10) + 1, 1 << 16, 1 << 21] {
                let mut screen = screen();
                for _ in 0..3 {
                    screen.feed(open.as_bytes());
                    screen.fill(b'a', bytes, bytes.min(1 << 16));
                    screen.feed(cancel.as_bytes());
                }
                screen.feed("after \x1b[1mé\x1b[?2026l".as_bytes());
                let shown = screen.text();
                assert_eq!(shown.trim_start(), "after é", "{open:?} {cancel:?} {bytes}");
                if !open.contains("2026") {
                    assert!(screen.grew() < 2 * SMALL, "{open:?} {}", screen.grew());
                }
            }
        }
    }
}

#[test]
fn plain_output_after_a_whole_sequence_is_all_drawn() {
    for open in [
        "\x1b[m",
        "\x1b(B",
        "\x1b]0;t\x07",
        "\x1bP\x18",
        "\x1b]8;;\x1b\\",
    ] {
        let mut screen = screen();
        screen.feed(open.as_bytes());
        let line = format!("{}\r\n", "a".repeat(COLUMNS - 1));
        for _ in 0..(2 << 20) / line.len() {
            screen.feed(line.as_bytes());
        }
        assert_eq!(screen.term.grid().history_size(), 10_000, "{open:?}");
        assert_eq!(screen.text().len(), 5 * COLUMNS - 1, "{open:?}");
    }
}

#[test]
fn titles_and_their_saved_copies_take_no_memory() {
    for length in [900, 1 << 16, (4 << 20) - 8] {
        let mut screen = screen();
        for number in [0, 1, 2] {
            screen.feed(format!("\x1b]{number};").as_bytes());
            screen.fill(b't', length, length.min(1 << 16));
            screen.feed(b"\x07");
            for save in ["\x1b[22t", "\x1b[22;0t", "\x1b[22;1t", "\x1b[22;2t"] {
                screen.feed(save.repeat(5_000).as_bytes());
            }
            screen.feed("\x1b[23;0t".repeat(9_000).as_bytes());
        }
        assert!(screen.grew() < 3 * SMALL, "{length} {}", screen.grew());
        assert_eq!(screen.text(), "");
    }
}

#[test]
fn links_take_no_memory_and_their_text_is_drawn() {
    let mut screen = screen();
    for at in 0..32 {
        screen.feed(format!("\x1b]8;;http://{at}/").as_bytes());
        screen.fill(b'a', (4 << 20) - 64, 1 << 16);
        screen.feed(b"\x07x");
    }
    assert_eq!(screen.text(), "x".repeat(32));
    for at in 0..5_000 {
        let long = "a".repeat(900);
        screen.feed(format!("\r\x1b]8;id={at};http://{at}/{long}\x1b\\y\x1b]8;;\x07").as_bytes());
    }
    let shown = screen.text();
    assert_eq!(shown, format!("y{}", "x".repeat(31)));
    assert!(screen.grew() < 2 * SMALL, "{}", screen.grew());
}

#[test]
fn marks_on_one_cell_stop_at_their_bound() {
    let wrap = format!("\x1b[1;{COLUMNS}Hz");
    for (at, put, again) in [
        ("one cell", "x", ""),
        ("a cell the cursor comes back to", "x", "\x1b[D\x1b[C"),
        ("a wide cell", "\u{6a21}", ""),
        ("the last cell of a line", wrap.as_str(), ""),
        ("the first cell", "\r", ""),
    ] {
        let mut screen = screen();
        screen.feed(put.as_bytes());
        let marks = format!("{}{again}", "\u{301}".repeat(1 << 10));
        for _ in 0..1 << 14 {
            screen.feed(marks.as_bytes());
        }
        let held = screen.text().chars().filter(|c| *c == '\u{301}').count();
        assert_eq!(held, ZERO_WIDTH_MAX, "{at}");
        assert!(screen.grew() < SMALL, "{at} {}", screen.grew());
        screen.feed(b"\rok");
        assert!(screen.text().starts_with("ok"), "{at}");
    }
}

#[test]
fn the_longest_clusters_of_real_scripts_stay_whole() {
    for cluster in [
        "\u{f67}\u{f90}\u{fb5}\u{fa8}\u{fb3}\u{fba}\u{fbc}\u{fbb}\u{f82}",
        "\u{1f3f4}\u{e0067}\u{e0062}\u{e0065}\u{e006e}\u{e0067}\u{e007f}",
        "\u{5e9}\u{5bc}\u{5c1}\u{5b8}\u{591}\u{5bd}",
        "\u{1ec7}\u{323}\u{302}",
    ] {
        let mut screen = screen();
        screen.feed(cluster.as_bytes());
        assert_eq!(screen.text(), cluster);
    }
}

#[test]
fn a_pane_full_of_marked_cells_stays_under_a_fixed_size_for_each_cell() {
    let mut screen = screen();
    let cell = format!("x{}", "\u{301}".repeat(ZERO_WIDTH_MAX + 2));
    let line = format!("\x1b[4;58;2;1;2;3m{}\r\n", cell.repeat(COLUMNS));
    for _ in 0..10_100 {
        screen.feed(line.as_bytes());
    }
    assert_eq!(screen.term.grid().history_size(), 10_000);
    let each = screen.grew() / (COLUMNS * (10_000 + 6));
    println!("{each} bytes for each cell");
    assert!((80..=160).contains(&each), "{each}");
}

#[test]
fn saved_keyboard_modes_cursors_tabs_and_colours_do_not_add_up() {
    let mut screen = screen();
    for _ in 0..5_000 {
        screen.feed(b"\x1b[>1u\x1b[?1049h\x1b[>5u\x1b7\x1b[s\x1bH\x1b[?1049l");
        screen.feed(b"\x1b]4;1;rgb:ff/00/00\x07\x1b]104\x07\x1b[?1h\x1b[?2004h");
    }
    assert!(screen.grew() < SMALL, "{}", screen.grew());
}

/// The time the terminal takes for one sequence, the best of a few.
fn cost(before: &str, sequence: &str) -> Duration {
    let columns = 1_000;
    let mut term = Term::new(Config::default(), &Wide(columns), Told::default());
    let mut parser = Bounded::default();
    parser.advance(&mut term, "x".repeat(columns * 6).as_bytes());
    let mut best = Duration::MAX;
    for _ in 0..5 {
        parser.advance(&mut term, before.as_bytes());
        let start = Instant::now();
        parser.advance(&mut term, sequence.as_bytes());
        best = best.min(start.elapsed());
    }
    best
}

/// How often both times are taken before a sequence counts as longer than what it draws: another
/// program on a busy computer slows one of the two down now and then.
const TRIES: usize = 10;

#[test]
fn a_short_sequence_costs_no_more_than_the_characters_it_draws() {
    let _alone = ALONE.lock().unwrap_or_else(PoisonError::into_inner);
    for (before, sequence) in [
        ("\x1b[4ha", "\x1b[65535b"),
        ("\x1b[4h\u{6a21}", "\x1b[65535b"),
        ("\x1b[3g\x1b[999C", "\x1b[65535Z"),
        ("\x1b[3g\r", "\x1b[65535I"),
    ] {
        let mut seen = Vec::new();
        let short = (0..TRIES).any(|_| {
            let (drawn, cost) = (cost("a", "\x1b[65535b"), cost(before, sequence));
            seen.push((cost, drawn));
            cost < 4 * drawn
        });
        println!("{before:?} {sequence:?} {seen:?}");
        assert!(short, "{before:?} {sequence:?} {seen:?}");
    }
}

#[test]
fn an_update_lasts_from_its_first_start_to_its_end_or_a_reset() {
    let mut screen = screen();
    for end in ["\x1b[?2026l", "\x1bc"] {
        assert_eq!(screen.parser.updating(), None);
        screen.feed(b"\x1b[?2026hab");
        let since = screen.parser.updating();
        assert!(since.is_some());
        screen.feed(b"\x1b[?2026hcd");
        assert_eq!(screen.parser.updating(), since);
        assert!(screen.text().ends_with("abcd"), "{}", screen.text());
        screen.feed(end.as_bytes());
    }
    assert_eq!(screen.parser.updating(), None);
}

#[test]
fn an_update_counts_from_the_first_start_that_was_not_drawn() {
    let start = b"\x1b[?2026h";
    for end in ["\x1b[?2026l", "\x1bc", "lost"] {
        let mut screen = screen();
        let end = |screen: &mut Screen| match end {
            "lost" => screen.parser.break_off(&mut screen.term),
            end => screen.feed(end.as_bytes()),
        };
        screen.feed(start);
        let first = screen.parser.updating();
        end(&mut screen);
        assert_eq!(screen.parser.updating(), None);
        screen.feed(start);
        assert_eq!(screen.parser.updating(), first, "nothing was drawn");
        screen.parser.drew();
        screen.feed(start);
        assert_eq!(screen.parser.updating(), first, "it goes on");
        end(&mut screen);
        screen.feed(start);
        let second = screen.parser.updating();
        assert!(second > first, "the one before was drawn");
        end(&mut screen);
        screen.parser.drew();
        screen.feed(start);
        assert!(screen.parser.updating() > second, "drawn after its end");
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
fn random_output_read_in_random_shares_does_what_it_does_read_whole() {
    let _alone = ALONE.lock().unwrap_or_else(PoisonError::into_inner);
    let config = Config {
        scrolling_history: 30,
        ..Config::default()
    };
    let narrow = [
        "a",
        "b",
        "~",
        " ",
        "hello",
        "\r",
        "\n",
        "\t",
        "\x08",
        "\x1b[4h",
        "\x1b[4l",
        "\x1b[?7l",
        "\x1b[?7h",
        "\x1b[31m",
        "\x1b[1;4m",
        "\x1b[m",
        "\x1b(0",
        "\x1b(B",
        "\x0e",
        "\x0f",
        "\x1b)0",
        "\x1b[2;4r",
        "\x1b[r",
        "\x1bM",
        "\x1b7",
        "\x1b8",
        "\x1bH",
        "\x1b[3g",
        "\x1b[J",
        "\x1b[1J",
        "\x1b[2J",
        "\x1b[K",
        "\x1b[?1049h",
        "\x1b[?1049l",
        "\x1b#8",
        "\x1b[?6h",
        "\x1b[?6l",
        "\x1b[58;5;9m",
        "\x1bc",
    ];
    let start = Instant::now();
    let wide = ["\u{6a21}", "\u{1f600}", "\u{6a21}\x1b[9b"];
    let mut dice = Dice(0x9e37_79b9_7f4a_7c15);
    for round in 0..3_000 {
        let mut text = String::new();
        let pick_wide = round % 2 == 0;
        for _ in 0..1 + dice.roll(60) {
            let last = [
                'A', 'B', 'C', 'D', 'G', 'L', 'M', 'P', 'S', 'T', 'X', 'Z', '@', 'b',
            ];
            match dice.roll(4) {
                0 => {
                    let count = [0, 1, 2, 3, 7, 39, 40, 41, 77, 300][dice.roll(10)];
                    text += &format!("\x1b[{count}{}", last[dice.roll(last.len())]);
                }
                1 if pick_wide => text += wide[dice.roll(wide.len())],
                _ => text += narrow[dice.roll(narrow.len())],
            }
        }
        if pick_wide {
            text = text.replace("\x1b[4h", "");
        }
        let mut shares = Term::new(config.clone(), &Size, Told::default());
        let mut whole = Term::new(config.clone(), &Size, Told::default());
        Processor::<StdSyncHandler>::new().advance(&mut whole, text.as_bytes());
        let mut parser = Bounded::default();
        let mut rest = text.as_bytes();
        while !rest.is_empty() {
            let cut = 1 + dice.roll(rest.len());
            let most = 1 + dice.roll(50);
            let step = parser.advance_some(&mut shares, &rest[..cut], most, 0, start);
            assert!(step.read > 0 && step.work > 0);
            rest = &rest[step.read..];
        }
        same(&format!("{round} {text:?}"), &shares, &whole);
    }
}

/// Gives both terminals the same output and holds them equal.
fn both(name: &str, parts: [&str; 3], new: &mut Term<Told>, plain: &mut Term<Told>) {
    let mut parser = Bounded::default();
    let mut bare: Processor = Processor::new();
    for part in parts {
        parser.advance(new, part.as_bytes());
        bare.advance(plain, part.as_bytes());
    }
    same(name, new, plain);
}

/// Holds two terminals equal: every line, the cursor, the modes and the colours.
fn same(name: &str, new: &Term<Told>, plain: &Term<Told>) {
    let history = plain.grid().history_size();
    assert_eq!(new.grid().history_size(), history, "{name}");
    let point = |term: &Term<Told>| (term.grid().cursor.point, term.grid().display_offset());
    assert_eq!(point(new), point(plain), "{name}");
    for line in -(history as i32)..6 {
        assert_eq!(new.grid()[Line(line)], plain.grid()[Line(line)], "{name}");
    }
    assert_eq!(new.mode(), plain.mode(), "{name}");
    assert_eq!(new.cursor_style(), plain.cursor_style(), "{name}");
    let colours = |term: &Term<Told>| (0..COUNT).all(|at| term.colors()[at] == plain.colors()[at]);
    assert!(colours(new), "{name}");
}

#[test]
fn every_other_sequence_does_what_it_did() {
    let _alone = ALONE.lock().unwrap_or_else(PoisonError::into_inner);
    let config = Config {
        scrolling_history: 9,
        kitty_keyboard: true,
        osc52: Osc52::CopyPaste,
        ..Config::default()
    };
    let (told, plainly) = (Told::default(), Told::default());
    let mut new = Term::new(config.clone(), &Size, told.clone());
    let mut plain = Term::new(config, &Size, plainly.clone());
    let mut sequences = Vec::new();
    let codes: Vec<String> = (0..=30)
        .chain([
            39, 49, 58, 59, 90, 107, 1000, 1002, 1004, 1006, 1007, 1049, 2004,
        ])
        .map(|code: u32| code.to_string())
        .chain(["", "2;4", "4;2", "4:3", "38;5;9", "48;2;1;2;3", "58;5;9"].map(String::from))
        .collect();
    for between in ["", " ", "$", "!", "\""] {
        for lead in ["", "?", ">", "=", "<"] {
            for code in &codes {
                for last in '@'..='~' {
                    sequences.push(format!("\x1b[{lead}{code}{between}{last}"));
                }
            }
        }
    }
    for between in ["", "(", ")", "*", "+", "#", "%"] {
        for last in ('0'..='~').filter(|c| !"P]X^_[".contains(*c)) {
            sequences.push(format!("\x1b{between}{last}"));
        }
    }
    sequences.extend((0..0x20u8).chain([0x7f]).map(|c| char::from(c).to_string()));
    sequences.extend(
        [
            "é",
            "模型",
            "e\u{301}",
            "\u{200d}",
            "\u{ad}",
            "\u{1f600}\u{fe0f}",
        ]
        .map(String::from),
    );
    for colour in [
        "4;1;rgb:ff/00/00",
        "4;1;?",
        "10;?",
        "10;#ff0000",
        "11;#00ff00",
        "12;?",
        "104",
        "104;1",
        "110",
        "111",
        "112",
        "22;pointer",
        "50;CursorShape=1",
        "52;c;aGk=",
        "52;c;?",
    ] {
        sequences.push(format!("\x1b]{colour}\x07"));
        sequences.push(format!("\x1b]{colour}\x1b\\"));
    }
    sequences.extend(
        [
            "\x1b7\x1b[1;1H\x1b8",
            "\x1b[s\x1b[1;1H\x1b[u",
            "\x1b)0\x0eqx\x0f",
            "\x1b[3g\x1b[?5W\x1b[1;1H\t",
            "\x1b[20h\n\x1b[20l",
        ]
        .map(String::from),
    );
    for sequence in &sequences {
        let name = format!("{sequence:?}");
        let parts = ["ab\r\ncd\te\x1b[2;3Hf", sequence, "gh\x1b[?2026l"];
        both(&name, parts, &mut new, &mut plain);
        let (said, plainly_said) = (told.0.lock().unwrap(), plainly.0.lock().unwrap());
        assert_eq!(*said, *plainly_said, "{name}");
    }
    assert!(sequences.len() > 70_000, "{}", sequences.len());
    assert!(told.0.lock().unwrap().len() > 100);
}
