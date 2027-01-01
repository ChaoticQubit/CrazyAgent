use std::rc::Rc;

use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::term::Term;

use super::{Geometry, Grid, Marks, Text, build, marks, text_key, visible};
use crate::codec::grid_for;
use crate::pane::{GRID_MAX, Replies};
use crate::screen::char_cells;

/// The most characters one change tells. Of a longer one its end is told, which a program printed
/// last.
pub const TOLD_CHARS_MAX: usize = 16 * 1024;

/// Where the parts of a text that a reader asks for begin: at each character, at each word or line,
/// or at the end of each.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Character,
    WordStart,
    WordEnd,
    LineStart,
    LineEnd,
}

/// The accessibility text of one frame with every offset counted in characters, as ATK counts
/// them: a wide character and an emoji are one each, and so is a mark that joins the one before it.
#[derive(Debug)]
pub struct Spoken {
    text: Text,
    chars: Vec<char>,
    units: Vec<usize>,
    size: (usize, usize),
}

/// Whether a character belongs to a word. Input: the character. Output: the answer.
fn in_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || (!c.is_control() && char_cells(c) == 0)
}

impl Spoken {
    /// Builds the text of a grid. Input: the grid. Output: the text.
    pub fn new(grid: &Grid) -> Spoken {
        let text = build(grid);
        let chars: Vec<char> = text.string.chars().collect();
        let mut units = Vec::with_capacity(chars.len() + 1);
        let mut unit = 0;
        units.push(unit);
        for c in &chars {
            unit += c.len_utf16();
            units.push(unit);
        }
        assert_eq!(unit, text.units());
        Spoken {
            text,
            chars,
            units,
            size: (grid.rows.len(), grid.columns),
        }
    }

    /// The length of the text. Output: its characters.
    pub fn count(&self) -> usize {
        self.chars.len()
    }

    /// The character at an offset. Input: the offset. Output: the character, or none at the end.
    pub fn character(&self, offset: usize) -> Option<char> {
        self.chars.get(offset).copied()
    }

    /// A part of the text. Inputs: its start and end, held to the text. Output: the part, empty for
    /// an end before the start.
    pub fn slice(&self, start: usize, end: usize) -> String {
        let end = end.min(self.count());
        self.chars[start.min(end)..end].iter().collect()
    }

    /// The offset of the cursor, also while it is hidden. Output: the offset.
    pub fn caret(&self) -> usize {
        self.offset(self.text.cursor)
    }

    /// What is selected. Output: its start and end, or none.
    pub fn selection(&self) -> Option<(usize, usize)> {
        let (start, length) = self.text.selection.filter(|(_, length)| *length > 0)?;
        Some((self.offset(start), self.offset(start + length)))
    }

    fn offset(&self, unit: usize) -> usize {
        let offset = self.units.partition_point(|start| *start < unit);
        assert!(offset <= self.count());
        offset
    }

    fn begins(&self, at: usize, part: Part) -> bool {
        let (before, here) = (self.chars[at - 1], self.chars[at]);
        match part {
            Part::Character => true,
            Part::WordStart => before == '\n' || (in_word(here) && !in_word(before)),
            Part::WordEnd => in_word(before) && !in_word(here),
            Part::LineStart => before == '\n',
            Part::LineEnd => here == '\n',
        }
    }

    /// The part of the text an offset is in. At the end of the text it is the last word or line, and
    /// nothing for a character or for a last line with nothing on it. Inputs: the offset and the
    /// part. Output: its start and end.
    pub fn around(&self, offset: usize, part: Part) -> (usize, usize) {
        let count = self.count();
        let mut at = offset.min(count);
        if at == count {
            let blank = self.chars.last().is_none_or(|last| *last == '\n');
            if part == Part::Character || (blank && part != Part::LineEnd) || count == 0 {
                return (count, count);
            }
            at = count - 1;
        }
        let start = (1..=at).rev().find(|at| self.begins(*at, part));
        let end = (at + 1..count).find(|at| self.begins(*at, part));
        let span = (start.unwrap_or(0), end.unwrap_or(count));
        assert!(span.0 <= at && at < span.1);
        span
    }

    /// The part before the one an offset is in. Inputs: the offset and the part. Output: its start
    /// and end, both 0 when there is none.
    pub fn before(&self, offset: usize, part: Part) -> (usize, usize) {
        match self.around(offset, part).0 {
            0 => (0, 0),
            start => self.around(start - 1, part),
        }
    }

