use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use sdk::Refusal;
use sdk::generated::project_rows::{ProjectRow, RowsPage};
use sdk::generated::storage;

use crate::LIMITS;

/// The most bytes a project id holds, so its head key stays under the namespace key bound.
pub(crate) const ID_BYTES_MAX: usize = 128;

/// The most bytes a project name holds.
pub(crate) const NAME_BYTES_MAX: usize = 255;

/// The key prefix of every project head record; the project id follows it.
pub(crate) const HEAD: &str = "p/";

/// The head record layout this plugin reads.
const VERSION: u8 = 1;

/// The most head ids one page may try: the most records the kernel keeps in one plugin's
/// namespace, so a walk that tries more was handed ids by a provider that never ends.
pub const HEADS_MAX: usize = 4_096;

/// Lists one page of projects in id order from the plugin's own namespace records through
/// `storage.*`, reading on past heads removed before their `get` until the page is full
/// or the heads end. Inputs: the host, the id to start after and the size, 1 to 32.
/// Output: the page, with `more` only when it is full, `owner_page_limit`,
/// `projects_after_invalid`, `projects_record_invalid`, `projects_keys_invalid` or the bus refusal.
pub fn page(host: &dyn sdk::Host, after: Option<String>, limit: u16) -> Result<RowsPage, Refusal> {
    if !LIMITS.contains(&limit) {
        return Err(rejected("owner_page_limit"));
    }
    if after.as_deref().is_some_and(|id| !is_id(id)) {
        return Err(rejected("projects_after_invalid"));
    }
    let size = usize::from(limit);
    let mut rows = Vec::with_capacity(size);
    let mut cursor = after;
    let mut tried = 0;
    loop {
        let need = size - rows.len();
        let ids = head_ids(host, cursor.as_deref(), need + 1)?;
        let listed = ids.len();
        for id in ids.into_iter().take(need) {
            tried += 1;
            if tried > HEADS_MAX {
                return Err(keys_invalid());
            }
            if let Some(bytes) = storage::get(host, format!("{HEAD}{id}"))? {
                rows.push(decode(&id, &bytes)?);
            }
            cursor = Some(id);
        }
        if rows.len() == size || listed <= need {
            return Ok(RowsPage {
                more: listed > need,
                rows,
            });
        }
    }
}

/// Lists the ids of head keys past `after` through `storage.keys`, page after page, until
/// `wanted` ids, a key past the heads, or a last page. Each page's keys must ascend past
/// the last key listed, and a page saying `more` must hold a key, so at most `wanted`
/// calls run. Inputs: the host, the id to list past and the ids wanted. Output: the ids,
/// `projects_keys_invalid` for a page out of shape, or the bus refusal.
fn head_ids(
    host: &dyn sdk::Host,
    after: Option<&str>,
    wanted: usize,
) -> Result<Vec<String>, Refusal> {
    let mut last = format!("{HEAD}{}", after.unwrap_or(""));
    let mut ids = Vec::with_capacity(wanted);
    for _ in 0..wanted {
        let page = storage::keys(host, Some(last.clone()))?;
        if page.more && page.keys.is_empty() {
            return Err(keys_invalid());
        }
        for key in page.keys {
            if key <= last {
                return Err(keys_invalid());
            }
            let Some(id) = key.strip_prefix(HEAD) else {
                return Ok(ids);
            };
            ids.push(String::from(id));
            if ids.len() == wanted {
                return Ok(ids);
            }
            last = key;
        }
        if !page.more {
            return Ok(ids);
        }
    }
    Err(keys_invalid())
}

