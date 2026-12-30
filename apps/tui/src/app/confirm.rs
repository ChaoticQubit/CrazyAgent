//! The owner's confirmation: a prompt the app draws over everything, which only an explicit
//! key press answers. A page's plugin cannot draw on it, answer it or press its keys.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use kernel_plugin_host::generated::permissions::CONFIRMED;
use serde_json::{Value, json};

use super::screen::{plain, spelled};
use super::{App, Effect};
use crate::js_host::HostCall;
use crate::keys::Key;

/// How long a drawn prompt ignores the confirming key, so a key typed before it was seen
/// confirms nothing.
pub const CONFIRM_DWELL_MS: u64 = 300;

const PAGE_LINES: usize = 10;

struct Ask {
    page: u64,
    plugin: String,
    label: String,
    call: HostCall,
    drawn: Option<Instant>,
}

/// The calls waiting on the owner, oldest first.
#[derive(Default)]
pub(crate) struct Asks {
    waiting: VecDeque<Ask>,
    pub(crate) scroll: usize,
}

/// What the screen draws of the oldest waiting call.
pub struct Prompt {
    /// The label of the page that asks.
    pub asker: String,
    pub capability: String,
    /// Each input field with its value, one of a list each on its own, with what a terminal
    /// could act on written out.
    pub fields: Vec<(String, String)>,
}

/// The one such capability whose input only the owner fills in, with a folder path, so the
/// session holds it and asks for the path.
const ASKS_A_FOLDER: &str = "projects.move_home";

/// Whether the owner's yes or no is asked here before the call is made.
pub fn needs_owner(capability: &str) -> bool {
    CONFIRMED.contains(&capability) && capability != ASKS_A_FOLDER
}

fn shown(value: &Value) -> String {
    match value {
        Value::String(text) => spelled(text),
        other => spelled(&other.to_string()),
    }
}

impl Asks {
    pub(crate) fn push(&mut self, page: u64, plugin: &str, label: &str, call: HostCall) {
        self.waiting.push_back(Ask {
            page,
            plugin: plugin.to_owned(),
            label: label.to_owned(),
            call,
            drawn: None,
        });
    }

    /// Whether a page waits on the owner, so its plugin must not run on.
    pub(crate) fn holds(&self, page: u64) -> bool {
        self.waiting.iter().any(|ask| ask.page == page)
    }

    pub(crate) fn keep(&mut self, live: impl Fn(u64) -> bool) {
        self.waiting.retain(|ask| live(ask.page));
    }
}

impl App {
    /// The prompt to draw, none while no call waits on the owner.
    pub fn prompt(&self) -> Option<Prompt> {
        let ask = self.asks.waiting.front()?;
        let fields = ask.call.input.as_object().map(|input| {
            let rows = input.iter().flat_map(|(name, value)| match value {
                Value::Array(items) if !items.is_empty() => items
                    .iter()
                    .map(|item| (plain(name), shown(item)))
                    .collect(),
                value => vec![(plain(name), shown(value))],
            });
            rows.collect()
        });
        Some(Prompt {
            asker: plain(&ask.label),
            capability: plain(&ask.call.capability),
            fields: fields.unwrap_or_default(),
        })
    }

    /// The prompt reached the screen; the confirming key counts from its dwell on.
    pub(crate) fn prompt_drawn(&mut self, now: Instant) {
        if let Some(ask) = self.asks.waiting.front_mut() {
            ask.drawn.get_or_insert(now);
        }
    }

    /// Takes one key while the prompt is up. Inputs: the key and when it was typed.
    pub(crate) fn confirm_key(&mut self, key: &Key, typed: Instant) {
        let dwell = Duration::from_millis(CONFIRM_DWELL_MS);
        let seen = self
            .asks
            .waiting
            .front()
            .and_then(|ask| ask.drawn)
            .is_some_and(|drawn| typed >= drawn + dwell);
        let yes = match key {
            Key::Char('y') if seen => true,
            Key::Char('n') | Key::Esc => false,
            Key::PageUp => {
                self.asks.scroll = self.asks.scroll.saturating_sub(PAGE_LINES);
                return;
            }
            Key::PageDown => {
                self.asks.scroll = self.asks.scroll.saturating_add(PAGE_LINES);
                return;
            }
            _ => return,
        };
        let Some(ask) = self.asks.waiting.pop_front() else {
            return;
        };
        self.asks.scroll = 0;
        let (page, call) = (ask.page, ask.call);
        let mut pages = self.pages.iter_mut().chain(&mut self.leaving);
        let held = pages.find(|held| held.serial == page);
        let Some(js) = held.and_then(|held| held.js.as_mut()) else {
            return;
        };
        js.resume(typed);
        if yes {
            self.effects.push(Effect::Confirmed {
                page,
                plugin: ask.plugin,
                call,
            });
        } else {
            let refused =
                json!({ "refused": { "kind": "failed", "code": "capability_needs_owner" } });
            js.answer(call.id, &refused);
        }
    }
}
