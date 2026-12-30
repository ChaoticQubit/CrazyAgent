use alloc::string::String;
use alloc::vec::Vec;

use sdk::text::{coded, hides, plain};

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

/// The blanks a header may hold round a value; any other is part of it.
const SPACES: [char; 4] = [' ', '\t', '\r', '\n'];

/// A skill file's header lines and the text after them, none when it has no closed header.
pub(crate) fn split(text: &str) -> Option<(Vec<&str>, &str)> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut rest = text.split_inclusive('\n');
    let first = rest
        .next()
        .filter(|line| line.trim_end_matches(SPACES) == "---")?;
    let mut at = first.len();
    let mut lines = Vec::new();
    for line in rest.take(LINES_MAX + 1) {
        at += line.len();
        if line.starts_with("---") {
            return (line.trim_end_matches(SPACES) == "---").then(|| (lines, &text[at..]));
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
    let first = first.trim_matches(SPACES);
    let block = matches!(first, "|" | ">" | "|-" | ">-" | "|+" | ">+");
    let under = lines
        .take_while(|line| line.starts_with([' ', '\t']) || line.is_empty())
        .map(|line| line.trim_matches(SPACES));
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
            return inner.trim_matches(SPACES).into();
        }
    }
    value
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

/// Reads a skill file. Output: its name and its description as written, whose blanks that only
/// look like a space an owner is shown by their code, or the end of the refusal's code.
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
    if !plain(&coded(&description)) {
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
