use alloc::borrow::ToOwned;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::string::String;
use alloc::vec::Vec;

const SECTION_REMOVED: &str = "This section was removed.";
const PREAMBLE_REMOVED: &str = "The text before the first section was removed.";
const SECTIONS_CUT: &str =
    "More sections changed than one message carries; they apply in full when you next start.";
const SECTION_SEPARATOR: &str = "\n\n";
/// The words a running agent's next task starts with after the owner edited its
/// instructions, before the changed sections.
const CHANGED_HEADER: &str =
    "Your instructions changed since you started. The changed sections now read:";

/// What tells one part of a text from another: its `## ` heading line, empty for the text
/// before the first, and how many parts above it carry the same one.
type Key<'a> = (&'a str, usize);

/// Cuts a text before every line starting `## `, blank pieces aside. Output: each part's
/// key and its text without the blank lines around it, in order.
fn parts(text: &str) -> Vec<(Key<'_>, &str)> {
    let cuts = text.match_indices("\n## ").map(|(at, _)| at + 1);
    let ends = cuts.clone().chain([text.len()]);
    let mut seen: BTreeMap<&str, usize> = BTreeMap::new();
    [0].into_iter()
        .chain(cuts)
        .zip(ends)
        .filter_map(|(from, to)| {
            let piece = &text[from..to];
            let heading = match piece.lines().next() {
                Some(line) if line.starts_with("## ") => line.trim_end(),
                _ => "",
            };
            let body = piece.trim();
            if body.is_empty() {
                return None;
            }
            assert!(body.starts_with(heading));
            let count = seen.entry(heading).or_default();
            let key = (heading, *count);
            *count += 1;
            Some((key, body))
        })
        .collect()
}

/// The lines of a part that count when two readings of it are compared.
fn solid_lines(part: &str) -> impl Iterator<Item = &str> {
    part.lines()
        .map(str::trim_end)
        .filter(|line| !line.is_empty())
}

/// Every part that differs between the two texts, uncut: the added and edited ones in the
/// order they now read, then the removed ones.
fn changed_parts(started: &str, now: &str) -> Vec<String> {
    let before = parts(started);
    let after = parts(now);
    let had: BTreeMap<Key<'_>, &str> = before.iter().copied().collect();
    let kept: BTreeSet<Key<'_>> = after.iter().map(|(key, _)| *key).collect();
    let edited = after.iter().filter_map(|(key, body)| {
        let same = had
            .get(key)
            .is_some_and(|old| solid_lines(old).eq(solid_lines(body)));
        (!same).then(|| (*body).to_owned())
    });
    let removed = before
        .iter()
        .filter(|(key, _)| !kept.contains(key))
        .map(|((heading, _), _)| match *heading {
            "" => PREAMBLE_REMOVED.to_owned(),
            heading => [heading, SECTION_SEPARATOR, SECTION_REMOVED].concat(),
        });
    edited.chain(removed).collect()
}

/// Keeps the changed parts that fit in `limit` bytes joined by blank lines: all of them, or
/// the leading ones that fit with `SECTIONS_CUT` as the last line. Inputs: the parts and the
/// limit, at least the cut line and one separator. Output: at most `limit` bytes of parts.
fn fit_sections(mut changed: Vec<String>, limit: usize) -> Vec<String> {
    let note = SECTION_SEPARATOR.len() + SECTIONS_CUT.len();
    assert!(limit >= note);
    let mut length = 0;
    let mut ends = changed.iter().map(|part| {
        length += part.len() + SECTION_SEPARATOR.len();
        length - SECTION_SEPARATOR.len()
    });
    if ends.all(|end| end <= limit) {
        return changed;
    }
    let mut length = 0;
    let fitting = changed
        .iter()
        .take_while(|part| {
            length += part.len() + SECTION_SEPARATOR.len();
            length + SECTIONS_CUT.len() <= limit
        })
        .count();
    changed.truncate(fitting);
    changed.push(SECTIONS_CUT.to_owned());
    assert!(changed.join(SECTION_SEPARATOR).len() <= limit);
    changed
}

/// The parts of the owner's instruction text that changed between what an agent started with
/// and the text now, split at `## ` headings: each added or edited part in full, in the
/// order it now reads, then each removed part as its heading and "This section was removed.".
/// Blank lines alone are no change. Inputs: both texts and the byte limit, at least the cut
/// line and one separator. Output: the parts, at most `limit` bytes joined by blank lines; when they do not all fit, the parts that
/// fit in order and a last line saying the rest apply at the agent's next start.
pub fn changed_sections(started: &str, now: &str, limit: usize) -> Vec<String> {
    fit_sections(changed_parts(started, now), limit)
}

/// The text without control characters other than line feed and tab.
fn plain(text: &str) -> String {
    text.replace(
        |found: char| found.is_control() && found != '\n' && found != '\t',
        "",
    )
}

/// The block a running agent's next task starts with after the owner edited its
/// instructions, cut to fit `bytes`, for a terminal input with a size limit such as the
/// live master's: `CHANGED_HEADER`, the changed parts that fit, then `SECTIONS_CUT` when some
/// do not, ending in a blank line, with control characters other than line feed and tab
/// dropped so the input stays plain. Inputs: the text the agent has, the text now, the bytes
/// the block may take and the most bytes of parts. Output: the block, or none when not even
/// the header and the cut line fit.
pub fn changed_block(started: &str, now: &str, bytes: usize, limit: usize) -> Option<String> {
    let framing = CHANGED_HEADER.len() + 2 * SECTION_SEPARATOR.len();
    let limit = bytes.checked_sub(framing)?.min(limit);
    if limit < SECTION_SEPARATOR.len() + SECTIONS_CUT.len() {
        return None;
    }
    let mut changed = changed_parts(&plain(started), &plain(now));
    if changed.is_empty() {
        changed.push(SECTIONS_CUT.to_owned());
    }
    let mut block = String::from(CHANGED_HEADER);
    for part in fit_sections(changed, limit) {
        block.push_str(SECTION_SEPARATOR);
        block.push_str(&part);
    }
    block.push_str(SECTION_SEPARATOR);
    assert!(block.len() <= bytes);
    Some(block)
}

#[cfg(test)]
mod tests;
