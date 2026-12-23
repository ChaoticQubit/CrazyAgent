//! The roadmap, the research reports and the overview refresh a project waits for.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use sdk::Refusal;
use sdk::generated::projects::{RefreshWhen, Roadmap};
use sdk::generated::storage;

use crate::edit::registered;
use crate::overview::{self, ROADMAP_SLOT, TAB_BYTES_MAX};
use crate::page::{record_invalid, rejected};

/// The key prefix of a project's research reports; the project id, `/` and the research
/// kind follow it.
const REPORT: &str = "x/";

/// The key prefix of a project whose overview waits to be written; the project id follows.
const REFRESH_WANTED: &str = "q/";

/// The most bytes of one research report.
const REPORT_BYTES_MAX: usize = 16 * 1024;

/// The most bytes of a research kind.
const KIND_BYTES_MAX: usize = 64;

/// Reads a project's roadmap with its proposal. Inputs: the plugin's host and the project.
/// Output: the roadmap, one never written empty at version 0, `projects_unknown`,
/// `projects_record_invalid` or the bus refusal.
pub fn roadmap(host: &dyn sdk::Host, project: String) -> Result<Roadmap, Refusal> {
    registered(host, &project)?;
    let (text, version, edited, proposal) = overview::held(host, &project, ROADMAP_SLOT)?;
    Ok(Roadmap {
        text: text.into_bytes(),
        version,
        edited,
        proposal_version: proposal.as_ref().map_or(0, |(_, version)| *version),
        proposal: proposal.map(|(text, _)| text.into_bytes()),
    })
}

/// Replaces the roadmap with the proposal the owner looked at. Inputs and output as
/// [`crate::overview_accept`], for the roadmap.
pub fn roadmap_accept(
    host: &dyn sdk::Host,
    project: String,
    version: u64,
    proposal_version: u64,
) -> Result<u64, Refusal> {
    registered(host, &project)?;
    overview::accept(host, &project, ROADMAP_SLOT, version, proposal_version)
}

/// Drops the roadmap's proposal. Output: nothing, `overview_no_proposal`,
/// `projects_unknown` or the bus refusal.
pub fn roadmap_reject(host: &dyn sdk::Host, project: String) -> Result<(), Refusal> {
    registered(host, &project)?;
    overview::reject(host, &project, ROADMAP_SLOT)
}

/// Keeps a planner's roadmap as the roadmap's proposal. Output: nothing,
/// `overview_tab_invalid`, `projects_unknown` or the bus refusal.
pub fn roadmap_propose(host: &dyn sdk::Host, project: &str, text: String) -> Result<(), Refusal> {
    assert!(TAB_BYTES_MAX >= REPORT_BYTES_MAX);
    overview::propose(host, project, ROADMAP_SLOT, text)
}

/// Asks for the project's overview to be written again. Output: nothing,
/// `projects_unknown` or the bus refusal.
pub fn overview_refresh(host: &dyn sdk::Host, project: String) -> Result<(), Refusal> {
    registered(host, &project)?;
    storage::put(host, format!("{REFRESH_WANTED}{project}"), Vec::from([1]))
}

/// The key of a report, `projects_research_kind_invalid` for a kind that is not a short
/// lowercase name.
fn report_key(project: &str, kind: &str) -> Result<String, Refusal> {
    let named = !kind.is_empty()
        && kind.len() <= KIND_BYTES_MAX
        && kind.bytes().all(|c| c.is_ascii_lowercase() || c == b'_');
    if !named {
        return Err(rejected("projects_research_kind_invalid"));
    }
    Ok(format!("{REPORT}{project}/{kind}"))
}

/// Keeps a research report over the earlier one of its kind and, unless the project turned
/// overview refreshes off, asks for the overview to be written again. Output: nothing,
/// `projects_report_too_large`, a kind or project rejection, or the bus refusal.
pub fn report_save(
    host: &dyn sdk::Host,
    project: &str,
    kind: &str,
    text: String,
) -> Result<(), Refusal> {
    registered(host, project)?;
    if text.len() > REPORT_BYTES_MAX {
        return Err(rejected("projects_report_too_large"));
    }
    storage::put(host, report_key(project, kind)?, text.into_bytes())?;
    if overview::settings(host, project)?.overview != RefreshWhen::Off {
        overview_refresh(host, project.into())?;
    }
    Ok(())
}

/// Reads a research report. Output: it, none when never written, or a rejection.
pub fn report(host: &dyn sdk::Host, project: &str, kind: &str) -> Result<Option<String>, Refusal> {
    let Some(bytes) = storage::get(host, report_key(project, kind)?)? else {
        return Ok(None);
    };
    String::from_utf8(bytes)
        .map(Some)
        .map_err(|_| record_invalid())
}

/// The projects whose overview waits to be written, the first page of them.
pub fn refreshes_wanted(host: &dyn sdk::Host) -> Result<Vec<String>, Refusal> {
    let page = storage::keys(host, Some(REFRESH_WANTED.into()))?;
    Ok(page
        .keys
        .iter()
        .map_while(|key| key.strip_prefix(REFRESH_WANTED).map(String::from))
        .collect())
}

/// Takes back the wish for a project's overview once it is being written.
pub fn refresh_started(host: &dyn sdk::Host, project: &str) -> Result<(), Refusal> {
    storage::remove(host, format!("{REFRESH_WANTED}{project}"))?;
    Ok(())
}

/// Removes the reports and the wish kept for a project.
pub(crate) fn forget(host: &dyn sdk::Host, project: &str) -> Result<(), Refusal> {
    let prefix = format!("{REPORT}{project}/");
    let page = storage::keys(host, Some(prefix.clone()))?;
    for key in page.keys.iter().take_while(|key| key.starts_with(&prefix)) {
        storage::remove(host, key.clone())?;
    }
    refresh_started(host, project)
}
