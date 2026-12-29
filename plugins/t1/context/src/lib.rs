#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

mod bundle;
mod chunks;
mod default_process;
mod edit;
mod repeats;
mod sections;
mod served;
mod settings;
mod sources;
mod store;

pub use self::bundle::{
    BUDGET_OVER, GIVEN_BYTES_MAX, TOO_LARGE_APP, TOO_LARGE_PROJECT, bundle, given,
};
pub use self::chunks::{CHUNK_BYTES_MAX, CHUNKS_MAX, chunks};
pub use self::default_process::DEFAULT_PROCESS;
pub use self::edit::{
    ITEM_ID, ITEM_ID_BYTES_MAX, ITEM_MISSING, ITEM_READ_BYTES_MAX, ITEMS_FULL,
    ITEMS_PER_PROJECT_MAX, add_item, delete_item, item, items,
};
pub use self::repeats::{
    JOINED_BYTES_MAX, Repeated, TEXT_BYTES_MAX, render, repeated_line_numbers, repeated_lines,
    repeats_within, with_agent,
};
pub use self::sections::{changed_block, changed_sections};
pub use self::served::{CONTEXT, Context};
pub use self::settings::{BUDGET, BUDGET_FIXED, save, settings};
pub use self::sources::{
    NAME_BYTES_MAX, RECORD_INVALID, SOURCE_NAME, SOURCE_RESERVED, SOURCE_WEIGHT, item_key,
    item_value, register_source, search, spec_key, spec_value,
};
pub use self::store::{
    AGENT_NEEDS_PROJECT, Own, PROJECT_ID_BYTES_MAX, PROJECT_INVALID, Records, STALE, Scope,
    StoredText, TEXT_INVALID, TEXT_TOO_LARGE, project_id, read_settings, read_text, read_texts,
    write_settings, write_text,
};
