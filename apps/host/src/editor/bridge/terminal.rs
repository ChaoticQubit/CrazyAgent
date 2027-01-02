use std::collections::BTreeMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use kernel_sandbox::policy::AgentAccess;
use serde::Deserialize;
use serde_json::{Value, json};

use super::asks::ANSWER_WAIT;
use super::{INVALID, Nothing, Served, locked, read};
use crate::project_policy::LaunchPaths;

/// How long a read waits here for output, and how often it looks.
const READ_HOLD: Duration = Duration::from_secs(5);
const READ_LOOK: Duration = Duration::from_millis(15);
/// The most output bytes one reply holds, which fits its frame in hex.
const OUTPUT_BYTES_MAX: usize = 24 * 1024;
/// The most bytes one call types.
const INPUT_BYTES_MAX: usize = 16 * 1024;
/// How long a terminal nobody reads stays open. The editor's side reads without a pause, so
/// an older one lost its window.
const UNREAD_MAX: Duration = Duration::from_secs(30);
/// The rows and columns a terminal opens with until its window says its own.
const FIRST_SIZE: (u16, u16) = (24, 80);
const SIDE_MAX: u16 = 1000;

/// The refusal of a terminal this launch's editor did not open.
const UNKNOWN: &str = "ide_terminal_unknown";
/// The refusal where the host has no shells.
const UNSERVED: &str = "ide_terminal_unserved";

/// What a shell has shown from a position on.
pub struct Output {
    /// The bytes.
    pub data: Vec<u8>,
    /// The position after them.
    pub next: u64,
    /// How many bytes before them are gone.
    pub dropped: u64,
    /// Whether the shell ended and showed all it had.
    pub ended: bool,
}

