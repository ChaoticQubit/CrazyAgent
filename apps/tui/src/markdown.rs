use std::collections::{HashMap, HashSet};

use crate::text::{char_width, seen_on, width as cells};

/// Names how one piece of a rendered report is styled.
/// Heading and Bold are bold, Code and Rule are muted, Link uses the accent.
/// Plain uses the body text color.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Plain,
    Heading,
    Bold,
    Italic,
    Code,
    Link,
    Muted,
}

/// One display line of a rendered report: styled pieces that fit the width.
/// Each piece holds text without control characters and its role.
/// Adjacent pieces never share a role.
pub type MdLine = Vec<(String, Role)>;

/// Renders the Markdown subset of research reports into wrapped, styled lines.
/// Takes untrusted report text and the width in cells; control and terminal escape characters are removed.
/// Returns lines no wider than the width.
pub fn render(text: &str, width: usize) -> Vec<MdLine> {
    let width = width.max(8);
    let mut lines: Vec<MdLine> = Vec::new();
    let mut fence: Option<(char, usize)> = None;
    for raw in sanitize(text).split('\n') {
        match fence {
            Some((marker, run))
                if fence_line(raw).is_some_and(|line| fence_closes(line, marker, run)) =>
            {
                fence = None;
            }
            Some(_) => {
                let code: Vec<(char, Role)> = raw.chars().map(|c| (c, Role::Code)).collect();
                lines.append(&mut wrap(&code, width, 0, false));
            }
            None => match fence_line(raw).and_then(fence_open) {
                Some(opened) => {
                    assert!(opened.1 >= 3);
                    fence = Some(opened);
                }
                None => draw_block(raw, width, &mut lines),
            },
        }
    }
    let kept = lines.iter().rposition(|line| !line.is_empty());
    lines.truncate(kept.map_or(0, |last| last + 1));
    assert!(lines.iter().all(|line| line_width(line) <= width));
    lines
}

/// Adds the lines of one line of text outside a code fence. Inputs: the raw line, the
/// width and the lines so far. Output: none.
fn draw_block(raw: &str, width: usize, lines: &mut Vec<MdLine>) {
    let content = raw.trim_start();
    if content.is_empty() {
        lines.push(Vec::new());
    } else if is_rule(content) {
        lines.push(vec![("\u{2500}".repeat(width), Role::Muted)]);
    } else if let Some(title) = heading(content) {
        lines.append(&mut wrap(&inline(title, Role::Heading), width, 0, false));
    } else {
        let depth = ((raw.len() - content.len()) / 2).min(4) * 2;
        let (marker, body, tone) = opening(content, depth);
        let mut pieces: Vec<(char, Role)> = marker.chars().map(|c| (c, tone)).collect();
        let hang = pieces
            .iter()
            .map(|&(c, _)| char_width(c))
            .sum::<usize>()
            .min(width / 2);
        pieces.append(&mut inline(body, tone));
        lines.append(&mut wrap(&pieces, width, hang, true));
    }
}

/// Splits a list item or quote into its marker and body. Inputs: the line without its
/// indent and the indent to draw before a list marker. Output: the drawn marker, the
/// body and the role of both.
fn opening(content: &str, depth: usize) -> (String, &str, Role) {
    let margin = " ".repeat(depth);
    if let Some(body) = bullet(content) {
        (format!("{margin}- "), body, Role::Plain)
    } else if let Some((number, body)) = ordered(content) {
        (format!("{margin}{number}. "), body, Role::Plain)
    } else if let Some(quoted) = content.strip_prefix('>') {
        ("\u{2502} ".to_owned(), quoted.trim_start(), Role::Muted)
    } else {
        (String::new(), content, Role::Plain)
    }
}

/// Measures a rendered line.
/// Takes the line.
/// Returns its width in cells.
pub fn line_width(line: &MdLine) -> usize {
    line.iter().map(|(text, _)| cells(text)).sum()
}

/// Gives the plain text of a rendered line.
/// Takes the line.
/// Returns the pieces joined without styles.
pub fn line_text(line: &MdLine) -> String {
    line.iter().map(|(text, _)| text.as_str()).collect()
}

