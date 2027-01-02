//! What the owner has for packaged programs on a path, where the list on it lets them do less: a guard narrows
//! their allows, takes some off, and makes entries of the path's own of what it inherited.
use crate::dacl::{ACL_HEADER_BYTES, INHERITED, explicit, list_from, package, spans, specific};

const ALLOWED: u8 = 0;
const PASSES_ON: u8 = 0x03;
const NO_PROPAGATE: u8 = 0x04;
const INHERIT_ONLY: u8 = 0x08;
const MASK_AT: usize = 4;
const SID_AT: usize = 8;

/// Entries of a list as bytes, in order.
pub type Entries = Vec<Vec<u8>>;

/// The entries of a list, or why it is malformed.
fn all(list: &[u8]) -> Result<Entries, &'static str> {
    let bytes = spans(list)?
        .into_iter()
        .map(|span| list[span.range].to_vec());
    Ok(bytes.collect())
}

/// Whether an entry lets a packaged program in: a container, all of them or those with a capability.
fn lets_in(entry: &[u8]) -> bool {
    entry[0] == ALLOWED && package(&entry[SID_AT..])
}

const fn inherited(entry: &[u8]) -> bool {
    entry[1] & INHERITED != 0
}

fn mask(entry: &[u8]) -> u32 {
    let bytes = entry[MASK_AT..SID_AT].try_into();
    specific(u32::from_le_bytes(bytes.expect("a mask is four bytes")))
}

/// Whether one package's allow may be what a guard left of another: it is for the same one and gives it nothing
/// more, on the path and below it.
fn left_of(part: &[u8], whole: &[u8]) -> bool {
    let (part_flags, whole_flags) = (part[1], whole[1]);
    let here = part_flags & INHERIT_ONLY != 0 || whole_flags & INHERIT_ONLY == 0;
    let passed = part_flags & PASSES_ON;
    let below = passed & !whole_flags == 0
        && (passed == 0 || whole_flags & NO_PROPAGATE <= part_flags & NO_PROPAGATE);
    part[SID_AT..] == whole[SID_AT..] && mask(part) & !mask(whole) == 0 && here && below
}

/// The packages' allows of a list, as [`packages`] gives them.
pub fn of(list: &[u8]) -> Result<Entries, &'static str> {
    let mut entries = all(list)?;
    entries.retain(|entry| lets_in(entry));
    Ok(entries)
}

/// The packages' allows the owner has on a path, by the list that is there now. What the owner saw of an allow and
/// took away is gone, and what came since is the owner's; of what no guard showed the owner all stays, unless the
/// list has nothing at all of the one before, which is a list the owner made anew. Inputs: the saved list with the
/// allows as the owner had them, the lists the boundary wrote or found there, of which the nearest counts, and the
/// list now. Output: the allows, those the path inherited before it was cut with the flag that says so, or why a
/// list is malformed.
pub fn packages(saved: &[u8], written: &[&[u8]], list: &[u8]) -> Result<Entries, &'static str> {
    let own = |list: &[u8]| all(&explicit(list)?);
    let found = own(list)?;
    let apart = |known: &Entries| {
        let gone = known.iter().filter(|entry| !found.contains(entry)).count();
        gone + found.iter().filter(|entry| !known.contains(entry)).count()
    };
    let written: Result<Vec<Entries>, _> = written.iter().map(|list| own(list)).collect();
    let known = written?.into_iter().min_by_key(apart).unwrap_or_default();
    let mut came: Entries = found
        .iter()
        .filter(|entry| lets_in(entry))
        .cloned()
        .collect();
    if !known.is_empty() && !known.iter().any(|entry| found.contains(entry)) {
        return Ok(came);
    }
    let stays = |whole: &Vec<u8>| {
        let mut shown = known
            .iter()
            .filter(|part| lets_in(part) && left_of(part, whole));
        found.contains(whole) || shown.all(|part| found.contains(part))
    };
    let (mut kept, gone): (Entries, Entries) = of(saved)?.into_iter().partition(stays);
    came.retain(|entry| {
        let part = |of: &Entries| of.iter().any(|whole| left_of(entry, whole));
        !known.contains(entry) || (part(&gone) && !part(&kept))
    });
    for entry in came {
        if !kept.contains(&entry) {
            kept.push(entry);
        }
    }
    Ok(kept)
}

