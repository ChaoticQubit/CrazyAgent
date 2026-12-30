use alloc::string::String;
use alloc::vec::Vec;

/// The most lines between the two `---` of a header, which a detail lists.
const LINES_MAX: usize = 64;
const LINE_BYTES_MAX: usize = 8192;
const NAME_BYTES_MAX: usize = 64;
const DESCRIPTION_BYTES_MAX: usize = 1024;

/// What a skill's header says it is.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Header {
    pub(crate) name: String,
    pub(crate) description: String,
}

/// A skill file's header lines and the text after them, none when it has no closed header.
pub(crate) fn split(text: &str) -> Option<(Vec<&str>, &str)> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut rest = text.split_inclusive('\n');
    let first = rest.next().filter(|line| line.trim_end() == "---")?;
    let mut at = first.len();
    let mut lines = Vec::new();
    for line in rest.take(LINES_MAX + 1) {
        at += line.len();
        if line.starts_with("---") {
            return (line.trim_end() == "---").then(|| (lines, &text[at..]));
        }
        let line = line.trim_end_matches(['\n', '\r']);
        if line.len() > LINE_BYTES_MAX {
            return None;
        }
        lines.push(line);
    }
    None
}

/// One field's value: what follows its name on the line and the indented lines under it,
/// joined by spaces, without the quotes or the block mark around it.
fn field(lines: &[&str], name: &str) -> String {
    let mut lines = lines.iter();
    let Some(first) = lines.find_map(|line| line.strip_prefix(name)?.strip_prefix(':')) else {
        return String::new();
    };
    let first = first.trim();
    let block = matches!(first, "|" | ">" | "|-" | ">-" | "|+" | ">+");
    let under = lines
        .take_while(|line| line.starts_with([' ', '\t']) || line.is_empty())
        .map(|line| line.trim());
    let words: Vec<&str> = core::iter::once(if block { "" } else { first })
        .chain(under)
        .filter(|part| !part.is_empty())
        .collect();
    let value = words.join(" ");
    for quote in ['"', '\''] {
        let inner = value
            .strip_prefix(quote)
            .and_then(|rest| rest.strip_suffix(quote));
        if let Some(inner) = inner.filter(|_| !block) {
            return inner.trim().into();
        }
    }
    value
}

/// Characters a reader cannot see or that reorder what is read.
fn unseen(mark: char) -> bool {
    matches!(
        mark,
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
            | '\u{2800}'
            | '\u{3164}'
            | '\u{fe00}'..='\u{fe0f}'
            | '\u{feff}'
            | '\u{ffa0}'
            | '\u{fff0}'..='\u{fffc}'
            | '\u{13430}'..='\u{13442}'
            | '\u{16fe4}'
            | '\u{1bca0}'..='\u{1bca3}'
            | '\u{1d159}'
            | '\u{1d173}'..='\u{1d17a}'
            | '\u{e0000}'..='\u{e0fff}'
    )
}

/// Letters of right-to-left scripts, which reorder the text around them.
fn right_to_left(mark: char) -> bool {
    matches!(
        mark,
        '\u{0590}'..='\u{08ff}'
            | '\u{fb1d}'..='\u{fdff}'
            | '\u{fe70}'..='\u{fefe}'
            | '\u{10800}'..='\u{10fff}'
            | '\u{1e800}'..='\u{1efff}'
    )
}

/// Whether a skill's text holds what its reader cannot see. The joiner and selector an emoji
/// is written with, tabs and line ends stay.
fn hides(text: &str) -> bool {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    text.chars().any(|mark| {
        let control = mark.is_control() && !matches!(mark, '\n' | '\r' | '\t');
        control || (unseen(mark) && !matches!(mark, '\u{200d}' | '\u{fe0f}'))
    })
}

fn named(name: &str) -> bool {
    (1..=NAME_BYTES_MAX).contains(&name.len())
        && !name.starts_with('-')
        && !name.ends_with('-')
        && !name.contains("---")
        && name
            .chars()
            .all(|mark| mark.is_ascii_lowercase() || mark.is_ascii_digit() || mark == '-')
}

/// Whether a description holds only what its reader sees, left to right.
pub(crate) fn plain(line: &str) -> bool {
    !line
        .chars()
        .any(|mark| mark.is_control() || unseen(mark) || right_to_left(mark))
}

/// Reads a skill file. Output: its name and description, or the end of the refusal's code.
pub(crate) fn read(text: &str) -> Result<Header, &'static str> {
    if hides(text) {
        return Err("skill_hidden");
    }
    let (lines, _) = split(text).ok_or("skill_header")?;
    let name = field(&lines, "name");
    if !named(&name) {
        return Err("skill_name");
    }
    let description = field(&lines, "description");
    if !plain(&description) {
        return Err("skill_hidden");
    }
    if description.is_empty()
        || description.len() > DESCRIPTION_BYTES_MAX
        || description.contains("---")
    {
        return Err("skill_description");
    }
    Ok(Header { name, description })
}
