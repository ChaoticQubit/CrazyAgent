use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use sdk::Refusal;
use sdk::generated::context::{ItemHead, ItemPage, ItemText, Source};
use sdk::generated::storage;

use crate::sources::{ITEM_FOLDER, item_keys, read_item};

/// The refusal for an item id that is empty, past `ITEM_ID_BYTES_MAX` bytes, or holds a
/// `/` or a control character.
pub const ITEM_ID: &str = "context_item_id";

/// The refusal for an added item past `ITEMS_PER_PROJECT_MAX` items in one project.
pub const ITEMS_FULL: &str = "context_items_full";

/// The refusal for an item this project does not hold.
pub const ITEM_MISSING: &str = "context_item_missing";

/// The most bytes of an item id, so the longest key stays under the namespace key bound.
pub const ITEM_ID_BYTES_MAX: usize = 57;

/// The most bytes of one item a read answers: twice what `context.add_item` takes.
pub const ITEM_READ_BYTES_MAX: usize = 2 * sdk::TEXT_BYTES_MAX;

/// The most items the owner's additions may bring one project to.
pub const ITEMS_PER_PROJECT_MAX: usize = 256;

/// Checks one part of an item key. Inputs: the part and its bound. Output: nothing or
/// `ITEM_ID`.
fn key_part(part: &str, bound: usize) -> Result<(), Refusal> {
    let plain =
        (1..=bound).contains(&part.len()) && !part.chars().any(|c| c == '/' || c.is_control());
    match plain {
        true => Ok(()),
        false => Err(rejected(ITEM_ID)),
    }
}

/// Adds or replaces one item of a project under the calling plugin. Inputs: the host, the
/// caller the gateway bound, the project, the item id and the text. Output: nothing,
/// `PROJECT_INVALID`, `ITEM_ID` or `ITEMS_FULL` before any write, or the refusal.
pub fn add_item(
    host: &dyn sdk::Host,
    caller: &'static str,
    project: &str,
    id: &str,
    text: &str,
) -> Result<(), Refusal> {
    crate::project_id(project)?;
    key_part(id, ITEM_ID_BYTES_MAX)?;
    let key = crate::item_key(project, caller, id);
    let keys = item_keys(host, &format!("{ITEM_FOLDER}{project}/"))?;
    if keys.len() >= ITEMS_PER_PROJECT_MAX && !keys.contains(&key) {
        return Err(rejected(ITEMS_FULL));
    }
    storage::put(host, key, crate::item_value(Source::Files, text))
}

/// Deletes one item of a project. Inputs: the host, the project, the plugin that added it
/// and the item id. Output: whether it was there, `PROJECT_INVALID`, `ITEM_ID` or the
/// refusal.
pub fn delete_item(
    host: &dyn sdk::Host,
    project: &str,
    from: &str,
    id: &str,
) -> Result<bool, Refusal> {
    crate::project_id(project)?;
    key_part(from, ITEM_ID_BYTES_MAX + 7)?;
    key_part(id, ITEM_ID_BYTES_MAX)?;
    storage::remove(host, crate::item_key(project, from, id))
}

/// Lists one page of a project's items in key order. Inputs: the host, the project and the
/// `from/id` to start after. Output: at most `sdk::LIST_ITEMS_MAX` heads, `more` when
/// others follow, `PROJECT_INVALID` or the refusal.
pub fn items(
    host: &dyn sdk::Host,
    project: &str,
    after: Option<String>,
) -> Result<ItemPage, Refusal> {
    crate::project_id(project)?;
    let prefix = format!("{ITEM_FOLDER}{project}/");
    let mut found = Vec::new();
    let mut more = false;
    for key in item_keys(host, &prefix)? {
        let name = &key[prefix.len()..];
        if after.as_deref().is_some_and(|after| name <= after) {
            continue;
        }
        if found.len() == sdk::LIST_ITEMS_MAX {
            more = true;
            break;
        }
        let Some((from, id)) = name.split_once('/') else {
            continue;
        };
        let Some(value) = storage::get(host, key.clone())? else {
            continue;
        };
        let (_, text) = read_item(&value)?;
        found.push(ItemHead {
            from: from.into(),
            id: id.into(),
            bytes: u32::try_from(text.len()).unwrap_or(u32::MAX),
        });
    }
    Ok(ItemPage { items: found, more })
}

/// Reads one item of a project. Inputs: the host, the project, the plugin that added it
/// and the item id. Output: at most `ITEM_READ_BYTES_MAX` bytes of its text in chunks, `cut`
/// when more follows, `PROJECT_INVALID`, `ITEM_ID`, `ITEM_MISSING` or the refusal.
pub fn item(
    host: &dyn sdk::Host,
    project: &str,
    from: &str,
    id: &str,
) -> Result<ItemText, Refusal> {
    crate::project_id(project)?;
    key_part(from, ITEM_ID_BYTES_MAX + 7)?;
    key_part(id, ITEM_ID_BYTES_MAX)?;
    let Some(value) = storage::get(host, crate::item_key(project, from, id))? else {
        return Err(rejected(ITEM_MISSING));
    };
    let (_, text) = read_item(&value)?;
    let end = text.floor_char_boundary(ITEM_READ_BYTES_MAX);
    Ok(ItemText {
        chunks: crate::chunks(&text[..end]),
        cut: end < text.len(),
    })
}

/// A rejection with a code. Input: the code. Output: the refusal.
fn rejected(code: &str) -> Refusal {
    Refusal::Rejected { code: code.into() }
}
