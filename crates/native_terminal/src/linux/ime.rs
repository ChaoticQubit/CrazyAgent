use std::time::{Duration, Instant};

use super::super::event::ViewEvent;
use super::super::ime::{Ime, char_cell, text_inputs};
use super::super::screen::Frame;
use super::place::Rect;

/// The widest and tallest cell, in logical pixels, a place is reckoned with.
const CELL_MAX: f64 = 1_000.0;

/// How long an ended method that shows no marked text is left alone before it is heard again. What
/// it commits in answer to the end comes with the end of its marked text or just after.
pub const REST: Duration = Duration::from_secs(1);

/// What one view's input method composes, and where on the page. It hears the method only between
/// `hear` and `end`, so that what a method says as it is told to stop types nothing.
#[derive(Debug, Default)]
pub struct Composer {
    hears: bool,
    clear: Option<Instant>,
    ime: Ime,
    caret: Option<Rect>,
    told: Option<Rect>,
}

impl Composer {
    /// Hears the input method from here on, which was told no place yet.
    pub fn hear(&mut self) {
        self.hears = true;
        self.clear = None;
        self.told = None;
    }

    /// Notes that a method that is not heard shows no marked text of its own. Input: the time now.
    /// Output: whether `REST` begins with it, as it does once after each `end`.
    pub fn cleared(&mut self, now: Instant) -> bool {
        let begins = !self.hears && self.clear.is_none();
        if begins {
            self.clear = Some(now);
        }
        begins
    }

    /// Whether `REST` is over for a method that is not heard. Input: the time now. Output: the
    /// answer.
    pub fn rested(&self, now: Instant) -> bool {
        let since = |clear| now.saturating_duration_since(clear);
        !self.hears && self.clear.is_some_and(|clear| since(clear) >= REST)
    }

    /// Whether the input method is heard. Output: the answer.
    pub fn hears(&self) -> bool {
        self.hears
    }

    /// The marked text. Output: it, or none while nothing is composed.
    pub fn marked(&self) -> Option<&str> {
        self.ime.composing().then(|| self.ime.marked())
    }

    /// Hears the input method no more and drops the marked text with nothing sent. Output: what
    /// the host is told, nothing when no text was marked.
    pub fn end(&mut self) -> Option<ViewEvent> {
        self.hears = false;
        self.clear = None;
        self.ime.cancel().then_some(ViewEvent::Marked)
    }

    /// Shows what the input method composes now. Inputs: the marked text, empty when it is over,
    /// and the characters before its caret. Output: what the host is told, nothing when nothing
    /// changed or the method is not heard.
    pub fn mark(&mut self, text: &str, caret: i32) -> Option<ViewEvent> {
        if !self.hears {
            return None;
        }
        let before = (self.ime.marked().to_owned(), self.ime.selected_range());
        let passed = usize::try_from(caret).unwrap_or(usize::MAX);
        let at = text.chars().take(passed).map(char::len_utf16).sum();
        self.ime.set_marked(text, (at, 0));
        let after = (self.ime.marked(), self.ime.selected_range());
        ((before.0.as_str(), before.1) != after).then_some(ViewEvent::Marked)
    }

    /// What a committed text types, up to `COMMIT_BYTES_MAX`. The marked text stays until the
    /// method changes it. Input: the text. Output: what the host is told, in order, and nothing
    /// while the method is not heard.
    pub fn commit(&self, text: &str) -> Vec<ViewEvent> {
        if !self.hears {
            return Vec::new();
        }
        text_inputs(text).into_iter().map(ViewEvent::Key).collect()
    }

    /// Notes where a frame drew the cursor or the caret of the marked text. A frame with neither
    /// leaves the last place. Inputs: the frame and the size of a cell in logical pixels. Output:
    /// the cell the cursor or the marked text begins in, by its row and column.
    pub fn drawn(&mut self, frame: &Frame, cell: (f64, f64)) -> Option<(usize, usize)> {
        let cursor = frame.cursor.as_ref().map(|at| (at.row, at.column));
        let first = frame.preedit.map(|drawn| (drawn.row, drawn.column));
        let first = first.or(cursor)?;
        let caret = self.ime.selected_range().map_or(0, |(at, _)| at);
        let (row, column) = char_cell(first, frame.preedit, self.ime.cells_before(caret));
        let (w, h) = (cell.0.round(), cell.1.round());
        if (1.0..=CELL_MAX).contains(&w) && (1.0..=CELL_MAX).contains(&h) {
            self.caret = Some(Rect {
                x: (column as f64 * cell.0).round() as i32,
                y: (row as f64 * cell.1).round() as i32,
                w: w as i32,
                h: h as i32,
            });
        }
        Some(first)
    }

