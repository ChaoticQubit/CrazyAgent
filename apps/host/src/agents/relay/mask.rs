use super::written::{WRITTEN_BYTES_MAX, overlong, written};
use kernel_security::secret::{SecretString, Zeroizing};
use std::io::{Read, Write};
use std::ops::Range;

/// The fewest characters of a key whose cover in a reply does not give it away to guesses.
pub(crate) const KEY_CHARS_MIN: usize = 16;
/// The most bytes of one line that wait for its end.
const LINE_WAITS_MAX: usize = 64 * 1024;
const COVER: u8 = b'*';

/// Covers a server's keys in what it answers. A key is found however each of its characters
/// is written: as it is, as JSON escapes it, percent-encoded, or as HTML names or numbers
/// it. One written through two of these at once, in another encoding such as base64, or in
/// pieces, is not.
pub(super) struct Mask {
    keys: Vec<Zeroizing<Vec<u8>>>,
    longest: usize,
}

impl Mask {
    /// The mask of some keys. Output: it, or none when one of them is short enough to be
    /// guessed by what is covered.
    pub(super) fn of<'a>(keys: impl Iterator<Item = &'a SecretString>) -> Option<Self> {
        let mut kept = Vec::new();
        for key in keys {
            if key.expose().len() < KEY_CHARS_MIN {
                return None;
            }
            kept.push(Zeroizing::new(key.expose().as_bytes().to_vec()));
        }
        let longest = kept.iter().map(|key| key.len()).max()? * WRITTEN_BYTES_MAX;
        assert!(longest < LINE_WAITS_MAX);
        Some(Self {
            keys: kept,
            longest,
        })
    }

    fn found(&self, bytes: &[u8]) -> Vec<Range<usize>> {
        let mut found = Vec::new();
        for key in &self.keys {
            written(key, bytes, &mut found);
        }
        overlong(bytes, &mut found);
        found
    }

    pub(super) fn finds(&self, text: &str) -> bool {
        !self.found(text.as_bytes()).is_empty()
    }

    /// Passes a reply's body on with every key in it covered, as many bytes as it had. A line
    /// goes out once it ends, so an event is never held back and how long one waits tells
    /// nothing of a key. A body cut at the limit has its last bytes covered, as they may be
    /// the start of a key. Inputs: the body, the harness's connection and the most bytes
    /// passed on.
    pub(super) fn pour(&self, body: &mut impl Read, to: &mut impl Write, most: usize) {
        let mut chunk = Zeroizing::new(vec![0_u8; 16 * 1024]);
        let mut waiting = Zeroizing::new(Vec::new());
        let mut left = most;
        let mut carried = 0;
        while let Ok(count) = body.read(&mut chunk) {
            let count = count.min(left);
            left -= count;
            waiting.extend_from_slice(&chunk[..count]);
            let over = count == 0 || left == 0;
            let grown = chunk[..count].iter().any(|byte| b"\n\r".contains(byte));
            if !over && !grown && waiting.len() <= LINE_WAITS_MAX {
                continue;
            }
            let ready = match over {
                true => waiting.len(),
                false => self.ready(&waiting),
            };
            let mut found = self.found(&waiting);
            let rest = Zeroizing::new(waiting.split_off(ready));
            carried = cover(&mut waiting, &mut found, carried);
            if left == 0 {
                let unsure = waiting.len().saturating_sub(self.longest - 1);
                waiting[unsure..].fill(COVER);
            }
            let sent = to.write_all(&waiting).and_then(|()| to.flush());
            if sent.is_err() || over {
                return;
            }
            waiting = rest;
        }
    }

    /// How many of the waiting bytes can go out: all whole lines, or of one too long to wait
    /// for, all but the end a key could still be growing in.
    fn ready(&self, waiting: &[u8]) -> usize {
        let ended = waiting
            .iter()
            .rposition(|byte| matches!(byte, b'\n' | b'\r'));
        let whole = ended.map_or(0, |at| at + 1);
        if waiting.len() - whole <= LINE_WAITS_MAX {
            return whole;
        }
        let cut = waiting.len() - (self.longest - 1);
        assert!(cut >= whole);
        cut
    }
}

/// Covers the bytes about to go out: the first `carried`, which end a key found before, and
/// every place found that begins in them. Output: how many of the bytes after them still end
/// one of those.
fn cover(going: &mut [u8], found: &mut [Range<usize>], carried: usize) -> usize {
    let length = going.len();
    going[..carried.min(length)].fill(COVER);
    found.sort_unstable_by_key(|each| each.start);
    let mut covered = carried;
    for each in found.iter().take_while(|each| each.start < length) {
        let from = each.start.max(covered).min(length);
        going[from..each.end.clamp(from, length)].fill(COVER);
        covered = covered.max(each.end);
    }
    covered.saturating_sub(length)
}
