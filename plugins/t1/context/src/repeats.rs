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
/// left out. A heading carries its level, one to six.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Blank,
    Heading(usize),
    Underline,
    Rule,
    Fence,
    Code,
    Table,
    Plain,
}

/// One line of an instructions text: what it is, its text, and the line it hangs on as an
/// index into the same list, always a lower one.
#[derive(Clone, Copy, Debug)]
struct Line<'a> {
    kind: Kind,
    text: &'a str,
    parent: Option<usize>,
}

impl<'a> Line<'a> {
    fn key(&self) -> &'a str {
        match self.kind {
            Kind::Heading(_) => self.text.trim(),
            _ => self.text.trim_end(),
        }
    }

    fn holds_content(&self) -> bool {
        matches!(
            self.kind,
            Kind::Plain | Kind::Code | Kind::Fence | Kind::Table
        )
    }
}

/// The columns a line is indented by: a space is one and a tab runs to the next multiple
/// of four.
fn indent(line: &str) -> usize {
    line.chars()
        .take_while(|found| matches!(found, ' ' | '\t'))
        .fold(0, |columns, found| match found {
            '\t' => columns / 4 * 4 + 4,
            _ => columns + 1,
        })
}

/// Whether a line starts a list item: a hyphen, star, plus, or a number with a dot or a
/// closing bracket, then a space.
fn list_item(line: &str) -> bool {
    let text = line.trim_start();
    let unnumbered = text.trim_start_matches(|found: char| found.is_ascii_digit());
    let after = if unnumbered.len() < text.len() {
        unnumbered.strip_prefix(['.', ')'])
    } else {
        text.strip_prefix(['-', '*', '+'])
    };
    after.is_some_and(|rest| rest.starts_with(' '))
}

/// A run of three or more backticks or tildes, indented by at most three spaces.
#[derive(Clone, Copy)]
struct Fence {
    mark: char,
    run: usize,
}

impl Fence {
    /// The run a line starts with and the text after it. A backtick run followed by another
    /// backtick is no fence.
    fn read(line: &str) -> Option<(Self, &str)> {
        let rest = line.trim_start_matches(' ');
        let mark = if rest.starts_with('`') { '`' } else { '~' };
        let info = rest.trim_start_matches(mark);
        let run = rest.len() - info.len();
        let fits = line.len() - rest.len() <= 3 && run >= 3;
        (fits && !(mark == '`' && info.contains('`'))).then_some((Self { mark, run }, info))
    }

    fn closed_by(self, line: &str) -> bool {
        Self::read(line).is_some_and(|(end, after)| {
            end.mark == self.mark && end.run >= self.run && after.trim().is_empty()
        })
    }
}

/// The level of a `#` heading: one to six number signs followed by a space, a tab or the
/// end of the trimmed line.
fn hash_level(text: &str) -> Option<usize> {
    let after = text.trim_start_matches('#');
    let level = text.len() - after.len();
    let spaced = after.is_empty() || after.starts_with([' ', '\t']);
    (spaced && (1..=6).contains(&level)).then_some(level)
}

/// The level a paragraph line takes from the line under it: one for a line of equals
/// signs, two for a line of hyphens, neither indented by four columns or more.
fn underline_level(under: &str) -> Option<usize> {
    let marks = under.trim();
    let level = match marks.chars().next()? {
        '=' => 1,
        '-' => 2,
        _ => return None,
    };
    let uniform = marks.trim_start_matches(if level == 1 { '=' } else { '-' });
    (uniform.is_empty() && indent(under) < 4).then_some(level)
}

/// What a line outside a code block is when its neighbours are not looked at.
fn lone_kind(line: &str) -> Kind {
    let text = line.trim();
    if text.is_empty() {
        Kind::Blank
    } else if indent(line) >= 4 {
        Kind::Code
    } else if Fence::read(line).is_some() {
        Kind::Fence
    } else if let Some(level) = hash_level(text) {
        Kind::Heading(level)
    } else if matches!(text, "---" | "***" | "___") {
        Kind::Rule
    } else if text.starts_with('|') {
        Kind::Table
    } else {
        Kind::Plain
    }
}

/// Every line of a text with its kind and no parent yet. A code block left open runs to the
/// end. Only a plain line that is no list item and no quote can be underlined.
fn kinds(text: &str) -> Vec<Line<'_>> {
    let mut source = text.lines().peekable();
    let mut lines = Vec::with_capacity(text.len() / 16);
    let mut open: Option<Fence> = None;
    let mut push = |kind, text| {
        lines.push(Line {
            kind,
            text,
            parent: None,
        });
    };
    while let Some(line) = source.next() {
        if let Some(fence) = open {
            let closed = fence.closed_by(line);
            open = open.filter(|_| !closed);
            push(if closed { Kind::Fence } else { Kind::Code }, line);
            continue;
        }
        let kind = lone_kind(line);
        if kind == Kind::Fence {
            open = Fence::read(line).map(|(fence, _)| fence);
        }
        let paragraph =
            kind == Kind::Plain && !list_item(line.trim()) && !line.trim_start().starts_with('>');
        let level = source
            .peek()
            .filter(|_| paragraph)
            .and_then(|under| underline_level(under));
        match level {
            Some(level) => {
                push(Kind::Heading(level), line);
                push(Kind::Underline, source.next().unwrap_or_default());
            }
            None => push(kind, line),
        }
    }
    lines
}

