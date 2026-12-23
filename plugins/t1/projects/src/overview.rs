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
const TAB_BYTES_MAX: usize = 24 * 1024;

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

/// The key of a tab's record under a prefix.
fn key(prefix: &str, project: &str, tab: OverviewTabId) -> String {
    let number = TABS.iter().position(|known| *known == tab);
    format!(
        "{prefix}{project}/{}",
        number.expect("every tab is numbered")
    )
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

/// Writes a saved tab. Inputs: the plugin's host, the project, the tab and the record.
fn write(
    host: &dyn sdk::Host,
    project: &str,
    tab: OverviewTabId,
    saved: &Text,
) -> Result<(), Refusal> {
    assert!(saved.text.len() <= TAB_BYTES_MAX);
    let mut record = Writer::new();
    record.number(saved.version);
    record.byte(u8::from(saved.edited));
    record.text(&saved.text);
    storage::put(host, key(TAB, project, tab), record.finish())
}

/// Reads a project's refresh settings, the first choice of each where none were saved.
fn settings(host: &dyn sdk::Host, project: &str) -> Result<RefreshSettings, Refusal> {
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
        let saved = read(host, key(TAB, &project, tab))?;
        let proposal = read(host, key(PROPOSAL, &project, tab))?;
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
    let current = read(host, key(TAB, &project, tab))?.map_or(0, |saved| saved.version);
    if current != version {
        return Err(rejected("overview_tab_changed"));
    }
    let next = current.checked_add(1).ok_or_else(record_invalid)?;
    let saved = Text {
        version: next,
        edited: true,
        text,
    };
    write(host, &project, tab, &saved)?;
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
    let at = key(PROPOSAL, &project, tab);
    let proposal = read(host, at.clone())?.ok_or_else(|| rejected("overview_no_proposal"))?;
    if proposal.version != proposal_version {
        return Err(rejected("overview_proposal_changed"));
    }
    let current = read(host, key(TAB, &project, tab))?.map_or(0, |saved| saved.version);
    if current != version {
        return Err(rejected("overview_tab_changed"));
    }
    let next = current.checked_add(1).ok_or_else(record_invalid)?;
    let saved = Text {
        version: next,
        edited: false,
        text: proposal.text,
    };
    write(host, &project, tab, &saved)?;
    storage::remove(host, at)?;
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
    if storage::remove(host, key(PROPOSAL, &project, tab))? {
        Ok(())
    } else {
        Err(rejected("overview_no_proposal"))
    }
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
    let mut record = Writer::new();
    record.byte(refresh(choices.overview));
    record.byte(apply);
    record.byte(refresh(choices.roadmap));
    storage::put(host, format!("{REFRESH}{project}"), record.finish())
}

/// Removes every record this module keeps for a project. Inputs: the plugin's host and the
/// project id. Output: nothing, or the bus refusal.
pub(crate) fn forget(host: &dyn sdk::Host, project: &str) -> Result<(), Refusal> {
    for tab in TABS {
        storage::remove(host, key(TAB, project, tab))?;
        storage::remove(host, key(PROPOSAL, project, tab))?;
    }
    storage::remove(host, format!("{REFRESH}{project}"))?;
    Ok(())
}
