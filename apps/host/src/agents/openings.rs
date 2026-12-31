//! Openings of a terminal that may take longer than one call. Each runs on a thread of its
//! own: whoever asked is answered at once when it is quick, else told that it goes on and
//! asks for it again, and a second asker for the same terminal shares it.

use std::collections::BTreeMap;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use sdk::Refusal;

use super::terminal::{Action, Answer};
use super::{AgentCaps, failed, rejected};

/// The most openings that go on or keep an answer. A new one takes the place of the oldest
/// whose answer was told.
const OPENINGS_MAX: usize = 16;

/// How long the answer of an opening can be asked for, and asked for again, after it ended.
const KEPT_FOR: Duration = Duration::from_secs(60);

/// The refusal of an opening that ended without an answer.
const LOST: &str = "terminal_opening_lost";

type Answered = Result<Answer, Refusal>;

#[derive(Default)]
struct Stage {
    answer: Option<(Answered, Instant)>,
    given: bool,
}

/// One opening, going on or ended.
#[derive(Default)]
struct Opening {
    /// What a second asker names to share it, none for one that always opens another.
    target: Option<String>,
    stage: Mutex<Stage>,
    ended: Condvar,
}

fn lock<T>(held: &Mutex<T>) -> MutexGuard<'_, T> {
    held.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Opening {
    fn end(&self, answer: Answered) {
        let mut stage = lock(&self.stage);
        stage.answer.get_or_insert_with(|| (answer, Instant::now()));
        self.ended.notify_all();
    }

    /// Waits for the answer. Input: how long. Output: it, none while the opening goes on. The
    /// first asker opened the terminal; to every later one it was running already.
    fn answer(&self, within: Duration) -> Option<Answered> {
        let going = |stage: &mut Stage| stage.answer.is_none();
        let (mut stage, _) = self
            .ended
            .wait_timeout_while(lock(&self.stage), within, going)
            .unwrap_or_else(PoisonError::into_inner);
        let answer = stage.answer.as_ref()?.0.clone();
        let given = std::mem::replace(&mut stage.given, true);
        Some(match answer {
            Ok(Answer::Opened(id)) if given => Ok(Answer::Running(id)),
            answer => answer,
        })
    }

    fn goes_on(&self) -> bool {
        lock(&self.stage).answer.is_none()
    }

    fn lapsed(&self, now: Instant) -> bool {
        let stage = lock(&self.stage);
        let ended = stage.answer.as_ref().map(|(_, ended)| *ended);
        ended.is_some_and(|ended| now.duration_since(ended) >= KEPT_FOR)
    }

    fn told(&self) -> bool {
        lock(&self.stage).given
    }
}

/// Ends an opening however its thread ends, so no asker waits for one that is gone.
struct Ending(Arc<Opening>);

impl Drop for Ending {
    fn drop(&mut self) {
        self.0.end(Err(failed(LOST)));
    }
}

#[derive(Default)]
struct Kept {
    next: u64,
    openings: BTreeMap<u64, Arc<Opening>>,
}

/// The openings that go on and those whose answer can still be asked for.
#[derive(Default)]
pub(super) struct Openings(Mutex<Kept>);

impl Openings {
    /// The opening of a target that goes on, else a new one. Input: the target. Output: its
    /// number, it and whether it is new, or none when there are too many.
    fn enter(&self, target: Option<String>) -> Option<(u64, Arc<Opening>, bool)> {
        let mut kept = lock(&self.0);
        let now = Instant::now();
        kept.openings.retain(|_, opening| !opening.lapsed(now));
        let shared = kept
            .openings
            .iter()
            .find(|(_, opening)| target.is_some() && opening.target == target && opening.goes_on());
        if let Some((number, opening)) = shared {
            return Some((*number, Arc::clone(opening), false));
        }
        if kept.openings.len() >= OPENINGS_MAX {
            let oldest = kept.openings.iter().find(|(_, opening)| opening.told());
            let oldest = *oldest?.0;
            kept.openings.remove(&oldest);
        }
        kept.next += 1;
        let number = kept.next;
        let opening = Arc::new(Opening {
            target,
            ..Opening::default()
        });
        kept.openings.insert(number, Arc::clone(&opening));
        Some((number, opening, true))
    }

