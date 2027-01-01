use super::*;
use crate::a11y::Glyph;
use crate::screen::GridSize;
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::Config;
use alacritty_terminal::vte::ansi::Processor;

/// The cells of the rows' frames: 8 by 16 points at twice the scale.
const CELLS: Geometry = Geometry {
    cell: (16.0, 32.0),
    pad: 0.0,
    scale: 2.0,
    top: 0,
};

fn term(columns: usize, lines: usize, bytes: &[u8]) -> Term<Replies> {
    let size = GridSize { columns, lines };
    let mut term = Term::new(Config::default(), &size, Replies::default());
    print(&mut term, bytes);
    term
}

fn print(term: &mut Term<Replies>, bytes: &[u8]) {
    Processor::<alacritty_terminal::vte::ansi::StdSyncHandler>::new().advance(term, bytes);
}

fn select(term: &mut Term<Replies>, from: (i32, usize), to: (i32, usize)) {
    let start = Point::new(Line(from.0), Column(from.1));
    let mut selection = Selection::new(SelectionType::Simple, start, Side::Left);
    selection.update(Point::new(Line(to.0), Column(to.1)), Side::Right);
    term.selection = Some(selection);
}

fn spoken(bytes: &str) -> Spoken {
    Spoken::new(&visible(&term(20, 3, bytes.as_bytes())))
}

/// The size in points of a view that draws every row of a terminal.
fn room(term: &Term<Replies>) -> (f64, f64) {
    (
        term.columns() as f64 * 8.0 + 20.0,
        term.screen_lines() as f64 * 16.0,
    )
}

fn draws(script: &mut Script, term: &Term<Replies>) {
    script.drawn(CELLS, room(term), term);
}

fn told(old: &str, new: &str) -> Vec<(bool, usize, String)> {
    let chars = |text: &str| text.chars().collect::<Vec<_>>();
    let mut text = chars(old);
    let told = changes(&text, &chars(new));
    assert!(told.len() <= 3);
    for change in &told {
        let words = chars(&change.text);
        assert_eq!(words.len(), change.chars);
        let end = change.at + change.chars;
        if change.added {
            text.splice(change.at..change.at, words);
        } else {
            let gone: Vec<char> = text.splice(change.at..end, []).collect();
            assert_eq!(gone, words);
        }
    }
    assert_eq!(text, chars(new), "the changes make the new text of the old");
    let plain = |change: Change| (change.added, change.at, change.text);
    told.into_iter().map(plain).collect()
}

#[test]
fn the_drawn_text_is_given_to_the_accessibility_tree() {
    let mut term = term(10, 3, "a界😀e\u{301}".as_bytes());
    select(&mut term, (0, 1), (0, 4));
    let mut script = Script::default();
    draws(&mut script, &term);
    assert_eq!(script.built(), 0, "no text is built before a tool asks");
    let text = script.read(|| Some(visible(&term))).expect("the text");
    assert_eq!(text.slice(0, usize::MAX), "a界😀e\u{301}\n\n");
    assert_eq!((text.count(), text.caret()), (7, 5));
    assert_eq!(text.selection(), Some((1, 3)));
    assert_eq!(text.slice(1, 3), "界😀");
    assert_eq!(text.character(2), Some('😀'));
    assert_eq!(text.character(7), None);
    assert_eq!(text.at(0, 3), Some(2));
    assert_eq!(text.at(0, 4), Some(2), "the right half of a wide character");
    assert_eq!(text.at(0, 5), Some(3));
    assert_eq!((text.at(3, 0), text.at(0, 10)), (None, None));
    assert_eq!(script.news(), News::default(), "what was read is not told");

    print(&mut term, b"\r\nnext");
    assert_eq!(
        script.read(|| None).expect("a text").count(),
        7,
        "output no frame showed is not read"
    );
    draws(&mut script, &term);
    let news = script.news();
    assert_eq!(
        news.changes,
        [Change {
            added: true,
            at: 6,
            chars: 4,
            text: "next".to_owned()
        }]
    );
    assert_eq!(news.caret, Some(10));
    assert!(!news.selection);
}

