use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

#[cfg(test)]
mod tests;

/// How long the host waits for the editor to do what it was asked, below the ten seconds one
/// request of the owner may take.
pub const ANSWER_WAIT: Duration = Duration::from_secs(5);
/// How long one call of the extension waits here for something to do.
pub const HOLD: Duration = Duration::from_secs(5);
/// The most things asked of one editor at a time.
const ASKS_MAX: usize = 4;

/// The refusal when the editor's side has not begun to listen, or no longer does.
pub const NOT_LISTENING: &str = "editor_not_listening";
/// The refusal when the editor's side took what was asked and did not say it was done.
pub const UNANSWERED: &str = "editor_unanswered";
/// The refusal when the editor's side said it could not.
pub const NOT_SHOWN: &str = "editor_not_shown";
/// The refusal while too much is asked of one editor.
pub const FULL: &str = "editor_asks_full";
/// The refusal of an answer to nothing that is asked.
pub const UNKNOWN: &str = "ide_ask_unknown";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    Waiting,
    Taken,
    Answered(bool),
}

struct Ask {
    id: u64,
    what: Value,
    until: Instant,
    stage: Stage,
}

#[derive(Default)]
struct Held {
    last: u64,
    ended: bool,
    asks: Vec<Ask>,
}

/// What the host asks of one editor. Each ask is taken once, answered once, and gone when its
/// time is up, so nothing the owner was told did not happen happens later.
#[derive(Default)]
pub struct Asks {
    held: Mutex<Held>,
    moved: Condvar,
}

impl Asks {
    fn held(&self) -> MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Asks the editor for one thing and waits until it says how it went. Inputs: what is
    /// asked, an object, and the longest wait.
    ///
    /// # Errors
    ///
    /// [`NOT_LISTENING`], [`UNANSWERED`], [`NOT_SHOWN`] or [`FULL`].
    pub fn put(&self, what: Value, wait: Duration) -> Result<(), &'static str> {
        assert!(what.is_object());
        let until = Instant::now() + wait;
        let mut held = self.held();
        if held.ended {
            return Err(NOT_LISTENING);
        }
        if held.asks.len() >= ASKS_MAX {
            return Err(FULL);
        }
        held.last += 1;
        let id = held.last;
        held.asks.push(Ask {
            id,
            what,
            until,
            stage: Stage::Waiting,
        });
        self.moved.notify_all();
        let open = |held: &mut Held| {
            let stage = held.asks.iter().find(|ask| ask.id == id);
            !held.ended && stage.is_some_and(|ask| !matches!(ask.stage, Stage::Answered(_)))
        };
        let (mut held, _) = self
            .moved
            .wait_timeout_while(held, wait, open)
            .unwrap_or_else(PoisonError::into_inner);
        let at = held.asks.iter().position(|ask| ask.id == id);
        match at.map(|at| held.asks.remove(at).stage) {
            Some(Stage::Answered(true)) => Ok(()),
            Some(Stage::Answered(false)) => Err(NOT_SHOWN),
            Some(Stage::Taken) => Err(UNANSWERED),
            Some(Stage::Waiting) | None => Err(NOT_LISTENING),
        }
    }

    /// Hands out the oldest thing nobody has taken, waiting for one. Input: the longest wait.
    /// Output: it with its number as `ask` and the time left for it as `left_ms`, or null.
    pub fn take(&self, hold: Duration) -> Value {
        let free = |held: &Held| {
            let now = Instant::now();
            held.asks
                .iter()
                .position(|ask| ask.stage == Stage::Waiting && ask.until > now)
        };
        let (mut held, _) = self
            .moved
            .wait_timeout_while(self.held(), hold, |held| {
                !held.ended && free(held).is_none()
            })
            .unwrap_or_else(PoisonError::into_inner);
        let Some(at) = free(&held).filter(|_| !held.ended) else {
            return Value::Null;
        };
        let ask = &mut held.asks[at];
        ask.stage = Stage::Taken;
        let left = ask.until.saturating_duration_since(Instant::now());
        let mut given = ask.what.clone();
        given["ask"] = json!(ask.id);
        given["left_ms"] = json!(u64::try_from(left.as_millis()).unwrap_or(0));
        given
    }

    /// Takes the editor's word on one ask it took. Inputs: the ask's number and whether it
    /// was done.
    ///
    /// # Errors
    ///
    /// [`UNKNOWN`] for one that was not taken, was answered before or whose time is up.
    pub fn answer(&self, id: u64, done: bool) -> Result<(), &'static str> {
        let mut held = self.held();
        let now = Instant::now();
        let ask = held
            .asks
            .iter_mut()
            .find(|ask| ask.id == id && ask.stage == Stage::Taken && ask.until > now)
            .ok_or(UNKNOWN)?;
        ask.stage = Stage::Answered(done);
        self.moved.notify_all();
        Ok(())
    }

    /// Lets everyone who waits here go, and takes nothing more.
    pub fn end(&self) {
        self.held().ended = true;
        self.moved.notify_all();
    }
}
