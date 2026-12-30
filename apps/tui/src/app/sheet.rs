//! A question to the owner as a screen of any size shows it: which rows fit, which of them
//! were drawn, and so whether an answer counts yet.

use std::time::{Duration, Instant};

use ratatui::text::Line;

use super::confirm::CONFIRM_DWELL_MS;
use crate::keys::Key;
use crate::text::{styled, wrap};
use crate::theme::{Role, Theme};

/// The narrowest screen a question is drawn whole on.
pub(super) const SHEET_CELLS_MIN: u16 = 20;

/// What a sheet says while a part of it is under the screen's end.
pub(super) const MORE_BELOW: &str = "There is more below. PageDown shows it, PageUp goes back.";
/// What it says once its end is on the screen.
pub(super) const MORE_ABOVE: &str = "There is more above. PageUp goes back.";
/// What it says while a row of it was not drawn yet.
pub(super) const NOT_YET: &str = "You can answer once you have seen all of it.";
/// What it says where its keys have no room.
pub(super) const TOO_SMALL: &str = "Too small to answer. Make this window larger. Esc cancels.";
/// What it says to an answer pressed as soon as its last row was drawn.
pub(super) const TOO_FAST: &str = "Press it once more.";

/// The rows of one question and the keys that answer it.
pub(super) struct Asked {
    pub(super) rows: Vec<Line<'static>>,
    /// How many of the rows, from the first, the owner answers to; the rest is the owner's own
    /// typing.
    pub(super) needed: usize,
    pub(super) keys: &'static str,
}

/// How far the owner has seen one question at one screen size.
#[derive(Default)]
pub(super) struct Sheet {
    size: (u16, u16),
    /// The rows of the last frame: all of them, the first one drawn and how many were.
    total: usize,
    first: usize,
    drawn: usize,
    /// How many rows, from the first, were drawn without a gap.
    seen: usize,
    needed: usize,
    /// When the last row the owner answers to was drawn with the keys under it.
    read: Option<Instant>,
    hasty: bool,
}

fn said(text: &str, role: Role, width: usize, theme: &Theme) -> Vec<Line<'static>> {
    let parts = wrap(text, width).into_iter();
    parts.map(|part| styled(part, role, theme)).collect()
}

/// The width a question is broken to on a screen. Input: the screen's width.
pub(super) fn sheet_width(width: u16) -> usize {
    usize::from(width.max(SHEET_CELLS_MIN))
}

impl Sheet {
    /// Moves by the rows the last frame drew, never past a row that was not drawn. Input: the
    /// key. Output: whether it is one that moves.
    pub(super) fn turn(&mut self, key: &Key) -> bool {
        self.first = match key {
            Key::PageUp => self.first.saturating_sub(self.drawn),
            Key::PageDown => (self.first + self.drawn).min(self.seen),
            _ => return false,
        };
        self.hasty = false;
        true
    }

    /// Whether an answer counts: every row it answers to was drawn at this size, long enough
    /// ago to have been the reason for it. Input: when it was pressed.
    pub(super) fn answers(&mut self, typed: Instant) -> bool {
        let dwell = Duration::from_millis(CONFIRM_DWELL_MS);
        let counts = self.read.is_some_and(|read| typed >= read + dwell);
        self.hasty = self.read.is_some() && !counts;
        counts
    }

    /// Takes the rows after those the owner answered to as new ones.
    pub(super) fn ask_on(&mut self) {
        self.seen = self.seen.min(self.needed);
        self.total = self.seen;
        self.read = None;
        self.hasty = false;
    }

    /// Lays the question out and counts its rows as drawn. Inputs: the screen's size, the
    /// question, the theme and the time. Output: the screen's lines, no more than it has.
    pub(super) fn lay(
        &mut self,
        size: (u16, u16),
        asked: Asked,
        theme: &Theme,
        now: Instant,
    ) -> Vec<Line<'static>> {
        if self.size != size {
            *self = Self {
                size,
                ..Self::default()
            };
        }
        let wide = sheet_width(size.0);
        let height = usize::from(size.1);
        let Asked { rows, needed, keys } = asked;
        assert!(needed <= rows.len());
        let keys = said(keys, Role::Accent, wide, theme);
        let below = said(MORE_BELOW, Role::Warning, wide, theme);
        let not_yet = said(NOT_YET, Role::Warning, wide, theme);
        let whole = rows.len() < height.saturating_sub(keys.len());
        let hint = if whole {
            0
        } else {
            below.len() + not_yet.len()
        };
        let foot = 1 + hint + keys.len();
        let fits = size.0 >= SHEET_CELLS_MIN && height > foot;
        let mut small = said(TOO_SMALL, Role::Warning, wide, theme);
        small.truncate(height / 2);
        let room = height - if fits { foot } else { small.len() };

        let last = rows.len().saturating_sub(room);
        let followed = self.first + self.drawn >= self.total && rows.len() > self.total;
        self.seen = self.seen.min(rows.len());
        self.first = if followed { last } else { self.first.min(last) }.min(self.seen);
        self.total = rows.len();
        self.needed = needed;
        self.drawn = room.min(self.total - self.first);
        self.seen = self.seen.max(self.first + self.drawn);
        if fits && self.seen >= needed {
            self.read.get_or_insert(now);
        } else {
            self.read = None;
        }

        let mut shown: Vec<_> = rows.into_iter().skip(self.first).take(room).collect();
        shown.resize(room, Line::default());
        if !fits {
            shown.extend(small);
            return shown;
        }
        shown.push(match self.hasty {
            true => styled(TOO_FAST, Role::Warning, theme),
            false => Line::default(),
        });
        if !whole {
            let mut says = match self.first + self.drawn >= self.total {
                true => said(MORE_ABOVE, Role::Warning, wide, theme),
                false => below,
            };
            if self.read.is_none() {
                says.extend(not_yet);
            }
            assert!(says.len() <= hint);
            says.resize(hint, Line::default());
            shown.extend(says);
        }
        shown.extend(keys);
        assert!(shown.len() == height);
        shown
    }
}
