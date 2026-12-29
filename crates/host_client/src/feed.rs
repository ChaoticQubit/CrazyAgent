use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use zeroize::Zeroizing;

use crate::session::{Phase, SESSIONS_MAX, Session, State, is_plugin_name};

/// The most kinds one plugin watches.
const KINDS_MAX: usize = 64;

/// The most pages one pull reads of one plugin's stem.
pub const PAGES_MAX: usize = 16;

/// The host's refusal of a stem or kind a plugin may not read.
const KINDS_REFUSED: &str = "session_kinds_refused";

/// The one kind the feed makes itself, from no event: it draws a page that waits on something
/// again, and the host is never asked for it.
const TICK: (&str, &str) = ("clock", "Tick");

/// A kind only the window raises, so the host is never asked for it.
const FOCUSED: (&str, &str) = ("window", "Focused");

/// How long between two ticks.
const TICK_EVERY: Duration = Duration::from_secs(3);

/// Where one plugin has read one stem to, kept for the life of the process.
#[derive(Default)]
struct Cursor {
    after: u64,
    kinds: BTreeSet<String>,
    caught_up: bool,
    saw: bool,
    refused: bool,
}

/// What one plugin watches, its kinds grouped by stem.
struct Watch {
    plugin: String,
    stems: BTreeMap<String, BTreeSet<String>>,
    junk: bool,
}

/// What one pull found.
#[derive(Default)]
struct Found {
    kinds: BTreeSet<String>,
    refused: BTreeSet<String>,
}

/// The event feed's cursors. One pull runs at a time.
#[derive(Default)]
pub struct Feed {
    cursors: tokio::sync::Mutex<HashMap<(String, String), Cursor>>,
    clock: Mutex<Option<Instant>>,
    tick_every: Option<Duration>,
}

/// Whether a text is a stem or a kind word.
fn is_word(word: &str) -> bool {
    !word.is_empty()
        && word.len() <= 64
        && word
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
}

impl Watch {
    /// Drops one kind the host is not asked for. Input: its stem and word. Output: whether
    /// the watch named it.
    fn take(&mut self, (stem, word): (&str, &str)) -> bool {
        let Some(words) = self.stems.get_mut(stem) else {
            return false;
        };
        let named = words.remove(word);
        if words.is_empty() {
            self.stems.remove(stem);
        }
        named
    }
}

/// Reads the page's watches, a list of `{plugin, kinds}` with each kind `<stem>.<Kind>`. A kind
/// of another shape marks its plugin and is not sent on.
///
/// # Errors
///
/// `watches_invalid` for any other shape or a list past its bound.
fn watches_of(value: &Value) -> Result<Vec<Watch>, &'static str> {
    const INVALID: &str = "watches_invalid";
    let list = value
        .as_array()
        .filter(|list| list.len() <= SESSIONS_MAX)
        .ok_or(INVALID)?;
    list.iter()
        .map(|one| {
            let plugin = one["plugin"]
                .as_str()
                .filter(|name| is_plugin_name(name))
                .ok_or(INVALID)?;
            let kinds = one["kinds"]
                .as_array()
                .filter(|kinds| kinds.len() <= KINDS_MAX)
                .ok_or(INVALID)?;
            let mut watch = Watch {
                plugin: plugin.to_owned(),
                stems: BTreeMap::new(),
                junk: false,
            };
            for kind in kinds {
                let kind = kind.as_str().ok_or(INVALID)?;
                match kind.split_once('.') {
                    Some((stem, word)) if is_word(stem) && is_word(word) => {
                        let words = watch.stems.entry(stem.to_owned()).or_default();
                        words.insert(word.to_owned());
                    }
                    _ => watch.junk = true,
                }
            }
            Ok(watch)
        })
        .collect()
}