    /// The answer of an opening. Inputs: its number and how long to wait. Output: the answer,
    /// or [`Answer::Opening`] while it goes on.
    ///
    /// # Errors
    ///
    /// `terminal_opening_unknown` for a number no opening has, else the opening's refusal.
    pub(super) fn answer(&self, number: &str, within: Duration) -> Answered {
        let known = number
            .parse()
            .ok()
            .and_then(|number| lock(&self.0).openings.get(&number).cloned());
        let opening = known.ok_or_else(|| rejected("terminal_opening_unknown"))?;
        let going = || Ok(Answer::Opening(number.to_owned()));
        opening.answer(within).unwrap_or_else(going)
    }
}

/// Holds a test host's start of a program for the milliseconds written in the file that
/// `CRAZYAGENT_TEST_START_HOLD` names, at most two minutes, or until that file is gone. Without
/// the variable or the file it does nothing.
#[cfg(all(feature = "test-support", debug_assertions))]
pub(super) fn hold_a_start() {
    let Some(file) = std::env::var_os("CRAZYAGENT_TEST_START_HOLD") else {
        return;
    };
    let written = std::fs::read_to_string(&file).ok();
    let Some(millis) = written.and_then(|text| text.trim().parse::<u64>().ok()) else {
        return;
    };
    eprintln!("test_start_held millis={millis}");
    let end = Instant::now() + Duration::from_millis(millis.min(120_000));
    let _ = crate::poll_support::poll_until(end, || !std::path::Path::new(&file).exists());
}

/// A shipped host holds no start.
#[cfg(not(all(feature = "test-support", debug_assertions)))]
pub(super) fn hold_a_start() {}

/// What two askers of the same terminal have in common, none for an action that opens another
/// terminal each time.
fn target_of(action: &Action) -> Option<String> {
    match action {
        Action::Project {
            project, harness, ..
        } => Some(format!("project\0{project}\0{harness:?}")),
        Action::Agent { id, .. } => Some(format!("agent\0{id}")),
        _ => None,
    }
}

impl AgentCaps {
    /// Opens a terminal on a thread of its own, or shares the opening of the same one. Input:
    /// the action. Output: the terminal, or [`Answer::Opening`] when it takes longer than a
    /// caller waits.
    ///
    /// # Errors
    ///
    /// `terminal_limit` for too many openings, else the refusal of the action.
    pub(super) fn opening(self: &Arc<Self>, action: Action) -> Answered {
        let (target, size) = (target_of(&action), action.size());
        self.in_an_opening(target, size, move |caps| caps.terminal(action))
    }

    /// Does work that ends in a terminal as an opening. Inputs: what a second asker shares it
    /// by, if anything, the size such an asker gives it and the work.
    ///
    /// # Errors
    ///
    /// `terminal_limit` for too many openings, else the refusal of the work.
    pub(crate) fn in_an_opening(
        self: &Arc<Self>,
        target: Option<String>,
        size: Option<(u16, u16)>,
        work: impl FnOnce(&Self) -> Answered + Send + 'static,
    ) -> Answered {
        let entered = self.openings.enter(target);
        let (number, opening, new) = entered.ok_or_else(|| failed("terminal_limit"))?;
        if new {
            let ending = Ending(opening);
            let caps = Arc::clone(self);
            let work = move || {
                #[cfg(test)]
                let _scope = caps.scoped();
                ending.0.end(work(&caps));
            };
            std::thread::Builder::new()
                .name("terminal-opening".to_owned())
                .spawn(work)
                .map_err(|_| failed(LOST))?;
        }
        let answer = self
            .openings
            .answer(&number.to_string(), self.answer_within)?;
        if let (false, Some((rows, cols)), Answer::Opened(id) | Answer::Running(id)) =
            (new, size, &answer)
        {
            let id = id.clone();
            let _ = self.terminal(Action::Resize { id, rows, cols });
        }
        Ok(answer)
    }
}

#[cfg(test)]
#[path = "openings_tests.rs"]
mod tests;
