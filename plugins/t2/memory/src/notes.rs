use alloc::collections::BTreeSet;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::cmp::Reverse;

use sdk::Refusal;
use sdk::generated::memory::{Note, NotePage, NoteState};
use sdk::json::{self, Json};

#[cfg(test)]
pub(crate) mod tests;

/// Where each note is stored, before its number.
const KEY: &str = "note.";
/// The number of the last note stored, which no later note takes.
const LAST: &str = "last";
const NOTE_BYTES_MAX: usize = 2000;
/// The most notes of one project, and the most for every project.
const PLACE_MAX: usize = 200;
const NOTES_MAX: usize = 2000;
const PROJECT_BYTES_MAX: usize = 256;
const SEARCH_BYTES_MAX: usize = 100;
const PAGE_MAX: usize = 20;
/// The most notes of one launch and their bytes as the agent reads them.
pub(crate) const GIVEN_MAX: usize = 24;
pub(crate) const GIVEN_BYTES_MAX: usize = 12 * 1024;

/// The plugin's own store.
pub(crate) trait Store {
    fn get(&self, key: &str) -> Result<Option<Vec<u8>>, Refusal>;
    fn put(&mut self, key: &str, value: Vec<u8>) -> Result<(), Refusal>;
    fn remove(&mut self, key: &str) -> Result<(), Refusal>;
    /// Every stored key.
    fn keys(&self) -> Result<Vec<String>, Refusal>;
}

/// One note as stored.
#[derive(Debug, Clone)]
pub(crate) struct Record {
    pub(crate) number: u64,
    /// The one project it is for, none for every project.
    pub(crate) project: Option<String>,
    pub(crate) text: String,
    pub(crate) state: NoteState,
    /// The agent that suggested it, none for a note the owner wrote.
    from: Option<String>,
    /// Saved by an agent, its words never read and saved by the owner.
    unchecked: bool,
    /// The project of the agent that suggested it, none for a note the owner wrote.
    pub(crate) by: Option<String>,
}

/// What one launch of a project is given of the notes.
#[derive(Debug, Default)]
pub(crate) struct Given {
    /// The owner's given notes as the agent reads them, one list item a note.
    pub(crate) text: String,
    /// The given notes agents saved and the owner never checked, drawn the same way.
    pub(crate) unchecked: String,
    /// The approved notes that did not fit.
    left: Vec<u64>,
}

pub(crate) fn refused(code: &str) -> Refusal {
    Refusal::Rejected { code: code.into() }
}

