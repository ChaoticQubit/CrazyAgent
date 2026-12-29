use alloc::string::String;
use alloc::vec::Vec;

use sdk::Refusal;

use crate::rules::refused;
use crate::secrets::number;
use crate::servers::{Checked, Store, approved, record, records, save};
use crate::{Listing, Taken};

/// The most tools one check keeps.
const TOOLS_MAX: usize = 100;
const PROBLEM_BYTES_MAX: usize = 200;
/// Where the number of the next check is stored.
const NEXT: &str = "next-check";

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
    check.number = number(store, NEXT, "mcp_check_limit")?;
    check.running = true;
    check.problem = None;
    save(store, id, &record)
}

/// What to start for a server marked by [`begin`]. Inputs: the store and the server. Output:
/// it, none when no check of the server as it is now is waiting, or the store's refusal.
pub(crate) fn taken(store: &dyn Store, id: &str) -> Result<Option<Taken>, Refusal> {
    let record = match record(store, id) {
        Ok(record) => record,
        Err(Refusal::Rejected { .. }) => return Ok(None),
        Err(refusal) => return Err(refusal),
    };
    let running = record.check.as_ref().filter(|check| check.running);
    let Some(check) = running.map(|check| check.number) else {
        return Ok(None);
    };
    if !approved(&record) {
        return Ok(None);
    }
    let keys = record
        .form
        .keys
        .iter()
        .map(|name| (name.clone(), record.kept(name)))
        .collect();
    let project = record.project;
    Ok(record.form.runs.map(|runs| Taken {
        runs,
        keys,
        check,
        project,
    }))
}

/// Records what one check found, unless the server changed or went while it ran. Inputs: the
/// store, the server, the check's number and the tools or the reason the check failed.
pub(crate) fn finish(
    store: &mut dyn Store,
    id: &str,
    number: u64,
    found: Result<Listing, String>,
) -> Result<(), Refusal> {
    let mut record = match record(store, id) {
        Ok(record) => record,
        Err(Refusal::Rejected { .. }) => return Ok(()),
        Err(refusal) => return Err(refusal),
    };
    let check = record.check.as_ref();
    if !check.is_some_and(|check| check.running && check.number == number) {
        return Ok(());
    }
    record.check = Some(match found {
        Ok(Listing { mut tools, cut }) => {
            let cut = cut || tools.len() > TOOLS_MAX;
            tools.truncate(TOOLS_MAX);
            Checked {
                number,
                cut,
                tools,
                ..Checked::default()
            }
        }
        Err(mut problem) => {
            let mut end = problem.len().min(PROBLEM_BYTES_MAX);
            while !problem.is_char_boundary(end) {
                end -= 1;
            }
            problem.truncate(end);
            Checked {
                number,
                problem: Some(problem),
                ..Checked::default()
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
