use std::collections::BTreeSet;

use kernel_storage::folder::folders_of;
use landing::PATH_BYTES_MAX;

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
    /// The id of the commit of another repository it is a link to, none for what is no link.
    pub(super) link: Option<Vec<u8>>,
}

impl Name {
    /// The bytes it takes.
    pub(super) fn bytes(&self) -> usize {
        size_of::<Self>() + self.path.len() + self.link.as_ref().map_or(0, Vec::len)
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
/// object id takes. Output: that, none for an index that shares entries, that cannot be read or that
/// holds a name longer than [`PATH_BYTES_MAX`].
pub(super) fn without_times(index: &[u8], id: usize) -> Option<Vec<u8>> {
    let mut said = Vec::with_capacity(index.len());
    let rest = walk(index, id, |entry, _, _| {
        said.extend_from_slice(&entry[MODE..MODE + 4]);
        said.extend_from_slice(&entry[STAT..]);
        Some(())
    })?;
    shared(rest, id).is_none().then_some(said)
}

/// The entries of the file of an index in their order. Inputs: its bytes, the bytes an object id takes
/// and the bytes the names may still take, which theirs are taken from. Output: the names, empty for an
/// entry that takes the place of a shared one, and what comes after the entries, none once they would
/// take more.
fn entries<'a>(index: &'a [u8], id: usize, left: &mut usize) -> Option<(Vec<Name>, &'a [u8])> {
    let mut names = Vec::new();
    let rest = walk(index, id, |entry, mode, path| {
        let link = (mode == LINK).then(|| entry[STAT..STAT + id].to_vec());
        let path = path.to_vec();
        let name = Name { path, link };
        *left = left.checked_sub(name.bytes())?;
        names.push(name);
        Some(())
    })?;
    Some((names, rest))
}

/// Gives each entry of the file of an index in its order. Inputs: its bytes, the bytes an object id
/// takes and what is given the bytes of an entry, its kind and its name, and stops the walk with none.
/// Output: what comes after the entries, none also for a name longer than [`PATH_BYTES_MAX`].
fn walk(
    index: &[u8],
    id: usize,
    mut each: impl FnMut(&[u8], u32, &[u8]) -> Option<()>,
) -> Option<&[u8]> {
    let version = word(index, 4)?;
    if !index.starts_with(b"DIRC") || !(2..=4).contains(&version) {
        return None;
    }
    let mut path = Vec::new();
    let mut at = HEADER;
    for _ in 0..word(index, 8)? {
        let mode = word(index, at + MODE)?;
        let flags = at + STAT + id;
        let longer = version > 2 && index.get(flags)? & 0x40 != 0;
        let mut start = flags + if longer { 4 } else { 2 };
        if version == 4 {
            let (less, next) = left_out(index, start)?;
            path.truncate(path.len().checked_sub(less)?);
            start = next;
        } else {
            path.clear();
        }
        let rest = index.get(start..)?;
        let length = rest.iter().position(|byte| *byte == 0)?;
        if path.len() + length > PATH_BYTES_MAX {
            return None;
        }
        path.extend_from_slice(&rest[..length]);
        let end = start + length;
        each(&index[at..end + 1], mode, &path)?;
        at = match version {
            4 => end + 1,
            _ => at + ((end - at) / 8 + 1) * 8,
        };
    }
    index.get(at..)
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

/// Whether an entry of an index is one a caller looks for. Inputs: the files of the index, the bytes an
/// object id takes and what tells it from the bytes of an entry and its name, which is empty for an
/// entry that takes the place of a shared one. Output: that, also for a shared file no entry is left to,
/// or none for an index that cannot be read.
fn any(parts: &[Part], id: usize, is: impl Fn(&[u8], &[u8]) -> bool) -> Option<bool> {
    let mut found = false;
    for part in parts.iter().filter(|part| part.is_index()) {
        walk(&part.bytes, id, |entry, _, path| {
            found |= is(entry, path);
            Some(())
        })?;
    }
    Some(found)
}

/// Whether git is told of a file of an index not to look at it, as for one outside a sparse checkout or
/// one that is taken to be unchanged. Inputs and output: as [`any`].
pub(super) fn is_marked(parts: &[Part], id: usize) -> Option<bool> {
    const UNCHANGED: u8 = 0x80;
    const LONGER: u8 = 0x40;
    const SKIPPED: u8 = 0x40;
    let flags = STAT + id;
    any(parts, id, |entry, _| {
        entry[flags] & UNCHANGED != 0
            || entry[flags] & LONGER != 0 && entry[flags + 2] & SKIPPED != 0
    })
}

/// Whether an index holds the same links, to the same commits, as another one. Inputs: the files and
/// the names of each, and the bytes an object id takes. Output: that, no also where an entry takes the
/// place of a shared one while there is a link, since the names do not tell which, or none for an index
/// that cannot be read.
pub(super) fn links_alike(
    one: (&[Part], &[Name]),
    other: (&[Part], &[Name]),
    id: usize,
) -> Option<bool> {
    for (parts, _) in [one, other] {
        let replaces = any(parts, id, |_, path| path.is_empty())?;
        if replaces && any(parts, id, |entry, _| word(entry, MODE) == Some(LINK))? {
            return Some(false);
        }
    }
    let is_link = |name: &&Name| name.link.is_some();
    let (one, other) = (one.1.iter(), other.1.iter());
    Some(one.filter(is_link).eq(other.filter(is_link)))
}

/// Whether an index holds an object for a file of some name in any folder. Inputs: the files of the
/// index, the object and the name. Output: as [`any`].
pub(super) fn holds(parts: &[Part], object: &str, name: &[u8]) -> Option<bool> {
    let id = object.len() / 2;
    any(parts, id, |entry, path| {
        let is_named = path.rsplit(|byte| *byte == b'/').next() == Some(name);
        is_named && hex(&entry[STAT..STAT + id]) == object
    })
}

fn hex(id: &[u8]) -> String {
    id.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The most bytes the names decoded for one reading of a copy take together.
pub(super) const NAMES_BYTES_MAX: usize = 512 << 20;

/// Adds the folders some names are in. A folder that a name shares with the one before it is not
/// looked up again, so names in their order give each folder once. Inputs: what they are added to, the
/// names and the bytes the folders may still take, which those of each one looked up are taken from.
/// Output: none once they would take more, with no further folder added.
pub(super) fn add_folders(
    folders: &mut BTreeSet<Vec<u8>>,
    names: &[Name],
    left: &mut usize,
) -> Option<()> {
    let mut last: &[u8] = &[];
    for name in names {
        let pairs = last.iter().zip(&name.path);
        let same = pairs.take_while(|(one, other)| one == other).count();
        last = &name.path;
        for folder in folders_of(&name.path).filter(|folder| folder.len() >= same) {
            *left = left.checked_sub(size_of::<Vec<u8>>() + folder.len())?;
            if !folders.contains(folder) {
                folders.insert(folder.to_vec());
            }
        }
    }
    Some(())
}

/// The paths an index holds, sorted, each once. Inputs: as [`listed`]. Output: them, none for an index
/// that does not name them all or that [`listed`] gives none for.
pub(super) fn held(parts: &[Part], id: usize, left: &mut usize) -> Option<Vec<Name>> {
    let names = listed(parts, id, left)?;
    let all = names.iter().all(|name| !name.path.ends_with(b"/"));
    all.then_some(names)
}

/// The entries of an index, sorted, each once. Inputs: its files, the bytes an object id takes and the
/// bytes the names may still take, which those of the index and of its shared file are taken from.
/// Output: them, one that stands for a folder of files not on the disk with a slash at its end, or
/// none for an index that cannot be read, whose names would take more or with a name longer than
/// [`PATH_BYTES_MAX`].
pub(super) fn listed(parts: &[Part], id: usize, left: &mut usize) -> Option<Vec<Name>> {
    let file = |name: &[u8]| parts.iter().find(|part| part.name == name);
    let Some(index) = file(INDEX) else {
        return Some(Vec::new());
    };
    let (mut names, rest) = entries(&index.bytes, id, left)?;
    if let Some(link) = shared(rest, id) {
        let (of, list) = link.split_at_checked(id)?;
        let base = file(&[SHARED, hex(of).as_bytes()].concat())?;
        let (base, _) = entries(&base.bytes, id, left)?;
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
