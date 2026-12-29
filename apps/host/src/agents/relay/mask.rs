use kernel_security::secret::{SecretString, Zeroizing};
use std::io::{Read, Write};
use std::ops::Range;

/// The fewest characters of a key that can be told apart from a reply's own words.
pub(super) const KEY_CHARS_MIN: usize = 8;
/// The most bytes of one line that wait for its end.
const LINE_WAITS_MAX: usize = 64 * 1024;
const COVER: u8 = b'*';

/// Covers a server's keys in what it answers. A key is found as it is, as JSON writes it and
/// percent-encoded; one in any other encoding, or in pieces, is not.
pub(super) struct Mask {
    forms: Vec<Zeroizing<Vec<u8>>>,
    longest: usize,
}

/// The ways a key can stand in a reply as itself.
fn forms_of(key: &str) -> Vec<Zeroizing<Vec<u8>>> {
    let written = |each: &dyn Fn(u8, &mut Vec<u8>)| {
        let mut out = Zeroizing::new(Vec::with_capacity(key.len() * 3));
        key.bytes().for_each(|byte| each(byte, &mut out));
        out
    };
    let percent = |byte: u8, digits: &[u8; 16], out: &mut Vec<u8>| {
        out.extend([
            b'%',
            digits[usize::from(byte >> 4)],
            digits[usize::from(byte & 15)],
        ]);
    };
    let json = |byte: u8, slash: bool, out: &mut Vec<u8>| {
        if matches!(byte, b'"' | b'\\') || (slash && byte == b'/') {
            out.push(b'\\');
        }
        out.push(byte);
    };
    let kept = |byte: u8, marks: &[u8]| byte.is_ascii_alphanumeric() || marks.contains(&byte);
    let mut forms = vec![
        written(&|byte, out| out.push(byte)),
        written(&|byte, out| json(byte, false, out)),
        written(&|byte, out| json(byte, true, out)),
    ];
    for marks in [b"-._~".as_slice(), b"-._*", b"-._~!'()*"] {
        for digits in [b"0123456789ABCDEF", b"0123456789abcdef"] {
            forms.push(written(&|byte, out| match kept(byte, marks) {
                true => out.push(byte),
                false => percent(byte, digits, out),
            }));
        }
    }
    forms.sort_by(|a, b| a.as_slice().cmp(b.as_slice()));
    forms.dedup_by(|a, b| a.as_slice() == b.as_slice());
    forms
}

impl Mask {
    /// The mask of some keys. Output: it, or none when one of them is too short to be told
    /// apart from a reply's own words.
    pub(super) fn of<'a>(keys: impl Iterator<Item = &'a SecretString>) -> Option<Self> {
        let mut forms = Vec::new();
        for key in keys {
            if key.expose().len() < KEY_CHARS_MIN {
                return None;
            }
            forms.extend(forms_of(key.expose()));
        }
        let longest = forms.iter().map(|form| form.len()).max()?;
        Some(Self { forms, longest })
    }

    fn found(&self, bytes: &[u8]) -> Vec<Range<usize>> {
        let mut found = Vec::new();
        for form in &self.forms {
            let first = form[0];
            for at in 0..(bytes.len() + 1).saturating_sub(form.len()) {
                if bytes[at] == first && bytes[at..].starts_with(form) {
                    found.push(at..at + form.len());
                }
            }
        }
        found
    }

    pub(super) fn finds(&self, text: &str) -> bool {
        !self.found(text.as_bytes()).is_empty()
    }

    /// Passes a reply's body on with every key in it covered, as many bytes as it had. A line
    /// goes out once it ends, so an event is never held back and how long one waits tells
    /// nothing of a key. Inputs: the body, the harness's connection and the most bytes
    /// passed on.
    pub(super) fn pour(&self, body: &mut impl Read, to: &mut impl Write, most: usize) {
        let mut chunk = Zeroizing::new(vec![0_u8; 16 * 1024]);
        let mut waiting = Zeroizing::new(Vec::new());
        let mut left = most;
        while let Ok(count) = body.read(&mut chunk) {
            let count = count.min(left);
            left -= count;
            waiting.extend_from_slice(&chunk[..count]);
            let found = self.found(&waiting);
            let ready = match count {
                0 => waiting.len(),
                _ => self.ready(&waiting, &found),
            };
            let rest = Zeroizing::new(waiting.split_off(ready));
            for each in found.into_iter().filter(|each| each.end <= ready) {
                waiting[each].fill(COVER);
            }
            let sent = to.write_all(&waiting).and_then(|()| to.flush());
            if sent.is_err() || count == 0 {
                return;
            }
            waiting = rest;
        }
    }

    /// How many of the waiting bytes can go out: all whole lines, or of one too long to wait
    /// for, all but the end a key could still be growing in.
    fn ready(&self, waiting: &[u8], found: &[Range<usize>]) -> usize {
        let ended = waiting
            .iter()
            .rposition(|byte| matches!(byte, b'\n' | b'\r'));
        let whole = ended.map_or(0, |at| at + 1);
        if waiting.len() - whole <= LINE_WAITS_MAX {
            return whole;
        }
        let mut cut = waiting.len() - (self.longest - 1);
        while let Some(across) = found.iter().find(|each| each.start < cut && cut < each.end) {
            cut = across.start;
        }
        assert!(cut >= whole);
        cut
    }
}
