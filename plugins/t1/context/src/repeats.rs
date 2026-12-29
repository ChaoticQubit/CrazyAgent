use alloc::borrow::ToOwned;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

/// The most bytes each of the app, project and agent texts may hold.
pub const TEXT_BYTES_MAX: usize = 64 * 1024;
const TITLE: &str = "# Instructions from CrazyAgent\n";
const APP_HEADING: &str = "\n## App instructions\n\n";
const PROJECT_HEADING: &str = "\n## Project instructions\n\n";
const AGENT_HEADING: &str = "\n## Instructions for this agent\n\n";
/// The most bytes `render` and then `with_agent` give: the title, the three headings and
/// the three texts, each with its closing line feed.
pub const JOINED_BYTES_MAX: usize = TITLE.len()
    + APP_HEADING.len()
    + PROJECT_HEADING.len()
    + AGENT_HEADING.len()
    + 3 * (TEXT_BYTES_MAX + 1);

/// Whether the project part of a joined text leaves out lines the app part already has in
/// the same place, or keeps both texts whole.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Repeated {
    LeaveOut,
    Keep,
}

/// What one line of an instructions text is, for deciding whether a repeated line may be
/// left out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LineKind {
    Blank,
    Heading,
    Underline,
    Rule,
    Fence,
    Code,
    Table,
    Plain,
}

/// One line of an instructions text as `outline` reads it: what it is, the place it stands
/// in, the line it hangs on as an index into the same list, always a lower one, and its
/// text.
#[derive(Clone, Copy, Debug)]
struct Entry<'a> {
    kind: LineKind,
    place: usize,
    anchor: Option<usize>,
    text: &'a str,
}

/// Numbers the places lines stand in. A place is the chain of lines a line hangs on, from
/// its outermost heading down to the line right above it in that chain, each compared whole
/// with only trailing spaces ignored. Two lines stand in the same place exactly when their
/// numbers match; zero is the start of a text.
#[derive(Default)]
struct Places<'a> {
    known: BTreeMap<(usize, &'a str), usize>,
}

impl<'a> Places<'a> {
    /// The place right under one line. Inputs: the place that line stands in and the line.
    /// Output: the place's number, never zero, the same for the same pair every time.
    fn under(&mut self, place: usize, line: &'a str) -> usize {
        let next = self.known.len() + 1;
        let found = *self.known.entry((place, line.trim_end())).or_insert(next);
        assert!((1..=self.known.len()).contains(&found));
        found
    }
}

/// How far a line is indented, in columns: a space is one column and a tab runs to the next
/// multiple of four. Input: the line. Output: the column of its first other character.
fn indent(line: &str) -> usize {
    let mut columns = 0;
    for found in line.chars() {
        match found {
            ' ' => columns += 1,
            '\t' => columns += 4 - columns % 4,
            _ => break,
        }
    }
    assert!(columns <= 4 * line.len());
    columns
}

/// Tells whether a line starts a list item: a hyphen, star or plus, or a number with a dot
/// or a closing bracket, then a space. Input: the line. Output: the answer.
fn list_item(line: &str) -> bool {
    let text = line.trim_start();
    let numbered = text.trim_start_matches(|found: char| found.is_ascii_digit());
    ["- ", "* ", "+ "].iter().any(|mark| text.starts_with(mark))
        || (numbered.len() < text.len()
            && [". ", ") "].iter().any(|mark| numbered.starts_with(mark)))
}

/// The fence a line opens: its character and run length. A fence line is indented by at
/// most three spaces and starts with three or more backticks or tildes; a backtick fence's
/// info text holds no backtick. Input: the line. Output: the fence, or none.
fn fence_open(line: &str) -> Option<(char, usize)> {
    let spaces = line.len() - line.trim_start_matches(' ').len();
    let rest = &line[spaces..];
    let mark = rest
        .chars()
        .next()
        .filter(|mark| matches!(mark, '`' | '~'))?;
    let run = rest.chars().take_while(|found| *found == mark).count();
    let info = &rest[run..];
    (spaces <= 3 && run >= 3 && !(mark == '`' && info.contains('`'))).then_some((mark, run))
}

/// Tells whether a line closes an open fence: the same character, at least as many as the
/// opening run, indented by at most three spaces, with nothing after it. Inputs: the line
/// and the open fence. Output: the answer.
fn fence_close(line: &str, open: (char, usize)) -> bool {
    fence_open(line).is_some_and(|(mark, run)| {
        mark == open.0 && run >= open.1 && line.trim().chars().all(|found| found == mark)
    })
}

