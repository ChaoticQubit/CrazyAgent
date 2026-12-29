//! What the frame holds about one drawn page: the values the user put in its inputs, the
//! controls that take focus and the action each one sends.

use std::collections::BTreeMap;

use ::ui::{Action, Component, Page};

use crate::keys::Key;
use crate::widgets::TextField;

const FIELD_CHARS_MAX: usize = 16_384;
const WALK_DEPTH_MAX: usize = 64;

/// The mark put on the focused control's text; the screen draws it as a cursor.
pub const FOCUS_MARK: char = '\u{e000}';

/// The mark at the text cursor of the focused field.
const CURSOR_MARK: &str = "\u{2588}";

/// A control of a page that takes focus: a node, and the row of a table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stop {
    pub node: u16,
    pub row: Option<u16>,
}

/// An action to send: its id and the values of the inputs it names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Activation {
    pub id: String,
    pub inputs: serde_json::Map<String, serde_json::Value>,
}

struct Held {
    first: String,
    value: String,
    editor: Option<TextField>,
}

/// The values held for a page's inputs, by input id.
#[derive(Default)]
pub struct Values {
    held: BTreeMap<String, Held>,
}

fn input_of(component: &Component) -> Option<(&str, String)> {
    match component {
        Component::Field { id, value, .. } => Some((id, value.clone())),
        Component::Switch { id, on, .. } => Some((id, on.to_string())),
        Component::Tabs { id, selected, .. } => Some((id, selected.to_string())),
        Component::Select {
            id,
            choices,
            selected,
            ..
        }
        | Component::Segmented {
            id,
            choices,
            selected,
            ..
        } => choices
            .get(usize::from(*selected))
            .map(|choice| (id.as_str(), choice.value.clone())),
        _ => None,
    }
}

fn walk(page: &Page, at: u16, depth: usize, values: &Values, found: &mut Vec<Stop>) {
    let Some(node) = page.nodes.get(usize::from(at)) else {
        return;
    };
    if depth > WALK_DEPTH_MAX {
        return;
    }
    let stop = Stop {
        node: at,
        row: None,
    };
    match &node.component {
        Component::Button { .. }
        | Component::Field { .. }
        | Component::Select { .. }
        | Component::Segmented { .. }
        | Component::Switch { .. }
        | Component::ListRow {
            action: Some(_), ..
        }
        | Component::Card { action: Some(_) } => found.push(stop),
        Component::Table { rows, .. } => {
            let pressable = rows
                .iter()
                .enumerate()
                .filter(|(_, row)| row.action.is_some());
            found.extend(pressable.map(|(row, _)| Stop {
                node: at,
                row: u16::try_from(row).ok(),
            }));
        }
        Component::Tabs { id, .. } => {
            found.push(stop);
            if let Some(&child) = node.children.get(values.tab(id)) {
                walk(page, child, depth + 1, values, found);
            }
            return;
        }
        _ => {}
    }
    for &child in &node.children {
        walk(page, child, depth + 1, values, found);
    }
    if matches!(node.component, Component::Form { .. }) {
        found.push(stop);
    }
}

impl Values {
    /// Keeps what the user typed across a redraw: a held value stays while the page draws
    /// the same first value and still offers it. Input: the new page.
    pub fn settle(&mut self, page: &Page) {
        let mut next = BTreeMap::new();
        for node in &page.nodes {
            let Some((id, first)) = input_of(&node.component) else {
                continue;
            };
            let old = self.held.remove(id);
            let kept = old.filter(|old| match &node.component {
                Component::Tabs { labels, .. } => {
                    old.value.parse::<usize>().is_ok_and(|at| at < labels.len())
                }
                Component::Select { choices, .. } | Component::Segmented { choices, .. } => {
                    old.first == first && choices.iter().any(|choice| choice.value == old.value)
                }
                _ => old.first == first,
            });
            let held = kept.unwrap_or_else(|| {
                let editor = matches!(node.component, Component::Field { .. }).then(|| {
                    let multiline = matches!(
                        node.component,
                        Component::Field {
                            multiline: true,
                            ..
                        }
                    );
                    let mut field = TextField::new("", FIELD_CHARS_MAX);
                    if multiline {
                        field = field.multiline();
                    }
                    field.set(&first);
                    field
                });
                Held {
                    value: first.clone(),
                    first: first.clone(),
                    editor,
                }
            });
            next.insert(id.to_owned(), held);
        }
        self.held = next;
    }

