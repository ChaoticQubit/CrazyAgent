use super::{COPY_EMPTY, Replies};
use crate::codec::COPY_BYTES_MAX;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::selection::SelectionRange;
use alacritty_terminal::term::Term;

/// The most cells whose text is kept between two frames, as many as the longest copy has bytes.
const KEPT_CELLS_MAX: usize = COPY_BYTES_MAX;

/// What a copy of the selection takes: always text the last drawn frame had, so that a program
/// cannot put other text under a selection, or under the pointer, without showing it.
#[derive(Debug, Default)]
pub enum Drawn {
    /// The cells are those of the last frame.
    Now,
    /// The cells or the scroll changed since the last frame, which had this text selected.
    Before(Result<String, &'static str>),
    /// The selection was made over cells no frame showed or is of more than `KEPT_CELLS_MAX`, or
    /// no frame was drawn yet. A copy takes nothing until the next frame.
    #[default]
    Unseen,
}

impl Drawn {
    /// Keeps the selected text when the cells are still those of the last frame, and does nothing
    /// after the first change since. Input: the terminal, before its cells or its scroll change.
    pub fn before_change(&mut self, term: &Term<Replies>) {
        if !matches!(self, Drawn::Now) {
            return;
        }
        let range = term.selection.as_ref().and_then(|s| s.to_range(term));
        *self = match range.map(|range| cells(term, range)) {
            None => Drawn::Before(Err(COPY_EMPTY)),
            Some(..=KEPT_CELLS_MAX) => Drawn::Before(selected(term)),
            Some(_) => Drawn::Unseen,
        };
    }

    /// Notes a selection the owner made or changed.
    pub fn picked(&mut self) {
        if !matches!(self, Drawn::Now) {
            *self = Drawn::Unseen;
        }
    }

    /// The selected text a copy takes. Input: the terminal. Output: the text, or a plain code
    /// when there is none or it is over `COPY_BYTES_MAX`.
    pub fn copy(&self, term: &Term<Replies>) -> Result<String, &'static str> {
        match self {
            Drawn::Now => selected(term),
            Drawn::Before(text) => text.clone(),
            Drawn::Unseen => Err(COPY_EMPTY),
        }
    }
}

/// How many cells the rows of a selection have. Inputs: the terminal and the selection. Output:
/// the number.
fn cells(term: &Term<Replies>, range: SelectionRange) -> usize {
    let rows = (range.end.line - range.start.line).0.unsigned_abs() as usize + 1;
    rows * term.columns()
}

fn selected(term: &Term<Replies>) -> Result<String, &'static str> {
    within_bounds(term.selection_to_string())
}

/// The text when a copy can take it. Input: the text, if any. Output: the text, or a plain code
/// when it is blank or over `COPY_BYTES_MAX`.
pub fn within_bounds(text: Option<String>) -> Result<String, &'static str> {
    let text = text.filter(|t| !t.trim().is_empty()).ok_or(COPY_EMPTY)?;
    if text.len() > COPY_BYTES_MAX {
        return Err("native_terminal_copy_too_large");
    }
    assert!(!text.is_empty() && text.len() <= COPY_BYTES_MAX);
    Ok(text)
}
