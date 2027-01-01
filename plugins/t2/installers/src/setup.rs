use alloc::string::{String, ToString};
use alloc::vec::Vec;

use sdk::Refusal;
use sdk::generated::installer::QueueVerb;
use sdk::generated::setup::{self, Serve, SetupSkipped, Tool};

use crate::Bus;
use crate::install::{self, Kind, MANUAL_TOOL, POWERSHELL, Runs, TOOLS};

/// A tool the app reports and never installs.
pub const NO_INSTALLER: &str = "setup_no_installer";

/// Each tool with the file the host would start, whether the app can install it and, for a
/// missing one, the owner's own copy the app does not use. Input: the host. Output: each tool
/// the app installs, in [`TOOLS`]'s order, then git. PowerShell 7 is left out where it is
/// neither found nor offered, as on macOS and Linux.
pub(crate) fn status(keep: &mut dyn Runs) -> Result<Vec<Tool>, Refusal> {
    TOOLS
        .iter()
        .chain([MANUAL_TOOL].iter())
        .filter_map(|id| tool(keep, id).transpose())
        .collect()
}

/// One tool as [`status`] gives it. Inputs: the host and the id. Output: it, or none for
/// PowerShell 7 where it is neither found nor offered.
fn tool(keep: &mut dyn Runs, id: &str) -> Result<Option<Tool>, Refusal> {
    let first = keep.found(id)?.into_iter().next();
    let installable = id != MANUAL_TOOL && keep.pin(id)?.is_some();
    if id == POWERSHELL && first.is_none() && !installable {
        return Ok(None);
    }
    let (path, version) = match first {
        Some(program) => (Some(program.path), program.version),
        None => (None, None),
    };
    let other = match path {
        None => keep.elsewhere(id)?,
        Some(_) => None,
    };
    Ok(Some(Tool {
        id: id.to_string(),
        path,
        version,
        installable,
        other,
    }))
}

/// Queues the install of one of [`TOOLS`]. Inputs: the host and the tool id. Output: nothing,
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

/// Queues the removal of a tool the app installed in a folder of its own. Inputs: the host and
/// the tool id. Output: nothing, or `installer_not_removable`, `installer_unknown` or
/// `installer_queued`.
pub(crate) fn remove(keep: &mut dyn Runs, id: &str) -> Result<(), Refusal> {
    install::enqueue(keep, &[String::from(id)], QueueVerb::Remove, Kind::Tool)
}

/// The stored skipped steps, one id a line.
pub const SKIPPED_KEY: &str = "skipped_steps";

/// A first-run step id the app does not have.
pub const STEP_UNKNOWN: &str = "setup_step_unknown";

/// The first-run steps the owner may skip.
const STEPS: [&str; 4] = ["profile", "tools", "harnesses", "accounts"];

/// The steps the owner skipped, in the app's order. Input: the store. Output: the ids.
pub(crate) fn skipped(keep: &mut dyn Runs) -> Result<Vec<String>, Refusal> {
    let stored = keep.get(SKIPPED_KEY)?.unwrap_or_default();
    Ok(STEPS
        .iter()
        .filter(|step| {
            stored
                .split(|byte| *byte == b'\n')
                .any(|one| one == step.as_bytes())
        })
        .map(|step| step.to_string())
        .collect())
}

/// Records a skipped step; skipping it again changes nothing. Inputs: the store and the step
/// id. Output: nothing, or `setup_step_unknown`.
pub(crate) fn skip(keep: &mut dyn Runs, step: &str) -> Result<(), Refusal> {
    if !STEPS.contains(&step) {
        return Err(Refusal::Failed {
            code: String::from(STEP_UNKNOWN),
        });
    }
    let mut steps = skipped(keep)?;
    if !steps.iter().any(|one| one == step) {
        steps.push(step.to_string());
        keep.put(SKIPPED_KEY, steps.join("\n").into_bytes())?;
    }
    Ok(())
}

/// The installer plugin's server for the `setup` stem. It keeps the skipped first-run steps
/// and shares the installer queue, so one install runs at a time.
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

    /// Queues a tool's removal. Inputs: the bound host, the caller and the id. Output:
    /// nothing, or the refusal.
    fn remove(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        id: String,
    ) -> Result<(), Refusal> {
        remove(&mut Bus(host), &id)
    }

    /// Reads the skipped first-run steps. Inputs: the bound host and the caller. Output: the
    /// ids, or the refusal.
    fn skipped(&self, host: &dyn sdk::Host, _caller: &'static str) -> Result<Vec<String>, Refusal> {
        skipped(&mut Bus(host))
    }

    /// Records a skipped first-run step and tells watchers. Inputs: the bound host, the
    /// caller and the step id. Output: nothing, or the refusal. A refused event costs only a
    /// redraw.
    fn skip(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        step: String,
    ) -> Result<(), Refusal> {
        skip(&mut Bus(host), &step)?;
        let _ = setup::emit_setup_skipped(host, &SetupSkipped { step });
        Ok(())
    }
}

#[cfg(test)]
mod tests;
