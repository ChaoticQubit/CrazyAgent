//! Go to: every place the client can open, searched by typing. The rules of the desktop
//! shell's `goto.js`.

use std::time::Instant;

use ::ui::Component;

use super::route::Route;
use super::view::Activation;
use super::{App, Item};
use crate::keys::Key;

/// The most matches Go to shows.
const ROWS_MAX: usize = 8;
/// The most characters of a query.
pub(super) const QUERY_MAX: usize = 100;
const PROJECT_PREFIX: &str = "go:project:overview:";

fn place(label: String, pick: Pick) -> Target {
    Target {
        label,
        kind: String::new(),
        pick,
    }
}

/// The open Go to: what was typed, the match the cursor was moved to and the query the hidden
/// page of which serial was last given.
#[derive(Debug, Default)]
pub struct GoTo {
    pub query: String,
    on: Option<Pick>,
    pub(super) asked: Option<(u64, String)>,
}

impl GoTo {
    /// Where the cursor rests among the matches: on the row it was moved to, else on the
    /// first. Input: the matches. Output: the index.
    pub fn at(&self, matches: &[Target]) -> usize {
        let held = self.on.as_ref();
        held.and_then(|on| matches.iter().position(|target| target.pick == *on))
            .unwrap_or(0)
    }
}

/// What choosing a target does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Pick {
    Open(Route),
    NewProject,
    Agent { project: String, id: String },
    File { project: String, path: String },
}

/// One row Go to lists: what it says, what kind of thing it is when that is not a place, and
/// what choosing it does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub label: String,
    pub kind: String,
    pub pick: Pick,
}

pub(super) fn rank(query: &str, label: &str) -> Option<u8> {
    let wanted = query.trim().to_lowercase();
    let text = label.to_lowercase();
    if text.starts_with(&wanted) {
        return Some(0);
    }
    if text.contains(&wanted) {
        return Some(1);
    }
    let mut rest = text.chars();
    wanted
        .chars()
        .filter(|c| !c.is_whitespace())
        .all(|c| rest.any(|at| at == c))
        .then_some(2)
}

impl App {
    /// The projects the drawn sidebar lists, each its id and name.
    fn listed_projects(&self) -> Vec<(String, String)> {
        let nav = |page: &&super::Instance| page.plugin == "projects-ui" && page.page == "nav";
        let Some(page) = self.pages.iter().find(nav) else {
            return Vec::new();
        };
        let nodes = &page.shown.page().nodes;
        let project = |node: &::ui::Node| {
            let Component::ListRow {
                action: Some(action),
                ..
            } = &node.component
            else {
                return None;
            };
            let id = action.id.strip_prefix(PROJECT_PREFIX)?;
            let name = node.children.iter().find_map(|at| {
                match &nodes.get(usize::from(*at))?.component {
                    Component::Text { text, .. } => Some(text.clone()),
                    _ => None,
                }
            })?;
            Some((id.to_owned(), name))
        };
        nodes.iter().filter_map(project).collect()
    }

    /// The matches of the open Go to: at most eight places, best first: a prefix, then text
    /// that contains the query, then text with its letters in order. The running agents and
    /// matching files follow. Output: the targets, none while Go to is closed.
    pub fn go_to_matches(&self) -> Vec<Target> {
        let Some(open) = &self.go_to else {
            return Vec::new();
        };
        let mut all = Vec::new();
        let projects = self.listed_projects();
        for (id, name) in &projects {
            for (item, label, _) in self.project_sections(id) {
                let Item::Tab(tab) = item else { continue };
                let label = match tab.as_str() {
                    "overview" => name.clone(),
                    _ => format!("{name} / {label}"),
                };
                let route = Route::Project {
                    id: id.clone(),
                    tab,
                };
                all.push(place(label, Pick::Open(route)));
            }
        }
        all.push(place("Home".into(), Pick::Open(Route::Home)));
        all.push(place("Metrics".into(), Pick::Open(Route::Metrics)));
        for area in self.places.groups.iter().flat_map(|group| &group.areas) {
            let route = Route::Settings {
                area: area.id.clone(),
            };
            all.push(place(
                format!("Settings / {}", area.label),
                Pick::Open(route),
            ));
        }
        all.push(place("New project".into(), Pick::NewProject));
        let reachable = |target: &Target| match &target.pick {
            Pick::Open(route) => self.switched.lists(Some(route)),
            _ => self.switched.lists(None),
        };
        let mut ranked: Vec<(u8, Target)> = all
            .into_iter()
            .filter(reachable)
            .filter_map(|target| rank(&open.query, &target.label).map(|rank| (rank, target)))
            .collect();
        ranked.sort_by_key(|(rank, _)| *rank);
        let places = ranked.into_iter().take(ROWS_MAX).map(|(_, target)| target);
        places
            .chain(self.found(&open.query, &projects).rows)
            .collect()
    }

    /// What the hidden page says about the rows it found for the typed query.
    pub(super) fn go_to_notes(&self) -> Vec<String> {
        let open = self.go_to.as_ref();
        open.map_or_else(Vec::new, |open| {
            self.found(&open.query, &self.listed_projects()).notes
        })
    }

    /// Opens Go to and places its hidden page.
    pub(super) fn open_go_to(&mut self, now: Instant) {
        self.go_to = Some(GoTo::default());
        self.sync(now);
    }

    fn close_go_to(&mut self, now: Instant) {
        self.go_to = None;
        self.sync(now);
    }

    /// Takes a key while Go to is open. Inputs: the key and when it was typed.
    pub(super) fn go_to_key(&mut self, key: &Key, now: Instant) {
        let mut matches = self.go_to_matches();
        let Some(open) = self.go_to.as_mut() else {
            return;
        };
        let at = open.at(&matches);
        match key {
            Key::Esc | Key::Ctrl('k') => self.close_go_to(now),
            Key::Up | Key::Down => {
                let next = if *key == Key::Up {
                    at.saturating_sub(1)
                } else {
                    (at + 1).min(matches.len().saturating_sub(1))
                };
                open.on = matches.get(next).map(|target| target.pick.clone());
            }
            Key::Backspace => {
                open.query.pop();
                open.on = None;
            }
            Key::Ctrl('u') => {
                open.query.clear();
                open.on = None;
            }
            Key::Char(letter) if open.query.chars().count() < QUERY_MAX => {
                open.query.push(*letter);
                open.on = None;
            }
            Key::Enter if at < matches.len() => {
                let target = matches.swap_remove(at);
                self.close_go_to(now);
                match target.pick {
                    Pick::Open(route) => self.go(route, now),
                    Pick::NewProject => {
                        self.go(Route::Home, now);
                        self.wants_new_project = true;
                    }
                    found => self.open_found(found, now),
                }
            }
            _ => {}
        }
    }

    /// Opens the New project form once Home's projects page has drawn.
    pub(super) fn start_new_project(&mut self, now: Instant) {
        if !self.wants_new_project {
            return;
        }
        if self.route != Route::Home {
            self.wants_new_project = false;
            return;
        }
        let ready = |page: &super::Instance| {
            page.plugin == "projects-ui"
                && page.page == "projects"
                && page.running.is_none()
                && !page.dirty
        };
        let Some(at) = self.pages.iter().position(ready) else {
            return;
        };
        self.wants_new_project = false;
        let action = Activation {
            id: "new:open".into(),
            inputs: serde_json::Map::new(),
        };
        self.act(at, action, now);
    }
}
