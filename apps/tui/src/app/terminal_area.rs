//! The Settings area this client draws itself: the choices that are this terminal app's own.

use ratatui::text::Line;

use super::view::FOCUS_MARK;
use super::{App, Effect, Item};
use crate::glyphs::Glyphs;
use crate::prefs::Prefs;
use crate::text::{styled, wrap};
use crate::theme::{Colors, Role, Theme};

/// The area's id in the Settings list.
pub const TERMINAL_AREA: &str = "terminal";

/// The area's name in the Settings list.
pub const TERMINAL_TITLE: &str = "Terminal";

const ABOUT: &str = "These choices are kept on this computer for the terminal app alone.";
const SHIFT_ENTER: &str = "Auto asks your terminal to tell Shift-Enter from Enter, so \
    Shift-Enter starts a new line. Off suits a terminal that misreads its keys.";
const UNSAVED: &str = "This choice could not be saved. It holds until you quit.";

/// One choice of the area.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    Colors,
    ShiftEnter,
}

impl App {
    /// The terminal app's choices in force. Output: the choices.
    pub fn prefs(&self) -> Prefs {
        self.prefs
    }

    /// Takes the choices kept from an earlier run. Input: the choices.
    pub(crate) fn kept_prefs(&mut self, prefs: Prefs) {
        self.prefs = prefs;
    }

    /// The last choice could not be saved, or was. Input: which.
    pub(crate) fn prefs_unsaved(&mut self, unsaved: bool) {
        self.unsaved = unsaved;
    }

    /// The controls of the open route that this client draws itself. Output: the items.
    pub(super) fn own_items(&self) -> Vec<Item> {
        match &self.route {
            super::route::Route::Settings { area } if area == TERMINAL_AREA => {
                vec![
                    Item::Choice(Choice::Colors),
                    Item::Choice(Choice::ShiftEnter),
                ]
            }
            _ => Vec::new(),
        }
    }

    /// Moves a choice to its next or earlier value and asks for it to be kept. Inputs: the
    /// choice and the step, one forward or one back.
    pub(super) fn turn_choice(&mut self, choice: Choice, step: isize) {
        match choice {
            Choice::Colors => {
                let count = Colors::ALL.len() as isize;
                let at = Colors::ALL
                    .iter()
                    .position(|(colors, _)| *colors == self.prefs.colors)
                    .unwrap_or(0) as isize;
                let next = (at + step).rem_euclid(count) as usize;
                self.prefs.colors = Colors::ALL[next].0;
            }
            Choice::ShiftEnter => self.prefs.shift_enter = !self.prefs.shift_enter,
        }
        self.effects.push(Effect::Keep(self.prefs));
    }

    /// The area as drawn. Inputs: the width, the theme and the glyphs. Output: its lines.
    pub(super) fn terminal_lines(
        &self,
        width: u16,
        theme: &Theme,
        glyphs: &Glyphs,
    ) -> Vec<Line<'static>> {
        let colors = Colors::ALL
            .iter()
            .find(|(colors, _)| *colors == self.prefs.colors)
            .map_or("", |(_, label)| label);
        let shift = if self.prefs.shift_enter {
            "Auto"
        } else {
            "Off"
        };
        let focused = self.focused();
        let row = |choice: Choice, name: &str, value: &str| {
            let mark = if focused == Some(Item::Choice(choice)) {
                FOCUS_MARK.to_string()
            } else {
                String::new()
            };
            let (left, right) = (glyphs.left, glyphs.right);
            Line::raw(format!("{mark}{name:<13}{left} {value} {right}"))
        };
        let muted = |text: &str| {
            let parts = wrap(text, usize::from(width.max(1)));
            parts
                .into_iter()
                .map(|part| styled(part, Role::Muted, theme))
                .collect::<Vec<_>>()
        };
        let mut lines = vec![styled("Terminal app", Role::Heading, theme)];
        lines.extend(muted(ABOUT));
        lines.push(Line::default());
        lines.push(row(Choice::Colors, "Colors", colors));
        lines.push(row(Choice::ShiftEnter, "Shift-Enter", shift));
        lines.extend(muted(SHIFT_ENTER));
        if self.unsaved {
            lines.extend(
                wrap(UNSAVED, usize::from(width.max(1)))
                    .into_iter()
                    .map(|part| styled(part, Role::Warning, theme)),
            );
        }
        lines
    }
}