/// What is done to an open shell.
pub enum Use<'a> {
    /// Types bytes given in hex.
    Input(&'a str),
    /// Types a command's bytes once the shell has shown something.
    First(&'a [u8]),
    /// Sets the rows and columns.
    Resize(u16, u16),
    /// Ends it.
    Close,
}

/// The host's project shells, as far as an editor reaches them.
pub trait Shells {
    /// Opens a shell of a project at a level, with the choices a command was confirmed under
    /// when there is one, and answers its id or a fixed code. The size is rows and columns.
    fn open(
        &self,
        project: &str,
        level: AgentAccess,
        confirmed: Option<&LaunchPaths>,
        size: (u16, u16),
    ) -> Result<String, String>;
    /// Reads a shell's output from a position on, without a wait.
    fn output(&self, id: &str, from: u64) -> Result<Output, String>;
    /// Uses a shell.
    fn put(&self, id: &str, what: Use<'_>) -> Result<(), String>;
}

/// The shells one launch's editor shows, each with when it was last read.
#[derive(Default)]
pub(super) struct Shown(Mutex<BTreeMap<String, Instant>>);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Open {
    level: AgentAccess,
    rows: u16,
    cols: u16,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct From {
    terminal: String,
    from: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    terminal: String,
    data_hex: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Resize {
    terminal: String,
    rows: u16,
    cols: u16,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct One {
    terminal: String,
}

fn sized(rows: u16, cols: u16) -> Result<(u16, u16), String> {
    let fits = |side: u16| (1..=SIDE_MAX).contains(&side);
    (fits(rows) && fits(cols))
        .then_some((rows, cols))
        .ok_or_else(|| INVALID.to_owned())
}

impl Served {
    fn shells(&self) -> Result<&dyn Shells, String> {
        self.agents.shells().ok_or_else(|| UNSERVED.to_owned())
    }

    /// Serves one call about a terminal. Inputs: the word after `ide.terminal_` and the
    /// arguments. Every id but one this launch's editor opened is refused, so no terminal of
    /// the app is reached.
    pub(super) fn terminal(&self, name: &str, args: Value) -> Result<Value, String> {
        match name {
            "open" => {
                let Open { level, rows, cols } = read(args)?;
                let size = sized(rows, cols)?;
                if !locked(&self.opens).take(Instant::now()) {
                    return Err("ide_terminals_too_many".to_owned());
                }
                let id = self.opened(level, None, size)?;
                Ok(json!({ "terminal": id }))
            }
            "read" => {
                let From { terminal, from } = read(args)?;
                self.output(&terminal, from)
            }
            "input" => {
                let Input { terminal, data_hex } = read(args)?;
                if data_hex.len() > 2 * INPUT_BYTES_MAX {
                    return Err(INVALID.to_owned());
                }
                self.used(&terminal, Use::Input(&data_hex))
            }
            "resize" => {
                let Resize {
                    terminal,
                    rows,
                    cols,
                } = read(args)?;
                let (rows, cols) = sized(rows, cols)?;
                self.used(&terminal, Use::Resize(rows, cols))
            }
            "close" => {
                let One { terminal } = read(args)?;
                self.own(&terminal)?;
                self.shut(&terminal).map(|()| Value::Null)
            }
            "close_all" => {
                let Nothing {} = read(args)?;
                self.shut_every();
                Ok(Value::Null)
            }
            _ => Err(INVALID.to_owned()),
        }
    }

    /// Opens a shell and keeps it as this launch's, or ends it when the launch ended
    /// meanwhile.
    fn opened(
        &self,
        level: AgentAccess,
        confirmed: Option<&LaunchPaths>,
        size: (u16, u16),
    ) -> Result<String, String> {
        let id = self.shells()?.open(&self.project, level, confirmed, size)?;
        locked(&self.shown.0).insert(id.clone(), Instant::now());
        if self.grant().ended {
            let _ = self.shut(&id);
            return Err("ide_capability_refused".to_owned());
        }
        Ok(id)
    }

    fn own(&self, id: &str) -> Result<(), String> {
        match locked(&self.shown.0).get_mut(id) {
            Some(read) => {
                *read = Instant::now();
                Ok(())
            }
            None => Err(UNKNOWN.to_owned()),
        }
    }

    fn used(&self, id: &str, what: Use<'_>) -> Result<Value, String> {
        self.own(id)?;
        self.shells()?.put(id, what).map(|()| Value::Null)
    }

    /// Reads a shell, waiting a little for output. A shell the host ended by itself, as when
    /// the project's access was narrowed, answers its refusal.
    fn output(&self, id: &str, from: u64) -> Result<Value, String> {
        let until = Instant::now() + READ_HOLD;
        loop {
            self.own(id)?;
            let mut seen = self.shells()?.output(id, from)?;
            let waits = seen.data.is_empty() && !seen.ended && Instant::now() < until;
            if waits && !self.grant().ended {
                std::thread::sleep(READ_LOOK);
                continue;
            }
            if seen.data.len() > OUTPUT_BYTES_MAX {
                let over = seen.data.len() - OUTPUT_BYTES_MAX;
                seen.data.truncate(OUTPUT_BYTES_MAX);
                seen.next -= over as u64;
                seen.ended = false;
            }
            let hex: String = seen.data.iter().map(|byte| format!("{byte:02x}")).collect();
            return Ok(json!({
                "data_hex": hex,
                "next": seen.next,
                "dropped": seen.dropped,
                "ended": seen.ended,
            }));
        }
    }

    /// Ends a shell of this launch. One that is already gone is no error.
    ///
    /// # Errors
    ///
    /// The code of an end that failed, after which the shell is no longer shown.
    fn shut(&self, id: &str) -> Result<(), String> {
        let known = locked(&self.shown.0).remove(id).is_some();
        if known && let Ok(shells) = self.shells() {
            match shells.put(id, Use::Close) {
                Err(code) if code != "terminal_unknown" => {
                    eprintln!("editor_terminal_unclosed id={id} {code}");
                    return Err(code);
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Ends the shells nobody has read for longer than a lease. Input: the time.
    pub(crate) fn sweep(&self, now: Instant) {
        self.shut_all(|read| now.saturating_duration_since(read) > UNREAD_MAX);
    }

    /// Ends every shell of this launch, as when it ends or its window starts again.
    pub(super) fn shut_every(&self) {
        self.shut_all(|_| true);
    }

    fn shut_all(&self, over: impl Fn(Instant) -> bool) {
        let ids: Vec<String> = locked(&self.shown.0)
            .iter()
            .filter(|(_, read)| over(**read))
            .map(|(id, _)| id.clone())
            .collect();
        for id in ids {
            let _ = self.shut(&id);
        }
    }

    /// Opens a new shell under the choices the owner confirmed, has the editor show it, and
    /// types the command only once it is shown. The editor is told the shell's id and never the
    /// command. Inputs: the confirmed choices and the bytes to type. Output: the shell's id.
    ///
    /// # Errors
    ///
    /// A fixed code, on which the shell is closed and nothing was typed, but for the shell's
    /// own refusal of the bytes.
    pub(crate) fn run(&self, confirmed: &LaunchPaths, keys: &[u8]) -> Result<String, String> {
        let level = confirmed.policy().access;
        let id = self.opened(level, Some(confirmed), FIRST_SIZE)?;
        let what = json!({ "kind": "terminal", "terminal": id });
        let typed = match self.asks.put(what, ANSWER_WAIT) {
            Ok(()) => self
                .own(&id)
                .and_then(|()| self.shells()?.put(&id, Use::First(keys))),
            Err(code) => Err(code.to_owned()),
        };
        if typed.is_err() {
            let _ = self.shut(&id);
        }
        typed.map(|()| id)
    }
}