/// The level of an ATX heading line, one to six number signs followed by a space or the
/// line's end. Input: the trimmed line. Output: the level, or none.
fn heading_level(line: &str) -> Option<usize> {
    let level = line.chars().take_while(|found| *found == '#').count();
    let rest = &line[level..];
    ((1..=6).contains(&level) && (rest.is_empty() || rest.starts_with([' ', '\t'])))
        .then_some(level)
}

/// The level of the heading a line becomes when the next line underlines it: one for a
/// line of equals signs, two for a line of hyphens. Only a paragraph line can be underlined,
/// so a list item, a quote, a table row or an indented line never is, and neither line is
/// indented by four columns or more. Inputs: the line and the line after it. Output: the
/// level, or none.
fn underlined_level(line: &str, next: Option<&str>) -> Option<usize> {
    let text = line.trim();
    let list = list_item(text) || text.starts_with('>') || text.starts_with('|');
    let rule = matches!(text, "---" | "***" | "___");
    if text.is_empty() || indent(line) >= 4 || list || rule || heading_level(text).is_some() {
        return None;
    }
    let under = next.filter(|under| indent(under) < 4)?.trim();
    match under.chars().next()? {
        '=' if under.chars().all(|found| found == '=') => Some(1),
        '-' if under.chars().all(|found| found == '-') => Some(2),
        _ => None,
    }
}

/// Reads an instructions text line by line: what each line is, the place it stands in and
/// the line it hangs on. Lines inside a code block and lines indented by four columns or
/// more are `Code` whatever they hold, a block left open runs to the end, and the line
/// under an underlined heading is `Underline`. A line hangs on the nearest line above it in
/// its section, blank lines aside; a list item passes over the items of its own list and
/// their deeper lines, so the items of one list all hang on the line that leads the list.
/// The first line of a section hangs on its heading, and a heading on the heading it stands
/// under. Inputs: the text, at most `TEXT_BYTES_MAX` bytes, and the place numbers shared
/// with the other text. Output: one entry per line, in order.
fn outline<'a>(text: &'a str, places: &mut Places<'a>) -> Vec<Entry<'a>> {
    assert!(text.len() <= TEXT_BYTES_MAX);
    let lines: Vec<&str> = text.lines().collect();
    let mut entries: Vec<Entry<'a>> = Vec::with_capacity(lines.len());
    let mut path: Vec<(usize, usize, usize)> = Vec::new();
    let mut lists: Vec<(usize, usize, Option<usize>)> = Vec::new();
    let mut above: Option<usize> = None;
    let mut open: Option<(char, usize)> = None;
    let mut underline = false;
    for (index, line) in lines.iter().copied().enumerate() {
        let trimmed = line.trim();
        let columns = indent(line);
        let mut level = 0;
        let kind = if let Some(fence) = open {
            if fence_close(line, fence) {
                open = None;
                LineKind::Fence
            } else {
                LineKind::Code
            }
        } else if underline {
            underline = false;
            LineKind::Underline
        } else if trimmed.is_empty() {
            LineKind::Blank
        } else if columns >= 4 {
            LineKind::Code
        } else if let Some(fence) = fence_open(line) {
            open = Some(fence);
            LineKind::Fence
        } else if let Some(found) = heading_level(trimmed) {
            level = found;
            LineKind::Heading
        } else if let Some(found) = underlined_level(line, lines.get(index + 1).copied()) {
            level = found;
            underline = true;
            LineKind::Heading
        } else if matches!(trimmed, "---" | "***" | "___") {
            LineKind::Rule
        } else if trimmed.starts_with('|') {
            LineKind::Table
        } else {
            LineKind::Plain
        };
        let section = path.last().map(|(_, place, heading)| (*place, *heading));
        let (place, anchor) = match kind {
            LineKind::Heading => {
                assert!((1..=6).contains(&level));
                while path.last().is_some_and(|(outer, _, _)| *outer >= level) {
                    path.pop();
                }
                let outer = path.last().map(|(_, place, heading)| (*place, *heading));
                let place = outer.map_or(0, |(place, _)| place);
                path.push((level, places.under(place, trimmed), index));
                assert!(path.len() <= 6);
                lists.clear();
                above = None;
                (place, outer.map(|(_, heading)| heading))
            }
            LineKind::Blank | LineKind::Underline => (section.map_or(0, |(place, _)| place), None),
            LineKind::Rule
            | LineKind::Fence
            | LineKind::Code
            | LineKind::Table
            | LineKind::Plain => {
                let item = kind == LineKind::Plain && list_item(line);
                while lists
                    .last()
                    .is_some_and(|(deep, _, _)| *deep > columns || (!item && *deep == columns))
                {
                    lists.pop();
                }
                let listed = lists
                    .last()
                    .filter(|(same, _, _)| item && *same == columns)
                    .map(|(_, place, anchor)| (*place, *anchor));
                let found = match (listed, above) {
                    (Some(found), _) => found,
                    (None, Some(line)) => (
                        places.under(entries[line].place, entries[line].text),
                        Some(line),
                    ),
                    (None, None) => (
                        section.map_or(0, |(place, _)| place),
                        section.map(|(_, heading)| heading),
                    ),
                };
                if item && listed.is_none() {
                    lists.push((columns, found.0, found.1));
                }
                assert!(lists.len() <= 4);
                above = Some(index);
                found
            }
        };
        assert!(anchor.is_none_or(|line| line < index));
        entries.push(Entry {
            kind,
            place,
            anchor,
            text: line,
        });
    }
    assert_eq!(entries.len(), lines.len());
    entries
}