    /// The part after the one an offset is in. Inputs: the offset and the part. Output: its start
    /// and end, both the end of the text when there is none.
    pub fn after(&self, offset: usize, part: Part) -> (usize, usize) {
        let count = self.count();
        match self.around(offset, part).1 {
            end if end >= count => (count, count),
            end => self.around(end, part),
        }
    }

    /// The cells around a part of the text. Inputs: its start and end. Output: the first row and
    /// column and how many of each, one cell for a part that shows nothing, or none past the end.
    pub fn cells(&self, start: usize, end: usize) -> Option<((usize, usize), (usize, usize))> {
        let from = *self.units.get(start)?;
        let to = self.units[end.clamp(start, self.count())];
        let mut lines = self.text.lines_of(from, to);
        if lines.is_empty() {
            lines.extend(self.text.cells_for_range((from, 0)));
        }
        let (first, last) = (lines.first()?.0, lines.last()?.0);
        let left = lines.iter().map(|line| line.1).min()?;
        let right = lines.iter().map(|line| line.2).max()?;
        assert!(first <= last && left < right);
        Some(((first, left), (last - first + 1, right - left)))
    }

    /// The offset of the character in a cell. Inputs: the row and the column. Output: the offset,
    /// or none for a cell the frame does not have.
    pub fn at(&self, row: usize, column: usize) -> Option<usize> {
        let inside = row < self.size.0 && column < self.size.1;
        inside.then(|| self.offset(self.text.index_at(row, column)))
    }

    /// The rows and columns of the frame. Output: both.
    pub fn size(&self) -> (usize, usize) {
        self.size
    }
}

/// One change of the text: what was added, or removed, and where.
#[derive(Debug, PartialEq, Eq)]
pub struct Change {
    pub added: bool,
    pub at: usize,
    pub chars: usize,
    pub text: String,
}

impl Change {
    fn of(added: bool, at: usize, text: &[char]) -> Option<Change> {
        let left_out = text.len().saturating_sub(TOLD_CHARS_MAX);
        let told = &text[left_out..];
        (!told.is_empty()).then(|| Change {
            added,
            at: at + left_out,
            chars: told.len(),
            text: told.iter().collect(),
        })
    }
}

/// How many lines left the top of the screen between two texts: as many as leave the most lines
/// with text on them in place, and none when that is no more than stay without. Inputs: the old
/// lines and the new. Output: the count.
fn scrolled(old: &[&[char]], new: &[&[char]]) -> usize {
    let stay = |gone: usize| {
        let same = old[gone..].iter().zip(new).take_while(|(a, b)| a == b);
        same.filter(|(line, _)| line.iter().any(|c| *c != ' '))
            .count()
    };
    let mut best = (stay(0), 0);
    for gone in 1..old.len() {
        let stays = stay(gone);
        if stays > best.0 {
            best = (stays, gone);
        }
    }
    best.1
}

/// What changed from one text to the next, so that a reader says what a program printed and not the
/// whole screen: the lines that scrolled off, then what was removed and what was added in one place.
/// Each `at` counts in the text as the changes before it left it. Inputs: both texts. Output: at
/// most three changes.
fn changes(old: &[char], new: &[char]) -> Vec<Change> {
    let lines = |text: &[char]| -> usize { text.iter().filter(|c| **c == '\n').count() };
    assert!(lines(old) < GRID_MAX && lines(new) < GRID_MAX);
    let before: Vec<&[char]> = old.split(|c| *c == '\n').collect();
    let after: Vec<&[char]> = new.split(|c| *c == '\n').collect();
    let gone = scrolled(&before, &after);
    let head = before[..gone].iter().map(|line| line.len() + 1).sum();
    let (head, old) = old.split_at(head);
    let same = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    let (rest, added) = (&old[same..], &new[same..]);
    let tail = rest.iter().rev().zip(added.iter().rev());
    let tail = tail.take_while(|(a, b)| a == b).count();
    let told = [
        Change::of(false, 0, head),
        Change::of(false, same, &rest[..rest.len() - tail]),
        Change::of(true, same, &added[..added.len() - tail]),
    ];
    told.into_iter().flatten().collect()
}

/// What a listener is told of a frame: the changes of the text, the cursor's offset when it moved,
/// and whether the selection is another.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct News {
    pub changes: Vec<Change>,
    pub caret: Option<usize>,
    pub selection: bool,
}

