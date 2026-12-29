//! Where each item of a project's roadmap stands, and the wish to have that checked.

use alloc::borrow::ToOwned;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write as _;
use sdk::Refusal;
use sdk::generated::projects::{
    RefreshWhen, RoadmapItemPage, RoadmapItemState, RoadmapItemStatus, RoadmapStatus,
};
use sdk::generated::storage;

use crate::edit::registered;
use crate::overview::{self, ROADMAP_SLOT};
use crate::page::{record_invalid, rejected};
use crate::record::{Reader, Writer};

/// The key prefix of a project's last check; the project id follows it.
const CHECKED: &str = "e/";

/// The key prefix of the checked items; the project id, `/` and the record's number follow.
const ITEMS: &str = "i/";

/// The key prefix of a project whose check is wished for or running; the id follows it.
const CLAIM: &str = "w/";

/// The bits of a claim record.
const WANTED: u8 = 1;
const RUNNING: u8 = 2;

/// The most items one status holds.
const ITEMS_MAX: usize = 200;

/// The most bytes of one item's text.
const ITEM_BYTES_MAX: usize = 300;

/// The most bytes of the heading an item sits under.
const SECTION_BYTES_MAX: usize = 120;

/// The most bytes of the evidence line kept for one item.
const EVIDENCE_BYTES_MAX: usize = 300;

/// The most bytes of the words saying why a check failed.
const PROBLEM_BYTES_MAX: usize = 512;

/// The items one stored record holds, and the records a status takes at most.
const RECORD_ITEMS: usize = 50;
const RECORDS_MAX: usize = ITEMS_MAX.div_ceil(RECORD_ITEMS);

const _: () = assert!(RECORD_ITEMS * (ITEM_BYTES_MAX + EVIDENCE_BYTES_MAX + 5) + 2 <= 32 * 1024);
const _: () = assert!(RECORD_ITEMS <= sdk::LIST_ITEMS_MAX);
const _: () = assert!(RECORDS_MAX <= sdk::LIST_ITEMS_MAX);

/// The sections of a roadmap that hold no items.
const SKIPPED: [&str; 3] = ["open questions", "release process", "owner answers"];

/// The statuses in the order a record numbers them.
const STATUSES: [RoadmapItemStatus; 4] = [
    RoadmapItemStatus::Pending,
    RoadmapItemStatus::InProgress,
    RoadmapItemStatus::Done,
    RoadmapItemStatus::Tested,
];

/// What one check found for an item, kept under the item's text.
struct Kept {
    text: String,
    status: RoadmapItemStatus,
    evidence: String,
}

/// When the last check ran and why the last one failed.
#[derive(Default)]
struct Last {
    checked_ms: Option<u64>,
    problem: String,
}

/// Whether a character is a control, invisible or reorders the text around it, as 2.4.4
/// counts them.
fn hidden_char(c: char) -> bool {
    (c.is_control() && c != '\n' && c != '\t')
        || matches!(
            c,
            '\u{00ad}'
                | '\u{034f}'
                | '\u{061c}'
                | '\u{115f}'
                | '\u{1160}'
                | '\u{17b4}'
                | '\u{17b5}'
                | '\u{180b}'..='\u{180f}'
                | '\u{200b}'..='\u{200f}'
                | '\u{2028}'..='\u{202e}'
                | '\u{2060}'..='\u{206f}'
                | '\u{3164}'
                | '\u{fe00}'..='\u{fe0f}'
                | '\u{feff}'
                | '\u{ffa0}'
                | '\u{fff0}'..='\u{fffb}'
                | '\u{1bca0}'..='\u{1bca3}'
                | '\u{1d173}'..='\u{1d17a}'
                | '\u{e0000}'..='\u{e0fff}'
        )
}

