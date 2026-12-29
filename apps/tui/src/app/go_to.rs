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
const QUERY_MAX: usize = 100;
const PROJECT_PREFIX: &str = "go:project:overview:";

/// The open Go to: what was typed and the match the next Enter opens.
#[derive(Debug, Default)]
pub struct GoTo {
    pub query: String,
    pub selected: usize,
}

/// What choosing a target does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Pick {
    Open(Route),
    NewProject,
}

/// One place Go to lists.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub label: String,
    pub pick: Pick,
}

fn rank(query: &str, label: &str) -> Option<u8> {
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

    /// The matches of the open Go to, best first: a prefix, then text that contains the
    /// query, then text with its letters in order. Output: at most eight targets, none
    /// while Go to is closed.
    pub fn go_to_matches(&self) -> Vec<Target> {
        let Some(open) = &self.go_to else {
            return Vec::new();
        };
        let mut all = Vec::new();
        for (id, name) in self.listed_projects() {
            for (item, label, _) in self.project_sections(&id) {
                let Item::Tab(tab) = item else { continue };
                let label = match tab.as_str() {
                    "overview" => name.clone(),
                    _ => format!("{name} / {label}"),
                };
                let route = Route::Project {
                    id: id.clone(),
                    tab,
                };
                all.push(Target {
                    label,
                    pick: Pick::Open(route),
                });
            }
        }
        all.push(Target {
            label: "Home".into(),
            pick: Pick::Open(Route::Home),
        });
        all.push(Target {
            label: "Metrics".into(),
            pick: Pick::Open(Route::Metrics),
        });
        for area in self.places.groups.iter().flat_map(|group| &group.areas) {
            all.push(Target {
                label: format!("Settings / {}", area.label),
                pick: Pick::Open(Route::Settings {
                    area: area.id.clone(),
                }),
            });
        }
        all.push(Target {
            label: "New project".into(),
            pick: Pick::NewProject,
        });
        let mut ranked: Vec<(u8, Target)> = all
            .into_iter()
            .filter_map(|target| rank(&open.query, &target.label).map(|rank| (rank, target)))
            .collect();
        ranked.sort_by_key(|(rank, _)| *rank);
        ranked
            .into_iter()
            .take(ROWS_MAX)
            .map(|(_, target)| target)
            .collect()
    }

    /// Takes a key while Go to is open. Inputs: the key and when it was typed.
    pub(super) fn go_to_key(&mut self, key: &Key, now: Instant) {
        let count = self.go_to_matches().len();
        let Some(open) = self.go_to.as_mut() else {
            return;
        };
        match key {
            Key::Esc | Key::Ctrl('k') => self.go_to = None,
            Key::Up => open.selected = open.selected.saturating_sub(1),
            Key::Down => open.selected = (open.selected + 1).min(count.saturating_sub(1)),
            Key::Backspace => {
                open.query.pop();
                open.selected = 0;
            }
            Key::Ctrl('u') => *open = GoTo::default(),
            Key::Char(letter) if open.query.chars().count() < QUERY_MAX => {
                open.query.push(*letter);
                open.selected = 0;
            }
            Key::Enter => {
                let selected = open.selected;
                let Some(target) = self.go_to_matches().into_iter().nth(selected) else {
                    return;
                };
                self.go_to = None;
                match target.pick {
                    Pick::Open(route) => self.go(route, now),
                    Pick::NewProject => {
                        self.go(Route::Home, now);
                        self.wants_new_project = true;
                    }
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
