use alloc::vec::Vec;

use sdk::Refusal;
use sdk::launch::{Asked, Bundle, Section};

use crate::notes::{Store, given as notes};

/// What the section of an agent's instructions is called.
const TITLE: &str = "Notes from the owner";
/// What the section of the notes the owner never checked is called.
const UNCHECKED_TITLE: &str = "Notes saved by agents, not checked by the owner";

/// The approved notes one launch is given. Inputs: the plugin's store and the launch.
/// Output: a section of the owner's notes and one of the unchecked ones, each only when it
/// holds a note, or the store's refusal.
pub(crate) fn given(store: &dyn Store, asked: &Asked<'_>) -> Result<Bundle, Refusal> {
    let found = notes(store, asked.project)?;
    let sections: Vec<Section> = [(TITLE, found.text), (UNCHECKED_TITLE, found.unchecked)]
        .into_iter()
        .filter(|(_, text)| !text.is_empty())
        .map(|(title, text)| Section {
            title: title.into(),
            text,
        })
        .collect();
    Ok(Bundle {
        sections,
        ..Bundle::default()
    })
}
