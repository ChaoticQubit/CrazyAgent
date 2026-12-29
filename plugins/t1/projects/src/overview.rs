use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use sdk::Refusal;
use sdk::generated::projects::{
    ApplyWhen, Overview, OverviewTab, OverviewTabId, RefreshSettings, RefreshWhen,
};
use sdk::generated::storage;

use crate::edit::registered;
use crate::page::{record_invalid, rejected};
use crate::record::{Reader, Writer};

/// The key prefix of a saved tab; the project id, `/` and the tab's number follow it.
const TAB: &str = "o/";

/// The key prefix of a tab's proposal, keyed as a saved tab is.
const PROPOSAL: &str = "n/";

/// The key prefix of a project's refresh settings; the project id follows it.
const REFRESH: &str = "r/";

/// The most bytes one tab's text holds, as in 2.4.4.
pub(crate) const TAB_BYTES_MAX: usize = 24 * 1024;

/// The tabs in the order a key numbers them and the overview lists them.
const TABS: [OverviewTabId; 4] = [
    OverviewTabId::QuickInfo,
    OverviewTabId::Features,
    OverviewTabId::Competitors,
    OverviewTabId::InstallAndUse,
];

/// The refresh choices in the order a settings record numbers them, the default first.
const REFRESHES: [RefreshWhen; 3] = [
    RefreshWhen::AfterLanding,
    RefreshWhen::RefreshOnly,
    RefreshWhen::Off,
];

/// The apply choices in the order a settings record numbers them, the default first.
const APPLIES: [ApplyWhen; 2] = [ApplyWhen::AlwaysAsk, ApplyWhen::WhenUnedited];

/// A saved tab or a proposal as its record holds it.
struct Text {
    version: u64,
    edited: bool,
    text: String,
}

/// The slot of the roadmap, past the tabs'.
pub(crate) const ROADMAP_SLOT: usize = TABS.len();

/// The key prefix of a project's proposal counter; the project id follows it.
const COUNTER: &str = "c/";

/// The number a key gives a tab.
fn slot(tab: OverviewTabId) -> usize {
    let number = TABS.iter().position(|known| *known == tab);
    number.expect("every tab is numbered")
}

/// The key of a document's record under a prefix.
fn key(prefix: &str, project: &str, slot: usize) -> String {
    assert!(slot <= ROADMAP_SLOT);
    format!("{prefix}{project}/{slot}")
}

/// Reads a tab's record. Inputs: the plugin's host and the key. Output: the record, none
/// when never written, `projects_record_invalid` or the bus refusal.
fn read(host: &dyn sdk::Host, key: String) -> Result<Option<Text>, Refusal> {
    let Some(bytes) = storage::get(host, key)? else {
        return Ok(None);
    };
    let mut record = Reader::new(&bytes)?;
    let version = record.number()?;
    let edited = record.byte()? != 0;
    let text = record.text()?;
    record.end()?;
    Ok(Some(Text {
        version,
        edited,
        text,
    }))
}

/// Writes a record. Inputs: the plugin's host, the key and the record.
fn write(host: &dyn sdk::Host, at: String, saved: &Text) -> Result<(), Refusal> {
    assert!(saved.text.len() <= TAB_BYTES_MAX);
    let mut record = Writer::new();
    record.number(saved.version);
    record.byte(u8::from(saved.edited));
    record.text(&saved.text);
    storage::put(host, at, record.finish())
}

/// Reads a project's refresh settings, the first choice of each where none were saved.
pub(crate) fn settings(host: &dyn sdk::Host, project: &str) -> Result<RefreshSettings, Refusal> {
    let Some(bytes) = storage::get(host, format!("{REFRESH}{project}"))? else {
        return Ok(RefreshSettings {
            overview: REFRESHES[0],
            apply: APPLIES[0],
            roadmap: REFRESHES[0],
        });
    };
    let mut record = Reader::new(&bytes)?;
    let mut number = || record.byte().map(usize::from);
    let (overview, apply, roadmap) = (number()?, number()?, number()?);
    record.end()?;
    Ok(RefreshSettings {
        overview: *REFRESHES.get(overview).ok_or_else(record_invalid)?,
        apply: *APPLIES.get(apply).ok_or_else(record_invalid)?,
        roadmap: *REFRESHES.get(roadmap).ok_or_else(record_invalid)?,
    })
}

