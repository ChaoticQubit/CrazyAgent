use std::path::Path;
use std::time::Duration;

use bus_gateway::listener;
use kernel_processes::service::{Service, ServiceError};
use serde_json::Value;

use crate::sdk_service::{Manager, OsManager};

const ASK_WAIT: Duration = Duration::from_secs(5);
#[cfg(unix)]
const LEAVE_WAIT: Duration = Duration::from_secs(30);
const STEP: Duration = Duration::from_millis(100);

/// An engine that answers for this app's data folder, whoever started it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Engine {
    /// Its process, none when it is too old to say.
    pub pid: Option<u32>,
    /// How many pieces of work end with it, none when that is unknown.
    pub work: Option<u64>,
}

/// What a word does with the service manager and the engine, beyond asking and installing.
pub trait Control: Manager {
    /// Removes this service. Input: the service.
    ///
    /// # Errors
    ///
    /// The manager's refusal.
    fn uninstall(&self, service: &Service) -> Result<(), ServiceError>;

    /// Starts the installed service. Input: the service.
    ///
    /// # Errors
    ///
    /// The manager's refusal.
    fn start(&self, service: &Service) -> Result<(), ServiceError>;

    /// Stops the service and keeps it installed. Input: the service.
    ///
    /// # Errors
    ///
    /// The manager's refusal.
    fn stop(&self, service: &Service) -> Result<(), ServiceError>;

    /// The engine that answers for the service's data folder. Input: the service. Output: the
    /// engine, or none when nothing answers.
    fn engine(&self, service: &Service) -> Option<Engine>;

    /// Whether an engine, answering or not, holds the service's data folder, so that no other
    /// can start on it yet. Input: the service.
    fn held(&self, service: &Service) -> bool;

    /// Ends an engine the service manager did not start and waits until it has left. Inputs:
    /// the service and the engine.
    ///
    /// # Errors
    ///
    /// Why it could not be ended, or that it still runs.
    fn end(&self, service: &Service, engine: &Engine) -> Result<(), ServiceError>;

    /// Waits a moment before the manager is asked again.
    fn pause(&self) {
        std::thread::sleep(STEP);
    }
}

impl Control for OsManager {
    fn uninstall(&self, service: &Service) -> Result<(), ServiceError> {
        service.uninstall()
    }

    fn start(&self, service: &Service) -> Result<(), ServiceError> {
        service.start()
    }

    fn stop(&self, service: &Service) -> Result<(), ServiceError> {
        service.stop()
    }

    fn engine(&self, service: &Service) -> Option<Engine> {
        answering(&service.root)
    }

    fn held(&self, service: &Service) -> bool {
        crate::layout::instance_held(&service.root)
    }

    fn end(&self, service: &Service, engine: &Engine) -> Result<(), ServiceError> {
        end_process(&service.root, engine)
    }
}

/// Asks the engine of a data folder who it is. Input: the folder. Output: what it said; an
/// engine that is there and says nothing of itself is still one.
pub(super) fn answering(root: &Path) -> Option<Engine> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .ok()?;
    let endpoint = listener::host_endpoint(root);
    let asked = listener::exchange(&endpoint, br#"{"op":"version"}"#, ASK_WAIT);
    match runtime.block_on(asked) {
        Ok(reply) => Some(said(&reply)),
        Err(error) => {
            use std::io::ErrorKind::{ConnectionRefused, NotFound};
            let gone = matches!(error.kind(), NotFound | ConnectionRefused);
            (!gone).then(Engine::default)
        }
    }
}

fn said(reply: &[u8]) -> Engine {
    let reply: Value = serde_json::from_slice(reply).unwrap_or_default();
    let counted = reply["uncounted"] == Value::Bool(false);
    Engine {
        pid: reply["pid"]
            .as_u64()
            .and_then(|pid| u32::try_from(pid).ok()),
        work: reply["agents"].as_u64().filter(|_| counted),
    }
}

#[cfg(unix)]
pub(super) fn end_process(root: &Path, engine: &Engine) -> Result<(), ServiceError> {
    use rustix::process::{Pid, Signal, kill_process};
    let pid = engine
        .pid
        .filter(|pid| *pid > 1 && *pid != std::process::id())
        .and_then(|pid| Pid::from_raw(i32::try_from(pid).ok()?))
        .ok_or_else(|| {
            ServiceError("The engine that runs doesn't say which process it is.".to_owned())
        })?;
    kill_process(pid, Signal::TERM)
        .map_err(|error| ServiceError(format!("Couldn't end the engine: {error}")))?;
    let asked = std::time::Instant::now();
    while answering(root).is_some_and(|now| now.pid == engine.pid) {
        if asked.elapsed() > LEAVE_WAIT {
            return Err(ServiceError(format!(
                "The engine (process {}) was asked to end and still runs.",
                pid.as_raw_nonzero()
            )));
        }
        std::thread::sleep(STEP);
    }
    Ok(())
}

#[cfg(not(unix))]
pub(super) fn end_process(_: &Path, engine: &Engine) -> Result<(), ServiceError> {
    let process = engine
        .pid
        .map_or(String::new(), |pid| format!(" (process {pid})"));
    Err(ServiceError(format!(
        "The engine that runs{process} was not started by the login service. End it in Task \
         Manager, then try again."
    )))
}
