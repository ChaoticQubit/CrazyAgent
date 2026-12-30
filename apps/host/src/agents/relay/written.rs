use std::ops::Range;

/// The most bytes one way of writing a character takes.
pub(super) const WRITTEN_BYTES_MAX: usize = 18;
/// The most digits of a character's number in HTML.
const DIGITS_MAX: usize = 8;

/// The most backslashes taken as one escape mark, which JSON inside JSON inside JSON needs.
const BACKSLASHES_MAX: usize = 8;

const _: () = assert!(BACKSLASHES_MAX + "u0000".len() <= WRITTEN_BYTES_MAX);

/// The names HTML gives the characters of visible ASCII.
const NAMES: [(u8, &[&str]); 30] = [
    (b'!', &["excl"]),
    (b'"', &["quot", "QUOT"]),
    (b'#', &["num"]),
    (b'$', &["dollar"]),
    (b'%', &["percnt"]),
    (b'&', &["amp", "AMP"]),
    (b'\'', &["apos"]),
    (b'(', &["lpar"]),
    (b')', &["rpar"]),
    (b'*', &["ast", "midast"]),
    (b'+', &["plus"]),
    (b',', &["comma"]),
    (b'.', &["period"]),
    (b'/', &["sol"]),
    (b':', &["colon"]),
    (b';', &["semi"]),
    (b'<', &["lt", "LT"]),
    (b'=', &["equals"]),
    (b'>', &["gt", "GT"]),
    (b'?', &["quest"]),
    (b'@', &["commat"]),
    (b'[', &["lsqb", "lbrack"]),
    (b'\\', &["bsol"]),
    (b']', &["rsqb", "rbrack"]),
    (b'^', &["Hat"]),
    (b'_', &["lowbar", "UnderBar"]),
    (b'`', &["grave", "DiacriticalGrave"]),
    (b'{', &["lcub", "lbrace"]),
    (b'|', &["verbar", "vert", "VerticalLine"]),
    (b'}', &["rcub", "rbrace"]),
];

/// Whether text begins with a number written in hex of either case. Inputs: the text, the
/// digits expected and the number.
fn hex(text: &[u8], digits: usize, of: u8) -> bool {
    text.get(..digits).is_some_and(|found| {
        found.iter().enumerate().all(|(at, byte)| {
            let shift = 4 * (digits - 1 - at);
            let digit = u32::from(of).checked_shr(u32::try_from(shift).unwrap_or(32));
            char::from(*byte).to_digit(16) == Some(digit.unwrap_or(0) & 15)
        })
    })
}

/// The bytes HTML takes to write a character by its number, after the `&#`.
fn numbered(text: &[u8], of: u8) -> Option<usize> {
    let (radix, mark) = match text.first() {
        Some(b'x' | b'X') => (16, 1),
        _ => (10, 0),
    };
    let mut value = 0_u32;
    for (at, byte) in text[mark..].iter().take(DIGITS_MAX + 1).enumerate() {
        if *byte == b';' {
            return (at > 0 && value == u32::from(of)).then_some(mark + at + 1);
        }
        let digit = char::from(*byte).to_digit(radix)?;
        value = value.saturating_mul(radix).saturating_add(digit);
    }
    None
}

/// The ways of writing one character behind a run of backslashes, which each level of JSON
/// holding the text makes longer. Inputs: as [`ways`], the text beginning with a backslash.
fn escaped(of: u8, text: &[u8], taken: &mut impl FnMut(usize)) {
    let kept = text.iter().take(BACKSLASHES_MAX);
    let run = kept.take_while(|byte| **byte == b'\\').count();
    assert!(run > 0);
    let after = &text[run..];
    if of == b'\\' {
        (2..=run).for_each(&mut *taken);
    } else if b"\"/".contains(&of) && after.first() == Some(&of) {
        taken(run + 1);
    }
    if after.starts_with(b"u00") && hex(&after[3..], 2, of) {
        taken(run + 5);
    }
}