/// The line a fence test reads: the raw line without up to 3 leading spaces, or none when it
/// is indented 4 spaces or more, as the desktop parser reads a fence. Input: the raw line.
/// Output: the line without its indent, or none.
fn fence_line(raw: &str) -> Option<&str> {
    let body = raw.trim_start_matches(' ');
    (raw.len() - body.len() <= 3).then_some(body)
}

/// The marker and run length of a line that opens a code fence: three or more backticks or
/// tildes, an info string allowed after them. Input: the line without its indent. Output: the
/// marker and the run, or none when the line opens no fence.
fn fence_open(trimmed: &str) -> Option<(char, usize)> {
    let marker = trimmed.chars().next().filter(|c| *c == '`' || *c == '~')?;
    let run = trimmed.chars().take_while(|c| *c == marker).count();
    (run >= 3).then_some((marker, run))
}

/// Whether a line closes the fence a marker and run opened: the same marker repeated at least
/// as often, then only spaces or tabs. Inputs: the line without its indent, the marker and the
/// opening run. Output: the answer.
fn fence_closes(trimmed: &str, marker: char, run: usize) -> bool {
    assert!(marker == '`' || marker == '~');
    let length = trimmed.chars().take_while(|c| *c == marker).count();
    length >= run && trimmed[length..].chars().all(|c| c == ' ' || c == '\t')
}

/// Removes terminal escape sequences and control characters, and shows hidden, zero-width,
/// tag and direction-changing characters as visible escapes, a mark on ASCII punctuation too,
/// since that may be markup the drawing takes out. Takes untrusted text.
/// Returns printable text with newlines kept and tabs expanded to spaces.
pub fn sanitize(text: &str) -> String {
    let mut printable = String::with_capacity(text.len());
    let mut rest = text.chars();
    while let Some(character) = rest.next() {
        match character {
            '\u{1b}' => skip_escape(&mut rest),
            '\n' => printable.push('\n'),
            '\t' => printable.push_str("    "),
            other if other.is_control() => {}
            other => printable.push(other),
        }
    }
    seen_on(&printable, |letter| !letter.is_ascii_punctuation())
}

/// Passes over what follows an escape character: a control sequence up to its final byte,
/// a command string up to its end, or else one character. Input: the characters after
/// the escape. Output: none.
fn skip_escape(rest: &mut std::str::Chars<'_>) {
    match rest.next() {
        Some('[') => {
            rest.find(|c| ('\u{40}'..='\u{7e}').contains(c));
        }
        Some(']' | 'P' | '_' | '^') => {
            let mut escaped = false;
            rest.find(|&c| {
                let ends = c == '\u{7}' || (escaped && c == '\\');
                escaped = c == '\u{1b}';
                ends
            });
        }
        _ => {}
    }
}

fn is_rule(line: &str) -> bool {
    let mut marks = line.chars().filter(|c| !c.is_whitespace());
    let Some(first @ ('-' | '*' | '_')) = marks.next() else {
        return false;
    };
    marks
        .try_fold(1_usize, |seen, mark| (mark == first).then_some(seen + 1))
        .is_some_and(|seen| seen >= 3)
}

fn heading(line: &str) -> Option<&str> {
    let title = line.trim_start_matches('#');
    let level = line.len() - title.len();
    let parted = title.is_empty() || title.starts_with(' ');
    ((1..=6).contains(&level) && parted).then(|| title.trim().trim_end_matches('#').trim_end())
}

fn bullet(line: &str) -> Option<&str> {
    ["- ", "* ", "+ "]
        .iter()
        .find_map(|marker| line.strip_prefix(marker))
        .map(str::trim_start)
}

fn ordered(line: &str) -> Option<(&str, &str)> {
    let (number, rest) = line.split_at(line.find(|c: char| !c.is_ascii_digit())?);
    if !(1..=4).contains(&number.len()) {
        return None;
    }
    let body = [". ", ") "]
        .iter()
        .find_map(|stop| rest.strip_prefix(stop))?;
    Some((number, body.trim_start()))
}

