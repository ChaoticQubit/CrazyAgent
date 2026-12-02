use alloc::borrow::ToOwned;
use alloc::string::String;
use alloc::vec;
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

/// One part of an instruction text: a `## ` heading line with the lines up to the next
/// one, or the text before the first heading (an empty heading). `place` counts the parts
/// with the same heading before it, so a repeated heading is told apart by its place.
struct Section<'a> {
    heading: &'a str,
    place: usize,
    text: &'a str,
}

/// Splits an instruction text at its `## ` heading lines, leaving out blank parts. Input:
/// the text. Output: the parts in order, each without the blank lines around it.
fn sections(text: &str) -> Vec<Section<'_>> {
    let mut bounds = Vec::new();
    let mut at = 0;
    for line in text.split_inclusive('\n') {
        if line.starts_with("## ") {
            bounds.push(at);
        }
        at += line.len();
    }
    assert_eq!(at, text.len());
    let mut found: Vec<Section<'_>> = Vec::new();
    let preamble = text[..bounds.first().copied().unwrap_or(text.len())].trim();
    if !preamble.is_empty() {
        found.push(Section {
            heading: "",
            place: 0,
            text: preamble,
        });
    }
    for (index, start) in bounds.iter().enumerate() {
        let end = bounds.get(index + 1).copied().unwrap_or(text.len());
        let whole = &text[*start..end];
        let part = whole.trim();
        let heading = whole.lines().next().unwrap_or_default().trim_end();
        assert!(heading.starts_with("##") && part.starts_with(heading));
        let place = found.iter().filter(|seen| seen.heading == heading).count();
        found.push(Section {
            heading,
            place,
            text: part,
        });
    }
    found
}

/// Tells whether two parts read the same once blank lines and trailing spaces are left out.
fn same_text(left: &str, right: &str) -> bool {
    left.lines()
        .map(str::trim_end)
        .filter(|line| !line.is_empty())
        .eq(right
            .lines()
            .map(str::trim_end)
            .filter(|line| !line.is_empty()))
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

/// Every part that changed between the two texts, as `changed_sections` describes, uncut.
/// Inputs: both texts. Output: the parts.
fn changed_parts(started: &str, now: &str) -> Vec<String> {
    let before = sections(started);
    let after = sections(now);
    let mut changed: Vec<String> = after
        .iter()
        .filter(|part| {
            !before.iter().any(|old| {
                old.heading == part.heading
                    && old.place == part.place
                    && same_text(old.text, part.text)
            })
        })
        .map(|part| part.text.to_owned())
        .collect();
    changed.extend(
        before
            .iter()
            .filter(|old| {
                !after
                    .iter()
                    .any(|part| part.heading == old.heading && part.place == old.place)
            })
            .map(|old| match old.heading {
                "" => PREAMBLE_REMOVED.to_owned(),
                heading => [heading, SECTION_SEPARATOR, SECTION_REMOVED].concat(),
            }),
    );
    changed
}

/// Keeps the changed parts that fit in `limit` bytes joined by blank lines: all of them, or
/// the leading ones that fit with `SECTIONS_CUT` as the last line. Inputs: the parts and the
/// limit, at least the cut line and one separator. Output: at most `limit` bytes of parts.
fn fit_sections(changed: Vec<String>, limit: usize) -> Vec<String> {
    assert!(limit >= SECTION_SEPARATOR.len() + SECTIONS_CUT.len());
    if changed.join(SECTION_SEPARATOR).len() <= limit {
        return changed;
    }
    let room = limit - SECTION_SEPARATOR.len() - SECTIONS_CUT.len();
    let mut kept = Vec::new();
    let mut used = 0;
    for part in changed {
        let cost = part.len()
            + if kept.is_empty() {
                0
            } else {
                SECTION_SEPARATOR.len()
            };
        if used + cost > room {
            break;
        }
        used += cost;
        kept.push(part);
    }
    kept.push(SECTIONS_CUT.to_owned());
    assert!(kept.join(SECTION_SEPARATOR).len() <= limit);
    kept
}

/// The block a running agent's next task starts with after the owner edited its
/// instructions: `CHANGED_HEADER`, then the changed parts. Inputs: at least one part from
/// `changed_sections` and the limit they were cut to. Output: the block, ending in a blank
/// line.
fn changed_message(sections: &[String], limit: usize) -> String {
    assert!(!sections.is_empty());
    let message = [
        CHANGED_HEADER,
        SECTION_SEPARATOR,
        &sections.join(SECTION_SEPARATOR),
        SECTION_SEPARATOR,
    ]
    .concat();
    assert!(message.len() <= CHANGED_HEADER.len() + 2 * SECTION_SEPARATOR.len() + limit);
    message
}

/// The change block cut to fit `bytes`, for a terminal input with a size limit such as the
/// live master's: the changed parts that fit, then `SECTIONS_CUT` when some do not, with
/// control characters other than line feed and tab dropped so the input stays plain. Inputs:
/// the text the agent has, the text now, the bytes the block may take and the most bytes of
/// parts. Output: the block, or none when not even the header and the cut line fit.
pub fn changed_block(started: &str, now: &str, bytes: usize, limit: usize) -> Option<String> {
    let framing = CHANGED_HEADER.len() + 2 * SECTION_SEPARATOR.len();
    let limit = bytes.checked_sub(framing)?.min(limit);
    if limit < SECTION_SEPARATOR.len() + SECTIONS_CUT.len() {
        return None;
    }
    let plain = |text: &str| -> String {
        text.chars()
            .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
            .collect()
    };
    let parts = match changed_parts(&plain(started), &plain(now)) {
        parts if parts.is_empty() => vec![SECTIONS_CUT.to_owned()],
        parts => fit_sections(parts, limit),
    };
    let message = changed_message(&parts, limit);
    assert!(message.len() <= bytes);
    Some(message)
}

#[cfg(test)]
mod tests;
