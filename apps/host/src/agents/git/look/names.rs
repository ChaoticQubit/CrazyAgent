use super::{INDEX, Part, SHARED};

/// The kind of an entry that is a link to a commit of another repository.
const LINK: u32 = 0o160_000;

/// The bytes of an index before its first entry, and those of an entry before its object.
const HEADER: usize = 12;
const STAT: usize = 40;
/// Where the kind of an entry is in it.
const MODE: usize = 24;

/// One path an index holds.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Name {
    pub(super) path: Vec<u8>,
    /// Whether it is a link to a commit of another repository.
    pub(super) is_link: bool,
}

impl Name {
    /// The bytes it takes.
    pub(super) fn bytes(&self) -> usize {
        size_of::<Self>() + self.path.len()
    }
}

fn word(bytes: &[u8], at: usize) -> Option<u32> {
    let word = bytes.get(at..at.checked_add(4)?)?;
    Some(u32::from_be_bytes(word.try_into().ok()?))
}

fn long(bytes: &[u8], at: usize) -> Option<u64> {
    let long = bytes.get(at..at.checked_add(8)?)?;
    Some(u64::from_be_bytes(long.try_into().ok()?))
}

/// How many bytes of the name before it a name of the fourth version leaves out. Inputs: the index and
/// where the number begins. Output: it and where it ends.
fn left_out(index: &[u8], mut at: usize) -> Option<(usize, usize)> {
    let mut byte = *index.get(at)?;
    let mut number = usize::from(byte & 0x7f);
    while byte & 0x80 != 0 {
        at += 1;
        byte = *index.get(at)?;
        number = number.checked_add(1)?.checked_mul(0x80)? | usize::from(byte & 0x7f);
    }
    Some((number, at + 1))
}

/// What the file of an index says of its entries, without the times and the numbers of their files on
/// the disk, which git writes anew whenever it looks at a file. Inputs: its bytes and the bytes an
/// object id takes. Output: that, none for an index that shares entries or cannot be read.
pub(super) fn without_times(index: &[u8], id: usize) -> Option<Vec<u8>> {
    let mut said = Vec::with_capacity(index.len());
    let (_, rest) = entries_with(index, id, |entry| {
        said.extend_from_slice(&entry[MODE..MODE + 4]);
        said.extend_from_slice(&entry[STAT..]);
    })?;
    shared(rest, id).is_none().then_some(said)
}

/// The entries of the file of an index in their order. Inputs: its bytes and the bytes an object id
/// takes. Output: the names, empty for an entry that takes the place of a shared one, and what comes
/// after the entries.
fn entries(index: &[u8], id: usize) -> Option<(Vec<Name>, &[u8])> {
    entries_with(index, id, |_| {})
}

/// [`entries`], with what is given the bytes of each entry.
fn entries_with(
    index: &[u8],
    id: usize,
    mut each: impl FnMut(&[u8]),
) -> Option<(Vec<Name>, &[u8])> {
    let version = word(index, 4)?;
    if !index.starts_with(b"DIRC") || !(2..=4).contains(&version) {
        return None;
    }
    let mut names: Vec<Name> = Vec::new();
    let mut at = HEADER;
    for _ in 0..word(index, 8)? {
        let mode = word(index, at + MODE)?;
        let flags = at + STAT + id;
        let longer = version > 2 && index.get(flags)? & 0x40 != 0;
        let mut start = flags + if longer { 4 } else { 2 };
        let mut path = Vec::new();
        if version == 4 {
            let (less, next) = left_out(index, start)?;
            let last = names.last().map_or(&[][..], |name| &name.path);
            path.extend_from_slice(&last[..last.len().checked_sub(less)?]);
            start = next;
        }
        let rest = index.get(start..)?;
        let length = rest.iter().position(|byte| *byte == 0)?;
        path.extend_from_slice(&rest[..length]);
        let end = start + length;
        each(&index[at..end + 1]);
        at = match version {
            4 => end + 1,
            _ => at + ((end - at) / 8 + 1) * 8,
        };
        let is_link = mode == LINK;
        names.push(Name { path, is_link });
    }
    Some((names, index.get(at..)?))
}

/// What an index says of the shared file it leaves entries to, none when it names all of them.
/// Inputs: what comes after its entries and the bytes an object id takes.
fn shared(mut rest: &[u8], id: usize) -> Option<&[u8]> {
    while rest.len() > id {
        let end = usize::try_from(word(rest, 4)?).ok()?.checked_add(8)?;
        if rest.starts_with(b"link") {
            return rest.get(8..end);
        }
        rest = rest.get(end..)?;
    }
    None
}

/// Which entries of a shared file an index has no more. Inputs: the list of them as the index has it
/// and how many entries that file has.
fn gone(list: &[u8], count: usize) -> Option<Vec<bool>> {
    let mut gone = vec![false; count];
    let mut set = |bit: u64| {
        let entry = usize::try_from(bit).ok().and_then(|bit| gone.get_mut(bit));
        entry.map(|entry| *entry = true).is_some()
    };
    let words = usize::try_from(word(list, 4)?).ok()?;
    let (mut at, end) = (8, words.checked_mul(8)?.checked_add(8)?);
    let mut bit = 0_u64;
    while at < end {
        let marker = long(list, at)?;
        at += 8;
        let run = (marker >> 1 & 0xffff_ffff) * 64;
        if marker & 1 == 1 {
            let _all = (bit..bit + run).all(&mut set);
        }
        bit += run;
        for _ in 0..marker >> 33 {
            let literal = long(list, at)?;
            at += 8;
            for of in (0..64).filter(|of| literal >> of & 1 == 1) {
                set(bit + of);
            }
            bit += 64;
        }
    }
    Some(gone)
}

/// The paths an index holds, sorted, each once. Inputs: its files and the bytes an object id takes.
/// Output: them, none for an index that does not name them all or that cannot be read.
pub(super) fn held(parts: &[Part], id: usize) -> Option<Vec<Name>> {
    let names = listed(parts, id)?;
    let all = names.iter().all(|name| !name.path.ends_with(b"/"));
    all.then_some(names)
}

/// The entries of an index, sorted, each once. Inputs: its files and the bytes an object id takes.
/// Output: them, one that stands for a folder of files not on the disk with a slash at its end, or
/// none for an index that cannot be read.
pub(super) fn listed(parts: &[Part], id: usize) -> Option<Vec<Name>> {
    let file = |name: &[u8]| parts.iter().find(|part| part.name == name);
    let Some(index) = file(INDEX) else {
        return Some(Vec::new());
    };
    let (mut names, rest) = entries(&index.bytes, id)?;
    if let Some(link) = shared(rest, id) {
        let (of, list) = link.split_at_checked(id)?;
        let hex: String = of.iter().map(|byte| format!("{byte:02x}")).collect();
        let base = file(&[SHARED, hex.as_bytes()].concat())?;
        let (base, _) = entries(&base.bytes, id)?;
        let gone = match list.is_empty() {
            true => vec![false; base.len()],
            false => gone(list, base.len())?,
        };
        names.retain(|name| !name.path.is_empty());
        let left = base.into_iter().zip(gone).filter(|(_, gone)| !gone);
        names.extend(left.map(|(name, _)| name));
    }
    names.sort();
    names.dedup();
    let named = names.iter().all(|name| !name.path.is_empty());
    named.then_some(names)
}

#[cfg(test)]
#[path = "names_tests.rs"]
mod tests;
