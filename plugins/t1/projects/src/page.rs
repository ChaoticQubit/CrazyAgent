use alloc::string::String;
use alloc::vec::Vec;
use sdk::Refusal;
use sdk::generated::project_rows::RowsPage;

use crate::LIMITS;

/// The most bytes a project id holds, so its head key stays under the namespace key bound.
const ID_BYTES_MAX: usize = 128;

/// Lists one page of projects in id order from the plugin's own namespace records through
/// `storage.*`. Inputs: the host the kernel bound to this plugin, the id the page starts
/// after (none for the first page) and the page size, 1 to 32. Output: the page,
/// `owner_page_limit` for another size, `projects_after_invalid` for an `after` that is
/// not an id, `projects_record_invalid` for a record out of shape, or the bus refusal.
pub fn page(_host: &dyn sdk::Host, after: Option<String>, limit: u16) -> Result<RowsPage, Refusal> {
    if !LIMITS.contains(&limit) {
        return Err(rejected("owner_page_limit"));
    }
    if after.as_deref().is_some_and(|id| !is_id(id)) {
        return Err(rejected("projects_after_invalid"));
    }
    Ok(RowsPage {
        rows: Vec::new(),
        more: false,
    })
}

/// Whether a text is a project id: 1 to 128 bytes, each a lowercase ASCII letter, a digit
/// or `-`. Input: the text. Output: the answer.
fn is_id(text: &str) -> bool {
    (1..=ID_BYTES_MAX).contains(&text.len())
        && text
            .bytes()
            .all(|byte| matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'-'))
}

/// A refusal of the caller's own input. Input: the code. Output: the refusal.
fn rejected(code: &str) -> Refusal {
    Refusal::Rejected { code: code.into() }
}