    fn tab(&self, id: &str) -> usize {
        let held = self.held.get(id);
        held.and_then(|held| held.value.parse().ok()).unwrap_or(0)
    }

    /// The held value of an input. Input: its id. Output: the value, empty when unknown.
    pub fn value(&self, id: &str) -> &str {
        self.held.get(id).map_or("", |held| &held.value)
    }

    /// The controls that take focus, in reading order. Input: the page. Output: the stops.
    pub fn stops(&self, page: &Page) -> Vec<Stop> {
        let mut found = Vec::new();
        walk(page, page.root, 0, self, &mut found);
        found
    }

    fn collect(&self, action: &Action) -> Activation {
        let inputs = action.inputs.iter().map(|id| {
            let value = serde_json::Value::from(self.value(id));
            (id.clone(), value)
        });
        Activation {
            id: action.id.clone(),
            inputs: inputs.collect(),
        }
    }

    /// Moves a choice, a switch or a tab strip. Inputs: the page, the focused stop and the
    /// step, 1 forward or -1 back. Output: whether the control is one that moves.
    pub fn turn(&mut self, page: &Page, stop: Stop, step: isize) -> bool {
        let Some(node) = page.nodes.get(usize::from(stop.node)) else {
            return false;
        };
        let offered: Vec<String> = match &node.component {
            Component::Switch { .. } => vec!["false".into(), "true".into()],
            Component::Tabs { labels, .. } => (0..labels.len()).map(|at| at.to_string()).collect(),
            Component::Select { choices, .. } | Component::Segmented { choices, .. } => {
                choices.iter().map(|choice| choice.value.clone()).collect()
            }
            _ => return false,
        };
        let held = input_of(&node.component).and_then(|(id, _)| self.held.get_mut(id));
        let Some(held) = held else {
            return false;
        };
        let count = offered.len().max(1) as isize;
        let at = offered.iter().position(|value| *value == held.value);
        let next = (at.unwrap_or(0) as isize + step).rem_euclid(count) as usize;
        if let Some(value) = offered.get(next) {
            held.value.clone_from(value);
        }
        true
    }

    /// Edits the focused field. Inputs: the page, the focused stop and the key. Output:
    /// whether a field took the key.
    pub fn edit(&mut self, page: &Page, stop: Stop, key: &Key) -> bool {
        let Some(node) = page.nodes.get(usize::from(stop.node)) else {
            return false;
        };
        let Component::Field { id, multiline, .. } = &node.component else {
            return false;
        };
        let Some(held) = self.held.get_mut(id) else {
            return false;
        };
        let Some(editor) = held.editor.as_mut() else {
            return false;
        };
        let taken = match key {
            Key::Paste(text) => {
                let clean: String = text
                    .chars()
                    .map(|c| if c == '\r' || c == '\t' { ' ' } else { c })
                    .filter(|&c| !::ui::is_refused_control(c) && (*multiline || c != '\n'))
                    .collect();
                editor.key(&Key::Paste(clean))
            }
            other => editor.key(other),
        };
        if taken {
            held.value = editor.value().to_owned();
        }
        taken
    }

    /// The action of the focused control. Inputs: the page and the stop. Output: the action
    /// with its inputs, none for a control that sends none.
    pub fn press(&self, page: &Page, stop: Stop) -> Option<Activation> {
        let node = page.nodes.get(usize::from(stop.node))?;
        match &node.component {
            Component::Button { action, .. } => Some(self.collect(action)),
            Component::ListRow { action, .. } | Component::Card { action } => {
                action.as_ref().map(|action| self.collect(action))
            }
            Component::Table { rows, .. } => {
                let row = rows.get(usize::from(stop.row?))?;
                row.action.as_ref().map(|action| self.collect(action))
            }
            Component::Form { submit, .. } => Some(self.collect(submit)),
            _ => None,
        }
    }

    /// The submit of the form that holds a stop. Inputs: the page and the stop. Output: the
    /// action, none outside a form.
    pub fn submit(&self, page: &Page, stop: Stop) -> Option<Activation> {
        fn holds(page: &Page, at: u16, wanted: u16, depth: usize) -> bool {
            let below = page.nodes.get(usize::from(at));
            at == wanted
                || (depth <= WALK_DEPTH_MAX
                    && below.is_some_and(|node| {
                        node.children
                            .iter()
                            .any(|&child| holds(page, child, wanted, depth + 1))
                    }))
        }
        let form = (0..page.nodes.len()).find_map(|at| {
            let at = u16::try_from(at).ok()?;
            match &page.nodes[usize::from(at)].component {
                Component::Form { submit, .. } if holds(page, at, stop.node, 0) => Some(submit),
                _ => None,
            }
        });
        form.map(|submit| self.collect(submit))
    }