#[test]
fn no_text_is_built_kept_or_told_while_no_tool_reads() {
    let mut term = term(20, 3, b"one");
    let mut script = Script::default();
    for _ in 0..50 {
        print(&mut term, b"more\r\n");
        draws(&mut script, &term);
        assert_eq!(script.news(), News::default());
    }
    assert!(!script.is_read());
    assert_eq!(script.built(), 0);
    script.read(|| Some(visible(&term))).expect("the text");
    draws(&mut script, &term);
    draws(&mut script, &term);
    assert!(script.built() <= 2, "frames that show the same build none");
    let built = script.built();
    script.rest();
    print(&mut term, b"more\r\n");
    draws(&mut script, &term);
    assert!(!script.is_read());
    assert_eq!((script.built(), script.news()), (built, News::default()));
}

#[test]
fn a_tool_that_asks_before_a_whole_frame_is_told_of_the_next_one() {
    let term = term(20, 2, b"first");
    let mut script = Script::default();
    assert!(
        script.read(|| Some(visible(&term))).is_none(),
        "nothing was drawn"
    );
    draws(&mut script, &term);
    let news = script.news();
    assert_eq!(news.changes.len(), 1);
    assert_eq!((news.changes[0].at, news.caret), (0, Some(5)));
    assert_eq!(news.changes[0].text, "first\n");
}

#[test]
fn of_many_frames_the_last_is_told_and_no_more_than_the_screen() {
    let mut term = term(20, 4, b"");
    let mut script = Script::default();
    draws(&mut script, &term);
    script.read(|| Some(visible(&term))).expect("the text");
    for line in 0..200 {
        print(&mut term, format!("line {line}\r\n").as_bytes());
        draws(&mut script, &term);
    }
    let news = script.news();
    let added: Vec<_> = news.changes.iter().filter(|change| change.added).collect();
    assert_eq!(added.len(), 1);
    assert_eq!(added[0].text, "line 197\nline 198\nline 199");
    assert_eq!(script.news(), News::default());
}

#[test]
fn output_that_scrolls_is_told_as_the_lines_that_came() {
    assert_eq!(told("same\n$ ", "same\n$ "), []);
    assert_eq!(told("$ l\n\n", "$ ls\n\n"), [(true, 3, "s".to_owned())]);
    assert_eq!(told("$ ls\n", "$ l\n"), [(false, 3, "s".to_owned())]);
    assert_eq!(
        told("one\ntwo\nthree\n$ ", "three\n$ ls\nfile\n$ "),
        [
            (false, 0, "one\ntwo\n".to_owned()),
            (true, 8, "ls\nfile\n$ ".to_owned())
        ]
    );
    assert_eq!(
        told("bar 1\nx\n", "bar 2\nx\n"),
        [(false, 4, "1".to_owned()), (true, 4, "2".to_owned())]
    );
    assert_eq!(told("", "a\n"), [(true, 0, "a\n".to_owned())]);
    assert_eq!(
        told("a😀\n\n", "a😀界\n\n"),
        [(true, 2, "界".to_owned())],
        "an emoji is one character"
    );
    assert_eq!(told("a\n\n\n", "\n\n\n"), [(false, 0, "a".to_owned())]);
}

#[test]
fn a_change_longer_than_a_listener_takes_is_told_by_its_end() {
    let new: Vec<char> = "x"
        .repeat(TOLD_CHARS_MAX)
        .chars()
        .chain("end".chars())
        .collect();
    let told = changes(&[], &new);
    assert_eq!(told.len(), 1);
    assert_eq!((told[0].at, told[0].chars), (3, TOLD_CHARS_MAX));
    assert!(told[0].text.ends_with("xend"));
}

