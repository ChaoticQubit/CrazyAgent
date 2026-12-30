//! What the session asks of the owner before a held call goes on: a key, a folder path or a
//! yes. The prompt takes the whole screen and every key, so no page sees what is typed.

use std::collections::VecDeque;
use std::path::Path;
use std::time::{Duration, Instant};

use host_client::session::KEY_BYTES_MAX;
use ratatui::text::Line;
use serde_json::Value;
use zeroize::Zeroizing;

use super::confirm::CONFIRM_DWELL_MS;
use super::screen::{fact, plain, spelled};
use super::{App, Effect};
use crate::keys::Key;
use crate::text::{styled, wrap};
use crate::theme::{Role, Theme};

/// How long an ask waits for the owner's next key before it is declined.
pub const ASK_WAIT_MAX: Duration = Duration::from_secs(300);

/// How long an ask waits in all, sooner than the host drops an idle session.
pub const ASK_HELD_MAX: Duration = Duration::from_secs(540);

/// What a sheet says while a part of it is under the screen's end.
pub(super) const MORE_BELOW: &str = "There is more below. PageDown shows it, PageUp goes back.";
/// What it says once its end is on the screen.
const MORE_ABOVE: &str = "There is more above. PageUp goes back.";

const PATH_BYTES_MAX: usize = 4_096;
const MASK_MAX: usize = 32;
const PAGE_LINES: usize = 10;

const KEY_TOO_LONG: &str = "That is longer than a key can be. Nothing was added.";
const KEY_NOT_ONE_LINE: &str = "A key is one line of text. Nothing was added.";
const PATH_TOO_LONG: &str = "That is longer than a folder path can be. Nothing was added.";
const PATH_NOT_FULL: &str = "Type the full path, or one that starts with ~/.";

/// What the owner types or answers for one ask.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Wants {
    Yes,
    Key,
    Folder { reviewed: bool },
}

/// One held call of a page and what the sheet says about it.
struct Held {
    page: u64,
    call: u64,
    ticket: u64,
    wants: Wants,
    action: String,
    words: String,
    rows: Vec<(String, String)>,
    drawn: Option<Instant>,
    raised: Instant,
    typed: Instant,
}

/// The asks waiting on the owner, oldest first, and what is typed for the oldest.
pub(crate) struct Owner {
    waiting: VecDeque<Held>,
    typed: Zeroizing<String>,
    approved: Option<(u64, Zeroizing<String>)>,
    reviewing: Option<String>,
    note: Option<&'static str>,
    /// What lapsed while something could still be typed for it, until the owner has seen it.
    lapsed: Option<String>,
    scroll: usize,
}

/// A buffer that holds a whole key without growing, so no copy of it is left behind.
fn empty() -> Zeroizing<String> {
    Zeroizing::new(String::with_capacity(PATH_BYTES_MAX.max(KEY_BYTES_MAX)))
}

impl Default for Owner {
    fn default() -> Self {
        Self {
            waiting: VecDeque::new(),
            typed: empty(),
            approved: None,
            reviewing: None,
            note: None,
            lapsed: None,
            scroll: 0,
        }
    }
}

fn pairs(rows: &Value) -> Vec<(String, String)> {
    let rows = rows.as_array().map(Vec::as_slice).unwrap_or_default();
    rows.iter()
        .filter_map(|row| Some((plain(row[0].as_str()?), spelled(row[1].as_str()?))))
        .collect()
}

fn held(page: u64, call: u64, ask: &Value, now: Instant) -> Option<Held> {
    let wants = match ask["kind"].as_str()? {
        "confirm" => Wants::Yes,
        "secret" => Wants::Key,
        "folder" => Wants::Folder {
            reviewed: ask["review"] == true,
        },
        _ => return None,
    };
    let text = |name: &str| plain(ask[name].as_str().unwrap_or_default());
    let mut rows = pairs(&ask["rows"]);
    let hosts = ask["hosts"].as_array().map(Vec::as_slice);
    let hosts: Vec<String> = hosts
        .unwrap_or_default()
        .iter()
        .filter_map(|host| host.as_str().map(plain))
        .collect();
    if wants == Wants::Key {
        rows.push(("Sent only to".to_owned(), hosts.join(", ")));
    }
    Some(Held {
        page,
        call,
        ticket: ask["ticket"].as_u64()?,
        wants,
        action: text("action"),
        words: text("words"),
        rows,
        drawn: None,
        raised: now,
        typed: now,
    })
}

/// The path a typed text names, with `~` as this user's home. Output: none unless it is a
/// full path of one line.
fn full_path(typed: &str) -> Option<String> {
    let typed = typed.trim();
    let home = || std::env::var(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).ok();
    let path = match typed.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => format!("{}{rest}", home()?),
        _ => typed.to_owned(),
    };
    let path = match path.trim_end_matches('/') {
        "" => path.clone(),
        kept => kept.to_owned(),
    };
    let one_line = !path.chars().any(char::is_control);
    (one_line && Path::new(&path).is_absolute()).then_some(path)
}