/// Every way of writing one character of a key: as it is, as JSON escapes it,
/// percent-encoded, and as HTML names or numbers it. Inputs: the character, the text and
/// what takes the length of each way the text begins with.
fn ways(of: u8, text: &[u8], mut taken: impl FnMut(usize)) {
    if text.first() == Some(&of) {
        taken(1);
    }
    match text {
        [b'\\', ..] => escaped(of, text, &mut taken),
        [b'%', rest @ ..] if hex(rest, 2, of) => taken(3),
        [b'&', b'#', rest @ ..] => {
            if let Some(length) = numbered(rest, of) {
                taken(2 + length);
            }
        }
        [b'&', rest @ ..] => {
            let named = NAMES.iter().find(|(named, _)| *named == of);
            for name in named.map_or(&[][..], |(_, names)| names) {
                let after = rest.strip_prefix(name.as_bytes());
                if after.is_some_and(|after| after.first() == Some(&b';')) {
                    taken(name.len() + 2);
                }
            }
        }
        _ => {}
    }
}

/// How much of a key ends just before one place, and where that writing of it began.
type Partial = (usize, usize);

/// The parts of a key that end at the places still to be read, one for each length of the key
/// at a place, the one that began first.
struct Ahead {
    at: [Vec<Partial>; WRITTEN_BYTES_MAX + 1],
    /// The place and position each length of the key was last noted for.
    noted: Vec<(usize, usize)>,
    key: usize,
    held: usize,
}

impl Ahead {
    fn keep(&mut self, place: usize, done: usize, start: usize) {
        let ring = place % self.at.len();
        if self.noted.is_empty() {
            self.noted = vec![(0, 0); self.at.len() * self.key];
        }
        let noted = &mut self.noted[ring * self.key + done];
        if noted.0 == place {
            let kept = &mut self.at[ring][noted.1];
            kept.1 = kept.1.min(start);
            return;
        }
        *noted = (place, self.at[ring].len());
        self.at[ring].push((done, start));
        self.held += 1;
    }
}

/// Where a key is written in some bytes, each of its characters in any of its ways. The
/// bytes are read once, keeping for every place how much of the key ends there.
/// Inputs: the key in visible ASCII, the bytes and where the places found are added.
pub(super) fn written(key: &[u8], text: &[u8], found: &mut Vec<Range<usize>>) {
    assert!(!key.is_empty() && key.iter().all(u8::is_ascii_graphic));
    let first = key[0];
    let mut ahead = Ahead {
        at: std::array::from_fn(|_| Vec::new()),
        noted: Vec::new(),
        key: key.len(),
        held: 0,
    };
    let mut here = Vec::new();
    for at in 0..text.len() {
        let starts = text[at] == first || matches!(text[at], b'\\' | b'%' | b'&');
        if ahead.held == 0 && !starts {
            continue;
        }
        let ring = at % ahead.at.len();
        std::mem::swap(&mut here, &mut ahead.at[ring]);
        ahead.held -= here.len();
        let begun = starts.then_some((0, at));
        for (done, start) in here.iter().copied().chain(begun) {
            ways(key[done], &text[at..], |length| {
                assert!((1..=WRITTEN_BYTES_MAX).contains(&length));
                if done + 1 == key.len() {
                    found.push(start..at + length);
                } else {
                    ahead.keep(at + length, done + 1, start);
                }
            });
        }
        here.clear();
    }
}

/// The HTML numbers with more digits than any character needs, which only hide what they
/// write. Inputs: the text and where each one is added.
pub(super) fn overlong(text: &[u8], found: &mut Vec<Range<usize>>) {
    let mut at = 0;
    while let Some(next) = text[at..].windows(2).position(|pair| pair == b"&#") {
        let start = at + next;
        let mut end = start + 2;
        let is_hex = matches!(text.get(end), Some(b'x' | b'X'));
        end += usize::from(is_hex);
        let digits = text[end..].iter().take_while(|byte| match is_hex {
            true => byte.is_ascii_hexdigit(),
            false => byte.is_ascii_digit(),
        });
        let digits = digits.count();
        end += digits;
        if digits > DIGITS_MAX {
            found.push(start..end);
        }
        at = end;
    }
}
