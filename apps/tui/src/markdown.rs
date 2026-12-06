use std::collections::HashMap;

use crate::text::char_width;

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
    let clean = sanitize(text);
    let mut lines: Vec<MdLine> = Vec::new();
    let mut fence: Option<(char, usize)> = None;
    for raw in clean.split('\n') {
        let trimmed = raw.trim_start();
        if let Some((marker, run)) = fence {
            if fence_line(raw).is_some_and(|line| fence_closes(line, marker, run)) {
                fence = None;
            } else {
                let pieces: Vec<(char, Role)> = raw.chars().map(|c| (c, Role::Code)).collect();
                lines.extend(wrap(&pieces, width, 0, false));
            }
            continue;
        }
        if let Some(opened) = fence_line(raw).and_then(fence_open) {
            assert!(opened.1 >= 3);
            fence = Some(opened);
            continue;
        }
        if trimmed.is_empty() {
            lines.push(Vec::new());
            continue;
        }
        if is_rule(trimmed) {
            lines.push(vec![("\u{2500}".repeat(width), Role::Muted)]);
            continue;
        }
        if let Some(heading) = heading(trimmed) {
            let pieces = inline(heading, Role::Heading);
            lines.extend(wrap(&pieces, width, 0, false));
            continue;
        }
        let indent = raw.len() - trimmed.len();
        let nested = (indent / 2).min(4) * 2;
        let (prefix, body, role) = if let Some(rest) = bullet(trimmed) {
            (format!("{}- ", " ".repeat(nested)), rest, Role::Plain)
        } else if let Some((number, rest)) = ordered(trimmed) {
            (
                format!("{}{number}. ", " ".repeat(nested)),
                rest,
                Role::Plain,
            )
        } else if let Some(rest) = trimmed.strip_prefix('>') {
            ("\u{2502} ".to_owned(), rest.trim_start(), Role::Muted)
        } else {
            (String::new(), trimmed, Role::Plain)
        };
        let mut pieces: Vec<(char, Role)> = prefix
            .chars()
            .map(|c| {
                (
                    c,
                    if role == Role::Muted {
                        Role::Muted
                    } else {
                        Role::Plain
                    },
                )
            })
            .collect();
        let hang = prefix.chars().map(char_width).sum::<usize>().min(width / 2);
        pieces.extend(inline(body, role));
        lines.extend(wrap(&pieces, width, hang, true));
    }
    while lines.last().is_some_and(Vec::is_empty) {
        lines.pop();
    }
    assert!(lines.iter().all(|line| line_width(line) <= width));
    lines
}