#[test]
fn characters_words_and_lines_are_the_ones_around_an_offset() {
    let text = spoken("$ ls a_b é\r\n界 x");
    assert_eq!(text.slice(0, usize::MAX), "$ ls a_b é\n界 x\n");
    let cases = [
        (0, Part::Character, "$"),
        (11, Part::Character, "界"),
        (15, Part::Character, ""),
        (99, Part::Character, ""),
        (0, Part::WordStart, "$ "),
        (3, Part::WordStart, "ls "),
        (4, Part::WordStart, "ls "),
        (6, Part::WordStart, "a_b "),
        (9, Part::WordStart, "é\n"),
        (3, Part::WordEnd, "$ ls"),
        (4, Part::WordEnd, " a_b"),
        (4, Part::LineStart, "$ ls a_b é\n"),
        (10, Part::LineStart, "$ ls a_b é\n"),
        (12, Part::LineStart, "界 x\n"),
        (15, Part::LineStart, ""),
        (4, Part::LineEnd, "$ ls a_b é"),
        (12, Part::LineEnd, "\n界 x"),
    ];
    for (offset, part, said) in cases {
        let (start, end) = text.around(offset, part);
        assert_eq!(text.slice(start, end), said, "{offset} {part:?}");
    }
    let said = |(start, end)| text.slice(start, end);
    assert_eq!(said(text.before(12, Part::LineStart)), "$ ls a_b é\n");
    assert_eq!(said(text.before(4, Part::LineStart)), "");
    assert_eq!(said(text.before(15, Part::LineStart)), "界 x\n");
    assert_eq!(said(text.after(4, Part::LineStart)), "界 x\n");
    assert_eq!(said(text.after(12, Part::LineStart)), "");
    assert_eq!(said(text.after(3, Part::WordStart)), "a_b ");
    assert_eq!(said(text.before(3, Part::Character)), "l");
}

#[test]
fn the_end_of_a_text_is_on_its_last_line_and_an_empty_one_has_no_parts() {
    let full = Spoken::new(&visible(&term(5, 2, b"a\r\n$ ")));
    assert_eq!(full.slice(0, 9), "a\n$ ");
    assert_eq!(full.caret(), 4);
    assert_eq!(full.around(4, Part::LineStart), (2, 4));
    assert_eq!(full.around(4, Part::Character), (4, 4));
    let none = Spoken::new(&Grid::default());
    let parts = [
        Part::Character,
        Part::WordStart,
        Part::WordEnd,
        Part::LineStart,
        Part::LineEnd,
    ];
    for part in parts {
        assert_eq!(none.around(3, part), (0, 0));
        assert_eq!(
            (none.before(0, part), none.after(0, part)),
            ((0, 0), (0, 0))
        );
    }
    assert_eq!((none.count(), none.caret()), (0, 0));
    assert_eq!((none.cells(0, 1), none.at(0, 0)), (None, None));
}

#[test]
fn a_part_of_the_text_has_the_cells_it_is_drawn_in() {
    let text = spoken("a界😀e\r\nxyz");
    assert_eq!(text.cells(1, 2), Some(((0, 1), (1, 2))));
    assert_eq!(text.cells(2, 3), Some(((0, 3), (1, 2))));
    assert_eq!(text.cells(1, 3), Some(((0, 1), (1, 4))));
    assert_eq!(text.cells(4, 5), Some(((0, 6), (1, 1))), "a line's end");
    assert_eq!(text.cells(3, 7), Some(((0, 0), (2, 6))));
    assert_eq!(text.cells(text.count(), 99), Some(((2, 0), (1, 1))));
    assert_eq!(text.cells(99, 100), None);
    assert_eq!(text.size(), (3, 20));
}

#[test]
fn a_view_that_draws_some_rows_gives_the_text_of_those() {
    let mut term = term(10, 4, b"a\r\nb\r\nc\r\nd");
    select(&mut term, (0, 0), (2, 0));
    let mut script = Script::default();
    let geometry = Geometry { top: 1, ..CELLS };
    script.drawn(geometry, (100.0, 32.0), &term);
    let text = script.read(|| Some(visible(&term))).expect("the text");
    assert_eq!(text.slice(0, 99), "b\nc");
    assert_eq!(text.selection(), Some((0, 3)));
    assert_eq!(text.caret(), 3, "a cursor under the last row");
    assert_eq!(script.geometry(), Some(CELLS));
    let blank = Glyph {
        text: " ".to_owned(),
        spacer: false,
    };
    let grid = Grid {
        rows: vec![vec![blank; 3]; 4],
        columns: 3,
        cursor: Some((2, 1)),
        selection: Some(((3, 0), (3, 1))),
    };
    let kept = clipped(grid, 1, 2);
    assert_eq!((kept.cursor, kept.selection), (Some((1, 1)), None));
}