fn inline(text: &str, base: Role) -> Vec<(char, Role)> {
    let characters: Vec<char> = text.chars().collect();
    let mut out = Vec::with_capacity(characters.len());
    let mut runs: Option<HashMap<usize, (Vec<usize>, usize)>> = None;
    let mut ends: Option<Ends> = None;
    let mut delimiters = Vec::new();
    let mut index = 0;
    while index < characters.len() {
        let character = characters[index];
        let rest = &characters[index..];
        if escaped(&characters, index) {
            out.push((characters[index + 1], base));
            index += 2;
            continue;
        }
        if character == '`' {
            let run = rest.iter().take_while(|c| **c == '`').count();
            let runs = runs.get_or_insert_with(|| backtick_runs(&characters));
            if let Some(close) = next_run(runs, run, index + run) {
                assert!(close > index && close + run <= characters.len());
                let code = span_text(&characters[index + run..close]);
                out.extend(code.iter().map(|c| (*c, Role::Code)));
                index = close + run;
            } else {
                out.extend(rest[..run].iter().map(|c| (*c, base)));
                index += run;
            }
            continue;
        }
        if character == '<'
            && let Some(end) = ends
                .get_or_insert_with(|| link_ends(&characters))
                .autolinks
                .get(&index)
                .copied()
        {
            assert!(end >= 5 && index + end <= characters.len());
            out.extend(rest[1..end - 1].iter().map(|c| (*c, Role::Link)));
            index += end;
            continue;
        }
        if character == '['
            && let Some((label, url, used)) = link(
                &characters,
                index,
                &ends.get_or_insert_with(|| link_ends(&characters)).links,
            )
        {
            let drawn = inline(&format!("[{label}]"), base);
            assert!(
                drawn.len() >= 2
                    && drawn[0] == ('[', base)
                    && drawn[drawn.len() - 1] == (']', base)
            );
            let shown = &drawn[1..drawn.len() - 1];
            out.extend(
                shown
                    .iter()
                    .map(|(c, role)| (*c, if *role == Role::Link { base } else { *role })),
            );
            if !url.is_empty() && !shown.iter().map(|(c, _)| *c).eq(url.chars()) {
                out.extend("  ".chars().map(|c| (c, base)));
                out.extend(url.chars().map(|c| (c, Role::Link)));
            }
            index += used;
            continue;
        }
        if matches!(character.to_ascii_lowercase(), 'h' | 'f')
            && let Some(end) = ends
                .get_or_insert_with(|| link_ends(&characters))
                .urls
                .get(&index)
                .copied()
        {
            out.extend(rest[..end].iter().map(|c| (*c, Role::Link)));
            index += end;
            continue;
        }
        if character == '*' || character == '_' {
            let run = delimiter(&characters, index, out.len());
            out.extend(rest[..run.length].iter().map(|c| (*c, base)));
            index += run.length;
            if run.open || run.close {
                delimiters.push(run);
            }
            continue;
        }
        out.push((character, base));
        index += 1;
    }
    if !delimiters.is_empty() {
        emphasize(&mut out, &mut delimiters, base);
    }
    out
}

/// A run of `*` or `_` the inline pass met: where its first piece is drawn, its marker and
/// length, how many markers it spent closing (from its left edge) and how many are still
/// unpaired after them (an opener spends from their right edge), and whether it can open or
/// close emphasis.
struct Delimiter {
    at: usize,
    marker: char,
    length: usize,
    closed: usize,
    left: usize,
    open: bool,
    close: bool,
}

/// Reads the run of `*` or `_` at an index as cmark-gfm does: left-flanking when not followed by
/// whitespace, and not followed by punctuation (ASCII or Unicode P) unless whitespace or
/// punctuation comes before; right-flanking the mirror; line ends count as whitespace. A `_` run
/// flanking both sides acts only next to punctuation, so `_` inside a word does nothing.
/// Inputs: the line's characters, the index and where the run is drawn. Output: the run.
fn delimiter(characters: &[char], index: usize, at: usize) -> Delimiter {
    let marker = characters[index];
    assert!(marker == '*' || marker == '_');
    let length = characters[index..]
        .iter()
        .take_while(|c| **c == marker)
        .count();
    let before = index.checked_sub(1).map(|i| characters[i]);
    let after = characters.get(index + length).copied();
    let space = |c: Option<char>| c.is_none_or(char::is_whitespace);
    let mark = |c: Option<char>| c.is_some_and(crate::punctuation::is_punctuation);
    let left = !space(after) && (!mark(after) || space(before) || mark(before));
    let right = !space(before) && (!mark(before) || space(after) || mark(after));
    let (open, close) = if marker == '_' {
        (
            left && (!right || mark(before)),
            right && (!left || mark(after)),
        )
    } else {
        (left, right)
    };
    Delimiter {
        at,
        marker,
        length,
        closed: 0,
        left: length,
        open,
        close,
    }
}