/// Keeps the rows of a grid that a view draws. Inputs: the grid, the first row and how many.
/// Output: the grid of those rows, with its cursor and selection held to them.
fn clipped(mut grid: Grid, top: usize, shown: usize) -> Grid {
    assert!(shown >= 1 && top + shown <= grid.rows.len());
    let last = (shown - 1, grid.columns - 1);
    grid.rows.drain(..top);
    grid.rows.truncate(shown);
    let kept = top..top + shown;
    grid.cursor = grid
        .cursor
        .filter(|cursor| kept.contains(&cursor.0))
        .map(|(row, column)| (row - top, column));
    grid.selection = grid
        .selection
        .filter(|(start, end)| end.0 >= top && start.0 < kept.end)
        .map(|(start, end)| {
            let start = match start.0.checked_sub(top) {
                Some(row) => (row, start.1),
                None => (0, 0),
            };
            let end = (end.0 - top, end.1);
            (start, if end.0 < shown { end } else { last })
        });
    grid
}

/// What a frame was drawn with, to tell a frame that shows the same from a new one.
type Key = (u64, Marks, Geometry, usize);

/// What assistive tools read of one view and what they were told. Until one reads it, and again
/// once `rest` says that none listens, it builds and keeps no text.
#[derive(Default)]
pub struct Script {
    read: bool,
    frame: Option<(Geometry, usize)>,
    key: Option<Key>,
    seen: Option<Rc<Spoken>>,
    told: Option<Rc<Spoken>>,
    built: usize,
}

impl Script {
    /// Takes the frame a view has just drawn. Inputs: the cell geometry, the view's size in points
    /// and the terminal the frame came from.
    pub fn drawn(&mut self, geometry: Geometry, size: (f64, f64), term: &Term<Replies>) {
        let Geometry {
            cell, scale, top, ..
        } = geometry;
        let cell = (cell.0 / scale, cell.1 / scale);
        let lines = term.screen_lines();
        assert!(top < lines);
        let rows = grid_for(size.0, size.1, cell, GRID_MAX).1.min(lines - top);
        self.frame = Some((geometry, rows));
        if !self.read {
            return;
        }
        let key = (text_key(term), marks(term), geometry, rows);
        if self.key != Some(key) {
            self.see(visible(term));
            self.key = Some(key);
        }
    }

    fn see(&mut self, grid: Grid) {
        let Some((Geometry { top, .. }, rows)) = self.frame else {
            return;
        };
        if top + rows <= grid.rows.len() {
            self.seen = Some(Rc::new(Spoken::new(&clipped(grid, top, rows))));
            self.built += 1;
        }
    }

    /// The text of the last frame for a tool that asks. The first to ask has it built, and is told
    /// of what changes from there on. Input: what gives the screen while it is as that frame showed
    /// it. Output: the text, or none, and then the next frame is told as new.
    pub fn read(&mut self, screen: impl FnOnce() -> Option<Grid>) -> Option<Rc<Spoken>> {
        self.read = true;
        if self.seen.is_none() && self.frame.is_some() {
            if let Some(grid) = screen() {
                self.see(grid);
            }
            self.told.clone_from(&self.seen);
        }
        self.seen.clone()
    }

    /// Whether a tool reads the view. Output: the answer.
    pub fn is_read(&self) -> bool {
        self.read
    }

    /// The cell geometry of the text, whose first row is the first the view draws. Output: it, or
    /// none before a frame.
    pub fn geometry(&self) -> Option<Geometry> {
        self.frame
            .map(|(geometry, _)| Geometry { top: 0, ..geometry })
    }

    /// What changed since the last news: however many frames came meanwhile, the last one wins.
    /// Output: the news, empty when nothing changed.
    pub fn news(&mut self) -> News {
        let Some(seen) = self.seen.clone() else {
            return News::default();
        };
        let told = self.told.replace(Rc::clone(&seen));
        let old = told.as_deref();
        if old.is_some_and(|old| std::ptr::eq(old, &raw const *seen)) {
            return News::default();
        }
        let caret = seen.caret();
        News {
            changes: changes(old.map_or(&[], |old| &old.chars), &seen.chars),
            caret: (old.map(Spoken::caret) != Some(caret)).then_some(caret),
            selection: old.and_then(Spoken::selection) != seen.selection(),
        }
    }

    /// Lets go of the text, as no tool listens any more.
    pub fn rest(&mut self) {
        *self = Script {
            frame: self.frame,
            built: self.built,
            ..Script::default()
        };
    }

    /// The texts built so far. Output: the count.
    #[cfg(test)]
    pub fn built(&self) -> usize {
        self.built
    }
}

#[cfg(test)]
#[path = "spoken_tests.rs"]
mod tests;
