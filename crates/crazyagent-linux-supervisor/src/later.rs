use crate::rules::{Held, Node, folded, folded_parts};
use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};

/// Tells whether a name begins as a held beginning does, in any letter case. Inputs: the name and
/// the beginning. Output: true also for every name with a byte outside ASCII, which a case-folding
/// folder can read as a held one and which git never makes.
fn begins(name: &OsStr, beginning: &OsStr) -> bool {
    let lower = |name: &OsStr| name.as_encoded_bytes().to_ascii_lowercase();
    !name.is_ascii() || lower(name).starts_with(&lower(beginning))
}

/// Tells whether two names are one to a folder that ignores letter case, the long s and the Kelvin
/// sign included.
fn alike(name: &OsStr, held: &OsStr) -> bool {
    let plain = |name: &OsStr| {
        folded(name)
            .replace('\u{17f}', "s")
            .replace('\u{212a}', "k")
    };
    plain(name) == plain(held)
}

/// The folder and the last name of a held shape. Output: none for a path with neither.
fn split(shape: &Path) -> Option<(&Path, &OsStr)> {
    shape.parent().zip(shape.file_name())
}

/// The names that lead from a folder down to an entry, by their paths. Inputs: the folder and the
/// entry's real path. Output: the names from the top, or none for an entry not below the folder.
pub(crate) fn below<'a>(folder: &Path, real: &'a Path) -> Option<Vec<&'a OsStr>> {
    let (above, parts) = (folded_parts(folder)?, folded_parts(real)?);
    let names = real.components().skip(1 + above.len());
    parts
        .starts_with(&above)
        .then(|| names.map(|name| name.as_os_str()).collect())
}

/// The names that lead from a folder down to an entry, by what the kernel knows of the folders the
/// entry was reached through, whatever path they have. Inputs: the folder's node, the nodes of the
/// entry's folder and of each one above, nearest first, and the entry's real path. Output: as
/// [`below`].
pub(crate) fn reached<'a>(folder: Node, chain: &[Node], real: &'a Path) -> Option<Vec<&'a OsStr>> {
    let steps = chain.iter().position(|node| *node == folder)? + 1;
    let names: Option<Vec<&OsStr>> = real.ancestors().take(steps).map(Path::file_name).collect();
    names.filter(|names| names.len() == steps).map(|mut names| {
        names.reverse();
        names
    })
}

/// Tells whether an entry has, or lies below, a name that begins as a held one does, and is not at
/// or below a freed name there. Inputs: the held places and the names from a folder down to the
/// entry.
pub(crate) fn begun<'a>(held: &Held, names: impl Fn(&Path) -> Option<Vec<&'a OsStr>>) -> bool {
    held.begun
        .iter()
        .filter_map(|shape| split(shape))
        .any(|(folder, beginning)| {
            let Some(names) = names(folder) else {
                return false;
            };
            let Some(first) = names.first() else {
                return false;
            };
            let freed = held.freed.iter().any(|freed| {
                let at = split(freed).and_then(|(above, name)| Some((split(above)?, name)));
                at.is_some_and(|((place, start), name)| {
                    let spelled = first
                        .as_encoded_bytes()
                        .starts_with(start.as_encoded_bytes());
                    place == folder && spelled && names.get(1) == Some(&name)
                })
            });
            begins(first, beginning) && !freed
        })
}

/// Tells whether an entry is a fixed place, a fixed folder or directly in one. Inputs: as [`begun`].
pub(crate) fn fixed<'a>(held: &Held, names: impl Fn(&Path) -> Option<Vec<&'a OsStr>>) -> bool {
    let at = |shape: &PathBuf, most: usize| {
        let named = split(shape).and_then(|(folder, name)| Some((names(folder)?, name)));
        named
            .is_some_and(|(names, name)| (1..=most).contains(&names.len()) && alike(names[0], name))
    };
    held.fixed.iter().any(|shape| at(shape, 1)) || held.fixed_in.iter().any(|shape| at(shape, 2))
}

/// The places [`Held`] names by a shape, each with the folder its names are looked for in.
pub(crate) fn shapes(held: &Held) -> impl Iterator<Item = &PathBuf> {
    held.begun.iter().chain(&held.fixed).chain(&held.fixed_in)
}

/// Takes the node of the folder of each held shape. Inputs: the held places and a stat that follows
/// no link, giving none for a path that is not there. Output: the folders with their nodes, or an
/// error for a shape that is no absolute plain path or whose folder is not there, for a beginning
/// with a byte outside ASCII and for a freed name under no held beginning.
pub(crate) fn folders(
    held: &Held,
    stat: impl Fn(&Path) -> io::Result<Option<Node>>,
) -> io::Result<Vec<(PathBuf, Node)>> {
    let refused = || io::Error::from(io::ErrorKind::InvalidInput);
    let mut folders = Vec::new();
    for shape in shapes(held) {
        let (folder, _) = split(shape).ok_or_else(refused)?;
        folded_parts(shape).ok_or_else(refused)?;
        folders.push((
            folder.to_path_buf(),
            stat(folder)?.ok_or(io::ErrorKind::NotFound)?,
        ));
    }
    let plain = |shape: &PathBuf| shape.file_name().is_some_and(OsStr::is_ascii);
    let under = |freed: &PathBuf| {
        let above = freed.parent().and_then(split);
        above.is_some_and(|(place, start)| {
            let mut all = held.begun.iter().filter_map(|shape| split(shape));
            all.any(|(folder, beginning)| {
                place == folder
                    && start
                        .as_encoded_bytes()
                        .starts_with(beginning.as_encoded_bytes())
            })
        })
    };
    if !held.begun.iter().all(plain) || !held.freed.iter().all(under) {
        return Err(refused());
    }
    folders.sort();
    folders.dedup();
    Ok(folders)
}
