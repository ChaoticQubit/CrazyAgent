use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use sdk::Refusal;

use crate::rules::refused;
use crate::servers::{Held, Store, record, records, save};

#[cfg(test)]
mod tests;

/// Where the number of the next key is stored.
const NEXT: &str = "next-key";

/// Takes a number not taken before under one stored counter. Inputs: the store, the counter's
/// key and the refusal once it has no more.
pub(crate) fn number(store: &mut dyn Store, counter: &str, spent: &str) -> Result<u64, Refusal> {
    let next = store
        .get(counter)?
        .and_then(|bytes| String::from_utf8(bytes).ok()?.parse::<u64>().ok())
        .unwrap_or(1);
    let after = next.checked_add(1).ok_or_else(|| refused(spent))?;
    store.put(counter, format!("{after}").into_bytes())?;
    Ok(next)
}

/// Readies one key to be stored. Inputs: the server, the key's name and the command line or
/// address the owner's dialog shows. Output: the name its value is stored under, or a refusal
/// for a server that does not run or reach exactly that or has no key of that name.
pub(crate) fn begin(
    store: &mut dyn Store,
    id: &str,
    name: &str,
    reaches: &str,
) -> Result<String, Refusal> {
    let mut found = record(store, id)?;
    let runs = found.form.runs.as_ref().map(|words| words.join(" "));
    let shown = runs.as_deref().or(found.form.url.as_deref());
    if shown != Some(reaches) || !found.form.keys.iter().any(|key| key == name) {
        return Err(refused("mcp_server_changed"));
    }
    if let Some(held) = found.held.iter().find(|held| held.name == name) {
        return Ok(held.kept());
    }
    let held = Held {
        name: name.into(),
        slot: number(store, NEXT, "mcp_key_limit")?,
        saved: false,
        short: false,
    };
    let kept = held.kept();
    found.held.push(held);
    save(store, id, &found)?;
    Ok(kept)
}

/// Records that a key's value was stored. Inputs: the server and the name the value is
/// stored under. Output: Ok, or a refusal once the server no longer takes that key.
pub(crate) fn stored(store: &mut dyn Store, id: &str, kept: &str) -> Result<(), Refusal> {
    let mut found = record(store, id)?;
    let held = found.held.iter_mut().find(|held| held.kept() == kept);
    let held = held.ok_or_else(|| refused("mcp_server_changed"))?;
    held.saved = true;
    held.short = false;
    let name = held.name.clone();
    found.cleared.retain(|cleared| *cleared != name);
    save(store, id, &found)
}

/// Every saved key of a server reached by address: the server, its address and the name the
/// value is stored under.
pub(crate) fn addressed(store: &dyn Store) -> Result<Vec<(String, String, String)>, Refusal> {
    let mut all = Vec::new();
    for (id, record) in records(store)? {
        let Some(url) = &record.form.url else {
            continue;
        };
        let saved = record.held.iter().filter(|held| held.saved);
        all.extend(saved.map(|held| (id.clone(), url.clone(), held.kept())));
    }
    Ok(all)
}

/// Records whether a saved value is too short to be sent to an address. Inputs: the server,
/// the name the value is stored under and the finding. Output: whether that changed.
pub(crate) fn measured(
    store: &mut dyn Store,
    id: &str,
    kept: &str,
    short: bool,
) -> Result<bool, Refusal> {
    let mut found = record(store, id)?;
    let held = found.held.iter_mut().find(|held| held.kept() == kept);
    let held = held.ok_or_else(|| refused("mcp_server_changed"))?;
    if held.short == short {
        return Ok(false);
    }
    held.short = short;
    save(store, id, &found)?;
    Ok(true)
}

/// Records that a key is no longer saved.
pub(crate) fn forget(store: &mut dyn Store, id: &str, name: &str) -> Result<(), Refusal> {
    let mut found = record(store, id)?;
    let held = found.held.iter_mut().find(|held| held.name == name);
    held.ok_or_else(|| refused("mcp_key_missing"))?.saved = false;
    save(store, id, &found)
}

/// Every name a server's values may be stored under, each with whether it is saved; none for
/// a server that is not stored.
pub(crate) fn kept(store: &dyn Store, id: &str) -> Vec<(String, bool)> {
    let held = record(store, id)
        .map(|found| found.held)
        .unwrap_or_default();
    held.iter().map(|held| (held.kept(), held.saved)).collect()
}