/// Reads a project's overview: every tab, an unwritten one empty at version 0, with its
/// proposal where one waits, and the refresh settings. Inputs: the plugin's host and the
/// project id. Output: the overview, `projects_unknown`, `projects_record_invalid` or the
/// bus refusal.
pub fn overview(host: &dyn sdk::Host, project: String) -> Result<Overview, Refusal> {
    registered(host, &project)?;
    let mut tabs = Vec::with_capacity(TABS.len());
    for tab in TABS {
        let saved = read(host, key(TAB, &project, slot(tab)))?;
        let proposal = read(host, key(PROPOSAL, &project, slot(tab)))?;
        let version = saved.as_ref().map_or(0, |saved| saved.version);
        let edited = saved.as_ref().is_some_and(|saved| saved.edited);
        tabs.push(OverviewTab {
            tab,
            text: saved.map_or_else(Vec::new, |saved| saved.text.into_bytes()),
            version,
            edited,
            proposal_version: proposal.as_ref().map_or(0, |proposal| proposal.version),
            proposal: proposal.map(|proposal| proposal.text.into_bytes()),
        });
    }
    Ok(Overview {
        tabs,
        refresh: settings(host, &project)?,
    })
}

/// Saves the owner's text of a tab over the version the owner read. Inputs: the plugin's
/// host, the project, the tab, the UTF-8 text and that version, 0 for a tab never written.
/// Output: the new version, `overview_tab_empty`, `overview_tab_too_large`,
/// `overview_tab_invalid`, `overview_tab_changed`, `projects_unknown` or the bus refusal.
pub fn overview_save(
    host: &dyn sdk::Host,
    project: String,
    tab: OverviewTabId,
    text: Vec<u8>,
    version: u64,
) -> Result<u64, Refusal> {
    if text.len() > TAB_BYTES_MAX {
        return Err(rejected("overview_tab_too_large"));
    }
    let text = String::from_utf8(text).map_err(|_| rejected("overview_tab_invalid"))?;
    if text.trim().is_empty() {
        return Err(rejected("overview_tab_empty"));
    }
    if text.contains('\0') {
        return Err(rejected("overview_tab_invalid"));
    }
    registered(host, &project)?;
    save(host, &project, slot(tab), text, version)
}

/// Writes the owner's text over the version the owner read. Output: the new version, or
/// `overview_tab_changed`.
pub(crate) fn save(
    host: &dyn sdk::Host,
    project: &str,
    slot: usize,
    text: String,
    version: u64,
) -> Result<u64, Refusal> {
    let at = key(TAB, project, slot);
    let current = read(host, at.clone())?.map_or(0, |saved| saved.version);
    if current != version {
        return Err(rejected("overview_tab_changed"));
    }
    let next = current.checked_add(1).ok_or_else(record_invalid)?;
    let saved = Text {
        version: next,
        edited: true,
        text,
    };
    write(host, at, &saved)?;
    Ok(next)
}

/// Replaces a tab with the proposal the owner looked at. Inputs: the plugin's host, the
/// project, the tab, the tab's version and the proposal's version as the owner read them.
/// Output: the new version, `overview_no_proposal`, `overview_proposal_changed`,
/// `overview_tab_changed`, `projects_unknown` or the bus refusal.
pub fn overview_accept(
    host: &dyn sdk::Host,
    project: String,
    tab: OverviewTabId,
    version: u64,
    proposal_version: u64,
) -> Result<u64, Refusal> {
    registered(host, &project)?;
    accept(host, &project, slot(tab), version, proposal_version)
}

/// [`overview_accept`] for a document of a registered project.
pub(crate) fn accept(
    host: &dyn sdk::Host,
    project: &str,
    slot: usize,
    version: u64,
    proposal_version: u64,
) -> Result<u64, Refusal> {
    let from = key(PROPOSAL, project, slot);
    let proposal = read(host, from.clone())?.ok_or_else(|| rejected("overview_no_proposal"))?;
    if proposal.version != proposal_version {
        return Err(rejected("overview_proposal_changed"));
    }
    let at = key(TAB, project, slot);
    let current = read(host, at.clone())?.map_or(0, |saved| saved.version);
    if current != version {
        return Err(rejected("overview_tab_changed"));
    }
    let next = current.checked_add(1).ok_or_else(record_invalid)?;
    let saved = Text {
        version: next,
        edited: false,
        text: proposal.text,
    };
    write(host, at, &saved)?;
    storage::remove(host, from)?;
    Ok(next)
}

/// Drops the proposal a tab holds. Inputs: the plugin's host, the project and the tab.
/// Output: nothing, `overview_no_proposal`, `projects_unknown` or the bus refusal.
pub fn overview_reject(
    host: &dyn sdk::Host,
    project: String,
    tab: OverviewTabId,
) -> Result<(), Refusal> {
    registered(host, &project)?;
    reject(host, &project, slot(tab))
}

/// Drops a document's proposal. Output: nothing, or `overview_no_proposal`.
pub(crate) fn reject(host: &dyn sdk::Host, project: &str, slot: usize) -> Result<(), Refusal> {
    if storage::remove(host, key(PROPOSAL, project, slot))? {
        Ok(())
    } else {
        Err(rejected("overview_no_proposal"))
    }
}

