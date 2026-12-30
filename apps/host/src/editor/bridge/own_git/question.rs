//! The question about a push, which the owner answers in the app. The editor can neither read
//! nor answer it: it goes only to the app's own window.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::{locked, named};
use crate::editor::git_shim::Sending;

/// How long the owner has to answer, and the pause between two looks at a stop.
const ANSWER_TIME: Duration = Duration::from_secs(300);
const LOOK: Duration = Duration::from_millis(200);

/// The refusal of an answer to a question that is not open.
const GONE: &str = "editor_push_gone";

struct Open {
    id: String,
    sending: Sending,
    /// Whether the app was told of it.
    told: bool,
    answer: Option<bool>,
}

/// The question that is open, one at most, since one push of a project runs at a time.
#[derive(Default)]
pub(super) struct Question {
    open: Mutex<Option<Open>>,
    answered: Condvar,
}

impl Question {
    /// Asks and waits. Inputs: what would be sent, and what says to stop. Output: whether the
    /// owner said yes; no answer in time and a stop are a no.
    pub(super) fn ask(&self, sending: Sending, stop: &AtomicBool) -> bool {
        let Ok(id) = named() else {
            return false;
        };
        let until = Instant::now() + ANSWER_TIME;
        let mut open = locked(&self.open);
        *open = Some(Open {
            id,
            sending,
            told: false,
            answer: None,
        });
        loop {
            let answer = open.as_ref().and_then(|open| open.answer);
            let over = stop.load(Ordering::SeqCst) || Instant::now() >= until;
            if over || answer.is_some() {
                *open = None;
                return !over && answer == Some(true);
            }
            let waited = self.answered.wait_timeout(open, LOOK);
            open = waited.unwrap_or_else(PoisonError::into_inner).0;
        }
    }

    /// The open question for the app, with `fresh` the first time; null when there is none.
    pub(super) fn shown(&self) -> Value {
        let mut open = locked(&self.open);
        let Some(open) = open.as_mut().filter(|open| open.answer.is_none()) else {
            return Value::Null;
        };
        let fresh = !std::mem::replace(&mut open.told, true);
        json!({ "id": open.id, "fresh": fresh, "sending": open.sending })
    }

    /// Takes the owner's answer to the question of an id, once.
    pub(super) fn answer(&self, id: &str, approve: bool) -> Result<(), &'static str> {
        let mut open = locked(&self.open);
        let open = open
            .as_mut()
            .filter(|open| open.id == id && open.answer.is_none());
        open.ok_or(GONE)?.answer = Some(approve);
        self.answered.notify_all();
        Ok(())
    }
}