/// Controls other than a line feed and a tab, and the characters a reader cannot see or
/// that reorder what is read.
pub(crate) fn hidden(c: char) -> bool {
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

/// The code points an emoji starts from.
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

/// Whether a text holds a hidden character, the selector right after an emoji and the
/// joiner between two aside.
pub(crate) fn hides(text: &str) -> bool {
    let base = |found: Option<char>| found.is_some_and(emoji_base);
    let mut before = [None; 2];
    let mut rest = text.chars().peekable();
    while let Some(c) = rest.next() {
        let [near, far] = before;
        let after = rest.peek().copied();
        let joins = match c {
            '\u{fe0e}' | '\u{fe0f}' => {
                base(near) && !matches!(after, Some('\u{fe00}'..='\u{fe0f}'))
            }
            '\u{200d}' => base(if near == Some('\u{fe0f}') { far } else { near }) && base(after),
            _ => false,
        };
        if hidden(c) && !joins {
            return true;
        }
        before = [Some(c), near];
    }
    false
}

/// A note's words as they are stored. Input: what was typed. Output: it with plain line
/// breaks and no blank ends, or the refusal of a blank, long or hidden text.
pub(crate) fn words(typed: &str) -> Result<String, Refusal> {
    let text = typed.replace("\r\n", "\n");
    let text = text.trim_matches(|c: char| c == ' ' || c == '\n' || c == '\t');
    if text.is_empty() {
        return Err(refused("memory_note_blank"));
    }
    if text.len() > NOTE_BYTES_MAX {
        return Err(refused("memory_note_too_long"));
    }
    if hides(text) {
        return Err(refused("memory_note_hidden"));
    }
    Ok(text.into())
}

pub(crate) fn place_of(project: Option<&str>) -> Result<(), Refusal> {
    match project {
        Some(id) if id.is_empty() || id.len() > PROJECT_BYTES_MAX => {
            Err(refused("memory_project_invalid"))
        }
        _ => Ok(()),
    }
}

fn key(number: u64) -> String {
    format!("{KEY}{number:016}")
}

fn written(record: &Record) -> Vec<u8> {
    Json::object([
        (
            "project",
            record
                .project
                .as_deref()
                .map_or_else(Json::null, Json::text),
        ),
        ("text", Json::text(&record.text)),
        ("waiting", Json::bool(record.state == NoteState::Waiting)),
        (
            "from",
            record.from.as_deref().map_or_else(Json::null, Json::text),
        ),
        ("unchecked", Json::bool(record.unchecked)),
        (
            "by",
            record.by.as_deref().map_or_else(Json::null, Json::text),
        ),
    ])
    .write()
}

fn read(number: u64, bytes: &[u8]) -> Option<Record> {
    let value = json::read(bytes).ok()?;
    let project = value.field("project")?;
    let text = value.field("text")?.as_text()?;
    Some(Record {
        number,
        project: match project.is_null() {
            true => None,
            false => Some(project.as_text()?.into()),
        },
        text: words(text).ok().filter(|kept| kept == text)?,
        state: match value.field("waiting")?.as_bool()? {
            true => NoteState::Waiting,
            false => NoteState::Approved,
        },
        from: match value.field("from") {
            Some(from) if !from.is_null() => Some(from.as_text()?.into()),
            _ => None,
        },
        unchecked: value
            .field("unchecked")
            .and_then(|flag| flag.as_bool())
            .unwrap_or(false),
        by: match value.field("by") {
            Some(by) if !by.is_null() => Some(by.as_text()?.into()),
            _ => None,
        },
    })
}

/// Every stored note that reads back as one that could have been saved, newest first.
pub(crate) fn records(store: &dyn Store) -> Result<Vec<Record>, Refusal> {
    let mut found = Vec::new();
    for stored in store.keys()? {
        let Some(number) = stored.strip_prefix(KEY).and_then(|n| n.parse().ok()) else {
            continue;
        };
        if let Some(record) = store.get(&stored)?.and_then(|bytes| read(number, &bytes)) {
            found.push(record);
        }
    }
    found.sort_by_key(|record| Reverse(record.number));
    Ok(found)
}

fn item(text: &str) -> String {
    let mut item = String::from("- ");
    for (at, line) in text.split('\n').enumerate() {
        if at > 0 {
            item.push('\n');
            if !line.is_empty() {
                item.push_str("  ");
            }
        }
        item.push_str(line);
    }
    item
}

/// Fills one launch. Inputs: the notes, newest first, and the project, none for the notes
/// of every project alone. Output: the project's approved notes and then those of every
/// project, those the owner wrote or read ahead of the unchecked ones, each that still fits
/// in the bounds, and the numbers of the others.
pub(crate) fn filled(records: &[Record], project: Option<&str>) -> Given {
    let own = records
        .iter()
        .filter(|record| project.is_some() && record.project.as_deref() == project);
    let all = records.iter().filter(|record| record.project.is_none());
    let mut given = Given::default();
    let mut taken = 0;
    let mut approved: Vec<&Record> = own
        .chain(all)
        .filter(|record| record.state == NoteState::Approved)
        .collect();
    approved.sort_by_key(|record| record.unchecked);
    for record in approved {
        let item = item(&record.text);
        let bytes = given.text.len() + given.unchecked.len();
        let section = match record.unchecked {
            true => &mut given.unchecked,
            false => &mut given.text,
        };
        let joint = usize::from(!section.is_empty());
        if taken == GIVEN_MAX || bytes + joint + item.len() > GIVEN_BYTES_MAX {
            given.left.push(record.number);
            continue;
        }
        if joint == 1 {
            section.push('\n');
        }
        section.push_str(&item);
        taken += 1;
    }
    assert!(taken <= GIVEN_MAX && given.text.len() + given.unchecked.len() <= GIVEN_BYTES_MAX);
    given
}

/// The notes one launch of a project is given.
pub(crate) fn given(store: &dyn Store, project: &str) -> Result<Given, Refusal> {
    Ok(filled(&records(store)?, Some(project)))
}

/// The numbers of the approved notes a screen marks as left out. Inputs: the notes, newest
/// first, and the project looked at, none for all of them. Output: for a project what its
/// launch leaves out; else what each note's own project leaves out.
fn left_out(records: &[Record], project: Option<&str>) -> BTreeSet<u64> {
    if project.is_some() {
        return filled(records, project).left.into_iter().collect();
    }
    let mut left: BTreeSet<u64> = filled(records, None).left.into_iter().collect();
    let projects: BTreeSet<&str> = records
        .iter()
        .filter_map(|record| record.project.as_deref())
        .collect();
    for one in projects {
        let own: Vec<Record> = records
            .iter()
            .filter(|record| record.project.as_deref() == Some(one))
            .cloned()
            .collect();
        left.extend(filled(&own, Some(one)).left);
    }
    left
}

fn record(store: &dyn Store, id: &str) -> Result<Record, Refusal> {
    let missing = || refused("memory_note_missing");
    let number: u64 = id.parse().map_err(|_| missing())?;
    store
        .get(&key(number))?
        .and_then(|bytes| read(number, &bytes))
        .ok_or_else(missing)
}

/// Refuses a note its place has no room for or already holds.
fn room(records: &[Record], note: &Record) -> Result<(), Refusal> {
    let there = || {
        records
            .iter()
            .filter(|other| other.project == note.project && other.number != note.number)
    };
    if there().any(|other| other.text == note.text) {
        return Err(refused("memory_duplicate"));
    }
    if there().count() >= PLACE_MAX {
        return Err(refused("memory_full"));
    }
    Ok(())
}

/// The number of the last note stored.
fn last(store: &dyn Store) -> Result<u64, Refusal> {
    Ok(store
        .get(LAST)?
        .and_then(|bytes| json::read(&bytes).ok()?.as_unsigned())
        .unwrap_or(0))
}

/// Stores one note under its number, which no later note takes.
fn put(store: &mut dyn Store, note: &Record) -> Result<(), Refusal> {
    let number = i64::try_from(note.number).map_err(|_| refused("memory_full"))?;
    store.put(LAST, Json::number(number).write())?;
    store.put(&key(note.number), written(note))
}

/// Whether a place with so many notes, among so many in all, takes one more after those
/// already taken.
pub(crate) fn fits(all: usize, there: usize, taken: usize) -> bool {
    all + taken < NOTES_MAX && there + taken < PLACE_MAX
}

/// Stores the owner's notes for one project. Inputs: the store, the project and the words,
/// each one already a note's, new there and within the room. Output: nothing, or the store's
/// refusal.
pub(crate) fn add_all(
    store: &mut dyn Store,
    project: &str,
    texts: Vec<String>,
) -> Result<(), Refusal> {
    let mut number = last(store)?;
    for text in texts {
        number = number.saturating_add(1);
        let note = Record {
            number,
            project: Some(project.into()),
            text,
            state: NoteState::Approved,
            from: None,
            unchecked: false,
            by: None,
        };
        put(store, &note)?;
    }
    Ok(())
}

/// Records which project's agent suggested a note. Inputs: the store, the note's number and
/// the project. Output: nothing, or the refusal of a missing note.
pub(crate) fn suggested_by(
    store: &mut dyn Store,
    number: u64,
    project: &str,
) -> Result<(), Refusal> {
    let mut note = record(store, &number.to_string())?;
    note.by = Some(project.into());
    store.put(&key(note.number), written(&note))
}

/// Stores a new note. Inputs: the store, the project, the words, whether it waits for the
/// owner and the agent that suggested it. Output: the note's number, or the refusal of the
/// words, the project or a full place.
pub(crate) fn keep(
    store: &mut dyn Store,
    project: Option<String>,
    typed: &str,
    state: NoteState,
    from: Option<String>,
) -> Result<u64, Refusal> {
    place_of(project.as_deref())?;
    let note = Record {
        number: last(store)?.saturating_add(1),
        project,
        text: words(typed)?,
        state,
        from,
        unchecked: false,
        by: None,
    };
    let records = records(store)?;
    if records.len() >= NOTES_MAX {
        return Err(refused("memory_full"));
    }
    room(&records, &note)?;
    put(store, &note)?;
    Ok(note.number)
}

/// Stores a note the owner wrote, which needs no approval.
pub(crate) fn add(
    store: &mut dyn Store,
    project: Option<String>,
    typed: &str,
) -> Result<(), Refusal> {
    keep(store, project, typed, NoteState::Approved, None).map(drop)
}

/// Approves a note, with the owner's words for it when given. Inputs: the store, the note,
/// the words the owner was shown and the new ones. Output: nothing, or the refusal, one of
/// them for a note whose stored words are no longer those shown.
pub(crate) fn approve(
    store: &mut dyn Store,
    id: &str,
    shown: &str,
    typed: Option<&str>,
) -> Result<(), Refusal> {
    let mut note = record(store, id)?;
    if note.text != shown {
        return Err(refused("memory_note_changed"));
    }
    if let Some(typed) = typed {
        note.text = words(typed)?;
        room(&records(store)?, &note)?;
    }
    note.state = NoteState::Approved;
    note.unchecked = false;
    store.put(&key(note.number), written(&note))
}

/// Saves a suggestion without the owner reading it, as the owner chose. A note already
/// approved stays as it is. Inputs: the store, the note and the words it was kept with.
/// Output: nothing, or the refusal of a missing or changed note.
pub(crate) fn keep_unchecked(store: &mut dyn Store, id: &str, shown: &str) -> Result<(), Refusal> {
    let mut note = record(store, id)?;
    if note.text != shown {
        return Err(refused("memory_note_changed"));
    }
    if note.state == NoteState::Approved {
        return Ok(());
    }
    note.state = NoteState::Approved;
    note.unchecked = true;
    store.put(&key(note.number), written(&note))
}

pub(crate) fn remove(store: &mut dyn Store, id: &str) -> Result<(), Refusal> {
    let note = record(store, id)?;
    store.remove(&key(note.number))
}

/// Deletes every note of one project.
pub(crate) fn forget(store: &mut dyn Store, project: &str) -> Result<(), Refusal> {
    for note in records(store)? {
        if note.project.as_deref() == Some(project) {
            store.remove(&key(note.number))?;
        }
    }
    Ok(())
}

/// Moves a note to one project, or to every project for none.
pub(crate) fn place(
    store: &mut dyn Store,
    id: &str,
    project: Option<String>,
) -> Result<(), Refusal> {
    place_of(project.as_deref())?;
    let mut note = record(store, id)?;
    note.project = project;
    room(&records(store)?, &note)?;
    store.put(&key(note.number), written(&note))
}

/// A search's words without blank ends. Input: them. Output: them, or the refusal of a
/// search past its bound.
pub(crate) fn searched(query: &str) -> Result<&str, Refusal> {
    let query = query.trim();
    if query.len() > SEARCH_BYTES_MAX {
        return Err(refused("memory_search_long"));
    }
    Ok(query)
}

/// The notes a screen shows. Inputs: the store, the project looked at, none for all of
/// them, the words searched for and the last note already shown. Output: up to 20 of them,
/// the waiting ones first, then the project's own or those of every project, newest first.
pub(crate) fn page(
    store: &dyn Store,
    project: Option<&str>,
    search: Option<&str>,
    after: Option<&str>,
) -> Result<NotePage, Refusal> {
    place_of(project)?;
    let search = searched(search.unwrap_or_default())?.to_lowercase();
    let records = records(store)?;
    let left = left_out(&records, project);
    let mut shown: Vec<&Record> = records
        .iter()
        .filter(|r| project.is_none() || r.project.is_none() || r.project.as_deref() == project)
        .collect();
    let total = shown.iter().filter(|r| left.contains(&r.number)).count();
    shown.retain(|record| record.text.to_lowercase().contains(&search));
    shown.sort_by_key(|record| {
        (
            record.state != NoteState::Waiting,
            project.is_some() == record.project.is_none(),
            &record.project,
            Reverse(record.number),
        )
    });
    let start = after
        .and_then(|after| shown.iter().position(|r| r.number.to_string() == after))
        .map_or(0, |at| at + 1);
    let notes: Vec<Note> = shown[start..]
        .iter()
        .take(PAGE_MAX)
        .map(|record| Note {
            id: record.number.to_string(),
            project: record.project.clone(),
            text: record.text.clone(),
            state: record.state,
            left_out: left.contains(&record.number),
            from: record.from.clone(),
        })
        .collect();
    let more = shown.len() > start + notes.len();
    Ok(NotePage {
        next: more
            .then(|| notes.last().map(|note| note.id.clone()))
            .flatten(),
        notes,
        left_out: u32::try_from(total).unwrap_or(u32::MAX),
    })
}