/// Pairs a line's runs as CommonMark's process_emphasis does and styles the drawn pieces: each
/// closer takes the nearest opener of its marker the rule of 3 allows, above the floor keyed by
/// marker, length mod 3 and whether the closer can open; a pair uses 2 markers when both hold 2,
/// the runs between drop out, unpaired markers stay. A failed search raises its floor: linear.
/// Inputs: the drawn pieces, the runs and the base role. Output: the pieces, styled in place.
fn emphasize(out: &mut Vec<(char, Role)>, runs: &mut [Delimiter], base: Role) {
    let mut marks: Vec<Option<(bool, i32)>> = vec![None; out.len()];
    let mut below: Vec<Option<usize>> = (0..runs.len()).map(|at| at.checked_sub(1)).collect();
    let mut floors: HashMap<(char, usize, bool), usize> = HashMap::new();
    let mut closer = 0;
    while closer < runs.len() {
        if !runs[closer].close {
            closer += 1;
            continue;
        }
        let marker = runs[closer].marker;
        let key = (marker, runs[closer].length % 3, runs[closer].open);
        let floor = floors.get(&key).copied().unwrap_or(0);
        let mut candidate = below[closer].filter(|at| *at >= floor);
        while let Some(at) = candidate {
            let (opener, shut) = (&runs[at], &runs[closer]);
            let odd = (shut.open || opener.close)
                && shut.length % 3 != 0
                && (opener.length + shut.length) % 3 == 0;
            if opener.open && opener.marker == marker && !odd {
                break;
            }
            candidate = below[at].filter(|at| *at >= floor);
        }
        let Some(opener) = candidate else {
            floors.insert(key, closer);
            if !runs[closer].open && closer + 1 < runs.len() {
                below[closer + 1] = below[closer];
            }
            closer += 1;
            continue;
        };
        assert!(opener < closer && runs[opener].left > 0 && runs[closer].left > 0);
        let used = if runs[opener].left >= 2 && runs[closer].left >= 2 {
            2
        } else {
            1
        };
        let from = runs[opener].at + runs[opener].closed + runs[opener].left - used;
        let to = runs[closer].at + runs[closer].closed;
        for at in 0..used {
            assert!(marks[from + at].is_none() && marks[to + at].is_none());
            marks[from + at] = Some((used == 2, 1));
            marks[to + at] = Some((used == 2, -1));
        }
        runs[opener].left -= used;
        runs[closer].left -= used;
        runs[closer].closed += used;
        below[closer] = if runs[opener].left == 0 {
            below[opener]
        } else {
            Some(opener)
        };
        if runs[closer].left == 0 {
            if closer + 1 < runs.len() {
                below[closer + 1] = below[closer];
            }
            closer += 1;
        }
    }
    let (mut strong, mut em) = (0, 0);
    let mut styled = Vec::with_capacity(out.len());
    for (&(character, role), mark) in out.iter().zip(marks) {
        match mark {
            Some((true, step)) => strong += step,
            Some((false, step)) => em += step,
            None => styled.push((
                character,
                match (base, role) {
                    (Role::Plain, Role::Plain | Role::Italic | Role::Bold)
                        if strong > 0 || role == Role::Bold =>
                    {
                        Role::Bold
                    }
                    (Role::Plain, Role::Plain | Role::Italic) if em > 0 || role == Role::Italic => {
                        Role::Italic
                    }
                    _ => role,
                },
            )),
        }
    }
    assert!(strong == 0 && em == 0);
    *out = styled;
}

/// Lists every maximal backtick run of a line by its length: the starts in order and a cursor
/// that only moves forward, so the next run of one length is found in linear time in all.
/// Input: the line's characters. Output: each length's run starts and a cursor at 0.
fn backtick_runs(characters: &[char]) -> HashMap<usize, (Vec<usize>, usize)> {
    let mut runs: HashMap<usize, (Vec<usize>, usize)> = HashMap::new();
    let mut index = 0;
    while index < characters.len() {
        let run = characters[index..]
            .iter()
            .take_while(|c| **c == '`')
            .count();
        if run > 0 {
            assert!(index + run <= characters.len());
            runs.entry(run).or_default().0.push(index);
        }
        index += run.max(1);
    }
    runs
}