impl Owner {
    /// Whether a page's plugin waits on the owner and must not run on.
    pub(crate) fn holds(&self, page: u64) -> bool {
        self.waiting.iter().any(|held| held.page == page)
    }

    fn clear(&mut self) {
        self.typed = empty();
        self.reviewing = None;
        self.note = None;
        self.scroll = 0;
    }

    /// Adds typed or pasted text, all of it or none. Input: the text.
    fn add(&mut self, text: &str) {
        let Some(wants) = self.waiting.front().map(|held| held.wants) else {
            return;
        };
        let max = match wants {
            Wants::Yes => return,
            Wants::Key => KEY_BYTES_MAX,
            Wants::Folder { .. } => PATH_BYTES_MAX,
        };
        let text = text.trim_matches(['\r', '\n']);
        if text.chars().any(char::is_control) {
            self.note = Some(match wants {
                Wants::Key => KEY_NOT_ONE_LINE,
                _ => PATH_NOT_FULL,
            });
        } else if self.typed.len() + text.len() > max {
            self.note = Some(match wants {
                Wants::Key => KEY_TOO_LONG,
                _ => PATH_TOO_LONG,
            });
        } else {
            self.typed.push_str(text);
            self.note = None;
        }
    }
}

impl App {
    /// Takes the session's ask for one call of a page. Inputs: the page and call of the
    /// effect, the ask and the time. Output: false when the client cannot show it.
    pub fn ask(&mut self, page: u64, call: u64, ask: &Value, now: Instant) -> bool {
        let mut pages = self.pages.iter().chain(&self.leaving);
        if !pages.any(|held| held.serial == page) {
            return false;
        }
        let Some(held) = held(page, call, ask, now) else {
            return false;
        };
        self.owner.waiting.push_back(held);
        true
    }

    /// Whether the owner's prompt is up. Output: the answer.
    pub fn asking(&self) -> bool {
        !self.owner.waiting.is_empty() || self.owner.lapsed.is_some()
    }

    /// The key typed for an approved ask, handed out once. Input: the ticket.
    pub fn take_key(&mut self, ticket: u64) -> Option<Zeroizing<String>> {
        let (approved, key) = self.owner.approved.take()?;
        (approved == ticket).then_some(key)
    }

    /// The owner's choice for the oldest ask goes to the session.
    fn decide(&mut self, approve: bool, folder: Option<String>) {
        let Some(held) = self.owner.waiting.pop_front() else {
            return;
        };
        if approve && held.wants == Wants::Key {
            let key = std::mem::replace(&mut self.owner.typed, empty());
            self.owner.approved = Some((held.ticket, key));
        }
        self.owner.clear();
        self.effects.push(Effect::Settle {
            page: held.page,
            call: held.call,
            ticket: held.ticket,
            approve,
            folder,
        });
    }

    /// Declines the asks that waited too long. One the owner types into leaves a word in its
    /// place, so what is typed next reaches no page. Input: the time.
    pub(super) fn expire_asks(&mut self, now: Instant) {
        while let Some(held) = self.owner.waiting.front() {
            if now < held.typed + ASK_WAIT_MAX && now < held.raised + ASK_HELD_MAX {
                break;
            }
            let lapsed = (held.wants != Wants::Yes).then(|| held.action.clone());
            self.decide(false, None);
            self.owner.lapsed = lapsed.or(self.owner.lapsed.take());
        }
    }

    /// Lets the plugin of an answered call run on, its clock restarted. Inputs: the page and
    /// the time.
    pub(super) fn resume(&mut self, page: u64, now: Instant) {
        let mut pages = self.pages.iter_mut().chain(&mut self.leaving);
        let js = pages
            .find(|held| held.serial == page)
            .and_then(|held| held.js.as_mut());
        if let Some(js) = js {
            js.resume(now);
        }
    }

    /// Takes one key while the prompt is up. Inputs: the key and when it was typed.
    pub(super) fn owner_key(&mut self, key: &Key, typed: Instant) {
        if self.owner.lapsed.is_some() {
            if *key == Key::Esc {
                self.owner.lapsed = None;
            }
            return;
        }
        let Some(held) = self.owner.waiting.front_mut() else {
            return;
        };
        held.typed = typed;
        let dwell = Duration::from_millis(CONFIRM_DWELL_MS);
        let seen = held.drawn.is_some_and(|drawn| typed >= drawn + dwell);
        let wants = held.wants;
        match key {
            Key::Esc => self.decide(false, None),
            Key::PageUp => self.owner.scroll = self.owner.scroll.saturating_sub(PAGE_LINES),
            Key::PageDown => self.owner.scroll = self.owner.scroll.saturating_add(PAGE_LINES),
            Key::Char('y') if wants == Wants::Yes && seen => self.decide(true, None),
            Key::Char('n') if wants == Wants::Yes => self.decide(false, None),
            Key::Char('y') if self.owner.reviewing.is_some() && seen => {
                let folder = self.owner.reviewing.take();
                self.decide(true, folder);
            }
            Key::Char('n') if self.owner.reviewing.is_some() => self.decide(false, None),
            _ if self.owner.reviewing.is_some() || wants == Wants::Yes => {}
            Key::Char(letter) => self.owner.add(letter.encode_utf8(&mut [0; 4])),
            Key::Paste(text) => self.owner.add(text),
            Key::Backspace => {
                self.owner.typed.pop();
            }
            Key::Ctrl('u') => self.owner.clear(),
            Key::Enter if seen => self.send_typed(wants),
            _ => {}
        }
    }