fn emoji_base(c: char) -> bool {
    matches!(
        c,
        '\u{00a9}'
            | '\u{00ae}'
            | '\u{203c}'
            | '\u{2049}'
            | '\u{2122}'
            | '\u{2139}'
            | '\u{2194}'..='\u{21aa}'
            | '\u{231a}'..='\u{23ff}'
            | '\u{24c2}'
            | '\u{25aa}'..='\u{27bf}'
            | '\u{2934}'
            | '\u{2935}'
            | '\u{2b05}'..='\u{2b55}'
            | '\u{3030}'
            | '\u{303d}'
            | '\u{3297}'
            | '\u{3299}'
            | '\u{1f000}'..='\u{1faff}'
    )
}

/// Whether a hidden character is the selector right after an emoji, or the joiner between
/// two. Inputs: the two characters before it, the nearer first, itself and the one after.
fn joins_emoji([near, far]: [Option<char>; 2], c: char, after: Option<char>) -> bool {
    let base = |found: Option<char>| found.is_some_and(emoji_base);
    match c {
        '\u{fe0e}' | '\u{fe0f}' => base(near) && !matches!(after, Some('\u{fe00}'..='\u{fe0f}')),
        '\u{200d}' => base(if near == Some('\u{fe0f}') { far } else { near }) && base(after),
        _ => false,
    }
}

/// The length of the longest start of `text` of at most `most` bytes.
fn boundary(text: &str, most: usize) -> usize {
    let mut end = text.len().min(most);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    end
}

/// One line made safe to store and show: hidden characters shown escaped, tabs and line
/// breaks turned into spaces, trimmed and cut to `most` bytes.
fn line(text: &str, most: usize) -> String {
    let mut shown = String::new();
    let mut before = [None; 2];
    let mut rest = text.chars().peekable();
    while let Some(c) = rest.next() {
        let point = u32::from(c);
        if !hidden_char(c) || joins_emoji(before, c, rest.peek().copied()) {
            shown.push(if c.is_control() { ' ' } else { c });
        } else if point > 0xffff {
            write!(shown, "\\u{{{point:x}}}").expect("a string takes any write");
        } else {
            write!(shown, "\\u{point:04x}").expect("a string takes any write");
        }
        before = [Some(c), before[0]];
    }
    let shown = shown.trim();
    let cut = shown[..boundary(shown, most)].trim_end().to_owned();
    assert!(cut.len() <= most);
    cut
}

/// The text of a list line at column 0 or 2: after `- `, `* ` or a number with `. `, with a
/// leading task box dropped.
fn bullet(written: &str) -> Option<&str> {
    let (mark, text) = written
        .strip_prefix("  ")
        .unwrap_or(written)
        .split_once(' ')?;
    let numbered = mark
        .strip_suffix('.')
        .is_some_and(|number| !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()));
    if !(numbered || mark == "-" || mark == "*") {
        return None;
    }
    let text = text.trim_start();
    let unboxed = ["[ ] ", "[x] ", "[X] "]
        .iter()
        .find_map(|task| text.strip_prefix(task));
    Some(unboxed.unwrap_or(text))
}

/// The name a level 1 to 3 heading line gives, as written after its number signs.
fn title(written: &str) -> Option<&str> {
    let name = written.trim_start_matches('#');
    let level = written.len() - name.len();
    ((1..=3).contains(&level) && name.starts_with(' ')).then_some(name)
}

/// The items of a Markdown roadmap, each pending: every list line at column 0 or 2, under
/// the level 1 to 3 heading above it, outside fenced code and the skipped sections.
fn items(markdown: &str) -> Vec<RoadmapItemState> {
    let mut fenced = false;
    let mut section = Some(String::new());
    let listed = markdown.lines().filter_map(|written| {
        let marked = written.trim_start();
        if marked.starts_with("```") || marked.starts_with("~~~") {
            fenced = !fenced;
        } else if fenced {
        } else if let Some(name) = title(written) {
            let name = line(name, SECTION_BYTES_MAX);
            let skipped = SKIPPED.iter().any(|one| name.eq_ignore_ascii_case(one));
            section = (!skipped).then_some(name);
        } else {
            let under = section.as_ref()?;
            let text = line(bullet(written)?, ITEM_BYTES_MAX);
            return (!text.is_empty()).then(|| RoadmapItemState {
                section: under.clone(),
                text,
                status: RoadmapItemStatus::Pending,
                evidence: String::new(),
            });
        }
        None
    });
    let found: Vec<_> = listed.take(ITEMS_MAX).collect();
    assert!(found.len() <= ITEMS_MAX);
    found
}

