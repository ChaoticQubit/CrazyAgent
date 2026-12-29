use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::editor_commands::before_end;
use kernel_processes::host_root::host_data_root_from;
use kernel_processes::update::read_channel;
use serde_json::{Value, json};
use tauri::{AppHandle, Runtime};

pub mod dialog;
mod engine;
pub mod host_version;
pub mod release;

#[cfg(test)]
#[path = "updates_tests.rs"]
mod tests;

const PROGRESS: &str = "update.progress";
const INSTALL: &str = "update.install";
const RESTART: &str = "update.restart";
const RESTART_ENGINE: &str = "update.restart_engine";
const KIND_STEM: &str = "update.";
const HELD_MAX: usize = 8;

/// What the app is asked to do: by an owner-confirmed `update.*` call, or by a press on the
/// line that says no engine runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Order {
    Install(String),
    Restart,
    RestartEngine,
    StartEngine,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Stage {
    #[default]
    Idle,
    Downloading,
    Installing,
    Installed,
    Failed,
}

impl Stage {
    fn word(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Downloading => "downloading",
            Self::Installing => "installing",
            Self::Installed => "installed",
            Self::Failed => "failed",
        }
    }
}

#[derive(Default)]
struct State {
    stage: Stage,
    version: Option<String>,
    downloaded: u64,
    total: Option<u64>,
    failure: Option<String>,
    engine: engine::Engine,
    changes: u64,
    seen: u64,
    held: BTreeMap<u64, Order>,
}

/// How far the running install is, shared with the task that runs it.
#[derive(Clone, Default)]
pub struct Tracker(Arc<Mutex<State>>);

const PROGRESS_STEP_BYTES: u64 = 512 * 1024;

impl Tracker {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Takes an order, refusing one the current stage forbids. Input: the order. Output:
    /// nothing, `busy`, `update_restart_pending` or `update_not_installed`.
    fn begin(&self, order: &Order) -> Result<(), &'static str> {
        let mut state = self.lock();
        if state.engine_moves() {
            return state.begin_engine(engine::Engine::Restarting);
        }
        match (order, state.stage) {
            (Order::StartEngine, _) => state.begin_engine(engine::Engine::Starting),
            (_, Stage::Downloading | Stage::Installing) => Err("busy"),
            (Order::Install(_) | Order::RestartEngine, Stage::Installed) => {
                Err("update_restart_pending")
            }
            (Order::Install(version), _) => {
                state.stage = Stage::Downloading;
                state.version = Some(version.clone());
                state.downloaded = 0;
                state.total = None;
                state.failure = None;
                state.changes += 1;
                Ok(())
            }
            (Order::Restart, Stage::Installed) => Ok(()),
            (Order::Restart, _) => Err("update_not_installed"),
            (Order::RestartEngine, _) => state.begin_engine(engine::Engine::Restarting),
        }
    }

    fn downloading(&self, downloaded: u64, total: Option<u64>) {
        let mut state = self.lock();
        let step = downloaded.saturating_sub(state.downloaded) >= PROGRESS_STEP_BYTES;
        if step || total == Some(downloaded) {
            state.downloaded = downloaded;
            state.total = total;
            state.changes += 1;
        }
    }

    fn installing(&self) {
        let mut state = self.lock();
        state.stage = Stage::Installing;
        state.changes += 1;
    }

    fn finished(&self, outcome: Result<(), &'static str>) {
        let mut state = self.lock();
        state.stage = match outcome {
            Ok(()) => Stage::Installed,
            Err(_) => Stage::Failed,
        };
        state.failure = outcome.err().map(str::to_owned);
        state.changes += 1;
    }

    fn progress(&self) -> Value {
        let state = self.lock();
        json!({
            "stage": state.stage.word(),
            "version": state.version,
            "downloaded": state.downloaded.to_string(),
            "total": state.total.map(|total| total.to_string()),
            "failure": state.failure,
        })
    }
}

