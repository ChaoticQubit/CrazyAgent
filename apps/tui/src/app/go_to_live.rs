//! What Go to finds as it stays open. The `goto` page is placed out of sight and read for the
//! running agents and the files that match what is typed; a chosen one is handed to its
//! project's Agents page. The rules of the desktop shell's `goto-live.js`.

use std::time::Instant;

use ::ui::{Component, Node};
use serde_json::{Map, Value};

use super::go_to::{Pick, QUERY_MAX, Target, rank};
use super::route::Route;
use super::view::Activation;
use super::{App, Instance};

/// The most agents listed for one query.
const AGENTS_MAX: usize = 5;
const AGENTS_TAB: &str = "agents";

/// A chosen agent or file that waits for its project's Agents page.
pub(super) struct Chosen {
    project: String,
    what: Pick,
}

/// The rows under the places, and the words the hidden page says about them.
#[derive(Default)]
pub(super) struct Found {
    pub(super) rows: Vec<Target>,
    pub(super) notes: Vec<String>,
}

fn query_of(page: &Instance) -> Option<&str> {
    page.shown
        .page()
        .nodes
        .iter()
        .find_map(|node| match &node.component {
            Component::Field { id, value, .. } if id == "find.query" => Some(value.as_str()),
            _ => None,
        })
}

fn first_text<'a>(nodes: &'a [Node], node: &Node) -> Option<&'a str> {
    node.children
        .iter()
        .find_map(|at| match &nodes.get(usize::from(*at))?.component {
            Component::Text { text, .. } => Some(text.as_str()),
            _ => None,
        })
}

fn is_id(word: &str) -> bool {
    let plain = |c: char| c.is_ascii_alphanumeric() || "_.-".contains(c);
    !word.is_empty() && word.chars().all(plain)
}

impl App {
    fn hidden(&self) -> Option<&Instance> {
        self.pages.iter().find(|page| page.slot == "goto")
    }

    /// The agents and files the hidden page lists for a query. Inputs: the query and the
    /// projects' ids and names. Output: at most five matching agents, then the files found
    /// for exactly this query, and the page's notes on them.
    pub(super) fn found(&self, query: &str, projects: &[(String, String)]) -> Found {
        let Some(page) = self.hidden() else {
            return Found::default();
        };
        let agents_off = |project: &str| {
            let route = Route::Project {
                id: project.to_owned(),
                tab: AGENTS_TAB.into(),
            };
            self.switched.away(&route).is_some()
        };
        let asked: String = query.chars().take(QUERY_MAX).collect();
        let current = query_of(page) == Some(asked.as_str());
        let nodes = &page.shown.page().nodes;
        let mut agents: Vec<(u8, Target)> = Vec::new();
        let mut files = Vec::new();
        let mut notes = Vec::new();
        for node in nodes {
            if let Component::Text { text, .. } = &node.component
                && current
                && (text.starts_with("More files match") || text.contains(" left out: "))
            {
                notes.push(text.clone());
            }
            let Component::ListRow {
                action: Some(action),
                ..
            } = &node.component
            else {
                continue;
            };
            let Some(name) = first_text(nodes, node) else {
                continue;
            };
            if let Some(agent) = action.id.strip_prefix("open:agent:") {
                let Some((project, id)) = agent.split_once(':') else {
                    continue;
                };
                if !is_id(project) || !is_id(id) || agents_off(project) {
                    continue;
                }
                let Some(rank) = rank(query, name) else {
                    continue;
                };
                let within = projects.iter().find(|(known, _)| known == project);
                let within = within.map_or("a project", |(_, name)| name.as_str());
                agents.push((
                    rank,
                    Target {
                        label: name.to_owned(),
                        kind: format!("Agent in {within}"),
                        pick: Pick::Agent {
                            project: project.to_owned(),
                            id: id.to_owned(),
                        },
                    },
                ));
            } else if action.id.starts_with("open:file:")
                && current
                && let Route::Project { id, .. } = &self.route
                && !agents_off(id)
            {
                files.push(Target {
                    label: name.to_owned(),
                    kind: "File".into(),
                    pick: Pick::File {
                        project: id.clone(),
                        path: name.to_owned(),
                    },
                });
            }
        }
        agents.sort_by_key(|(rank, _)| *rank);
        let rows = agents.into_iter().take(AGENTS_MAX).map(|(_, row)| row);
        Found {
            rows: rows.chain(files).collect(),
            notes,
        }
    }