    /// The action of the button a shortcut letter names. Inputs: the page and the letter.
    /// Output: the action, or none.
    pub fn shortcut(&self, page: &Page, letter: char) -> Option<Activation> {
        let typed = letter.to_string();
        self.stops(page).into_iter().find_map(|stop| {
            match &page.nodes[usize::from(stop.node)].component {
                Component::Button {
                    key: Some(key),
                    action,
                    ..
                } if *key == typed => Some(self.collect(action)),
                _ => None,
            }
        })
    }

    /// The page as the screen draws it: the held values in its inputs and the focus mark on
    /// the focused control. Inputs: the checked page and the focused stop, if it is here.
    /// Output: the page to draw.
    pub fn shown(&self, page: &Page, focus: Option<Stop>) -> Page {
        let mut shown = page.clone();
        for node in &mut shown.nodes {
            let Some((id, _)) = input_of(&node.component) else {
                continue;
            };
            let Some(held) = self.held.get(id) else {
                continue;
            };
            match &mut node.component {
                Component::Field { value, .. } => value.clone_from(&held.value),
                Component::Switch { on, .. } => *on = held.value == "true",
                Component::Tabs {
                    selected, labels, ..
                } => {
                    let at = held.value.parse::<usize>().ok();
                    if let Some(at) = at.filter(|&at| at < labels.len()) {
                        *selected = at as u16;
                    }
                }
                Component::Select {
                    selected, choices, ..
                }
                | Component::Segmented {
                    selected, choices, ..
                } => {
                    let at = choices.iter().position(|choice| choice.value == held.value);
                    if let Some(at) = at {
                        *selected = at as u16;
                    }
                }
                _ => {}
            }
        }
        if let Some(stop) = focus {
            self.mark(&mut shown, stop);
        }
        shown
    }

    fn mark(&self, page: &mut Page, stop: Stop) {
        let at = usize::from(stop.node);
        let Some(node) = page.nodes.get_mut(at) else {
            return;
        };
        let children = node.children.clone();
        match &mut node.component {
            Component::Button { label, .. }
            | Component::Switch { label, .. }
            | Component::Select { label, .. }
            | Component::Segmented { label, .. }
            | Component::Form { label, .. } => label.insert(0, FOCUS_MARK),
            Component::Field {
                id, label, value, ..
            } => {
                label.insert(0, FOCUS_MARK);
                if let Some(editor) = self.held.get(id).and_then(|held| held.editor.as_ref()) {
                    let cursor = editor.cursor().min(value.chars().count());
                    let byte = value
                        .char_indices()
                        .nth(cursor)
                        .map_or(value.len(), |(byte, _)| byte);
                    value.insert_str(byte, CURSOR_MARK);
                }
            }
            Component::Tabs {
                labels, selected, ..
            } => {
                if let Some(label) = labels.get_mut(usize::from(*selected)) {
                    label.insert(0, FOCUS_MARK);
                }
            }
            Component::Table { rows, .. } => {
                let row = stop.row.and_then(|row| rows.get_mut(usize::from(row)));
                if let Some(cell) = row.and_then(|row| row.cells.first_mut()) {
                    cell.insert(0, FOCUS_MARK);
                }
            }
            _ => {
                mark_first_text(page, &children, 0);
            }
        }
    }
}

/// Puts the focus mark on the first text under a row or card. Inputs: the page, the children
/// and the depth. Output: whether a text took it.
fn mark_first_text(page: &mut Page, children: &[u16], depth: usize) -> bool {
    if depth > WALK_DEPTH_MAX {
        return false;
    }
    for &child in children {
        let Some(node) = page.nodes.get_mut(usize::from(child)) else {
            continue;
        };
        match &mut node.component {
            Component::Heading { text }
            | Component::Text { text, .. }
            | Component::StatusChip { text, .. }
            | Component::Notice { text, .. } => {
                text.insert(0, FOCUS_MARK);
                return true;
            }
            _ => {
                let below = node.children.clone();
                if mark_first_text(page, &below, depth + 1) {
                    return true;
                }
            }
        }
    }
    false
}