/// The start of the first backtick run exactly as long as a code span opener at or after a
/// start, as CommonMark closes a code span. Inputs: the runs, the opener's length and the
/// start, which rises from call to call. Output: the closer's start, or none.
fn next_run(
    runs: &mut HashMap<usize, (Vec<usize>, usize)>,
    run: usize,
    from: usize,
) -> Option<usize> {
    let (starts, next) = runs.get_mut(&run)?;
    while starts.get(*next).is_some_and(|start| *start < from) {
        *next += 1;
    }
    starts.get(*next).copied()
}

/// The text a code span shows: one space dropped from each end when both ends are spaces and
/// the text is not only spaces, as CommonMark has it. Input: the characters between the
/// opener and the closer. Output: the shown characters.
fn span_text(code: &[char]) -> &[char] {
    let spaced = code.first() == Some(&' ') && code.last() == Some(&' ');
    if spaced && code.iter().any(|c| *c != ' ') {
        &code[1..code.len() - 1]
    } else {
        code
    }
}

fn starts_with(characters: &[char], prefix: &str) -> bool {
    characters.len() >= prefix.len()
        && prefix
            .chars()
            .zip(characters)
            .all(|(wanted, found)| found.eq_ignore_ascii_case(&wanted))
}

/// Whether a backslash at an index escapes the character after it, as CommonMark has it: a
/// backslash before ASCII punctuation draws that punctuation and opens or closes nothing.
/// Inputs: the line's characters and an index inside them. Output: true for an escape.
fn escaped(characters: &[char], index: usize) -> bool {
    characters[index] == '\\'
        && characters
            .get(index + 1)
            .is_some_and(char::is_ascii_punctuation)
}

/// The length of a `<scheme:...>` autolink opening at an index, both brackets counted, as
/// CommonMark reads one: a letter and 1 to 31 letters, digits, `+`, `.` or `-`, a colon, then
/// no space, control character, `<` or `>` before the closing `>`. The scan stops at the next
/// `<`, so the scans of a line are linear.
/// Inputs: the line's characters and the `<` index. Output: the length, or none.
fn autolink(characters: &[char], open: usize) -> Option<usize> {
    let rest = &characters[open + 1..];
    let scheme = rest
        .iter()
        .take(AUTOLINK_SCHEME_MAX + 1)
        .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'))
        .count();
    if !(2..=AUTOLINK_SCHEME_MAX).contains(&scheme)
        || !rest[0].is_ascii_alphabetic()
        || rest.get(scheme) != Some(&':')
    {
        return None;
    }
    let body = rest[scheme + 1..]
        .iter()
        .position(|c| c.is_ascii_whitespace() || c.is_control() || matches!(c, '<' | '>'))?;
    (rest[scheme + 1 + body] == '>').then_some(scheme + body + 3)
}

const AUTOLINK_SCHEME_MAX: usize = 32;
const URL_SCHEMES: [&str; 3] = ["http://", "https://", "ftp://"];

/// The length of a bare link starting at an index, as cmark-gfm reads one: http://, https://
/// or ftp:// in any case, not right after an ASCII letter, then a host character, then up to
/// the first ASCII space or `<`, less the trailing punctuation `url_kept` drops.
/// Inputs: the line's characters and an index inside them. Output: the length, or none.
fn bare_url(characters: &[char], at: usize) -> Option<usize> {
    if at > 0 && characters[at - 1].is_ascii_alphabetic() {
        return None;
    }
    let rest = &characters[at..];
    let scheme = URL_SCHEMES
        .iter()
        .find(|scheme| starts_with(rest, scheme))?
        .len();
    let host = *rest.get(scheme)?;
    if host.is_whitespace() || host.is_ascii_punctuation() {
        return None;
    }
    let end = rest
        .iter()
        .position(|c| c.is_ascii_whitespace() || *c == '<')
        .unwrap_or(rest.len());
    let kept = url_kept(&rest[..end]);
    assert!(kept > scheme && kept <= end);
    Some(kept)
}

