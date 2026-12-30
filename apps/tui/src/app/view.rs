//! What the frame holds about one drawn page: the values the user put in its inputs, the
//! controls that take focus and the action each one sends.

use std::collections::{BTreeMap, BTreeSet};

use ::ui::{Action, Component, Needs, Page};

use crate::keys::Key;
use crate::text::seen;
use crate::widgets::TextField;

const FIELD_CHARS_MAX: usize = 16_384;
const WALK_DEPTH_MAX: usize = 64;

pub use crate::text::FOCUS_MARK;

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
    change: Option<Action>,
    pending: bool,
    near: Option<usize>,
}

/// A fold or a menu as the owner left it.
struct Popup {
    name: (String, usize),
    first: bool,
    open: bool,
    menu: bool,
}

/// A pick to send: the input, the value the page showed before it and the change action.
pub struct Pick {
    pub id: String,
    pub was: String,
    pub action: Activation,
}

fn change_of(component: &Component) -> Option<&Action> {
    match component {
        Component::Switch { change, .. }
        | Component::Tabs { change, .. }
        | Component::Select { change, .. }
        | Component::Segmented { change, .. } => change.as_ref(),
        _ => None,
    }
}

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

/// The values held for a page's inputs, by input id.
#[derive(Default)]
pub struct Values {
    held: BTreeMap<String, Held>,
    popups: BTreeMap<u16, Popup>,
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
        Component::RadioGroup {
            id,
            choices,
            selected,
            ..
        } => {
            let picked = selected.and_then(|at| choices.get(usize::from(at)));
            let value = picked.map(|choice| choice.value.clone());
            Some((id, value.unwrap_or_default()))
        }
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
        | Component::RadioGroup { .. }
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
        Component::Menu { .. } | Component::Fold { .. } => {
            found.push(stop);
            if !values.is_open(at) {
                return;
            }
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
    /// the same first value and still offers it. A control with a change action holds only
    /// a pick not yet sent. A fold or a menu stays as it was left while the page draws it
    /// the same. Input: the new page.
    pub fn settle(&mut self, page: &Page) {
        let mut next = BTreeMap::new();
        for node in &page.nodes {
            let Some((id, first)) = input_of(&node.component) else {
                continue;
            };
            let change = change_of(&node.component).cloned();
            let old = self.held.remove(id);
            let old = old.filter(|old| change.is_none() || (old.pending && old.first == first));
            let kept = old.filter(|old| match &node.component {
                Component::Tabs { labels, .. } => {
                    old.value.parse::<usize>().is_ok_and(|at| at < labels.len())
                }
                Component::Select { choices, .. } | Component::Segmented { choices, .. } => {
                    old.first == first && choices.iter().any(|choice| choice.value == old.value)
                }
                Component::RadioGroup { choices, .. } => {
                    let offered = choices.iter().any(|choice| choice.value == old.value);
                    old.first == first && (offered || old.value == first)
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
                    let mut field = TextField::new(FIELD_CHARS_MAX);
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
                    change: None,
                    pending: false,
                    near: None,
                }
            });
            next.insert(id.to_owned(), Held { change, ..held });
        }
        self.held = next;
        self.settle_popups(page);
    }

    fn settle_popups(&mut self, page: &Page) {
        let old: Vec<Popup> = std::mem::take(&mut self.popups).into_values().collect();
        let mut seen: BTreeMap<&str, usize> = BTreeMap::new();
        for (at, node) in page.nodes.iter().enumerate() {
            let (title, first, menu) = match &node.component {
                Component::Menu { label } => (label, false, true),
                Component::Fold { title, open } => (title, *open, false),
                _ => continue,
            };
            let nth = seen.entry(title).or_default();
            let name = (title.clone(), *nth);
            *nth += 1;
            let kept = old
                .iter()
                .find(|old| old.name == name && old.menu == menu && old.first == first);
            let open = kept.map_or(first, |old| old.open);
            let Ok(at) = u16::try_from(at) else {
                continue;
            };
            let popup = Popup {
                name,
                first,
                open,
                menu,
            };
            self.popups.insert(at, popup);
        }
    }

    fn is_open(&self, node: u16) -> bool {
        self.popups.get(&node).is_some_and(|popup| popup.open)
    }

    /// Opens a closed fold or menu and closes an open one. Input: the stop. Output: whether
    /// it is one.
    pub fn toggle(&mut self, stop: Stop) -> bool {
        let popup = self.popups.get_mut(&stop.node);
        popup.map(|popup| popup.open = !popup.open).is_some()
    }

    /// Closes the open menu that holds a node. Inputs: the page and the node. Output: the
    /// menu's stop, none outside an open menu.
    pub fn close_menu(&mut self, page: &Page, node: u16) -> Option<Stop> {
        let (&at, popup) = self
            .popups
            .iter_mut()
            .find(|(at, popup)| popup.menu && popup.open && holds(page, **at, node, 0))?;
        popup.open = false;
        Some(Stop {
            node: at,
            row: None,
        })
    }

    /// Closes every menu the focus is not in. Inputs: the page and the focused node, if it
    /// is on this page.
    pub fn leave_menus(&mut self, page: &Page, focus: Option<u16>) {
        for (&at, popup) in &mut self.popups {
            if popup.menu && !focus.is_some_and(|node| holds(page, at, node, 0)) {
                popup.open = false;
            }
        }
    }

    /// Whether a stop is a control whose pick is sent. Inputs: the page and the stop.
    pub fn saves(&self, page: &Page, stop: Stop) -> bool {
        let node = page.nodes.get(usize::from(stop.node));
        node.is_some_and(|node| change_of(&node.component).is_some())
    }

    /// Whether the control at a stop holds a pick not yet sent. Inputs: the page and the stop.
    pub fn picking(&self, page: &Page, stop: Stop) -> bool {
        let node = page.nodes.get(usize::from(stop.node));
        let held = node
            .and_then(|node| input_of(&node.component))
            .and_then(|(id, _)| self.held.get(id));
        held.is_some_and(|held| held.pending)
    }

    /// Whether any pick is not yet sent.
    pub fn has_pick(&self) -> bool {
        self.held.values().any(|held| held.pending)
    }

    /// Takes the next pick to send and holds its value as the one shown. A pick back on the
    /// shown value is dropped. Output: the pick, none when nothing changed.
    pub fn take_pick(&mut self) -> Option<Pick> {
        loop {
            let (id, held) = self.held.iter_mut().find(|(_, held)| held.pending)?;
            held.pending = false;
            if held.value == held.first {
                continue;
            }
            let id = id.clone();
            let was = std::mem::replace(&mut held.first, held.value.clone());
            let change = held.change.clone()?;
            let action = self.collect(&change);
            return Some(Pick { id, was, action });
        }
    }

    /// Puts an input back on a value. Inputs: the input id and the value.
    pub fn revert(&mut self, id: &str, was: &str) {
        if let Some(held) = self.held.get_mut(id) {
            was.clone_into(&mut held.first);
            was.clone_into(&mut held.value);
            held.pending = false;
        }
    }

    /// Puts every pick not yet sent back on the value the page shows.
    pub fn drop_picks(&mut self) {
        for held in self.held.values_mut().filter(|held| held.pending) {
            held.value.clone_from(&held.first);
            held.pending = false;
        }
    }

    /// The ids of the inputs held. Output: the ids.
    pub fn ids(&self) -> BTreeSet<String> {
        self.held.keys().cloned().collect()
    }

    /// The first drawn field that asks for the focus and is new. Inputs: the page and the
    /// ids held before it was drawn. Output: its stop, or none.
    pub fn asking(&self, page: &Page, before: &BTreeSet<String>) -> Option<Stop> {
        self.stops(page).into_iter().find(|stop| {
            matches!(
                &page.nodes[usize::from(stop.node)].component,
                Component::Field { id, focus: Some(true), .. } if !before.contains(id)
            )
        })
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
        held.pending = held.change.is_some();
        true
    }

    /// The choice of a radio group the cursor is on: where it was moved to, else the picked
    /// one, else the first.
    fn cursor(&self, component: &Component) -> Option<usize> {
        let Component::RadioGroup { id, choices, .. } = component else {
            return None;
        };
        let held = self.held.get(id)?;
        let picked = || choices.iter().position(|choice| choice.value == held.value);
        let moved = held.near.filter(|&at| at < choices.len());
        Some(moved.or_else(picked).unwrap_or(0))
    }

    /// Moves the cursor of a radio group and picks nothing. Inputs: the page, the focused
    /// stop, the step, 1 forward or -1 back, and whether it goes round at the ends. Output:
    /// whether it moved.
    pub fn rove(&mut self, page: &Page, stop: Stop, step: isize, round: bool) -> bool {
        let Some(node) = page.nodes.get(usize::from(stop.node)) else {
            return false;
        };
        let Some(at) = self.cursor(&node.component) else {
            return false;
        };
        let Component::RadioGroup { id, choices, .. } = &node.component else {
            return false;
        };
        let next = at as isize + step;
        let count = choices.len() as isize;
        if !round && !(0..count).contains(&next) {
            return false;
        }
        if let Some(held) = self.held.get_mut(id) {
            held.near = Some(next.rem_euclid(count) as usize);
        }
        true
    }

    /// Picks the choice of a radio group the cursor is on. Inputs: the page and the focused
    /// stop. Output: whether it is a radio group.
    pub fn pick(&mut self, page: &Page, stop: Stop) -> bool {
        let Some(node) = page.nodes.get(usize::from(stop.node)) else {
            return false;
        };
        let at = self.cursor(&node.component);
        if let Component::RadioGroup { id, choices, .. } = &node.component
            && let Some(choice) = at.and_then(|at| choices.get(at))
            && let Some(held) = self.held.get_mut(id)
        {
            held.value.clone_from(&choice.value);
            return true;
        }
        false
    }

    /// Whether a button may be pressed: it needs nothing, or one of the inputs it needs holds
    /// more than blanks or is a switch that is on.
    fn ready(&self, page: &Page, needs: Option<&Needs>) -> bool {
        let given = |wanted: &String| {
            page.nodes.iter().any(|node| match &node.component {
                Component::Switch { id, .. } if id == wanted => self.value(id) == "true",
                other => input_of(other)
                    .is_some_and(|(id, _)| id == wanted && !self.value(id).trim().is_empty()),
            })
        };
        needs.is_none_or(|needs| needs.any.iter().any(given))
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
    /// with its inputs, none for a control that sends none or a button that still waits.
    pub fn press(&self, page: &Page, stop: Stop) -> Option<Activation> {
        let node = page.nodes.get(usize::from(stop.node))?;
        match &node.component {
            Component::Button { action, needs, .. } => self
                .ready(page, needs.as_ref())
                .then(|| self.collect(action)),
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

    /// What a control stands for across draws: the action it presses, the input it holds or
    /// its title. Inputs: the page and the stop. Output: the name, none for no control.
    pub fn stands_for(&self, page: &Page, stop: Stop) -> Option<String> {
        let node = page.nodes.get(usize::from(stop.node))?;
        match &node.component {
            Component::Button { action, .. } => Some(action.id.clone()),
            Component::ListRow { action, .. } | Component::Card { action } => {
                action.as_ref().map(|action| action.id.clone())
            }
            Component::Table { rows, .. } => {
                let row = rows.get(usize::from(stop.row?))?;
                row.action.as_ref().map(|action| action.id.clone())
            }
            Component::Menu { label } | Component::Form { label, .. } => Some(label.clone()),
            Component::Fold { title, .. } => Some(title.clone()),
            other => input_of(other).map(|(id, _)| id.to_owned()),
        }
    }

    /// The submit of the form that holds a stop. Inputs: the page and the stop. Output: the
    /// action, none outside a form.
    pub fn submit(&self, page: &Page, stop: Stop) -> Option<Activation> {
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
                    needs,
                    ..
                } if *key == typed && self.ready(page, needs.as_ref()) => {
                    Some(self.collect(action))
                }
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
            if let Component::Button { needs, .. } = &mut node.component
                && self.ready(page, needs.as_ref())
            {
                *needs = None;
            }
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
                Component::RadioGroup {
                    selected, choices, ..
                } => {
                    let at = choices.iter().position(|choice| choice.value == held.value);
                    *selected = at.and_then(|at| u16::try_from(at).ok());
                }
                _ => {}
            }
        }
        for (&at, popup) in &self.popups {
            let Some(node) = shown.nodes.get_mut(usize::from(at)) else {
                continue;
            };
            if let Component::Menu { label: title } | Component::Fold { title, .. } =
                &mut node.component
            {
                title.push_str(if popup.open { " [-]" } else { " [+]" });
            }
            if !popup.open {
                node.children.clear();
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
        let cursor = self.cursor(&node.component);
        match &mut node.component {
            Component::RadioGroup { choices, .. } => {
                if let Some(choice) = cursor.and_then(|at| choices.get_mut(at)) {
                    choice.label.insert(0, FOCUS_MARK);
                }
            }
            Component::Button { label, .. }
            | Component::Switch { label, .. }
            | Component::Select { label, .. }
            | Component::Segmented { label, .. }
            | Component::Form { label, .. }
            | Component::Menu { label }
            | Component::Fold { title: label, .. } => label.insert(0, FOCUS_MARK),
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
                    let (before, after) = value.split_at(byte);
                    *value = [&seen(before), CURSOR_MARK, &seen(after)].concat();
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