/// The allows for packaged programs that one list has and another one has not, those a list holds and those it lacks.
/// Inputs: the list, the one and the other. Output: both, or why one is malformed.
pub fn apart(list: &[u8], one: &[u8], other: &[u8]) -> Result<(Entries, Entries), &'static str> {
    let (here, other) = (of(list)?, of(other)?);
    let only = of(one)?.into_iter().filter(|entry| !other.contains(entry));
    Ok(only.partition(|entry| here.contains(entry)))
}

/// Whether one of some allows is an owner's, whole or as a guard left it, that a list does not hold whole. Inputs: the
/// allows, the owner's and the list. Output: the answer, or why the list is malformed.
pub fn lacks(gone: &Entries, owners: &Entries, list: &[u8]) -> Result<bool, &'static str> {
    let here = of(list)?;
    let mut lacking = owners.iter().filter(|whole| !here.contains(whole));
    Ok(lacking.any(|whole| gone.iter().any(|entry| left_of(entry, whole))))
}

/// Whether a list holds something a guard made that the path does not have without one. Inputs: the list the guard
/// left, the saved list and the list now. Output: the answer, or why one is malformed.
pub fn tells(guarded: &[u8], saved: &[u8], list: &[u8]) -> Result<bool, &'static str> {
    let [made, own, now] =
        [guarded, saved, list].map(|list| explicit(list).and_then(|own| all(&own)));
    let (made, own, now) = (made?, own?, now?);
    Ok(made
        .iter()
        .any(|entry| !own.contains(entry) && now.contains(entry)))
}

/// Whether the packages' allows among some entries are just those that are given, in whatever order.
fn same_allows(entries: &Entries, packages: &Entries) -> bool {
    let mut here = entries.iter().filter(|entry| lets_in(entry));
    here.all(|entry| packages.contains(entry)) && packages.iter().all(|one| entries.contains(one))
}

/// A list with the packages' allows as the owner has them in the place of what a guard left of them; every other entry
/// stays byte for byte and in order, and so does a list that has just those allows. Inputs: the list, the allows and
/// whether the path takes nothing from above, where what it inherited before is an entry of its own. Output: the list,
/// or why one is malformed or too long.
pub fn with_packages(list: &[u8], packages: &Entries, cut: bool) -> Result<Vec<u8>, &'static str> {
    let mut wanted = Entries::new();
    for entry in packages.iter().filter(|entry| cut || !inherited(entry)) {
        let mut entry = entry.clone();
        entry[1] &= !INHERITED;
        if !wanted.contains(&entry) {
            wanted.push(entry);
        }
    }
    let (above, own): (Entries, Entries) = all(list)?.into_iter().partition(|one| inherited(one));
    if same_allows(&own, &wanted) {
        return Ok(list.to_vec());
    }
    let mut entries = Entries::new();
    for entry in own {
        if lets_in(&entry) && packages.iter().any(|whole| left_of(&entry, whole)) {
            entries.append(&mut wanted);
        } else {
            entries.push(entry);
        }
    }
    entries.append(&mut wanted);
    entries.extend(above);
    list_from(&list[..ACL_HEADER_BYTES], &entries)
}

/// A list that holds the packages' allows as they are given, also those with the flag that says they were
/// inherited, and none of its own ones; every other entry stays where it is, and so does each of those allows that
/// is there. Output: the list, or why one is malformed or too long.
pub fn holding(list: &[u8], packages: &Entries) -> Result<Vec<u8>, &'static str> {
    let mut entries = all(list)?;
    entries.retain(|entry| !lets_in(entry) || packages.contains(entry));
    let fresh = packages.iter().filter(|one| !entries.contains(one));
    let (above, own): (Entries, Entries) = fresh.cloned().partition(|one| inherited(one));
    entries.extend(own);
    entries.extend(above);
    list_from(&list[..ACL_HEADER_BYTES], &entries)
}

/// The list of a path that a guard cut, with each package's allow that is not the owner's own one there told as
/// inherited, as it was before the cut. Inputs: the list and the allows [`packages`] gives. Output: the list, or why
/// it is malformed.
pub fn from_above(list: &[u8], packages: &Entries) -> Result<Vec<u8>, &'static str> {
    let mut entries = all(list)?;
    for entry in entries.iter_mut().filter(|entry| lets_in(entry)) {
        let mut own = packages.iter().filter(|whole| !inherited(whole));
        if !own.any(|whole| left_of(entry, whole)) {
            entry[1] |= INHERITED;
        }
    }
    list_from(&list[..ACL_HEADER_BYTES], &entries)
}
