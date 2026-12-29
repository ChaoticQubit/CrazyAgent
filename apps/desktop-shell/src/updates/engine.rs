//! The app's background engine: where a restart or a start of it is, told over the link the
//! pages draw, and the two that move it.

use std::path::PathBuf;
use std::sync::PoisonError;

use host_client::restart::{Outcome, restart, start_again};
use host_client::session::{DESKTOP_SLOT, Session};
use serde_json::{Value, json};
use tauri::{AppHandle, Manager, Runtime};

use super::{Stage, State, Tracker, dialog, host_version};
use crate::link::{self, Link, Sidecar};

#[cfg(test)]
#[path = "engine_tests.rs"]
mod tests;

/// The refusal of an engine order while another one still runs.
const ENGINE_BUSY: &str = "engine_restarting";

/// Where the engine is, as this app moves it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) enum Engine {
    /// Nothing moves it. The link says whether it answers.
    #[default]
    Settled,
    Restarting,
    /// The old engine has not left yet after a long wait.
    Leaving,
    Starting,
    /// No engine runs. Holds why none started.
    Down(String),
}

impl State {
    /// Takes an order for the engine. Input: the state it moves to. Output: nothing, or
    /// [`ENGINE_BUSY`] while an earlier order still runs.
    pub(super) fn begin_engine(&mut self, to: Engine) -> Result<(), &'static str> {
        if self.engine_moves() {
            return Err(ENGINE_BUSY);
        }
        if self.stage == Stage::Idle {
            self.failure = None;
        }
        self.engine = to;
        self.changes += 1;
        Ok(())
    }

    pub(super) fn engine_moves(&self) -> bool {
        matches!(
            self.engine,
            Engine::Restarting | Engine::Leaving | Engine::Starting
        )
    }
}

impl Tracker {
    fn move_engine(&self, to: Engine) {
        let mut state = self.lock();
        state.engine = to;
        state.changes += 1;
    }

    /// The owner kept the engine to save files first, so it is as it was before the press.
    pub(super) fn stays(&self) {
        self.move_engine(Engine::Settled);
    }

    /// The old engine serves on, which the Updates page tells. Input: the code of why.
    fn kept(&self, code: String) {
        let mut state = self.lock();
        state.engine = Engine::Settled;
        state.stage = Stage::Idle;
        state.failure = Some(code);
        state.changes += 1;
    }

    /// The link as the page draws it, with a moving or missing engine told over it. An engine
    /// that answers after none started is running again. Input: the session's link. Output:
    /// the link.
    pub(super) fn link(&self, link: Value) -> Value {
        let mut state = self.lock();
        let (word, failure) = match &state.engine {
            Engine::Settled => return link,
            Engine::Down(_) if link["connected"] == true => {
                state.engine = Engine::Settled;
                return link;
            }
            Engine::Restarting => ("host_restarting", None),
            Engine::Leaving => ("host_leaving", None),
            Engine::Starting => ("host_starting", None),
            Engine::Down(why) => ("host_failed", Some(why.clone())),
        };
        json!({ "state": word, "connected": false, "failure": failure })
    }

    /// Carries out an engine order the tracker took. Inputs: the work, given what to do once
    /// the old engine takes long to leave, and what takes the engine now in use, or none when
    /// no engine runs.
    fn carry<H>(&self, work: impl FnOnce(&dyn Fn()) -> Outcome<H>, used: impl FnOnce(Option<H>)) {
        match work(&|| self.move_engine(Engine::Leaving)) {
            Outcome::Serving(host) => {
                used(Some(host));
                self.move_engine(Engine::Settled);
            }
            Outcome::Kept(code) => self.kept(code),
            Outcome::Down(why) => {
                used(None);
                self.move_engine(Engine::Down(why));
            }
        }
    }
}

/// Keeps the engine now in use, then lets the session find out whether it answers. Inputs: the
/// app and the engine, none when no engine runs, which keeps the old one's place.
fn used<R: Runtime>(app: &AppHandle<R>, host: Option<(Option<Sidecar>, PathBuf)>) {
    let session = app.state::<Session>();
    if let Some((sidecar, endpoint)) = host {
        let slot = app.state::<crate::Host>();
        let mut slot = slot.0.lock().unwrap_or_else(PoisonError::into_inner);
        let before = std::mem::replace(&mut *slot, sidecar);
        drop(slot);
        if let Some(mut before) = before {
            before.exited();
        }
        session.serve(endpoint);
    }
    tauri::async_runtime::block_on(session.status());
}

fn start() -> (Option<Sidecar>, Link) {
    link::open(std::env::current_exe())
}

/// Stops the app's engine, its running work with it, and starts it again. It blocks, so it
/// runs on a thread of its own. Inputs: the running app and the tracker that took the order.
pub(super) fn restarted<R: Runtime>(app: &AppHandle<R>, tracker: &Tracker) {
    let endpoint = {
        let slot = app.state::<crate::Host>();
        let slot = slot.0.lock().unwrap_or_else(PoisonError::into_inner);
        slot.as_ref()
            .map(|sidecar| sidecar.endpoint().to_path_buf())
    };
    let Some(endpoint) = endpoint else {
        return started(app, tracker);
    };
    tracker.carry(
        |slow| restart(&endpoint, DESKTOP_SLOT, start, slow),
        |host| used(app, host),
    );
}

/// Starts the engine when none serves, by the rule the app opens with, which stops no newer
/// engine and asks before it ends work. It blocks, so it runs on a thread of its own. Inputs:
/// the running app and the tracker that took the order.
pub(super) fn started<R: Runtime>(app: &AppHandle<R>, tracker: &Tracker) {
    tracker.carry(
        |_| match host_version::settle(start_again(start), dialog::stop_agents, start) {
            (sidecar, Link::Serving(endpoint)) => Outcome::Serving((sidecar, endpoint)),
            (_, Link::Failed(why)) => Outcome::Down(why),
        },
        |host| used(app, host),
    );
}