/// Marks the line a line hangs on and every line that one hangs on in turn, stopping at a
/// line already marked. Inputs: the lines, the first line to mark or none, and the marks,
/// one per line.
fn mark(lines: &[Entry<'_>], from: Option<usize>, marks: &mut [bool]) {
    assert_eq!(lines.len(), marks.len());
    let mut next = from;
    while let Some(index) = next {
        if marks[index] {
            break;
        }
        marks[index] = true;
        assert!(lines[index].anchor.is_none_or(|line| line < index));
        next = lines[index].anchor;
    }
}

/// Marks the project lines `without_repeats` leaves out: each plain line the app text also
/// has in the same place, unless a line the project keeps hangs on it. Inputs: both texts.
/// Output: the project lines as `outline` reads them, one left-out mark and one needed mark
/// per line, and whether the project keeps any line that holds content.
fn repeat_marks<'a>(
    app: &'a str,
    project: &'a str,
) -> (Vec<Entry<'a>>, Vec<bool>, Vec<bool>, bool) {
    assert!(app.len() <= TEXT_BYTES_MAX && project.len() <= TEXT_BYTES_MAX);
    let mut places = Places::default();
    let known: BTreeSet<(usize, &str)> = outline(app, &mut places)
        .iter()
        .filter(|entry| entry.kind == LineKind::Plain)
        .map(|entry| (entry.place, entry.text.trim_end()))
        .collect();
    let lines = outline(project, &mut places);
    let mut gone: Vec<bool> = lines
        .iter()
        .map(|entry| {
            entry.kind == LineKind::Plain && known.contains(&(entry.place, entry.text.trim_end()))
        })
        .collect();
    let mut needed = vec![false; lines.len()];
    let mut content = false;
    for (index, entry) in lines.iter().enumerate() {
        let holds = matches!(
            entry.kind,
            LineKind::Plain | LineKind::Code | LineKind::Fence | LineKind::Table
        );
        if holds && !gone[index] {
            content = true;
            mark(&lines, entry.anchor, &mut needed);
        }
    }
    for (index, held) in needed.iter().enumerate() {
        gone[index] &= !*held;
    }
    assert!(gone.len() == lines.len() && needed.len() == lines.len());
    (lines, gone, needed, content)
}

/// Numbers the project lines a joined text leaves out because the app text already has
/// them, by the rule of `without_repeats`, for the instruction check. Inputs: both
/// texts, each at most `TEXT_BYTES_MAX` bytes. Output: the line numbers, counted from 1, in
/// order; as many as `repeated_lines` counts.
pub fn repeated_line_numbers(app: &str, project: &str) -> Vec<usize> {
    let (lines, gone, _, _) = repeat_marks(app, project);
    let numbers: Vec<usize> = (1..=lines.len()).filter(|line| gone[line - 1]).collect();
    assert!(numbers.is_empty() || !app.trim().is_empty());
    numbers
}

/// Pairs each plain line of one text with the earlier line it repeats in the same place, by
/// the rule `without_repeats` uses between the app and project texts, for the instruction
/// check. Input: the text, at most `TEXT_BYTES_MAX` bytes. Output: (repeat, first)
/// line numbers, counted from 1, in reading order.
pub fn repeats_within(text: &str) -> Vec<(usize, usize)> {
    let mut places = Places::default();
    let lines = outline(text, &mut places);
    let mut first: BTreeMap<(usize, &str), usize> = BTreeMap::new();
    let mut pairs = Vec::new();
    for (index, entry) in lines.iter().enumerate() {
        if entry.kind != LineKind::Plain {
            continue;
        }
        let earlier = *first
            .entry((entry.place, entry.text.trim_end()))
            .or_insert(index);
        if earlier != index {
            pairs.push((index + 1, earlier + 1));
        }
    }
    assert!(
        pairs
            .iter()
            .all(|(later, earlier)| earlier < later && *later <= lines.len())
    );
    pairs
}

