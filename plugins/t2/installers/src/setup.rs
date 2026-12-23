use alloc::string::{String, ToString};
use alloc::vec::Vec;

use sdk::Refusal;
use sdk::generated::installer::QueueVerb;
use sdk::generated::setup::{Serve, Tool};

use crate::Bus;
use crate::install::{self, Kind, MANUAL_TOOL, Runs, TOOLS};

/// A tool the app reports and never installs.
pub const NO_INSTALLER: &str = "setup_no_installer";

/// Each tool with the file the host would start, and whether the app can install it. Input:
/// the host. Output: uv, Node and git, in that order.
pub(crate) fn status(keep: &mut dyn Runs) -> Result<Vec<Tool>, Refusal> {
    TOOLS
        .iter()
        .chain([MANUAL_TOOL].iter())
        .map(|id| {
            let first = keep.found(id)?.into_iter().next();
            let installable = *id != MANUAL_TOOL && keep.pin(id)?.is_some();
            let (path, version) = match first {
                Some(program) => (Some(program.path), program.version),
                None => (None, None),
            };
            Ok(Tool {
                id: id.to_string(),
                path,
                version,
                installable,
            })
        })
        .collect()
}

/// Queues the install of uv or Node. Inputs: the host and the tool id. Output: nothing,
/// or `setup_no_installer` for git, `installer_unknown` for any other id, or
/// `installer_queued`.
pub(crate) fn start(keep: &mut dyn Runs, id: &str) -> Result<(), Refusal> {
    if id == MANUAL_TOOL {
        return Err(Refusal::Failed {
            code: String::from(NO_INSTALLER),
        });
    }
    install::enqueue(keep, &[String::from(id)], QueueVerb::Install, Kind::Tool)
}

/// The installer plugin's server for the `setup` stem. It holds no state and shares the
/// installer queue, so one install runs at a time.
pub struct Setup;

/// The served provider the host's generated `served()` names for the `setup` stem.
pub static SETUP: Setup = Setup;

impl Serve for Setup {
    /// Reads the tools' status. Inputs: the bound host and the caller. Output: the tools,
    /// or the refusal.
    fn status(&self, host: &dyn sdk::Host, _caller: &'static str) -> Result<Vec<Tool>, Refusal> {
        status(&mut Bus(host))
    }

    /// Queues a tool's install. Inputs: the bound host, the caller and the id. Output:
    /// nothing, or the refusal.
    fn run(&self, host: &dyn sdk::Host, _caller: &'static str, id: String) -> Result<(), Refusal> {
        start(&mut Bus(host), &id)
    }
}

#[cfg(test)]
mod tests;