/// The current items, each with what the last check found for the same text; two items of
/// one text take that text's findings in order.
fn joined(mut current: Vec<RoadmapItemState>, mut kept: Vec<Kept>) -> Vec<RoadmapItemState> {
    for item in &mut current {
        if let Some(at) = kept.iter().position(|held| held.text == item.text) {
            let held = kept.remove(at);
            item.status = held.status;
            item.evidence = held.evidence;
        }
    }
    current
}

/// The record of up to `RECORD_ITEMS` checked items.
fn encoded(kept: &[Kept]) -> Vec<u8> {
    assert!(kept.len() <= RECORD_ITEMS);
    let mut record = Writer::new();
    record.byte(u8::try_from(kept.len()).expect("a record's items fit a byte"));
    for item in kept {
        record.text(&item.text);
        let status = STATUSES.iter().position(|known| *known == item.status);
        record.byte(u8::try_from(status.expect("every status is numbered")).expect("four"));
        record.text(&item.evidence);
    }
    record.finish()
}

/// The checked items of a record.
fn decoded(bytes: &[u8]) -> Result<Vec<Kept>, Refusal> {
    let mut record = Reader::new(bytes)?;
    let count = usize::from(record.byte()?);
    if count > RECORD_ITEMS {
        return Err(record_invalid());
    }
    let mut kept = Vec::with_capacity(count);
    for _ in 0..count {
        let text = record.text()?;
        let status = STATUSES.get(usize::from(record.byte()?));
        kept.push(Kept {
            text,
            status: *status.ok_or_else(record_invalid)?,
            evidence: record.text()?,
        });
    }
    record.end()?;
    Ok(kept)
}

fn kept(host: &dyn sdk::Host, project: &str) -> Result<Vec<Kept>, Refusal> {
    let mut all = Vec::new();
    for number in 0..RECORDS_MAX {
        let Some(bytes) = storage::get(host, format!("{ITEMS}{project}/{number}"))? else {
            break;
        };
        all.extend(decoded(&bytes)?);
    }
    Ok(all)
}

fn last(host: &dyn sdk::Host, project: &str) -> Result<Last, Refusal> {
    let Some(bytes) = storage::get(host, format!("{CHECKED}{project}"))? else {
        return Ok(Last::default());
    };
    let mut record = Reader::new(&bytes)?;
    let checked = record.byte()? != 0;
    let at = record.number()?;
    let problem = record.text()?;
    record.end()?;
    Ok(Last {
        checked_ms: checked.then_some(at),
        problem,
    })
}

fn save_last(host: &dyn sdk::Host, project: &str, last: &Last) -> Result<(), Refusal> {
    let mut record = Writer::new();
    record.byte(u8::from(last.checked_ms.is_some()));
    record.number(last.checked_ms.unwrap_or(0));
    record.text(&last.problem);
    storage::put(host, format!("{CHECKED}{project}"), record.finish())
}

/// A project's claim: its bits and the number of the run that holds it.
fn claim(host: &dyn sdk::Host, project: &str) -> Result<(u8, u64), Refusal> {
    let Some(bytes) = storage::get(host, format!("{CLAIM}{project}"))? else {
        return Ok((0, 0));
    };
    let mut record = Reader::new(&bytes)?;
    let held = (record.byte()?, record.number()?);
    record.end()?;
    Ok(held)
}

fn save_claim(host: &dyn sdk::Host, project: &str, bits: u8, run: u64) -> Result<(), Refusal> {
    let key = format!("{CLAIM}{project}");
    if bits == 0 {
        storage::remove(host, key)?;
        return Ok(());
    }
    let mut record = Writer::new();
    record.byte(bits);
    record.number(run);
    storage::put(host, key, record.finish())
}

/// Takes back a project's wish and ends its running check's claim.
pub(crate) fn drop_claim(host: &dyn sdk::Host, project: &str) -> Result<(), Refusal> {
    save_claim(host, project, 0, 0)
}

