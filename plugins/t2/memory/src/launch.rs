use alloc::vec::Vec;

use sdk::Refusal;
use sdk::launch::{Asked, Bundle, Section};

use crate::notes::{Store, given as notes};

/// What the section of an agent's instructions is called.
const TITLE: &str = "Notes from the owner";

/// The approved notes one launch is given. Inputs: the plugin's store and the launch.
/// Output: one section holding the owner's words, none at all when there is no approved
/// note, or the store's refusal.
pub(crate) fn given(store: &dyn Store, asked: &Asked<'_>) -> Result<Bundle, Refusal> {
    let text = notes(store, asked.project)?.text;
    let sections: Vec<Section> = (!text.is_empty())
        .then(|| Section {
            title: TITLE.into(),
            text,
        })
        .into_iter()
        .collect();
    Ok(Bundle {
        sections,
        ..Bundle::default()
    })
}