/// Reads one head record: the version byte, the id with its `u8` length, the name with its
/// `u16` LE length and the `u16` LE repository count, nothing after. Inputs: the id its key
/// names and the bytes. Output: the row, or `projects_record_invalid` for another version,
/// a length past the end, trailing bytes, an id out of shape or unlike the key's, or a name
/// out of bounds.
pub(crate) fn decode(key_id: &str, bytes: &[u8]) -> Result<ProjectRow, Refusal> {
    let (&version, rest) = bytes.split_first().ok_or_else(record_invalid)?;
    let (&id_len, rest) = rest.split_first().ok_or_else(record_invalid)?;
    let (id, rest) = take(rest, usize::from(id_len))?;
    let (name_len, rest) = take(rest, 2)?;
    let (name, rest) = take(
        rest,
        usize::from(u16::from_le_bytes([name_len[0], name_len[1]])),
    )?;
    let (count, rest) = take(rest, 2)?;
    let id = core::str::from_utf8(id).map_err(|_| record_invalid())?;
    let name = core::str::from_utf8(name).map_err(|_| record_invalid())?;
    let named = (1..=NAME_BYTES_MAX).contains(&name.len()) && !name.chars().any(char::is_control);
    if version != VERSION || !rest.is_empty() || !is_id(id) || id != key_id || !named {
        return Err(record_invalid());
    }
    Ok(ProjectRow {
        id: String::from(id),
        name: String::from(name),
        repository_count: u16::from_le_bytes([count[0], count[1]]),
    })
}

/// The key of a project's head record in the projects plugin's namespace. Input: the id.
/// Output: the key, or none for a text that is no project id.
pub fn head_key(id: &str) -> Option<String> {
    is_id(id).then(|| format!("{HEAD}{id}"))
}

/// The project a key of the projects plugin's namespace is the head record of. Input: the
/// key. Output: the id, or none for any other record's key.
pub fn head_id(key: &str) -> Option<&str> {
    key.strip_prefix(HEAD).filter(|id| is_id(id))
}

/// The name of the folder a project's head record holds. Inputs: the id its key names and
/// the record's bytes. Output: the name, or `projects_record_invalid`.
pub fn folder_name(id: &str, record: &[u8]) -> Result<String, Refusal> {
    decode(id, record).map(|row| row.name)
}

/// Writes a version 1 head record, the layout `decode` reads. Inputs: the id, the name and
/// the repository count, both texts within their bounds. Output: the bytes.
pub(crate) fn encode(id: &str, name: &str, repository_count: u16) -> Vec<u8> {
    assert!(is_id(id) && name.len() <= NAME_BYTES_MAX);
    let mut bytes = Vec::with_capacity(6 + id.len() + name.len());
    bytes.push(VERSION);
    bytes.push(u8::try_from(id.len()).expect("an id fits a u8 length"));
    bytes.extend_from_slice(id.as_bytes());
    let name_len = u16::try_from(name.len()).expect("a name fits a u16 length");
    bytes.extend_from_slice(&name_len.to_le_bytes());
    bytes.extend_from_slice(name.as_bytes());
    bytes.extend_from_slice(&repository_count.to_le_bytes());
    bytes
}

/// Splits a length off the front of a record. Inputs: the bytes and the length. Output:
/// the front and the rest, or `projects_record_invalid` when fewer bytes are left.
pub(crate) fn take(bytes: &[u8], len: usize) -> Result<(&[u8], &[u8]), Refusal> {
    bytes.split_at_checked(len).ok_or_else(record_invalid)
}

/// Whether a text is a project id: 1 to 128 bytes, each a lowercase ASCII letter, a digit
/// or `-`. Input: the text. Output: the answer.
pub(crate) fn is_id(text: &str) -> bool {
    (1..=ID_BYTES_MAX).contains(&text.len())
        && text
            .bytes()
            .all(|byte| matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'-'))
}

/// A refusal of the caller's own input. Input: the code. Output: the refusal.
pub(crate) fn rejected(code: &str) -> Refusal {
    Refusal::Rejected { code: code.into() }
}

/// The refusal of a head record out of shape. Output: the refusal.
pub(crate) fn record_invalid() -> Refusal {
    Refusal::Failed {
        code: "projects_record_invalid".into(),
    }
}

/// The refusal of a `storage.keys` page out of shape. Output: the refusal.
fn keys_invalid() -> Refusal {
    Refusal::Failed {
        code: "projects_keys_invalid".into(),
    }
}

#[cfg(test)]
mod bounds_tests {
    use super::{ID_BYTES_MAX, is_id};

    #[test]
    fn an_id_is_lowercase_digits_and_hyphens_within_its_bytes() {
        assert!(is_id("a-9"));
        assert!(is_id(&"a".repeat(ID_BYTES_MAX)));
        assert!(!is_id(&"a".repeat(ID_BYTES_MAX + 1)));
        for text in ["", "A", "a_b", "a b", "é", "a/"] {
            assert!(!is_id(text), "{text:?}");
        }
    }
}