fn wish(host: &dyn sdk::Host, project: &str) -> Result<(), Refusal> {
    let (bits, run) = claim(host, project)?;
    save_claim(host, project, bits | WANTED, run)
}

fn setting(host: &dyn sdk::Host, project: &str) -> Result<RefreshWhen, Refusal> {
    Ok(overview::settings(host, project)?.roadmap)
}

fn current(host: &dyn sdk::Host, project: &str) -> Result<Vec<RoadmapItemState>, Refusal> {
    Ok(items(&overview::held(host, project, ROADMAP_SLOT)?.0))
}

/// Reads where a project's roadmap stands. Inputs: the plugin's host and the project.
/// Output: nothing listed before the first check, else the roadmap's current items, each with
/// the status last found for the same text; `projects_unknown`, `projects_record_invalid`
/// or the bus refusal.
pub fn roadmap_status(host: &dyn sdk::Host, project: String) -> Result<RoadmapStatus, Refusal> {
    registered(host, &project)?;
    let refresh = setting(host, &project)?;
    let last = last(host, &project)?;
    let listed = match last.checked_ms {
        Some(_) => joined(current(host, &project)?, kept(host, &project)?),
        None => Vec::new(),
    };
    let (bits, _) = claim(host, &project)?;
    Ok(RoadmapStatus {
        pages: listed
            .chunks(RECORD_ITEMS)
            .map(|items| RoadmapItemPage {
                items: items.to_vec(),
            })
            .collect(),
        checked_ms: last.checked_ms,
        running: bits & RUNNING != 0,
        stale: bits & WANTED != 0,
        refresh,
        problem: (!last.problem.is_empty()).then_some(last.problem),
    })
}

/// Asks for a check of a project's roadmap. Output: nothing, `roadmap_status_off` while the
/// setting is Off, `projects_unknown` or the bus refusal.
pub fn roadmap_status_refresh(host: &dyn sdk::Host, project: String) -> Result<(), Refusal> {
    registered(host, &project)?;
    if setting(host, &project)? == RefreshWhen::Off {
        return Err(rejected("roadmap_status_off"));
    }
    wish(host, &project)
}

/// Leaves the wish for a check after changes landed, where the setting follows landings.
pub fn roadmap_status_landed(host: &dyn sdk::Host, project: &str) -> Result<(), Refusal> {
    registered(host, project)?;
    if setting(host, project)? != RefreshWhen::AfterLanding {
        return Ok(());
    }
    wish(host, project)
}

/// The projects holding a claim bit with their run numbers, out of the first page of claims.
fn claimed(host: &dyn sdk::Host) -> Result<Vec<(String, u8, u64)>, Refusal> {
    let page = storage::keys(host, Some(CLAIM.into()))?;
    let mut found = Vec::new();
    for project in page.keys.iter().map_while(|key| key.strip_prefix(CLAIM)) {
        let (bits, run) = claim(host, project)?;
        found.push((project.to_owned(), bits, run));
    }
    Ok(found)
}

/// The projects whose check is wished for and not yet running.
pub fn roadmap_statuses_wanted(host: &dyn sdk::Host) -> Result<Vec<String>, Refusal> {
    Ok(claimed(host)?
        .into_iter()
        .filter(|(_, bits, _)| *bits == WANTED)
        .map(|(project, ..)| project)
        .collect())
}

/// The projects whose check was started and not finished, each with its run number.
pub fn roadmap_statuses_running(host: &dyn sdk::Host) -> Result<Vec<(String, u64)>, Refusal> {
    Ok(claimed(host)?
        .into_iter()
        .filter(|(_, bits, _)| bits & RUNNING != 0)
        .map(|(project, _, run)| (project, run))
        .collect())
}