/// How much of a bare link cmark-gfm keeps: trailing `?!.,:*_~'"` go, a trailing `)` goes while
/// the link holds more `)` than `(`, and a trailing `;` goes with an `&name` before it.
/// Each step drops at least one character, so the trim is linear.
/// Input: the link up to its first space or `<`. Output: the kept length.
fn url_kept(link: &[char]) -> usize {
    let opening = link.iter().filter(|c| **c == '(').count();
    let mut closing = link.iter().filter(|c| **c == ')').count();
    let mut end = link.len();
    while end > 0 {
        match link[end - 1] {
            ')' if closing > opening => {
                closing -= 1;
                end -= 1;
            }
            '?' | '!' | '.' | ',' | ':' | '*' | '_' | '~' | '\'' | '"' => end -= 1,
            ';' => {
                let name = link[..end - 1]
                    .iter()
                    .rev()
                    .take_while(|c| c.is_ascii_alphabetic())
                    .count();
                end = match (end - 1).checked_sub(name + 1) {
                    Some(amp) if name > 0 && link[amp] == '&' => amp,
                    _ => end - 1,
                };
            }
            _ => break,
        }
    }
    end
}

/// The label, target and source length of the link whose label opens at an index, as the
/// desktop reads the target: the first word of the destination, less the `<` and `>` of a
/// pointy one, with each backslash before ASCII punctuation dropped.
/// Inputs: the line's characters, the `[` index and the line's link ends. Output: the link.
fn link(
    characters: &[char],
    open: usize,
    ends: &HashMap<usize, (usize, usize)>,
) -> Option<(String, String, usize)> {
    let (close, end) = *ends.get(&open)?;
    assert!(open < close && close + 1 < end && end < characters.len());
    let label: String = characters[open + 1..close].iter().collect();
    let destination: String = characters[close + 2..end].iter().collect();
    let word = destination.split_whitespace().next().unwrap_or("");
    let word = word
        .strip_prefix('<')
        .and_then(|inner| inner.strip_suffix('>'))
        .unwrap_or(word);
    let mut url = String::with_capacity(word.len());
    let mut rest = word.chars().peekable();
    while let Some(character) = rest.next() {
        if character == '\\'
            && let Some(next) = rest.next_if(char::is_ascii_punctuation)
        {
            url.push(next);
        } else {
            url.push(character);
        }
    }
    Some((label, url, end + 1 - open))
}

/// Where a line's links sit: each opening bracket's closing bracket and parenthesis, and the
/// length of each `<scheme:...>` autolink and bare link, by where it starts.
#[derive(Default)]
struct Ends {
    links: HashMap<usize, (usize, usize)>,
    autolinks: HashMap<usize, usize>,
    urls: HashMap<usize, usize>,
}

/// Finds each link of a line as GFM scans it, left to right: an escape opens nothing; a code
/// span or autolink binds first, so a bracket inside one closes nothing; label brackets pair
/// innermost first, a link voiding the labels around it; `closing_parens` ends a destination;
/// and a bare link outside brackets is read whole. Every search moves forward, so the scan is
/// linear. Input: the line's characters. Output: the ends of its links.
fn link_ends(characters: &[char]) -> Ends {
    let mut runs = backtick_runs(characters);
    let mut ends = Ends::default();
    let mut open = Vec::new();
    let mut dead = 0;
    let mut closes: Option<Vec<Option<usize>>> = None;
    let mut index = 0;
    while index < characters.len() {
        let character = characters[index];
        if escaped(characters, index) {
            index += 2;
            continue;
        }
        if character == '<'
            && let Some(end) = autolink(characters, index)
        {
            ends.autolinks.insert(index, end);
            index += end;
            continue;
        }
        if character == '`' {
            let run = characters[index..]
                .iter()
                .take_while(|c| **c == '`')
                .count();
            index = next_run(&mut runs, run, index + run).unwrap_or(index) + run;
            continue;
        }
        if open.is_empty()
            && let Some(end) = bare_url(characters, index)
        {
            assert!(index + end <= characters.len());
            ends.urls.insert(index, end);
            index += end;
            continue;
        }
        if character == '[' {
            open.push(index);
        } else if character == ']'
            && let Some(opener) = open.pop()
        {
            let live = open.len() >= dead;
            dead = dead.min(open.len());
            if live && characters.get(index + 1) == Some(&'(') {
                let closes = closes.get_or_insert_with(|| closing_parens(characters));
                if let Some(end) = closes[index + 1] {
                    assert!(end > index + 1 && end < characters.len());
                    ends.links.insert(opener, (index, end));
                    dead = open.len();
                    index = end + 1;
                    continue;
                }
            }
        }
        index += 1;
    }
    ends
}

