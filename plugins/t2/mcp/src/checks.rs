use alloc::string::String;
use alloc::vec::Vec;

use sdk::Refusal;

use crate::Taken;
use crate::rules::refused;
use crate::servers::{Checked, Store, approved, record, records, save};

/// The most tools one check keeps.
const TOOLS_MAX: usize = 100;
const PROBLEM_BYTES_MAX: usize = 200;

/// Marks an approved command server as being checked. Inputs: the plugin's store and the
/// server. Output: Ok, or the refusal of a server that waits for approval, is reached by URL
/// or is being checked already.
pub(crate) fn begin(store: &mut dyn Store, id: &str) -> Result<(), Refusal> {
    let mut record = record(store, id)?;
    if record.form.runs.is_none() {
        return Err(refused("mcp_check_command_only"));
    }
    if !approved(&record) {
        return Err(refused("mcp_server_changed"));
    }
    let check = record.check.get_or_insert_with(Checked::default);
    if check.running {
        return Err(refused("mcp_check_running"));
    }
    check.running = true;
    check.problem = None;
    save(store, id, &record)
}

/// What to start for a server marked by [`begin`]. Inputs: the store and the server. Output:
/// it, or none when no check of the server as it is now is waiting.
pub(crate) fn taken(store: &dyn Store, id: &str) -> Option<Taken> {
    let record = record(store, id).ok()?;
    let running = record.check.as_ref().is_some_and(|check| check.running);
    if !running || !approved(&record) {
        return None;
    }
    let keys = record
        .form
        .keys
        .iter()
        .map(|name| (name.clone(), record.kept(name)))
        .collect();
    Some(Taken {
        runs: record.form.runs?,
        keys,
        version: record.version,
    })
}

/// Records what a check found, unless the server changed or went while it ran. Inputs: the
/// store, the server, the version that was started and the tools or the reason it could not
/// start.
pub(crate) fn finish(
    store: &mut dyn Store,
    id: &str,
    version: u64,
    found: Result<Vec<String>, String>,
) -> Result<(), Refusal> {
    let Ok(mut record) = record(store, id) else {
        return Ok(());
    };
    let running = record.check.as_ref().is_some_and(|check| check.running);
    if !running || record.version != version {
        return Ok(());
    }
    record.check = Some(match found {
        Ok(mut tools) => {
            tools.truncate(TOOLS_MAX);
            Checked {
                running: false,
                problem: None,
                tools,
            }
        }
        Err(mut problem) => {
            let mut end = problem.len().min(PROBLEM_BYTES_MAX);
            while !problem.is_char_boundary(end) {
                end -= 1;
            }
            problem.truncate(end);
            Checked {
                running: false,
                problem: Some(problem),
                tools: Vec::new(),
            }
        }
    });
    save(store, id, &record)
}

/// Ends every check a stopped host left running. Input: the store.
pub(crate) fn abandon(store: &mut dyn Store) -> Result<(), Refusal> {
    for (id, mut record) in records(store)? {
        let Some(check) = record.check.as_mut().filter(|check| check.running) else {
            continue;
        };
        check.running = false;
        check.problem = Some(String::from("the check was cut short"));
        save(store, &id, &record)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