/// Claims a wished-for check for one run. Inputs: the host, the project and a number no
/// earlier run of it had. Output: the items to ask about, in order, or none when no check is
/// wished for or one already runs.
pub fn roadmap_status_started(
    host: &dyn sdk::Host,
    project: &str,
    run: u64,
) -> Result<Option<Vec<RoadmapItemState>>, Refusal> {
    registered(host, project)?;
    if claim(host, project)?.0 != WANTED {
        return Ok(None);
    }
    let asked = current(host, project)?;
    save_claim(host, project, RUNNING, run)?;
    Ok(Some(asked))
}

/// Ends the running check. Inputs: the host, the project, the run's number, and either the
/// items as checked with the time or the words saying why it failed, which keep the last
/// statuses. Output: whether it was stored: nothing is for a run that no longer holds the
/// claim, as after its project was removed or its setting was saved as Off.
pub fn roadmap_status_finish(
    host: &dyn sdk::Host,
    project: &str,
    run: u64,
    outcome: Result<(&[RoadmapItemState], u64), &str>,
) -> Result<bool, Refusal> {
    let (bits, held) = claim(host, project)?;
    if bits & RUNNING == 0 || held != run {
        return Ok(false);
    }
    save_claim(host, project, bits & WANTED, run)?;
    let mut last = last(host, project)?;
    match outcome {
        Ok((states, now_ms)) => {
            let checked: Vec<Kept> = states
                .iter()
                .take(ITEMS_MAX)
                .map(|state| Kept {
                    text: line(&state.text, ITEM_BYTES_MAX),
                    status: state.status,
                    evidence: line(&state.evidence, EVIDENCE_BYTES_MAX),
                })
                .collect();
            let mut records = checked.chunks(RECORD_ITEMS);
            for number in 0..RECORDS_MAX {
                let key = format!("{ITEMS}{project}/{number}");
                match records.next() {
                    Some(record) => storage::put(host, key, encoded(record))?,
                    None => {
                        storage::remove(host, key)?;
                    }
                }
            }
            last = Last {
                checked_ms: Some(now_ms),
                problem: String::new(),
            };
        }
        Err(words) => last.problem = line(words, PROBLEM_BYTES_MAX),
    }
    save_last(host, project, &last)?;
    Ok(true)
}

/// Removes the statuses and the claim kept for a project.
pub(crate) fn forget(host: &dyn sdk::Host, project: &str) -> Result<(), Refusal> {
    for number in 0..RECORDS_MAX {
        storage::remove(host, format!("{ITEMS}{project}/{number}"))?;
    }
    storage::remove(host, format!("{CHECKED}{project}"))?;
    drop_claim(host, project)
}

#[cfg(test)]
mod tests {
    use alloc::format;
    use alloc::string::String;
    use alloc::vec::Vec;
    use sdk::generated::projects::RoadmapItemStatus::{Done, Pending, Tested};

    use super::{
        EVIDENCE_BYTES_MAX, ITEM_BYTES_MAX, ITEMS_MAX, Kept, RECORD_ITEMS, SECTION_BYTES_MAX,
        decoded, encoded, items, joined,
    };

    fn kept(text: &str, status: sdk::generated::projects::RoadmapItemStatus) -> Kept {
        Kept {
            text: text.into(),
            status,
            evidence: format!("saw {text}"),
        }
    }

    #[test]
    fn a_changed_roadmap_keeps_a_status_only_for_an_item_whose_text_is_the_same() {
        let now = items("- Share lists\n- Sign in with keys\n- Search\n- Search\n");
        let before = Vec::from([
            kept("Sign in", Done),
            kept("Search", Tested),
            kept("Share lists", Done),
        ]);
        let shown: Vec<_> = joined(now, before)
            .into_iter()
            .map(|item| (item.text, item.status, item.evidence))
            .collect();
        let row = |text: &str, status, evidence: &str| {
            (String::from(text), status, String::from(evidence))
        };
        assert_eq!(
            shown,
            [
                row("Share lists", Done, "saw Share lists"),
                row("Sign in with keys", Pending, ""),
                row("Search", Tested, "saw Search"),
                row("Search", Pending, ""),
            ]
        );
    }

    fn read(markdown: &str) -> Vec<(String, String)> {
        items(markdown)
            .into_iter()
            .map(|item| (item.section, item.text))
            .collect()
    }