const LINK_PARENS_MAX: usize = 32;
const LINK_SPAN_MAX: usize = 2048 + 256;

/// Pairs each link's `(` after a `]` with the `)` closing it, as cmark-gfm reads an inline link:
/// spaces or tabs, a pointy destination to its `>`, or a plain one up to a space, a tab or a `)`
/// its own `(` leave unpaired, then `link_close`. A plain destination over `LINK_PARENS_MAX` `(`
/// deep, or a pair over `LINK_SPAN_MAX` apart, gives no link. The pass skips nothing.
/// Input: the line's characters. Output: for each link's `(` its closer's index, else none.
fn closing_parens(characters: &[char]) -> Vec<Option<usize>> {
    let mut closes = vec![None; characters.len()];
    let mut open: Vec<usize> = Vec::new();
    let mut plain = HashSet::new();
    let mut label = None;
    let mut index = 0;
    while index < characters.len() {
        let character = characters[index];
        if is_gap(character) {
            close_plain(characters, index, &mut closes, &mut plain);
            open.clear();
        } else if escaped(characters, index) {
            index += 1;
        } else if character == ']' {
            label = Some(index);
        } else if character == '(' {
            open.push(index);
            if open.len() > LINK_PARENS_MAX + 1 {
                plain.remove(&open[open.len() - LINK_PARENS_MAX - 2]);
            }
            if label.is_some_and(|at| at + 1 == index) {
                let mut start = index + 1;
                while characters.get(start).copied().is_some_and(is_gap) {
                    start += 1;
                }
                if start > index + 1 {
                    close_plain(characters, index + 1, &mut closes, &mut plain);
                    open.clear();
                    open.push(index);
                }
                match characters.get(start) {
                    Some('<') => {
                        let end = pointy_end(characters, start);
                        let close = if characters[end] == '>' {
                            link_close(characters, end + 1)
                        } else {
                            None
                        };
                        pair(&mut closes, index, close);
                    }
                    Some(')') => pair(&mut closes, index, Some(start)),
                    _ => {
                        plain.insert(index);
                    }
                }
                index = start - 1;
            }
        } else if character == ')'
            && let Some(at) = open.pop()
            && plain.remove(&at)
        {
            pair(&mut closes, at, Some(index));
        }
        index += 1;
    }
    closes
}

/// Closes every plain destination still open at a space or tab with what `link_close` reads
/// from there, then forgets them. Inputs: the line's characters, the space or tab's index, the
/// closers so far and the open plain destinations. Output: none; the closers gain the pairs.
fn close_plain(
    characters: &[char],
    at: usize,
    closes: &mut [Option<usize>],
    plain: &mut HashSet<usize>,
) {
    if !plain.is_empty() {
        let end = link_close(characters, at);
        for opener in plain.drain() {
            pair(closes, opener, end);
        }
    }
}

/// Records a link's `(` and the `)` closing it, unless none closes it or the two sit over
/// `LINK_SPAN_MAX` apart. Each `(` pairs once, before its `)`.
/// Inputs: the closers, the `(` index and the `)` index, if any. Output: none.
fn pair(closes: &mut [Option<usize>], at: usize, end: Option<usize>) {
    assert!(end.is_none_or(|end| end > at && closes[at].is_none()));
    if let Some(end) = end
        && end - at <= LINK_SPAN_MAX
    {
        closes[at] = Some(end);
    }
}

/// Where a pointy link destination opening at a `<` ends, as CommonMark reads `<...>`: its `>`,
/// with backslash-escaped punctuation passed over, or the `<` itself when another `<` or the
/// line end comes first. A scan stops at the next `<`, so scans never overlap.
/// Inputs: the line's characters and the `<` index. Output: the index of the `>` or the `<`.
fn pointy_end(characters: &[char], at: usize) -> usize {
    assert!(characters[at] == '<');
    let mut index = at + 1;
    while index < characters.len() {
        match characters[index] {
            '>' => return index,
            '<' => return at,
            _ if escaped(characters, index) => index += 1,
            _ => {}
        }
        index += 1;
    }
    at
}

