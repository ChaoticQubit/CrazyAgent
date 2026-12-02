use alloc::borrow::ToOwned;
use alloc::string::String;
use alloc::vec::Vec;

/// The most bytes one chunk holds: the SDK's bound on one text.
pub const CHUNK_BYTES_MAX: usize = sdk::TEXT_BYTES_MAX;

/// The most chunks one instruction text of at most `TEXT_BYTES_MAX` bytes splits into: any
/// two chunks in a row hold more than `CHUNK_BYTES_MAX`, so 64 KiB fills at most 8 pairs
/// and one more chunk.
pub const CHUNKS_MAX: usize = 2 * (crate::TEXT_BYTES_MAX / CHUNK_BYTES_MAX) + 1;

const _: () = assert!(crate::TEXT_BYTES_MAX.is_multiple_of(CHUNK_BYTES_MAX));
const _: () = assert!(2 * CHUNKS_MAX <= sdk::LIST_ITEMS_MAX);

/// The last char boundary of `text` at or below `at`. Inputs: the text and a byte count.
/// Output: the boundary.
fn floor_boundary(text: &str, at: usize) -> usize {
    let mut end = at.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    end
}

/// Splits a text into chunks of whole lines, each taking lines while they fit in
/// `CHUNK_BYTES_MAX` bytes. A line longer than `CHUNK_BYTES_MAX` fills the room left and is
/// cut at the last char boundary that fits. A chunk closes only when the next line or char
/// does not fit, so any two chunks in a row hold more than `CHUNK_BYTES_MAX`. Input: the
/// text. Output: the chunks in order, joining back to the text; none for an empty text.
pub fn chunks(text: &str) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    let mut open = String::new();
    for line in text.split_inclusive('\n') {
        if open.len() + line.len() <= CHUNK_BYTES_MAX {
            open.push_str(line);
            continue;
        }
        if line.len() <= CHUNK_BYTES_MAX {
            found.push(open);
            open = line.to_owned();
            continue;
        }
        let mut rest = line;
        while open.len() + rest.len() > CHUNK_BYTES_MAX {
            let cut = floor_boundary(rest, CHUNK_BYTES_MAX - open.len());
            open.push_str(&rest[..cut]);
            rest = &rest[cut..];
            assert!(
                !open.is_empty(),
                "a cut always closes a chunk with bytes in it"
            );
            found.push(open);
            open = String::new();
        }
        open.push_str(rest);
    }
    if !open.is_empty() {
        found.push(open);
    }
    assert!(
        found
            .iter()
            .all(|chunk| !chunk.is_empty() && chunk.len() <= CHUNK_BYTES_MAX)
    );
    assert!(found.iter().map(String::len).sum::<usize>() == text.len());
    found
}