    /// Gives the hidden page the typed query once it is free, the latest one only.
    pub(super) fn ask_go_to(&mut self, now: Instant) {
        let Some(open) = &self.go_to else {
            return;
        };
        let query: String = open.query.chars().take(QUERY_MAX).collect();
        let Some(at) = self.pages.iter().position(|page| page.slot == "goto") else {
            return;
        };
        let page = &self.pages[at];
        let serial = page.serial;
        let same = match &open.asked {
            Some((asked_of, asked)) => *asked_of == serial && *asked == query,
            None => query.is_empty(),
        };
        if same || page.running.is_some() || page.dirty || query_of(page).is_none() {
            return;
        }
        self.pages[at].quiet_until = None;
        let inputs = Map::from_iter([("find.query".to_owned(), Value::from(query.as_str()))]);
        let find = Activation {
            id: "find".into(),
            inputs,
        };
        if self.act(at, find, now)
            && let Some(open) = &mut self.go_to
        {
            open.asked = Some((serial, query));
        }
    }

    /// Opens the Agents tab of a chosen agent's or file's project and keeps the choice for it.
    pub(super) fn open_found(&mut self, what: Pick, now: Instant) {
        let (Pick::Agent { project, .. } | Pick::File { project, .. }) = &what else {
            return;
        };
        let project = project.clone();
        let route = Route::Project {
            id: project.clone(),
            tab: AGENTS_TAB.into(),
        };
        self.go(route, now);
        self.chosen = Some(Chosen { project, what });
    }

    /// Hands a waiting choice to the drawn Agents page: a press that picks the agent, or one
    /// that tags the file after what the task box holds. The choice is dropped once the
    /// window shows anything else.
    pub(super) fn hand_over(&mut self, now: Instant) {
        let Some(chosen) = &self.chosen else {
            return;
        };
        let there = matches!(&self.route, Route::Project { id, tab }
            if *id == chosen.project && tab == AGENTS_TAB);
        if !there {
            self.chosen = None;
            return;
        }
        let agents = |page: &Instance| {
            page.plugin == "agents-ui"
                && page.page == AGENTS_TAB
                && page.target.as_deref() == Some(chosen.project.as_str())
        };
        let Some(at) = self.pages.iter().position(agents) else {
            return;
        };
        let page = &self.pages[at];
        if page.js.is_none() {
            self.chosen = None;
            return;
        }
        if page.running.is_some() || page.dirty {
            return;
        }
        let press = match &chosen.what {
            Pick::Agent { id, .. } => Activation {
                id: format!("pick:{id}"),
                inputs: Map::new(),
            },
            Pick::File { path, .. } => {
                let task = page
                    .shown
                    .page()
                    .nodes
                    .iter()
                    .find_map(|node| match &node.component {
                        Component::Field { id, .. } if id.starts_with("task.turn") => Some(id),
                        _ => None,
                    });
                let typed = task.map_or("", |id| page.values.value(id));
                let inputs = [("path", path.as_str()), ("typed", typed)];
                Activation {
                    id: "tag:given".into(),
                    inputs: inputs
                        .into_iter()
                        .map(|(name, value)| (name.to_owned(), Value::from(value)))
                        .collect(),
                }
            }
            Pick::Open(_) | Pick::NewProject => return,
        };
        if self.act(at, press, now) {
            self.chosen = None;
        }
    }
}