    fn send_typed(&mut self, wants: Wants) {
        match wants {
            Wants::Key if !self.owner.typed.is_empty() => self.decide(true, None),
            Wants::Folder { reviewed } => match full_path(&self.owner.typed) {
                None => self.owner.note = Some(PATH_NOT_FULL),
                Some(path) if !reviewed => self.decide(true, Some(path)),
                Some(path) => {
                    self.owner.reviewing = Some(path);
                    if let Some(held) = self.owner.waiting.front_mut() {
                        held.drawn = None;
                    }
                }
            },
            Wants::Key | Wants::Yes => {}
        }
    }

    /// The prompt's lines, its keys last; none while nothing waits. The dwell of the oldest
    /// ask starts with its first drawing. Inputs: the area's size, the theme, whether the
    /// terminal draws ASCII only and the time.
    pub(super) fn owner_lines(
        &mut self,
        (width, height): (u16, u16),
        theme: &Theme,
        ascii: bool,
        now: Instant,
    ) -> Option<Vec<Line<'static>>> {
        if let Some(action) = &self.owner.lapsed {
            let wide = usize::from(width.max(1));
            let words = "This waited too long for an answer. Nothing was added. Esc goes on.";
            let parts = [(action.as_str(), Role::Heading), (words, Role::Warning)];
            let lines = parts.iter().flat_map(|(text, role)| {
                let parts = wrap(text, wide).into_iter();
                parts.map(|part| styled(part, *role, theme))
            });
            return Some(lines.collect());
        }
        let held = self.owner.waiting.front_mut()?;
        held.drawn.get_or_insert(now);
        let wide = usize::from(width.max(1));
        let said = |text: &str, role: Role| {
            let parts = wrap(text, wide).into_iter();
            parts
                .map(|part| styled(part, role, theme))
                .collect::<Vec<_>>()
        };
        let mut lines = said(&held.action, Role::Heading);
        lines.extend(said(&held.words, Role::Warning));
        lines.push(Line::default());
        for (label, value) in &held.rows {
            lines.extend(fact(label, value, wide));
        }
        let typed = self.owner.typed.as_str();
        let cursor = if ascii { "_" } else { "\u{2588}" };
        let keys = match (held.wants, &self.owner.reviewing) {
            (Wants::Yes, _) => "y confirms. n or Esc cancels.",
            (Wants::Key, _) => {
                let dot = if ascii { "*" } else { "\u{2022}" };
                let mask = dot.repeat(typed.chars().count().min(MASK_MAX));
                lines.push(Line::default());
                lines.push(Line::raw(format!("Key: {mask}{cursor}")));
                "Type or paste the key. Enter saves it. Ctrl-U clears. Esc cancels."
            }
            (Wants::Folder { .. }, Some(path)) => {
                lines.push(Line::default());
                lines.extend(said(&format!("Folder: {}", plain(path)), Role::Accent));
                "y confirms. n or Esc cancels."
            }
            (Wants::Folder { .. }, None) => {
                lines.push(Line::default());
                let shown = format!("Folder: {}{cursor}", plain(typed));
                lines.extend(wrap(&shown, wide).into_iter().map(Line::raw));
                "Type the folder's full path. Enter continues. Ctrl-U clears. Esc cancels."
            }
        };
        if let Some(note) = self.owner.note {
            lines.extend(said(note, Role::Error));
        }
        let mut foot = said(keys, Role::Accent);
        let mut room = usize::from(height).saturating_sub(foot.len() + 1).max(1);
        if lines.len() > room {
            let mut hint = said(MORE_BELOW, Role::Warning);
            let taken = hint.len();
            room = room.saturating_sub(taken).max(1);
            if self.owner.scroll + room >= lines.len() {
                hint = said(MORE_ABOVE, Role::Warning);
                hint.resize(taken, Line::default());
            }
            foot.splice(0..0, hint);
        }
        self.owner.scroll = self.owner.scroll.min(lines.len().saturating_sub(room));
        let mut shown: Vec<Line<'static>> = lines
            .into_iter()
            .skip(self.owner.scroll)
            .take(room)
            .collect();
        shown.resize(room, Line::default());
        shown.push(Line::default());
        shown.extend(foot);
        Some(shown)
    }
}