/// Measures a rendered line.
/// Takes the line.
/// Returns its width in cells.
pub fn line_width(line: &MdLine) -> usize {
    line.iter()
        .map(|(text, _)| text.chars().map(char_width).sum::<usize>())
        .sum()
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
/// tag and direction-changing characters as visible escapes. Takes untrusted text.
/// Returns printable text with newlines kept and tabs expanded to spaces.
pub fn sanitize(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut characters = text.chars().peekable();
    while let Some(character) = characters.next() {
        match character {
            '\u{1b}' => match characters.peek() {
                Some('[') => {
                    characters.next();
                    for next in characters.by_ref() {
                        if ('\u{40}'..='\u{7e}').contains(&next) {
                            break;
                        }
                    }
                }
                Some(']') | Some('P') | Some('_') | Some('^') => {
                    characters.next();
                    while let Some(next) = characters.next() {
                        if next == '\u{7}' {
                            break;
                        }
                        if next == '\u{1b}' && characters.peek() == Some(&'\\') {
                            characters.next();
                            break;
                        }
                    }
                }
                Some(_) => {
                    characters.next();
                }
                None => {}
            },
            '\r' => {}
            '\n' => out.push('\n'),
            '\t' => out.push_str("    "),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    ::ui::visible_text(&out)
}

fn is_rule(line: &str) -> bool {
    let compact: String = line.chars().filter(|c| !c.is_whitespace()).collect();
    compact.len() >= 3
        && (compact.chars().all(|c| c == '-')
            || compact.chars().all(|c| c == '*')
            || compact.chars().all(|c| c == '_'))
}

fn heading(line: &str) -> Option<&str> {
    let hashes = line.chars().take_while(|c| *c == '#').count();
    if !(1..=6).contains(&hashes) {
        return None;
    }
    let rest = &line[hashes..];
    if !rest.is_empty() && !rest.starts_with(' ') {
        return None;
    }
    Some(rest.trim().trim_end_matches('#').trim_end())
}

fn bullet(line: &str) -> Option<&str> {
    ["- ", "* ", "+ "]
        .iter()
        .find_map(|marker| line.strip_prefix(marker))
        .map(str::trim_start)
}

fn ordered(line: &str) -> Option<(&str, &str)> {
    let digits = line.chars().take_while(char::is_ascii_digit).count();
    if digits == 0 || digits > 4 {
        return None;
    }
    let rest = &line[digits..];
    let rest = rest
        .strip_prefix(". ")
        .or_else(|| rest.strip_prefix(") "))?;
    Some((&line[..digits], rest.trim_start()))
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

/// Reads the run of `*` or `_` at an index as cmark-gfm does: left-flanking when not followed
/// by whitespace, and not followed by punctuation unless whitespace or punctuation comes
/// before; right-flanking the mirror; the line's ends count as whitespace. A `_` run that
/// flanks both sides opens or closes only next to punctuation, so `_` inside a word does
/// nothing. Inputs: the line's characters, the index and where the run is drawn. Output: the run.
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
    let mark = |c: Option<char>| c.is_some_and(|c| c.is_ascii_punctuation());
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

/// Pairs a line's runs as cmark-gfm's process_emphasis does and styles the drawn pieces: each
/// closer takes the nearest opener of its marker the rule of 3 allows, above the floor for its
/// marker and length mod 3; a pair uses 2 markers when both hold 2, the runs between drop out,
/// and unpaired markers stay as written. A failed search raises its floor, so the pass is linear.
/// Inputs: the drawn pieces, the runs and the base role. Output: the pieces, styled in place.
fn emphasize(out: &mut Vec<(char, Role)>, runs: &mut [Delimiter], base: Role) {
    let mut marks: Vec<Option<(bool, i32)>> = vec![None; out.len()];
    let mut below: Vec<Option<usize>> = (0..runs.len()).map(|at| at.checked_sub(1)).collect();
    let mut floors: HashMap<(char, usize), usize> = HashMap::new();
    let mut closer = 0;
    while closer < runs.len() {
        if !runs[closer].close {
            closer += 1;
            continue;
        }
        let (marker, length) = (runs[closer].marker, runs[closer].length);
        let floor = floors.get(&(marker, length % 3)).copied().unwrap_or(0);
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
            floors.insert((marker, length % 3), closer);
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
    prefix.chars().enumerate().all(|(index, expected)| {
        characters
            .get(index)
            .is_some_and(|c| c.eq_ignore_ascii_case(&expected))
    })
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

fn link(
    characters: &[char],
    open: usize,
    ends: &HashMap<usize, (usize, usize)>,
) -> Option<(String, String, usize)> {
    let (close, end) = *ends.get(&open)?;
    assert!(open < close && close + 1 < end && end < characters.len());
    let label: String = characters[open + 1..close].iter().collect();
    let url: String = characters[close + 2..end].iter().collect();
    let url = url.split_whitespace().next().unwrap_or("").to_owned();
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
/// span or autolink binds first, so a bracket inside one closes nothing; a destination is read
/// raw once its bracket closes; and a bare link outside brackets is read whole, so the
/// backticks in any of them open nothing. Every search moves forward, so the scan is linear.
/// Input: the line's characters. Output: the ends of its links.
fn link_ends(characters: &[char]) -> Ends {
    let mut runs = backtick_runs(characters);
    let mut ends = Ends::default();
    let mut open = Vec::new();
    let mut paren = 0;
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
        } else if character == ']' && !open.is_empty() && characters.get(index + 1) == Some(&'(') {
            paren = paren.max(index + 2);
            while characters.get(paren).is_some_and(|c| *c != ')') {
                paren += 1;
            }
            if paren < characters.len() {
                ends.links
                    .extend(open.drain(..).map(|at| (at, (index, paren))));
                index = paren + 1;
                continue;
            }
            open.clear();
        } else if character == ']' {
            open.clear();
        }
        index += 1;
    }
    ends
}

fn wrap(pieces: &[(char, Role)], width: usize, hang: usize, words: bool) -> Vec<MdLine> {
    let prefix = pieces
        .iter()
        .scan(0, |used, (c, _)| {
            *used += char_width(*c);
            Some(*used)
        })
        .take_while(|used| *used <= hang)
        .count();
    let mut lines: Vec<MdLine> = Vec::new();
    let mut start = 0;
    loop {
        let first = lines.is_empty();
        let room = if first { width } else { width - hang };
        let mut used = 0;
        let mut end = start;
        let mut space = None;
        while end < pieces.len() {
            let size = char_width(pieces[end].0);
            if used + size > room {
                break;
            }
            if pieces[end].0 == ' ' && end >= prefix {
                space = Some(end);
            }
            used += size;
            end += 1;
        }
        let (cut, next) = if end >= pieces.len() {
            (end, end)
        } else if let Some(space) = space.filter(|space| words && *space > start) {
            (space, space + 1)
        } else if end == start {
            (start + 1, start + 1)
        } else {
            (end, end)
        };
        let mut line: MdLine = Vec::new();
        if !first && hang > 0 {
            line.push((" ".repeat(hang), Role::Plain));
        }
        for (character, role) in &pieces[start..cut] {
            match line.last_mut() {
                Some((text, last)) if last == role => text.push(*character),
                _ => line.push((character.to_string(), *role)),
            }
        }
        lines.push(line);
        start = next;
        while words && start < pieces.len() && pieces[start].0 == ' ' {
            start += 1;
        }
        if start >= pieces.len() {
            break;
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(lines: &[MdLine]) -> Vec<String> {
        lines.iter().map(line_text).collect()
    }

    #[test]
    fn headings_lists_links_and_code_render_as_the_design_shows() {
        let report = "# Market research: Tidepool\n\nOcean labs and port authorities watch buoy data through vendor portals that refresh slowly and alert poorly. Most want one live view across vendors.\n\n## Who pays\n- University ocean labs, mostly grant funded\n* Port and harbor authorities\n\n## Sources\n1. [NOAA National Data Buoy Center](https://www.ndbc.noaa.gov)\n2. See https://coastwatch.pfeg.noaa.gov/erddap for **live** data and `erddap` exports.\n\n---\n";
        let lines = render(report, 76);
        assert_eq!(
            texts(&lines),
            [
                "Market research: Tidepool",
                "",
                "Ocean labs and port authorities watch buoy data through vendor portals that",
                "refresh slowly and alert poorly. Most want one live view across vendors.",
                "",
                "Who pays",
                "- University ocean labs, mostly grant funded",
                "- Port and harbor authorities",
                "",
                "Sources",
                "1. NOAA National Data Buoy Center  https://www.ndbc.noaa.gov",
                "2. See https://coastwatch.pfeg.noaa.gov/erddap for live data and erddap",
                "   exports.",
                "",
                &"\u{2500}".repeat(76),
            ]
        );
        assert_eq!(
            lines[0],
            [("Market research: Tidepool".into(), Role::Heading)]
        );
        assert_eq!(
            lines[10],
            [
                ("1. NOAA National Data Buoy Center  ".into(), Role::Plain),
                ("https://www.ndbc.noaa.gov".into(), Role::Link)
            ]
        );
        assert!(lines[11].contains(&("live".into(), Role::Bold)));
        assert!(lines[11].contains(&("erddap".into(), Role::Code)));
        assert!(
            lines[11].contains(&("https://coastwatch.pfeg.noaa.gov/erddap".into(), Role::Link))
        );
    }

    #[test]
    fn terminal_escapes_and_control_characters_never_reach_the_screen() {
        let hostile = "\u{1b}[2J\u{1b}[31mRed\u{1b}[0m text\u{7}\u{0}\u{8}\r\n\u{1b}]52;c;cGF5bG9hZA==\u{7}clip\u{1b}]8;;https://x\u{1b}\\link\u{9b}31m\u{202e}evil\ttab";
        let lines = render(hostile, 40);
        assert_eq!(texts(&lines), ["Red text", "cliplink31m\\u202eevil    tab"]);
        for line in &lines {
            for (text, _) in line {
                assert!(text.chars().all(|c| !c.is_control()), "{text:?}");
            }
        }
        assert_eq!(sanitize("a\u{1b}"), "a");
        assert_eq!(sanitize("\u{1b}Xb"), "b");
    }

    #[test]
    fn hidden_and_reordering_characters_show_as_escapes() {
        assert_eq!(
            sanitize("Plain\u{200b} text\u{e0041}\u{e0042} and \u{202e}evil\u{2028}end"),
            "Plain\\u200b text\\u{e0041}\\u{e0042} and \\u202eevil\\u2028end"
        );
        assert_eq!(
            sanitize("Thumbs \u{1f44d}\u{fe0f} up"),
            "Thumbs \u{1f44d}\u{fe0f} up"
        );
        assert_eq!(
            sanitize("\u{1f469}\u{200d}\u{1f4bb} codes"),
            "\u{1f469}\u{200d}\u{1f4bb} codes"
        );
        assert_eq!(
            texts(&render("Saved \u{2060}text", 40)),
            ["Saved \\u2060text"]
        );
    }

    #[test]
    fn very_long_lines_and_words_wrap_inside_the_width() {
        let word = "x".repeat(200);
        let lines = render(&format!("- {word} tail"), 40);
        assert!(lines.iter().all(|line| line_width(line) <= 40));
        assert_eq!(
            texts(&lines).concat().replace([' ', '-'], ""),
            format!("{word}tail")
        );
        assert!(texts(&lines)[1].starts_with("  x"));
        let long = "word ".repeat(5000);
        let lines = render(&long, 76);
        assert!(lines.len() > 300);
        assert!(lines.iter().all(|line| line_width(line) <= 76));
        let wide = "\u{6f22}".repeat(50);
        let lines = render(&wide, 9);
        assert!(lines.iter().all(|line| line_width(line) <= 9));
        assert_eq!(lines.iter().map(line_width).sum::<usize>(), 100);
        assert_eq!(render("", 40), Vec::<MdLine>::new());
        assert_eq!(texts(&render("a", 1)), ["a"]);
    }

    #[test]
    fn fenced_code_quotes_and_nested_lists_keep_their_shape() {
        let lines = render(
            "Intro\n```\nfn main() {}\n```\n> quoted words\n- top\n  - nested\n3) third\n#not heading\n####### seven",
            40,
        );
        assert_eq!(
            texts(&lines),
            [
                "Intro",
                "fn main() {}",
                "\u{2502} quoted words",
                "- top",
                "  - nested",
                "3. third",
                "#not heading",
                "####### seven"
            ]
        );
        assert_eq!(lines[1], [("fn main() {}".into(), Role::Code)]);
        assert_eq!(lines[2], [("\u{2502} quoted words".into(), Role::Muted)]);
        assert_eq!(
            texts(&render("snake_case_name and *em* here", 40)),
            ["snake_case_name and em here"]
        );
        assert!(render("*em*", 40)[0].contains(&("em".into(), Role::Italic)));
    }

    #[test]
    fn a_fence_closes_only_on_its_own_marker_at_least_as_long() {
        let lines = render("````\nouter\n```\n~~~\ninner\n`````  \nplain", 40);
        assert_eq!(texts(&lines), ["outer", "```", "~~~", "inner", "plain"]);
        for line in &lines[..4] {
            assert!(
                line.iter().all(|(_, role)| *role == Role::Code),
                "{lines:?}"
            );
        }
        assert_eq!(lines[4], [("plain".into(), Role::Plain)]);
    }

    #[test]
    fn a_fence_opens_and_closes_only_at_three_spaces_of_indent_or_less() {
        let lines = render("   ~~~\ncode\n    ~~~\nstill\n   ~~~\n    ~~~\nplain", 40);
        assert_eq!(texts(&lines), ["code", "    ~~~", "still", "~~~", "plain"]);
        for line in &lines[..3] {
            assert!(
                line.iter().all(|(_, role)| *role == Role::Code),
                "{lines:?}"
            );
        }
        assert_eq!(lines[3], [("~~~".into(), Role::Plain)]);
        assert_eq!(lines[4], [("plain".into(), Role::Plain)]);
        assert_eq!(texts(&render("\u{a0}~~~\nx", 40)), ["~~~", "x"]);
    }

    #[test]
    fn a_code_span_closes_only_on_a_backtick_run_of_its_own_length() {
        assert_eq!(texts(&render("`a``b`", 40)), ["a``b"]);
        assert_eq!(render("`a``b`", 40)[0], [("a``b".into(), Role::Code)]);
        let lines = render("    ```\nx", 40);
        assert_eq!(texts(&lines), ["```", "x"]);
        assert_eq!(lines[0], [("```".into(), Role::Plain)]);
        assert_eq!(
            render("x ``` y `z`", 40)[0],
            [("x ``` y ".into(), Role::Plain), ("z".into(), Role::Code)]
        );
        assert_eq!(render("` `` `", 40)[0], [("``".into(), Role::Code)]);
        assert_eq!(render("`  `", 40)[0], [("  ".into(), Role::Code)]);
        let mut ticks = String::new();
        for run in (1..=1500).rev() {
            if ticks.len() + run + 1 > ui::MARKDOWN_BYTES_MAX {
                break;
            }
            ticks.push_str(&"`".repeat(run));
            ticks.push(' ');
        }
        let drawn = inline(&ticks, Role::Plain);
        assert_eq!(drawn.len(), ticks.chars().count());
        assert!(
            drawn
                .iter()
                .all(|(c, role)| *role == Role::Plain && (*c == '`' || *c == ' '))
        );
    }

    #[test]
    fn a_code_span_binds_before_emphasis_and_link_brackets() {
        let line = |text: &str| render(text, 80).remove(0);
        let piece = |text: &str, role: Role| (text.to_owned(), role);
        assert_eq!(
            line("*a`*`b*"),
            [
                piece("a", Role::Italic),
                piece("*", Role::Code),
                piece("b", Role::Italic)
            ]
        );
        assert_eq!(
            line("**a`**`b**"),
            [
                piece("a", Role::Bold),
                piece("**", Role::Code),
                piece("b", Role::Bold)
            ]
        );
        assert_eq!(
            line("[a](https://x.dev/`) *b* `c`"),
            [
                piece("a  ", Role::Plain),
                piece("https://x.dev/`", Role::Link),
                piece(" ", Role::Plain),
                piece("b", Role::Italic),
                piece(" ", Role::Plain),
                piece("c", Role::Code)
            ]
        );
        assert_eq!(
            line("[not a `link](/foo`)"),
            [
                piece("[not a ", Role::Plain),
                piece("link](/foo", Role::Code),
                piece(")", Role::Plain)
            ]
        );
        assert_eq!(
            line("[a`]`b](https://x.dev/)"),
            [
                piece("a", Role::Plain),
                piece("]", Role::Code),
                piece("b  ", Role::Plain),
                piece("https://x.dev/", Role::Link)
            ]
        );
    }

    #[test]
    fn a_bare_link_is_read_whole_and_the_links_after_it_still_draw() {
        let line = |text: &str| render(text, 80).remove(0);
        let piece = |text: &str, role: Role| (text.to_owned(), role);
        assert_eq!(
            line("https://x.dev/` [a](https://y.dev/) `c`"),
            [
                piece("https://x.dev/`", Role::Link),
                piece(" a  ", Role::Plain),
                piece("https://y.dev/", Role::Link),
                piece(" ", Role::Plain),
                piece("c", Role::Code)
            ]
        );
        assert_eq!(
            line("see https://x.dev/`a`b end"),
            [
                piece("see ", Role::Plain),
                piece("https://x.dev/`a`b", Role::Link),
                piece(" end", Role::Plain)
            ]
        );
        assert_eq!(
            line("[see https://a.dev/](https://b.dev/)"),
            [
                piece("see https://a.dev/  ", Role::Plain),
                piece("https://b.dev/", Role::Link)
            ]
        );
        assert_eq!(
            line("[x https://x.dev/` [a](https://y.dev/) `c`"),
            [
                piece("[x https://x.dev/", Role::Plain),
                piece("[a](https://y.dev/)", Role::Code),
                piece("c`", Role::Plain)
            ]
        );
    }

    #[test]
    fn a_backslash_escape_draws_its_punctuation_and_opens_nothing() {
        let line = |text: &str| render(text, 80).remove(0);
        let piece = |text: &str, role: Role| (text.to_owned(), role);
        assert_eq!(
            line("\\[a](https://x.dev/)"),
            [
                piece("[a](", Role::Plain),
                piece("https://x.dev/", Role::Link),
                piece(")", Role::Plain)
            ]
        );
        assert_eq!(line("\\`a` b"), [piece("`a` b", Role::Plain)]);
        assert_eq!(line("\\*a\\* and \\\\"), [piece("*a* and \\", Role::Plain)]);
        assert_eq!(line("\\<ab:c>"), [piece("<ab:c>", Role::Plain)]);
        assert_eq!(
            line("\\\\`a`"),
            [piece("\\", Role::Plain), piece("a", Role::Code)]
        );
        assert_eq!(
            texts(&render("\\# x\n\\- x\n1\\. x\n\\> x", 40)),
            ["# x", "- x", "1. x", "> x"]
        );
    }

    #[test]
    fn a_backslash_before_other_text_or_inside_a_code_span_stays_as_written() {
        let line = |text: &str| render(text, 80).remove(0);
        let piece = |text: &str, role: Role| (text.to_owned(), role);
        assert_eq!(
            line("C:\\Users\\x \\1 \\\u{e9} a\\"),
            [piece("C:\\Users\\x \\1 \\\u{e9} a\\", Role::Plain)]
        );
        assert_eq!(
            line("`a\\`b`"),
            [piece("a\\", Role::Code), piece("b`", Role::Plain)]
        );
    }

    #[test]
    fn an_angle_autolink_draws_its_uri_as_a_link_and_binds_before_brackets() {
        let line = |text: &str| render(text, 80).remove(0);
        let piece = |text: &str, role: Role| (text.to_owned(), role);
        assert_eq!(
            line("<https://a.dev/`> [b](https://c.dev/)"),
            [
                piece("https://a.dev/`", Role::Link),
                piece(" b  ", Role::Plain),
                piece("https://c.dev/", Role::Link)
            ]
        );
        assert_eq!(
            line("[a<https://x.dev/?q=](uri)>"),
            [
                piece("[a", Role::Plain),
                piece("https://x.dev/?q=](uri)", Role::Link)
            ]
        );
        assert_eq!(
            line("[a <https://x.dev/]> b](https://y.dev/)"),
            [
                piece("a https://x.dev/] b  ", Role::Plain),
                piece("https://y.dev/", Role::Link)
            ]
        );
        assert_eq!(
            line("see <ab:c> end"),
            [
                piece("see ", Role::Plain),
                piece("ab:c", Role::Link),
                piece(" end", Role::Plain)
            ]
        );
        assert_eq!(
            line("<https://a.dev/<b>"),
            [
                piece("<", Role::Plain),
                piece("https://a.dev/", Role::Link),
                piece("<b>", Role::Plain)
            ]
        );
    }

    #[test]
    fn an_angle_bracket_that_opens_no_autolink_stays_as_written() {
        let line = |text: &str| render(text, 80).remove(0);
        let piece = |text: &str, role: Role| (text.to_owned(), role);
        assert_eq!(
            line("<a b> <x:y> <ab:c d>"),
            [piece("<a b> <x:y> <ab:c d>", Role::Plain)]
        );
        assert_eq!(
            line("`<https://a.dev/>`"),
            [piece("<https://a.dev/>", Role::Code)]
        );
        assert_eq!(
            line("[a <https://x.dev/> b](https://y.dev/)"),
            [
                piece("a https://x.dev/ b  ", Role::Plain),
                piece("https://y.dev/", Role::Link)
            ]
        );
    }

    #[test]
    fn a_bare_link_reads_its_scheme_in_any_case_and_starts_after_no_letter() {
        let line = |text: &str| render(text, 80).remove(0);
        let piece = |text: &str, role: Role| (text.to_owned(), role);
        assert_eq!(
            line("see HTTPS://a.dev/x end"),
            [
                piece("see ", Role::Plain),
                piece("HTTPS://a.dev/x", Role::Link),
                piece(" end", Role::Plain)
            ]
        );
        assert_eq!(line("Http://a.dev"), [piece("Http://a.dev", Role::Link)]);
        assert_eq!(line("ftp://a.dev/f"), [piece("ftp://a.dev/f", Role::Link)]);
        assert_eq!(
            line("xhttps://a.dev/"),
            [piece("xhttps://a.dev/", Role::Plain)]
        );
        assert_eq!(
            line("1https://a.dev"),
            [piece("1", Role::Plain), piece("https://a.dev", Role::Link)]
        );
        assert_eq!(
            line("https:// x and https://.x"),
            [piece("https:// x and https://.x", Role::Plain)]
        );
    }

    #[test]
    fn a_bare_link_drops_trailing_punctuation_and_an_unmatched_paren() {
        let line = |text: &str| render(text, 80).remove(0);
        let piece = |text: &str, role: Role| (text.to_owned(), role);
        assert_eq!(
            line("see https://a.dev/x. next"),
            [
                piece("see ", Role::Plain),
                piece("https://a.dev/x", Role::Link),
                piece(". next", Role::Plain)
            ]
        );
        assert_eq!(
            line("https://a.dev/a_(b))."),
            [
                piece("https://a.dev/a_(b)", Role::Link),
                piece(").", Role::Plain)
            ]
        );
        assert_eq!(
            line("*https://a.dev*"),
            [piece("https://a.dev", Role::Link)]
        );
        assert_eq!(
            line("https://a.dev/?q=a&amp; x"),
            [
                piece("https://a.dev/?q=a", Role::Link),
                piece("&amp; x", Role::Plain)
            ]
        );
        assert_eq!(
            line("https://a.dev/x>y<z"),
            [
                piece("https://a.dev/x>y", Role::Link),
                piece("<z", Role::Plain)
            ]
        );
    }

    #[test]
    fn a_bare_link_in_parentheses_or_quotes_keeps_its_ends_outside() {
        let line = |text: &str| render(text, 80).remove(0);
        let piece = |text: &str, role: Role| (text.to_owned(), role);
        assert_eq!(
            line("(https://a.dev/x)"),
            [
                piece("(", Role::Plain),
                piece("https://a.dev/x", Role::Link),
                piece(")", Role::Plain)
            ]
        );
        assert_eq!(
            line("\"https://a.dev/\""),
            [
                piece("\"", Role::Plain),
                piece("https://a.dev/", Role::Link),
                piece("\"", Role::Plain)
            ]
        );
    }

    #[test]
    fn a_full_size_line_of_brackets_and_backticks_draws_in_linear_time() {
        let size = ui::MARKDOWN_BYTES_MAX;
        for text in [
            "[".repeat(size),
            "[](".repeat(size / 3),
            "<".repeat(size),
            "<ab:".repeat(size / 4),
        ] {
            let drawn = inline(&text, Role::Plain);
            assert_eq!(drawn.iter().map(|(c, _)| *c).collect::<String>(), text);
            assert!(drawn.iter().all(|(_, role)| *role == Role::Plain));
        }
        let text = "[".repeat(size / 2) + &"`]` ".repeat(size / 8);
        let drawn = inline(&text, Role::Plain);
        assert_eq!(drawn.len(), size / 2 + size / 4);
        assert!(drawn.iter().all(|(_, role)| *role != Role::Link));
        let text = "https://a".to_owned() + &").".repeat((size - 9) / 2);
        let drawn = inline(&text, Role::Plain);
        assert_eq!(drawn.iter().map(|(c, _)| *c).collect::<String>(), text);
        assert!(drawn[..9].iter().all(|(_, role)| *role == Role::Link));
        assert!(drawn[9..].iter().all(|(_, role)| *role == Role::Plain));
    }

    #[test]
    fn an_emphasis_marker_with_no_closer_draws_as_written() {
        let line = |text: &str| render(text, 80).remove(0);
        let piece = |text: &str, role: Role| (text.to_owned(), role);
        assert_eq!(line("*a"), [piece("*a", Role::Plain)]);
        assert_eq!(line("a*"), [piece("a*", Role::Plain)]);
        assert_eq!(line("**a"), [piece("**a", Role::Plain)]);
        assert_eq!(line("_a b"), [piece("_a b", Role::Plain)]);
        assert_eq!(
            line("*a`b*c`"),
            [piece("*a", Role::Plain), piece("b*c", Role::Code)]
        );
        assert_eq!(line("*foo bar *"), [piece("*foo bar *", Role::Plain)]);
        assert_eq!(line("**foo bar **"), [piece("**foo bar **", Role::Plain)]);
        assert_eq!(line("# *a"), [piece("*a", Role::Heading)]);
    }

    #[test]
    fn emphasis_pairs_its_runs_as_commonmark_does() {
        let line = |text: &str| render(text, 80).remove(0);
        let piece = |text: &str, role: Role| (text.to_owned(), role);
        assert_eq!(
            line("foo*bar*"),
            [piece("foo", Role::Plain), piece("bar", Role::Italic)]
        );
        assert_eq!(line("*foo**bar*"), [piece("foo**bar", Role::Italic)]);
        assert_eq!(
            line("**foo **bar baz**"),
            [piece("**foo ", Role::Plain), piece("bar baz", Role::Bold)]
        );
        assert_eq!(
            line("*foo _bar* baz_"),
            [piece("foo _bar", Role::Italic), piece(" baz_", Role::Plain)]
        );
        assert_eq!(
            line("foo-_(bar)_"),
            [piece("foo-", Role::Plain), piece("(bar)", Role::Italic)]
        );
        assert_eq!(
            line("*a `*`*"),
            [piece("a ", Role::Italic), piece("*", Role::Code)]
        );
        assert_eq!(line("***foo***"), [piece("foo", Role::Bold)]);
        assert_eq!(
            line("*foo**bar**baz*"),
            [
                piece("foo", Role::Italic),
                piece("bar", Role::Bold),
                piece("baz", Role::Italic)
            ]
        );
        assert_eq!(line("_foo_bar_baz_"), [piece("foo_bar_baz", Role::Italic)]);
    }

    #[test]
    fn a_run_that_closes_and_then_opens_spends_each_marker_once() {
        let line = |text: &str| render(text, 80).remove(0);
        let piece = |text: &str, role: Role| (text.to_owned(), role);
        assert_eq!(
            line("*a***b**"),
            [piece("a", Role::Italic), piece("b", Role::Bold)]
        );
        assert_eq!(
            line("**a***b*"),
            [piece("a", Role::Bold), piece("b", Role::Italic)]
        );
        assert_eq!(
            line("_(a)___(b)__"),
            [piece("(a)", Role::Italic), piece("(b)", Role::Bold)]
        );
        assert_eq!(
            line("*a****b***"),
            [piece("a", Role::Italic), piece("b", Role::Bold)]
        );
        assert_eq!(
            line("*a***b*"),
            [
                piece("a", Role::Italic),
                piece("*", Role::Plain),
                piece("b", Role::Italic)
            ]
        );
    }

    #[test]
    fn no_line_of_emphasis_markers_and_letters_panics() {
        for (alphabet, longest) in [(&['*', 'a', 'b'][..], 8), (&['*', '_', 'a', ' '][..], 7)] {
            for length in 1..=longest {
                for number in 0..alphabet.len().pow(length) {
                    let text: String = (0..length)
                        .rev()
                        .map(|digit| alphabet[number / alphabet.len().pow(digit) % alphabet.len()])
                        .collect();
                    println!("{text:?}");
                    render(&text, 80);
                }
            }
        }
    }

    #[test]
    fn a_link_label_draws_its_emphasis_and_code_spans_but_no_link() {
        let line = |text: &str| render(text, 80).remove(0);
        let piece = |text: &str, role: Role| (text.to_owned(), role);
        assert_eq!(
            line("[link *foo **bar** `#`*](/uri)"),
            [
                piece("link ", Role::Plain),
                piece("foo ", Role::Italic),
                piece("bar", Role::Bold),
                piece(" ", Role::Italic),
                piece("#", Role::Code),
                piece("  ", Role::Plain),
                piece("/uri", Role::Link)
            ]
        );
        assert_eq!(
            line("*[foo*](/uri)"),
            [piece("*foo*  ", Role::Plain), piece("/uri", Role::Link)]
        );
        assert_eq!(
            line("[foo *bar](baz*)"),
            [piece("foo *bar  ", Role::Plain), piece("baz*", Role::Link)]
        );
        assert_eq!(
            line("**[*a*](https://x.dev/)**"),
            [
                piece("a  ", Role::Bold),
                piece("https://x.dev/", Role::Link)
            ]
        );
        assert_eq!(
            line("*[a](https://x.dev/)*"),
            [
                piece("a  ", Role::Italic),
                piece("https://x.dev/", Role::Link)
            ]
        );
        assert_eq!(
            line("[*a](https://x.dev/)*"),
            [
                piece("*a  ", Role::Plain),
                piece("https://x.dev/", Role::Link),
                piece("*", Role::Plain)
            ]
        );
        assert_eq!(
            line("[`*`](https://x.dev/)"),
            [
                piece("*", Role::Code),
                piece("  ", Role::Plain),
                piece("https://x.dev/", Role::Link)
            ]
        );
        assert_eq!(
            line("[https://a.dev/*x*](https://b.dev/)"),
            [
                piece("https://a.dev/", Role::Plain),
                piece("x", Role::Italic),
                piece("  ", Role::Plain),
                piece("https://b.dev/", Role::Link)
            ]
        );
    }

    #[test]
    fn a_link_label_draws_an_escaped_bracket_as_its_punctuation() {
        let line = |text: &str| render(text, 80).remove(0);
        let piece = |text: &str, role: Role| (text.to_owned(), role);
        assert_eq!(
            line("[a\\]b](https://x.dev/)"),
            [
                piece("a]b  ", Role::Plain),
                piece("https://x.dev/", Role::Link)
            ]
        );
        assert_eq!(
            line("[a\\b\\*c\\*](https://x.dev/)"),
            [
                piece("a\\b*c*  ", Role::Plain),
                piece("https://x.dev/", Role::Link)
            ]
        );
    }

    #[test]
    fn a_link_hides_its_destination_only_when_its_drawn_label_reads_the_same() {
        let line = |text: &str| render(text, 80).remove(0);
        let piece = |text: &str, role: Role| (text.to_owned(), role);
        assert_eq!(
            line("[https://x.dev/*foo*](https://x.dev/*foo*)"),
            [
                piece("https://x.dev/", Role::Plain),
                piece("foo", Role::Italic),
                piece("  ", Role::Plain),
                piece("https://x.dev/*foo*", Role::Link)
            ]
        );
        assert_eq!(
            line("[a\\*b](a\\*b)"),
            [piece("a*b  ", Role::Plain), piece("a\\*b", Role::Link)]
        );
        assert_eq!(
            line("[`a`](`a`)"),
            [
                piece("a", Role::Code),
                piece("  ", Role::Plain),
                piece("`a`", Role::Link)
            ]
        );
        assert_eq!(line("[*u*](u)"), [piece("u", Role::Italic)]);
        assert_eq!(line("[`u`](u)"), [piece("u", Role::Code)]);
        assert_eq!(
            line("[https://a.dev](https://a.dev)"),
            [piece("https://a.dev", Role::Plain)]
        );
        assert_eq!(line("[guide](guide)"), [piece("guide", Role::Plain)]);
    }

    #[test]
    fn a_full_size_line_of_emphasis_markers_draws_in_linear_time() {
        let size = ui::MARKDOWN_BYTES_MAX;
        for text in [
            "*".repeat(size),
            "_".repeat(size),
            "_a ".repeat(size / 6) + &"a* ".repeat(size / 6),
        ] {
            let drawn = inline(&text, Role::Plain);
            assert_eq!(drawn.len(), text.len());
            assert_eq!(drawn.iter().map(|(c, _)| *c).collect::<String>(), text);
            assert!(drawn.iter().all(|(_, role)| *role == Role::Plain));
        }
        let drawn = inline(&"[*a*](u)".repeat(size / 8), Role::Plain);
        let unit = [
            ('a', Role::Italic),
            (' ', Role::Plain),
            (' ', Role::Plain),
            ('u', Role::Link),
        ];
        assert_eq!(drawn.len(), size / 8 * 4);
        assert!(drawn.chunks(4).all(|piece| piece == unit));
    }
}