/// Where a link closes once its destination ends at an index, as cmark-gfm reads the rest:
/// spaces or tabs, a title in `""`, `''` or `()` only after at least one of them, spaces or
/// tabs, then `)`. A title ends at its last closer before an unescaped one, a `(` in `()` or
/// the line end, as cmark-gfm's longest match. Inputs: the line's characters and the index.
/// Output: the `)` index, or none.
fn link_close(characters: &[char], at: usize) -> Option<usize> {
    let gap = |index: usize| characters.get(index).copied().is_some_and(is_gap);
    assert!(gap(at) || characters[at - 1] == '>');
    let mut index = at;
    while gap(index) {
        index += 1;
    }
    let shut = match characters.get(index) {
        Some('"') if index > at => Some('"'),
        Some('\'') if index > at => Some('\''),
        Some('(') if index > at => Some(')'),
        _ => None,
    };
    if let Some(shut) = shut {
        let opener = index;
        let mut end = None;
        index += 1;
        while index < characters.len() {
            let character = characters[index];
            if character == shut || (characters[opener] == '(' && character == '(') {
                if character == shut {
                    end = Some(index);
                }
                if characters[index - 1] != '\\' || index - 1 == opener {
                    break;
                }
            }
            index += 1;
        }
        index = end? + 1;
        while gap(index) {
            index += 1;
        }
    }
    (characters.get(index) == Some(&')')).then_some(index)
}

/// Whether a character is a space or a tab, the gaps an inline link allows around its parts.
/// Input: the character. Output: true for a space or a tab.
fn is_gap(character: char) -> bool {
    matches!(character, ' ' | '\t')
}

/// Breaks styled characters into lines. Inputs: the characters, the width, the cells that
/// continuation lines are indented by (which also hold no break) and whether to break at
/// spaces. Output: at least one line.
fn wrap(pieces: &[(char, Role)], width: usize, hang: usize, words: bool) -> Vec<MdLine> {
    let held = fitting(pieces, hang);
    let mut lines: Vec<MdLine> = Vec::new();
    let mut start = 0;
    loop {
        let indent = if lines.is_empty() { 0 } else { hang };
        let rest = &pieces[start..];
        let fits = fitting(rest, width - indent);
        let space = rest[..fits].iter().rposition(|&(c, _)| c == ' ');
        let (shown, used) = match space {
            _ if fits == rest.len() => (fits, fits),
            Some(at) if words && at > 0 && start + at >= held => (at, at + 1),
            _ => (fits.max(1), fits.max(1)),
        };
        lines.push(merged(indent, &rest[..shown]));
        start += used;
        if words {
            start += pieces[start..]
                .iter()
                .take_while(|&&(c, _)| c == ' ')
                .count();
        }
        if start >= pieces.len() {
            return lines;
        }
    }
}

/// Counts the leading characters that fit a number of cells, a letter and its marks together.
fn fitting(pieces: &[(char, Role)], cells: usize) -> usize {
    let (mut used, mut letter, mut wide) = (0, 0, 0);
    for (at, &(c, _)) in pieces.iter().enumerate() {
        let added = match char_width(c) {
            0 if c == '\u{fe0f}' && wide == 1 => 1,
            0 => continue,
            own => {
                (letter, wide) = (at, 0);
                own
            }
        };
        used += added;
        wide += added;
        if used > cells {
            return letter;
        }
    }
    pieces.len()
}

/// Joins characters into pieces of one role each. Inputs: the indent and the characters.
/// Output: the line.
fn merged(indent: usize, pieces: &[(char, Role)]) -> MdLine {
    let mut line: MdLine = Vec::new();
    if indent > 0 {
        line.push((" ".repeat(indent), Role::Plain));
    }
    for &(character, role) in pieces {
        match line.last_mut() {
            Some((text, last)) if *last == role => text.push(character),
            _ => line.push((character.into(), role)),
        }
    }
    line
}

#[cfg(test)]
mod tests;
