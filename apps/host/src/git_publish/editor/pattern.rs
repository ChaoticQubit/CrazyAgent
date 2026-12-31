/// One part of a pattern for a file's name.
enum Mark {
    /// Any number of bytes.
    Any,
    /// One character, whichever it is.
    One,
    /// One byte, between two that are given or outside them all.
    Of { outside: bool, all: Vec<(u8, u8)> },
}

/// The most bytes one character has.
const CHARACTER_BYTES_MAX: usize = 4;

/// Whether a text is a pattern and not a plain name.
pub(super) fn is_pattern(text: &str) -> bool {
    text.contains(['*', '?', '['])
}

/// Reads the set that starts after a `[`. Output: the mark and what is left of the pattern, or
/// none when no `]` ends it, where the `[` stands for itself. A set that names a kind of
/// characters is taken for every character, which matches more names and never fewer.
fn set(text: &[u8]) -> Option<(Mark, &[u8])> {
    let outside = text.first() == Some(&b'!');
    let mut rest = &text[usize::from(outside)..];
    let mut known = rest.first() != Some(&b'^');
    let mut all = Vec::new();
    loop {
        let &first = rest.first()?;
        let kind = rest.strip_prefix(b"[:");
        let end = kind.and_then(|kind| kind.windows(2).position(|two| two == b":]"));
        if let Some(end) = end {
            (known, rest) = (false, &rest[end + 4..]);
        } else if let [_, b'-', last, ..] = *rest
            && last != b']'
        {
            known &= first.is_ascii() && last.is_ascii();
            all.push((first, last));
            rest = &rest[3..];
        } else {
            known &= first.is_ascii();
            all.push((first, first));
            rest = &rest[1..];
        }
        if let Some(after) = rest.strip_prefix(b"]") {
            let mark = if known {
                Mark::Of { outside, all }
            } else {
                Mark::One
            };
            return Some((mark, after));
        }
    }
}

/// Reads a pattern. Inputs: the pattern and whether a `[` starts a set in it.
fn marks(pattern: &str, sets: bool) -> Vec<Mark> {
    let mut marks = Vec::new();
    let mut rest = pattern.as_bytes();
    while let Some((&first, after)) = rest.split_first() {
        let itself = Mark::Of {
            outside: false,
            all: vec![(first, first)],
        };
        let (mark, left) = match first {
            b'*' => (Mark::Any, after),
            b'?' => (Mark::One, after),
            b'[' if sets => set(after).unwrap_or((itself, after)),
            _ => (itself, after),
        };
        marks.push(mark);
        rest = left;
    }
    marks
}

/// Whether a file's name fits a pattern as ssh reads one: `*`, `?` and `[…]`, and a dot at the
/// start of a name only for a dot in the pattern. Where it is not certain, the name fits.
/// Inputs: the pattern and the name's bytes.
pub(super) fn fits(pattern: &str, name: &[u8]) -> bool {
    if name.starts_with(b".") && !pattern.starts_with('.') {
        return false;
    }
    follows(&marks(pattern, true), name)
}

/// Whether a server's name fits a pattern as ssh reads one there: `*`, `?` and nothing else.
pub(super) fn fits_server(pattern: &str, name: &str) -> bool {
    follows(&marks(pattern, false), name.as_bytes())
}

/// Whether a name is what the marks of a pattern stand for, from its start to its end.
fn follows(marks: &[Mark], name: &[u8]) -> bool {
    let mut ends = vec![false; name.len() + 1];
    ends[0] = true;
    for mark in marks {
        let mut next = vec![false; ends.len()];
        for from in (0..ends.len()).filter(|&from| ends[from]) {
            let left = &name[from..];
            let most = match mark {
                Mark::Any => {
                    next[from..].fill(true);
                    break;
                }
                Mark::One => left.len().min(CHARACTER_BYTES_MAX),
                Mark::Of { outside, all } => {
                    let within =
                        |byte: &u8| all.iter().any(|(low, high)| (low..=high).contains(&byte));
                    let one = left.first().is_some_and(|byte| within(byte) != *outside);
                    let wide = *outside && !left.first().is_none_or(u8::is_ascii);
                    if wide {
                        left.len().min(CHARACTER_BYTES_MAX)
                    } else {
                        usize::from(one)
                    }
                }
            };
            next[from + 1..=from + most].fill(true);
        }
        ends = next;
    }
    ends[name.len()]
}