/// Takes out of the project text each plain line the app text also has in the same place:
/// under the same headings and hanging on the same lines, compared whole with only trailing
/// spaces ignored. So the same words under another heading, under another lead-in line or
/// parent item, or at another indent stay. A line also stays when a line the project keeps
/// hangs on it, such as a lead-in of a kept list item or code block. Rules, table rows, code
/// fence markers, every line inside a code block and every line indented by four columns or
/// more always stay; a heading goes only when lines under it were left out and nothing under
/// it is kept. A blank line goes only where lines left out would leave two in a row. A text
/// with no such line comes back as it is; one left with only headings, rules and blank
/// lines comes back empty. Inputs: both texts. Output: the kept text and how many plain
/// lines were left out.
fn without_repeats(app: &str, project: &str) -> (String, usize) {
    let (lines, mut gone, needed, content) = repeat_marks(app, project);
    let left_out = gone.iter().filter(|out| **out).count();
    if left_out == 0 {
        return (project.to_owned(), 0);
    }
    let mut lost = vec![false; lines.len()];
    for (index, entry) in lines.iter().enumerate() {
        if gone[index] {
            mark(&lines, entry.anchor, &mut lost);
        }
    }
    for (index, entry) in lines.iter().enumerate() {
        if entry.kind == LineKind::Heading {
            gone[index] =
                !needed[index] && (lost[index] || entry.anchor.is_some_and(|outer| gone[outer]));
        } else if entry.kind == LineKind::Underline {
            gone[index] = index > 0 && gone[index - 1];
        }
    }
    let mut kept = String::with_capacity(project.len());
    let mut blank = false;
    let mut gap = false;
    for (index, entry) in lines.iter().enumerate() {
        let empty = entry.kind == LineKind::Blank;
        if gone[index] {
            gap = true;
        } else if !(empty && blank && gap) {
            blank = empty;
            gap = false;
            kept.push_str(entry.text);
            kept.push('\n');
        }
    }
    assert!(kept.len() <= project.len() + 1);
    assert!(left_out <= lines.len());
    if content {
        (kept, left_out)
    } else {
        (String::new(), left_out)
    }
}

/// Counts the project lines a joined text leaves out because the app text already has
/// them, for the note beside the choice. Inputs: both texts, each at most `TEXT_BYTES_MAX`
/// bytes. Output: the count, zero when the app text is blank.
pub fn repeated_lines(app: &str, project: &str) -> usize {
    let lines = without_repeats(app, project).1;
    assert!(lines <= TEXT_BYTES_MAX);
    assert!(lines == 0 || !app.trim().is_empty());
    lines
}

/// Renders the app text then the project text under their headings, leaving out a blank
/// part and returning empty when both are blank. Under `Repeated::LeaveOut` the project
/// part leaves out the lines the app part already has. Inputs: both texts, each at most
/// `TEXT_BYTES_MAX` bytes, and the choice. Output: at most `JOINED_BYTES_MAX` bytes.
pub fn render(app: &str, project: &str, repeated: Repeated) -> String {
    assert!(app.len() <= TEXT_BYTES_MAX && project.len() <= TEXT_BYTES_MAX);
    let own = match repeated {
        Repeated::LeaveOut => without_repeats(app, project).0,
        Repeated::Keep => project.to_owned(),
    };
    assert!(own.len() <= project.len() + 1);
    let project = own.as_str();
    let mut text = String::new();
    for (heading, part) in [(APP_HEADING, app), (PROJECT_HEADING, project)] {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        if text.is_empty() {
            text.push_str(TITLE);
        }
        text.push_str(heading);
        text.push_str(part);
        text.push('\n');
    }
    assert!(text.len() <= JOINED_BYTES_MAX);
    text
}

/// Adds the owner's own instructions for one agent after the app and project text, under
/// their heading, leaving a blank part out. Inputs: the text from `render` and the agent's
/// own text, at most `TEXT_BYTES_MAX` bytes. Output: the text with at most the title, the
/// agent heading and the agent part added.
pub fn with_agent(mut text: String, agent: &str) -> String {
    assert!(agent.len() <= TEXT_BYTES_MAX);
    let given = text.len();
    let part = agent.trim();
    if part.is_empty() {
        return text;
    }
    if text.is_empty() {
        text.push_str(TITLE);
    }
    text.push_str(AGENT_HEADING);
    text.push_str(part);
    text.push('\n');
    assert!(text.len() <= given + TITLE.len() + AGENT_HEADING.len() + TEXT_BYTES_MAX + 1);
    text
}

#[cfg(test)]
mod tests;