/// Downloads, verifies and installs the release the owner confirmed. The installed app is
/// untouched by every refusal before the install step.
///
/// Inputs: the app, where releases come from, the confirmed version and the progress to
/// report. Output: nothing, `update_not_newer`, `update_version_changed` when the feed now
/// names another version, or the code of [`release`].
pub async fn carry_out<R: Runtime>(
    app: &AppHandle<R>,
    source: &release::Source,
    version: &str,
    tracker: &Tracker,
) -> Result<(), &'static str> {
    let mut update = release::find(app, source)
        .await?
        .ok_or("update_not_newer")?;
    if update.version != version {
        return Err("update_version_changed");
    }
    let bytes =
        release::download(&mut update, |done, total| tracker.downloading(done, total)).await?;
    tracker.installing();
    tauri::async_runtime::spawn_blocking(move || release::install(&update, &bytes))
        .await
        .map_err(|_| "update_install_failed")?
}

/// Offers a newer release when the app has no background service to ask through, so a build
/// whose service will not start can still be fixed. Only an explicit yes installs it.
///
/// Inputs: the app, where releases come from and the owner's answer for a version. Output:
/// whether an update was installed, or the code of [`carry_out`].
pub async fn rescue<R: Runtime>(
    app: &AppHandle<R>,
    source: &release::Source,
    agree: impl FnOnce(&str) -> bool,
) -> Result<bool, &'static str> {
    let Some(update) = release::find(app, source).await? else {
        return Ok(false);
    };
    if !agree(&update.version) {
        return Ok(false);
    }
    carry_out(app, source, &update.version, &Tracker::default()).await?;
    Ok(true)
}

/// Runs [`rescue`] in the background against the saved channel, asking in the OS's own
/// dialog, and restarts into what it installed.
pub fn offer_without_host<R: Runtime>(app: AppHandle<R>) {
    tauri::async_runtime::spawn(async move {
        let outcome = match published() {
            Ok(source) => rescue(&app, &source, dialog::install).await,
            Err(code) => Err(code),
        };
        match outcome {
            Ok(true) => app.request_restart(),
            Ok(false) => {}
            Err(code) => eprintln!("update_offer_failed {code}"),
        }
    });
}

/// The released feed of the channel saved in the host's state root. Output: the source,
/// `update_no_data_root`, `update_channel_invalid` or `update_key_missing`.
fn published() -> Result<release::Source, &'static str> {
    let root = host_data_root_from(|name| std::env::var_os(name)).ok_or("update_no_data_root")?;
    release::Source::published(read_channel(&root).map_err(|error| error.code)?)
}

fn order_of(capability: &str, input: &Value) -> Option<Order> {
    match capability {
        INSTALL => input["version"]
            .as_str()
            .map(|version| Order::Install(version.to_owned())),
        RESTART => Some(Order::Restart),
        RESTART_ENGINE => Some(Order::RestartEngine),
        _ => None,
    }
}

type Run = Box<dyn Fn(Order, Tracker) + Send + Sync>;

/// What follows the owner's answer about the open editors.
type Answered = Box<dyn FnOnce(bool) + Send>;

/// What a restart needs of the running app.
trait Restarts: Clone + Send + 'static {
    /// Asks whether every editor may close, and then runs `then` with the answer.
    fn may_end(&self, then: Answered);
    /// Ends the app and starts the installed one.
    fn app(&self);
    /// Restarts the engine, or starts it when none runs.
    fn engine(&self, tracker: &Tracker);
}

impl<R: Runtime> Restarts for AppHandle<R> {
    fn may_end(&self, then: Answered) {
        before_end(self, then);
    }

    fn app(&self) {
        self.request_restart();
    }

    fn engine(&self, tracker: &Tracker) {
        engine::restarted(self, tracker);
    }
}

/// Restarts the app or its engine once the owner's editors may close. An engine the owner
/// keeps is told as it was. Inputs: the running app, which restart and the tracker.
fn restart(running: impl Restarts, order: &Order, tracker: Tracker) {
    let whole = *order == Order::Restart;
    let ending = running.clone();
    running.may_end(Box::new(move |may| match (may, whole) {
        (true, true) => ending.app(),
        (true, false) => ending.engine(&tracker),
        (false, false) => tracker.stays(),
        (false, true) => {}
    }));
}

/// The app's side of `update.*`: the host checks who may call and asks the owner, and this
/// carries out what the host accepted and reports how far it is.
pub struct Updates {
    tracker: Tracker,
    run: Run,
}

impl Updates {
    fn new(run: Run) -> Self {
        Self {
            tracker: Tracker::default(),
            run,
        }
    }