    /// Where the input method puts its window, which follows the cursor. Input: the view's box on
    /// the page. Output: the cell on the page, or none when the method knows it, no frame was
    /// drawn yet or the method is not heard.
    pub fn place(&mut self, area: Rect) -> Option<Rect> {
        let caret = self.caret.filter(|_| self.hears)?;
        let place = Rect {
            x: area.x + caret.x.min(area.w - caret.w).max(0),
            y: area.y + caret.y.min(area.h - caret.h).max(0),
            ..caret
        };
        let news = self.told != Some(place);
        self.told = Some(place);
        news.then_some(place)
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::ime::{COMMIT_BYTES_MAX, MARKED_UNITS_MAX, units};
    use super::super::super::pane::{Input, Pane};
    use super::super::super::screen::{self, Preedit};
    use super::super::super::style::Theme;
    use super::*;

    const AREA: Rect = Rect {
        x: 100,
        y: 80,
        w: 400,
        h: 200,
    };

    const CELL: (f64, f64) = (10.0, 20.0);

    fn pane(output: &[u8]) -> Pane {
        let mut pane = Pane::new(true);
        assert!(pane.on_attached(40, 10));
        assert!(pane.on_output(output));
        pane
    }

    fn frame(pane: &Pane, composer: &Composer, lit: bool) -> Frame {
        let term = pane.term().expect("an attached pane");
        screen::frame(term, &Theme::default(), lit, composer.marked())
    }

    fn composer() -> Composer {
        let mut composer = Composer::default();
        composer.hear();
        composer
    }

    fn typed(text: &str) -> ViewEvent {
        ViewEvent::Key(Input::Text(text.as_bytes().to_vec()))
    }

    fn at(x: i32, y: i32) -> Option<Rect> {
        Some(Rect { x, y, w: 10, h: 20 })
    }

    #[test]
    fn marked_text_shows_at_the_cursor_and_is_not_sent() {
        let pane = pane(b"$ ");
        let mut composer = composer();
        assert_eq!(composer.mark("한", 1), Some(ViewEvent::Marked));
        let drawn = Preedit {
            row: 0,
            column: 2,
            cells: 2,
        };
        let shown = frame(&pane, &composer, true);
        assert_eq!(shown.preedit, Some(drawn), "at the cursor");
        assert_eq!(shown.cursor, None);
        assert_eq!(composer.mark("한", 1), None, "nothing changed");
        assert_eq!(composer.mark("한", 0), Some(ViewEvent::Marked), "the caret");
        assert_eq!(composer.mark("", 0), Some(ViewEvent::Marked));
        assert_eq!(composer.marked(), None);
        assert_eq!(frame(&pane, &composer, true).preedit, None);
    }

    #[test]
    fn a_commit_is_typed_once_and_leaves_the_marked_text_to_the_method() {
        let mut composer = composer();
        composer.mark("한그", 2);
        assert_eq!(composer.commit("한"), [typed("한")]);
        assert_eq!(
            composer.marked(),
            Some("한그"),
            "the method says what is left"
        );
        composer.mark("그", 1);
        assert_eq!(composer.marked(), Some("그"));
        assert_eq!(composer.commit(""), []);
        assert_eq!(composer.commit("🎉"), [typed("🎉")], "with nothing marked");
    }

    #[test]
    fn a_method_that_floods_is_held_to_the_limits_of_typed_text() {
        let mut composer = composer();
        composer.mark(&"か".repeat(MARKED_UNITS_MAX + 9), i32::MAX);
        assert_eq!(composer.marked().map(units), Some(MARKED_UNITS_MAX));
        let all = composer.commit(&"a".repeat(COMMIT_BYTES_MAX + 9));
        let bytes = all.iter().map(|event| match event {
            ViewEvent::Key(Input::Text(bytes)) => bytes.len(),
            other => panic!("a commit types text: {other:?}"),
        });
        assert_eq!(bytes.sum::<usize>(), COMMIT_BYTES_MAX);
    }

    #[test]
    fn composing_that_ends_sends_nothing_and_what_comes_late_is_refused() {
        let mut composer = Composer::default();
        assert_eq!(composer.mark("か", 1), None, "a view with no keys");
        assert_eq!(composer.commit("か"), []);
        composer.hear();
        composer.mark("か", 1);
        assert_eq!(composer.end(), Some(ViewEvent::Marked), "the text goes");
        assert_eq!(composer.marked(), None);
        assert_eq!(composer.commit("か"), [], "what a method says as it stops");
        assert_eq!(composer.mark("か", 1), None);
        assert_eq!(composer.end(), None);
        assert!(!composer.hears());
        composer.hear();
        assert!(composer.hears());
        assert_eq!(composer.commit("a"), [typed("a")], "the keys are back");
    }

    #[test]
    fn an_ended_method_is_due_a_while_after_its_own_marked_text_is_gone() {
        let now = Instant::now();
        let (soon, due) = (now + REST - Duration::from_millis(1), now + REST);
        let mut composer = composer();
        assert!(!composer.cleared(now), "a method that is heard");
        assert!(!composer.rested(due));
        composer.mark("か", 1);
        composer.end();
        assert!(!composer.rested(due), "the method still shows its text");
        assert!(composer.cleared(now));
        assert!(!composer.cleared(soon), "the wait goes on from the first");
        assert!(!composer.rested(soon));
        assert!(composer.rested(due));
        composer.end();
        assert!(!composer.rested(due), "another end waits anew");
        assert!(composer.cleared(soon));
        assert!(!composer.rested(due));
        assert!(composer.rested(soon + REST));
        composer.hear();
        assert!(!composer.rested(soon + REST), "it is heard already");
    }

    #[test]
    fn the_methods_window_follows_the_cursor_the_caret_and_the_view() {
        let mut pane = pane(b"$ ");
        let mut composer = composer();
        assert_eq!(composer.place(AREA), None, "nothing was drawn");
        assert_eq!(
            composer.drawn(&frame(&pane, &composer, true), CELL),
            Some((0, 2))
        );
        assert_eq!(composer.place(AREA), at(120, 80));
        assert_eq!(composer.place(AREA), None, "told once");
        composer.mark("かな", 1);
        let shown = frame(&pane, &composer, true);
        assert_eq!(
            composer.drawn(&shown, CELL),
            Some((0, 2)),
            "where it begins"
        );
        assert_eq!(
            composer.place(AREA),
            at(140, 80),
            "after one wide character"
        );
        composer.mark("かな", -1);
        composer.drawn(&shown, CELL);
        assert_eq!(composer.place(AREA), at(160, 80), "no caret: the end");
        let moved = Rect {
            x: 50,
            y: 30,
            ..AREA
        };
        assert_eq!(composer.place(moved), at(110, 30), "the view moved");
        composer.drawn(&shown, (20.0, 40.0));
        let large = Rect {
            x: 170,
            y: 30,
            w: 20,
            h: 40,
        };
        assert_eq!(composer.place(moved), Some(large), "the cells grew");
        assert!(pane.on_output(b"\r\n\n\nabc"));
        composer.drawn(&frame(&pane, &composer, true), CELL);
        assert_eq!(composer.place(AREA), at(170, 140), "the cursor moved");
        composer.drawn(&shown, (20.0, 40.0));
        assert_eq!(composer.place(moved), Some(large));
        composer.mark("", 0);
        assert_eq!(composer.drawn(&frame(&pane, &composer, false), CELL), None);
        assert_eq!(
            composer.place(moved),
            None,
            "a cursor that blinks off stays"
        );
        composer.end();
        assert_eq!(composer.place(AREA), None);
        composer.hear();
        assert_eq!(
            composer.place(moved),
            Some(large),
            "a new start tells it again"
        );
    }

    #[test]
    fn the_methods_window_stays_in_the_view() {
        let pane = pane(b"\x1b[10;40H");
        let mut composer = composer();
        composer.drawn(&frame(&pane, &composer, true), CELL);
        assert_eq!(composer.place(AREA), at(490, 260));
        let small = Rect {
            w: 100,
            h: 50,
            ..AREA
        };
        assert_eq!(composer.place(small), at(190, 110), "a view that shrank");
        let flat = Rect { w: 4, h: 4, ..AREA };
        assert_eq!(composer.place(flat), at(100, 80));
        for broken in [(f64::NAN, 20.0), (0.0, 20.0), (10.0, f64::INFINITY)] {
            composer.drawn(&frame(&pane, &composer, true), broken);
            assert_eq!(composer.place(flat), None, "{broken:?}");
        }
    }
}