    #[test]
    fn a_long_roadmap_is_cut_in_items_bytes_and_section_bytes() {
        let mut markdown = format!("## {}\n", "s".repeat(SECTION_BYTES_MAX + 1));
        markdown += &format!("- {}\u{e9}\n", "x".repeat(ITEM_BYTES_MAX - 1));
        markdown += &"- more\tof it\n".repeat(ITEMS_MAX);
        let found = read(&markdown);
        assert_eq!(found.len(), ITEMS_MAX);
        assert_eq!(found[0].0, "s".repeat(SECTION_BYTES_MAX));
        assert_eq!(found[0].1, "x".repeat(ITEM_BYTES_MAX - 1));
        assert_eq!(found[ITEMS_MAX - 1].1, "more of it");
    }

    #[test]
    fn a_list_line_is_a_dash_star_or_number_at_indent_0_or_2_without_its_box() {
        let texts = |line: &str| {
            read(line)
                .into_iter()
                .map(|(_, text)| text)
                .collect::<Vec<_>>()
        };
        for (line, text) in [
            ("- a", "a"),
            ("  * a", "a"),
            ("12. a", "a"),
            ("-   [ ] a", "a"),
            ("- [X] [x] a", "[x] a"),
            ("- [x]a", "[x]a"),
            ("- \ta \t", "a"),
        ] {
            assert_eq!(texts(line), [text], "{line:?}");
        }
        for line in [
            " - a", "   - a", "    - a", "\t- a", "+ a", "-a", "1) a", ". a", "a. b", "- ",
            "- [ ] ",
        ] {
            assert!(texts(line).is_empty(), "{line:?}");
        }
    }

    #[test]
    fn headings_name_the_section_and_fences_of_either_kind_hide_lines() {
        assert_eq!(
            read(
                "- a\n#  One  \n- b\n#### Four\n#None\n- c\n## RELEASE PROCESS\n- d\n    ```\n# In\n  ~~~\n- e\n### Two\n- f"
            ),
            [("", "a"), ("One", "b"), ("One", "c"), ("Two", "f")]
                .map(|(section, text)| (String::from(section), String::from(text)))
        );
        assert!(read("## Open questions\n```\n## Real\n```\n- a").is_empty());
    }

    #[test]
    fn one_selector_or_joiner_inside_an_emoji_stays_and_others_are_shown() {
        for (given, shown) in [
            ("\u{263a}\u{fe0f}", "\u{263a}\u{fe0f}"),
            ("a\u{fe0f}", "a\\ufe0f"),
            ("\u{263a}\u{fe0f}\u{fe0f}", "\u{263a}\\ufe0f\\ufe0f"),
            (
                "\u{263a}\u{fe0f}\u{200d}\u{1f525}",
                "\u{263a}\u{fe0f}\u{200d}\u{1f525}",
            ),
            (
                "\u{1f468}\u{fe0e}\u{200d}\u{1f469}",
                "\u{1f468}\u{fe0e}\\u200d\u{1f469}",
            ),
            ("\u{1f468}\u{200d}", "\u{1f468}\\u200d"),
            ("a\u{fe0f}\u{200d}\u{1f525}", "a\\ufe0f\\u200d\u{1f525}"),
            ("a\rb\u{e0041}", "a\\u000db\\u{e0041}"),
        ] {
            assert_eq!(read(&format!("- {given}"))[0].1, shown, "{given:?}");
        }
    }

    #[test]
    fn a_full_record_fits_one_stored_value_and_reads_back() {
        let full: Vec<Kept> = (0..RECORD_ITEMS)
            .map(|_| Kept {
                text: "t".repeat(ITEM_BYTES_MAX),
                status: Tested,
                evidence: "e".repeat(EVIDENCE_BYTES_MAX),
            })
            .collect();
        let bytes = encoded(&full);
        assert!(bytes.len() <= 32 * 1024);
        assert_eq!(decoded(&bytes).unwrap().len(), RECORD_ITEMS);
        assert!(decoded(&bytes[..bytes.len() - 1]).is_err());
    }
}