/// Hangs each line on its parent. A content line hangs on the content line above it in its
/// section, or on the section's heading; a list item instead joins its list, and so hangs
/// where the first item of that list does. A heading hangs on the heading it stands under.
fn hang(lines: &mut [Line<'_>]) {
    let mut headings: Vec<(usize, usize)> = Vec::new();
    let mut lists: [Option<Option<usize>>; 4] = [None; 4];
    let mut above = None;
    for (index, line) in lines.iter_mut().enumerate() {
        match line.kind {
            Kind::Blank | Kind::Underline => {}
            Kind::Heading(level) => {
                assert!((1..=6).contains(&level));
                while headings.last().is_some_and(|(outer, _)| *outer >= level) {
                    headings.pop();
                }
                line.parent = headings.last().map(|(_, heading)| *heading);
                headings.push((level, index));
                assert!(headings.len() <= 6);
                lists = [None; 4];
                above = None;
            }
            Kind::Rule | Kind::Fence | Kind::Code | Kind::Table | Kind::Plain => {
                let columns = indent(line.text);
                let item = line.kind == Kind::Plain && list_item(line.text);
                lists
                    .iter_mut()
                    .skip(columns + usize::from(item))
                    .for_each(|ended| *ended = None);
                let joined = if item { lists[columns] } else { None };
                line.parent = joined
                    .unwrap_or_else(|| above.or(headings.last().map(|(_, heading)| *heading)));
                if item {
                    lists[columns] = Some(line.parent);
                }
                above = Some(index);
            }
        }
        assert!(line.parent.is_none_or(|parent| parent < index));
    }
}

/// Reads a text, at most `TEXT_BYTES_MAX` bytes, into its lines, each hung on its parent.
fn outline(text: &str) -> Vec<Line<'_>> {
    assert!(text.len() <= TEXT_BYTES_MAX);
    let mut lines = kinds(text);
    hang(&mut lines);
    lines
}

/// Numbers for the chains of parents lines stand under, shared between texts, so two lines
/// stand in the same place exactly when their numbers match. Zero is no parent.
#[derive(Default)]
struct Places<'a> {
    known: BTreeMap<(usize, &'a str), usize>,
}