/// Keeps an agent's text of a document as its proposal, under a number no earlier
/// proposal of the project had. Text equal to the saved one drops the proposal, and where
/// the owner chose to have unedited documents updated, it is saved at once. Inputs: the
/// plugin's host, the project, the document's slot and the text, within a tab's bound.
/// Output: nothing, `projects_unknown`, or the bus refusal.
pub(crate) fn propose(
    host: &dyn sdk::Host,
    project: &str,
    slot: usize,
    text: String,
) -> Result<(), Refusal> {
    registered(host, project)?;
    if text.len() > TAB_BYTES_MAX || text.trim().is_empty() || text.contains('\0') {
        return Err(rejected("overview_tab_invalid"));
    }
    let from = key(PROPOSAL, project, slot);
    let at = key(TAB, project, slot);
    let saved = read(host, at.clone())?;
    if saved.as_ref().is_some_and(|saved| saved.text == text) {
        storage::remove(host, from)?;
        return Ok(());
    }
    let unedited = saved.as_ref().is_none_or(|saved| !saved.edited);
    if unedited && settings(host, project)?.apply == ApplyWhen::WhenUnedited {
        let version = saved.map_or(0, |saved| saved.version);
        let version = version.checked_add(1).ok_or_else(record_invalid)?;
        let applied = Text {
            version,
            edited: false,
            text,
        };
        write(host, at, &applied)?;
        storage::remove(host, from)?;
        return Ok(());
    }
    if read(host, from.clone())?.is_some_and(|held| held.text == text) {
        return Ok(());
    }
    let version = next_proposal(host, project)?;
    let proposal = Text {
        version,
        edited: false,
        text,
    };
    write(host, from, &proposal)
}

/// Takes the next proposal number of a project.
fn next_proposal(host: &dyn sdk::Host, project: &str) -> Result<u64, Refusal> {
    let at = format!("{COUNTER}{project}");
    let last = match storage::get(host, at.clone())? {
        Some(bytes) => {
            let mut record = Reader::new(&bytes)?;
            let last = record.number()?;
            record.end()?;
            last
        }
        None => 0,
    };
    let next = last.checked_add(1).ok_or_else(record_invalid)?;
    let mut record = Writer::new();
    record.number(next);
    storage::put(host, at, record.finish())?;
    Ok(next)
}

/// A document's saved text and proposal: (text, version, edited, proposal with its number).
pub(crate) type Held = (String, u64, bool, Option<(String, u64)>);

/// Reads a document of a registered project, one never written empty at version 0.
pub(crate) fn held(host: &dyn sdk::Host, project: &str, slot: usize) -> Result<Held, Refusal> {
    let saved = read(host, key(TAB, project, slot))?;
    let proposal = read(host, key(PROPOSAL, project, slot))?;
    let version = saved.as_ref().map_or(0, |saved| saved.version);
    let edited = saved.as_ref().is_some_and(|saved| saved.edited);
    Ok((
        saved.map_or_else(String::new, |saved| saved.text),
        version,
        edited,
        proposal.map(|proposal| (proposal.text, proposal.version)),
    ))
}

/// Keeps an agent's text of a tab as [`propose`] does.
pub fn overview_propose(
    host: &dyn sdk::Host,
    project: &str,
    tab: OverviewTabId,
    text: String,
) -> Result<(), Refusal> {
    propose(host, project, slot(tab), text)
}

/// Saves when a project's overview and roadmap are refreshed and what a refresh does with a
/// tab. Inputs: the plugin's host, the project and the choices. Output: nothing,
/// `projects_unknown` or the bus refusal.
pub fn save_refresh(
    host: &dyn sdk::Host,
    project: String,
    choices: RefreshSettings,
) -> Result<(), Refusal> {
    registered(host, &project)?;
    let refresh = |choice| {
        let number = REFRESHES.iter().position(|known| *known == choice);
        u8::try_from(number.expect("every choice is numbered")).expect("three choices fit a u8")
    };
    let apply = APPLIES.iter().position(|known| *known == choices.apply);
    let apply = u8::try_from(apply.expect("every choice is numbered")).expect("two fit a u8");
    if choices.roadmap == RefreshWhen::Off {
        crate::roadmap_status::drop_claim(host, &project)?;
    }
    let mut record = Writer::new();
    record.byte(refresh(choices.overview));
    record.byte(apply);
    record.byte(refresh(choices.roadmap));
    storage::put(host, format!("{REFRESH}{project}"), record.finish())
}

/// Removes every record this module keeps for a project. Inputs: the plugin's host and the
/// project id. Output: nothing, or the bus refusal.
pub(crate) fn forget(host: &dyn sdk::Host, project: &str) -> Result<(), Refusal> {
    for slot in 0..=ROADMAP_SLOT {
        storage::remove(host, key(TAB, project, slot))?;
        storage::remove(host, key(PROPOSAL, project, slot))?;
    }
    storage::remove(host, format!("{COUNTER}{project}"))?;
    storage::remove(host, format!("{REFRESH}{project}"))?;
    storage::remove(host, format!("{}{project}", crate::commands::MODE))?;
    Ok(())
}
