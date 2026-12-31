use alloc::string::{String, ToString};
use alloc::vec::Vec;

use sdk::Refusal;
use sdk::generated::memory::{MemorySettings, NoteState, Proposed, Recalled, RecalledNote};
use sdk::json::{self, Json};

use crate::notes::{self, GIVEN_BYTES_MAX, GIVEN_MAX, Store, hidden, hides, refused};

#[cfg(test)]
mod tests;

/// Where the owner's two choices are stored.
const SETTINGS: &str = "settings";
const NAME_CHARS_MAX: usize = 80;
/// The most suggestions that wait in one place.
const WAITING_MAX: usize = 64;
/// The most of them one project's agents have waiting for every project.
const SHARED_WAITING_MAX: usize = 16;
/// The most notes of a place, and of all places, that still take one from an agent. The
/// rest of each place's room is the owner's.
const AGENT_PLACE_MAX: usize = 150;
const AGENT_NOTES_MAX: usize = 1800;

/// The owner's choices. Input: the store. Output: them, each the careful one unless the
/// stored value says otherwise.
pub(crate) fn settings(store: &dyn Store) -> Result<MemorySettings, Refusal> {
    let stored = store.get(SETTINGS)?;
    let stored = stored.and_then(|bytes| json::read(&bytes).ok());
    let on = |name: &str| {
        stored
            .as_ref()
            .and_then(|value| value.field(name)?.as_bool())
            .unwrap_or(true)
    };
    Ok(MemorySettings {
        ask_first: on("ask_first"),
        this_project_only: on("this_project_only"),
    })
}

pub(crate) fn save_settings(store: &mut dyn Store, chosen: &MemorySettings) -> Result<(), Refusal> {
    let value = Json::object([
        ("ask_first", Json::bool(chosen.ask_first)),
        ("this_project_only", Json::bool(chosen.this_project_only)),
    ]);
    store.put(SETTINGS, value.write())
}

/// An agent's name as it is stored: one line without hidden characters, cut short.
fn name(agent: &str) -> String {
    let plain: String = agent
        .chars()
        .map(|c| if c == '\n' || c == '\t' { ' ' } else { c })
        .filter(|&c| !hidden(c))
        .take(NAME_CHARS_MAX)
        .collect();
    match plain.trim() {
        "" => "An agent".into(),
        plain => plain.into(),
    }
}

/// Keeps a note an agent suggests, waiting for the owner, whatever the owner chose about
/// saving. Inputs: the store, the agent's project and name, whether it asks for every
/// project and the words. Output: the note and where it is, the one already there for the
/// same words, or the refusal of the words or of a full list.
pub(crate) fn propose(
    store: &mut dyn Store,
    project: &str,
    agent: &str,
    everywhere: bool,
    typed: &str,
) -> Result<Proposed, Refusal> {
    let chosen = settings(store)?;
    let everywhere = everywhere && !chosen.this_project_only;
    let place = (!everywhere).then(|| String::from(project));
    let kept = |number: u64, text: String| Proposed {
        id: number.to_string(),
        text,
        everywhere,
    };
    let records = notes::records(store)?;
    let there = || records.iter().filter(|record| record.project == place);
    let text = notes::words(typed)?;
    if let Some(same) = there().find(|record| record.text == text) {
        return Ok(kept(same.number, text));
    }
    if records.len() >= AGENT_NOTES_MAX || there().count() >= AGENT_PLACE_MAX {
        return Err(refused("memory_full"));
    }
    let waiting = || there().filter(|record| record.state == NoteState::Waiting);
    let own = waiting().filter(|record| record.by.as_deref() == Some(project));
    let shared_full = everywhere && own.count() >= SHARED_WAITING_MAX;
    if chosen.ask_first && (waiting().count() >= WAITING_MAX || shared_full) {
        return Err(refused("memory_waiting_full"));
    }
    let state = NoteState::Waiting;
    let number = notes::keep(store, place, &text, state, Some(name(agent)))?;
    notes::suggested_by(store, number, project)?;
    Ok(kept(number, text))
}

/// The approved notes an agent finds. Inputs: the store, the agent's project and the words
/// it looks for. Output: the approved notes of that project and then of every project that
/// hold every word, each with whether the owner has read it, newest first, as many as fit one launch's bounds, and how many did not.
pub(crate) fn recall(store: &dyn Store, project: &str, query: &str) -> Result<Recalled, Refusal> {
    notes::searched(query)?;
    if hides(query) {
        return Err(refused("memory_note_hidden"));
    }
    let query = query.to_lowercase();
    let records = notes::records(store)?;
    let mut matching: Vec<_> = records
        .iter()
        .filter(|record| record.state == NoteState::Approved)
        .filter(|record| record.project.as_deref().is_none_or(|own| own == project))
        .filter(|record| {
            let text = record.text.to_lowercase();
            query.split_whitespace().all(|word| text.contains(word))
        })
        .collect();
    matching.sort_by_key(|record| record.project.is_none());
    let mut found = Vec::new();
    let mut bytes = 0;
    let mut left = 0;
    for record in matching {
        if found.len() == GIVEN_MAX || bytes + record.text.len() > GIVEN_BYTES_MAX {
            left += 1;
            continue;
        }
        bytes += record.text.len();
        found.push(RecalledNote {
            text: record.text.clone(),
            read_by_owner: !record.unchecked,
        });
    }
    Ok(Recalled {
        notes: found,
        left_out: left,
    })
}