impl<'a> Places<'a> {
    /// Each line's place and its text without trailing spaces.
    fn spots(&mut self, lines: &[Line<'a>]) -> Vec<(usize, &'a str)> {
        let mut spots: Vec<(usize, &'a str)> = Vec::with_capacity(lines.len());
        let mut last = None;
        for line in lines {
            let place = match (line.parent, last) {
                (None, _) => 0,
                (Some(parent), Some((same, place))) if parent == same => place,
                (Some(parent), _) => {
                    let chain = (spots[parent].0, lines[parent].key());
                    let next = self.known.len() + 1;
                    let place = *self.known.entry(chain).or_insert(next);
                    last = Some((parent, place));
                    place
                }
            };
            spots.push((place, line.text.trim_end()));
        }
        spots
    }
}

/// Which lines have a chosen line hanging on them, directly or through others.
fn holding(lines: &[Line<'_>], chosen: impl Fn(usize) -> bool) -> Vec<bool> {
    let mut held = vec![false; lines.len()];
    for (index, line) in lines.iter().enumerate().rev() {
        if let Some(parent) = line.parent.filter(|_| held[index] || chosen(index)) {
            held[parent] = true;
        }
    }
    held
}

/// The project's lines, and for each whether it is a plain line the app text also has in
/// the same place with nothing the project keeps hanging on it.
fn compare<'a>(app: &'a str, project: &'a str) -> (Vec<Line<'a>>, Vec<bool>) {
    assert!(app.len() <= TEXT_BYTES_MAX && project.len() <= TEXT_BYTES_MAX);
    let mut places = Places::default();
    let app = outline(app);
    let known: BTreeSet<(usize, &str)> = places
        .spots(&app)
        .into_iter()
        .zip(&app)
        .filter_map(|(spot, line)| (line.kind == Kind::Plain).then_some(spot))
        .collect();
    let lines = outline(project);
    let matched: Vec<bool> = places
        .spots(&lines)
        .iter()
        .zip(&lines)
        .map(|(spot, line)| line.kind == Kind::Plain && known.contains(spot))
        .collect();
    let needed = holding(&lines, |index| {
        lines[index].holds_content() && !matched[index]
    });
    let gone = matched
        .iter()
        .zip(needed)
        .map(|(matched, needed)| *matched && !needed)
        .collect();
    (lines, gone)
}

/// Numbers the project lines a joined text leaves out because the app text already has
/// them, by the rule of `without_repeats`, for the instruction check. Inputs: both
/// texts, each at most `TEXT_BYTES_MAX` bytes. Output: the line numbers, counted from 1, in
/// order; as many as `repeated_lines` counts.
pub fn repeated_line_numbers(app: &str, project: &str) -> Vec<usize> {
    let numbers: Vec<usize> = (1..)
        .zip(compare(app, project).1)
        .filter_map(|(number, gone)| gone.then_some(number))
        .collect();
    assert!(numbers.is_empty() || !app.trim().is_empty());
    numbers
}

/// Pairs each plain line of one text with the earlier line it repeats in the same place, by
/// the rule `without_repeats` uses between the app and project texts, for the instruction
/// check. Input: the text, at most `TEXT_BYTES_MAX` bytes. Output: (repeat, first)
/// line numbers, counted from 1, in reading order.
pub fn repeats_within(text: &str) -> Vec<(usize, usize)> {
    let lines = outline(text);
    let mut first = BTreeMap::new();
    let mut pairs = Vec::new();
    for (number, (spot, line)) in (1..).zip(Places::default().spots(&lines).into_iter().zip(&lines))
    {
        if line.kind == Kind::Plain {
            let earlier = *first.entry(spot).or_insert(number);
            if earlier != number {
                pairs.push((number, earlier));
            }
        }
    }
    assert!(pairs.iter().all(|(later, earlier)| earlier < later));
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
/// lines comes back empty. Inputs: both texts. Output: the kept text.
fn without_repeats(app: &str, project: &str) -> String {
    let (lines, mut gone) = compare(app, project);
    if !gone.contains(&true) {
        return project.to_owned();
    }
    let needed = holding(&lines, |index| lines[index].holds_content() && !gone[index]);
    let lost = holding(&lines, |index| gone[index]);
    if !lines
        .iter()
        .zip(&gone)
        .any(|(line, gone)| line.holds_content() && !gone)
    {
        return String::new();
    }
    let mut kept = String::with_capacity(project.len());
    let mut blank_before = false;
    let mut skipped = false;
    for (index, line) in lines.iter().enumerate() {
        gone[index] = match line.kind {
            Kind::Heading(_) => {
                !needed[index] && (lost[index] || line.parent.is_some_and(|outer| gone[outer]))
            }
            Kind::Underline => index > 0 && gone[index - 1],
            _ => gone[index],
        };
        let blank = line.kind == Kind::Blank;
        if gone[index] {
            skipped = true;
        } else if !(blank && blank_before && skipped) {
            blank_before = blank;
            skipped = false;
            kept.push_str(line.text);
            kept.push('\n');
        }
    }
    assert!(kept.len() <= project.len() + 1);
    kept
}

/// Counts the project lines a joined text leaves out because the app text already has
/// them, for the note beside the choice. Inputs: both texts, each at most `TEXT_BYTES_MAX`
/// bytes. Output: the count, zero when the app text is blank.
pub fn repeated_lines(app: &str, project: &str) -> usize {
    repeated_line_numbers(app, project).len()
}

/// Adds one part under its heading, after the title when it is the first, leaving a blank
/// part out.
fn append(text: &mut String, heading: &str, part: &str) {
    let part = part.trim();
    if part.is_empty() {
        return;
    }
    if text.is_empty() {
        text.push_str(TITLE);
    }
    for piece in [heading, part, "\n"] {
        text.push_str(piece);
    }
}

/// Renders the app text then the project text under their headings, leaving out a blank
/// part and returning empty when both are blank. Under `Repeated::LeaveOut` the project
/// part leaves out the lines the app part already has. Inputs: both texts, each at most
/// `TEXT_BYTES_MAX` bytes, and the choice. Output: at most `JOINED_BYTES_MAX` bytes.
pub fn render(app: &str, project: &str, repeated: Repeated) -> String {
    assert!(app.len() <= TEXT_BYTES_MAX && project.len() <= TEXT_BYTES_MAX);
    let mut text = String::new();
    append(&mut text, APP_HEADING, app);
    match repeated {
        Repeated::LeaveOut => append(&mut text, PROJECT_HEADING, &without_repeats(app, project)),
        Repeated::Keep => append(&mut text, PROJECT_HEADING, project),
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
    append(&mut text, AGENT_HEADING, agent);
    text
}

#[cfg(test)]
mod tests;