    /// The updates of a running app: an install runs in the background and a restart ends
    /// the app and starts the installed one, which asks before it stops a host of the old
    /// build that still runs work.
    pub fn over<R: Runtime>(app: AppHandle<R>) -> Self {
        Self::new(Box::new(move |order, tracker| match order {
            Order::Restart | Order::RestartEngine => restart(app.clone(), &order, tracker),
            Order::StartEngine => {
                let app = app.clone();
                std::thread::spawn(move || engine::started(&app, &tracker));
            }
            Order::Install(version) => {
                let app = app.clone();
                tauri::async_runtime::spawn(async move {
                    let outcome = match published() {
                        Ok(source) => carry_out(&app, &source, &version, &tracker).await,
                        Err(code) => Err(code),
                    };
                    tracker.finished(outcome);
                });
            }
        }))
    }

    fn take(&self, order: Order) -> Result<(), &'static str> {
        self.tracker.begin(&order)?;
        (self.run)(order, self.tracker.clone());
        Ok(())
    }

    fn accept(&self, order: Order, mut answer: Value) -> Value {
        if let Err(code) = self.take(order) {
            answer["reply"] = json!({ "refused": { "kind": "failed", "code": code } });
        }
        answer
    }

    /// Starts the engine when none runs. Output: nothing, or the code of an order that still
    /// runs.
    pub fn start_engine(&self) -> Result<(), &'static str> {
        self.take(Order::StartEngine)
    }

    /// The link as the page draws it, with a restart or a failed start of the engine told over
    /// it. Input: the session's link. Output: the link.
    pub fn link(&self, link: Value) -> Value {
        self.tracker.link(link)
    }

    /// Acts on the host's answer to a plugin's call. An accepted `update.progress` answers
    /// with this app's progress, an accepted order is carried out, and a call the owner is
    /// being asked about is remembered by its ticket. Every other answer passes unchanged.
    ///
    /// Inputs: the capability, its input and the answer. Output: the answer for the page.
    pub fn answered(&self, capability: &str, input: &Value, mut answer: Value) -> Value {
        if !capability.starts_with(KIND_STEM) {
            return answer;
        }
        if let Some(ticket) = answer["ask"]["ticket"].as_u64() {
            if let Some(order) = order_of(capability, input) {
                let mut state = self.tracker.lock();
                state.held.insert(ticket, order);
                while state.held.len() > HELD_MAX {
                    state.held.pop_first();
                }
            }
            return answer;
        }
        if answer["reply"].get("ok").is_none() {
            return answer;
        }
        if capability == PROGRESS {
            answer["reply"]["ok"] = self.tracker.progress();
            return answer;
        }
        match order_of(capability, input) {
            Some(order) => self.accept(order, answer),
            None => answer,
        }
    }

    /// Acts on the host's answer to a call the owner was asked about. Inputs: the ticket, the
    /// owner's choice and the answer. Output: the answer for the page.
    pub fn settled(&self, ticket: u64, approve: bool, answer: Value) -> Value {
        let held = self.tracker.lock().held.remove(&ticket);
        match held {
            Some(order) if approve && answer["reply"].get("ok").is_some() => {
                self.accept(order, answer)
            }
            _ => answer,
        }
    }

    /// Takes the `update.*` kinds out of the pages' watches, since the host has no such
    /// events. Input: the watches. Output: the rest, and whether a page watches progress.
    pub fn watched(mut watches: Value) -> (Value, bool) {
        let mut asked = false;
        for watch in watches.as_array_mut().into_iter().flatten() {
            if let Some(kinds) = watch.get_mut("kinds").and_then(Value::as_array_mut) {
                kinds.retain(|kind| {
                    let ours = kind.as_str().is_some_and(|kind| kind == PROGRESS);
                    asked |= ours;
                    !ours
                });
            }
        }
        (watches, asked)
    }

    /// Names `update.progress` as changed in a feed answer when a page watches it and the
    /// progress moved since the last time. Inputs: the answer and whether a page watches.
    pub fn redraw(&self, found: &mut Value, asked: bool) {
        let mut state = self.tracker.lock();
        if !asked || state.changes == state.seen {
            return;
        }
        if let Some(kinds) = found.get_mut("kinds").and_then(Value::as_array_mut) {
            kinds.push(Value::from(PROGRESS));
            state.seen = state.changes;
        }
    }
}