/// Reads one stem's pages from its cursor. A stem still catching up reports nothing until it
/// reaches the head, and then all its kinds once if any event was behind it; a caught-up stem
/// reports the kinds of the events each pull reads.
async fn read_stem(
    session: &Session,
    plugin: &str,
    stem: &str,
    cursor: &mut Cursor,
    found: &mut Found,
) {
    let kinds = Value::from(cursor.kinds.iter().cloned().collect::<Vec<_>>()).to_string();
    let named = Value::from(stem).to_string();
    for _ in 0..PAGES_MAX {
        let after = cursor.after;
        let reply = session
            .on_session(plugin, Phase::Render, |id| {
                Zeroizing::new(format!(
                    r#"{{"op":"after","session":"{id}","stem":{named},"kinds":{kinds},"after":{after}}}"#
                ))
            })
            .await;
        let Ok(reply) = reply else {
            return;
        };
        if reply["refused"] == KINDS_REFUSED {
            cursor.refused = true;
            found.refused.insert(plugin.to_owned());
            return;
        }
        let (Some(events), Some(next), Some(more)) = (
            reply["events"].as_array(),
            reply["next"].as_u64(),
            reply["more"].as_bool(),
        ) else {
            return;
        };
        cursor.after = cursor.after.max(next);
        if cursor.caught_up {
            for event in events {
                let word = event["kind"]
                    .as_str()
                    .and_then(|kind| kind.rsplit('.').next())
                    .and_then(|word| cursor.kinds.get(word));
                if let Some(word) = word {
                    found.kinds.insert(format!("{stem}.{word}"));
                }
            }
        } else {
            cursor.saw |= !events.is_empty();
        }
        if !more {
            if !cursor.caught_up && cursor.saw {
                let all = cursor.kinds.iter().map(|word| format!("{stem}.{word}"));
                found.kinds.extend(all);
            }
            cursor.caught_up = true;
            return;
        }
    }
}

impl Feed {
    /// Whether a tick is due. The clock starts when a page first names the kind, which it has
    /// just been drawn for, and stops once none does. Input: whether a page names it.
    fn ticked(&self, named: bool) -> bool {
        let mut clock = self.clock.lock().unwrap_or_else(PoisonError::into_inner);
        if !named {
            *clock = None;
            return false;
        }
        let now = Instant::now();
        let every = self.tick_every.unwrap_or(TICK_EVERY);
        let due = clock.is_some_and(|last| now.duration_since(last) >= every);
        if due || clock.is_none() {
            *clock = Some(now);
        }
        due
    }

    /// Reads what is new for the watched kinds. A silent host gets one probe and no read.
    ///
    /// A page naming `clock.Tick` gets it back every few seconds without an event.
    ///
    /// Output: `link` as [`Session::link`], `kinds`, the `<stem>.<Kind>` words with a new event,
    /// and `refused`, the plugins naming a kind they may not read. No event body is returned.
    ///
    /// # Errors
    ///
    /// `watches_invalid` for watches of another shape.
    pub async fn pull(&self, session: &Session, watches: &Value) -> Result<Value, &'static str> {
        let mut watches = watches_of(watches)?;
        let mut named = false;
        for watch in &mut watches {
            named |= watch.take(TICK);
            watch.take(FOCUSED);
        }
        let mut found = Found::default();
        if let Ok(mut cursors) = self.cursors.try_lock() {
            if session.state() == State::HostSilent {
                session.wake().await;
            } else if matches!(session.state(), State::Starting | State::Connected) {
                if self.ticked(named) {
                    found.kinds.insert(format!("{}.{}", TICK.0, TICK.1));
                }
                for watch in &watches {
                    if watch.junk {
                        found.refused.insert(watch.plugin.clone());
                    }
                    for (stem, words) in &watch.stems {
                        let key = (watch.plugin.clone(), stem.clone());
                        let cursor = cursors.entry(key).or_default();
                        if !words.is_subset(&cursor.kinds) {
                            *cursor = Cursor::default();
                        }
                        if *words != cursor.kinds {
                            cursor.refused = false;
                            cursor.kinds.clone_from(words);
                        }
                        if cursor.refused {
                            found.refused.insert(watch.plugin.clone());
                            continue;
                        }
                        read_stem(session, &watch.plugin, stem, cursor, &mut found).await;
                    }
                }
            }
        }
        let refused: Vec<Value> = found
            .refused
            .iter()
            .map(|plugin| json!({ "plugin": plugin, "code": KINDS_REFUSED }))
            .collect();
        Ok(json!({ "link": session.link(), "kinds": found.kinds, "refused": refused }))
    }
}

#[cfg(all(test, unix))]
#[path = "feed_tests.rs"]
mod tests;
