use std::path::{Path, PathBuf};

/// What a place is to the path whose resolution comes to it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Part {
    /// A folder the resolution only goes through.
    Passed,
    /// A link it follows or a folder a `..` leaves.
    Turned,
    /// Where it ends, or a part that is not there, which whoever can write there can make.
    Reached,
}

/// One place a path's resolution comes to, named where it really sits.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Step {
    pub at: PathBuf,
    pub part: Part,
}

/// The most links one chain may pass through, the bound Linux puts on one lookup.
#[cfg(unix)]
const LINK_HOPS_MAX: usize = 40;

/// Every link a path's resolution passes through, file and folder links alike, and every
/// real folder a `..` in it leaves, each named where it really sits, in the order the
/// resolution meets them, so a chain is judged by every place an agent could move it from,
/// not only by its two ends. Reads at most [`LINK_HOPS_MAX`] links. Input:
/// an absolute path. Output: those places, or none when the path does not resolve within
/// that bound.
#[cfg(unix)]
pub fn link_hops(path: &Path) -> Option<Vec<PathBuf>> {
    let turned = walked(path, false)?.into_iter();
    let turned = turned.filter(|step| step.part == Part::Turned);
    Some(turned.map(|step| step.at).collect())
}

/// Every place a path's resolution comes to. The walk goes on past a part that is not there,
/// each part after it named where it would sit. Reads at most [`LINK_HOPS_MAX`] links. Input:
/// an absolute path. Output: the places in order, or none past that bound or when one cannot
/// be read.
#[cfg(unix)]
pub fn steps(path: &Path) -> Option<Vec<Step>> {
    walked(path, true)
}

/// Walks a path's resolution. Inputs: the absolute path and whether the walk goes on past a
/// part that is not there. Output: each place, or none for a walk that does not end.
#[cfg(unix)]
fn walked(path: &Path, past_missing: bool) -> Option<Vec<Step>> {
    use std::io::ErrorKind::{InvalidFilename, NotADirectory, NotFound};
    use std::path::Component;
    assert!(path.is_absolute());
    let queue = |pending: &mut Vec<PathBuf>, from: &Path| {
        for part in from.components().rev() {
            match part {
                Component::Normal(name) => pending.push(PathBuf::from(name)),
                Component::ParentDir => pending.push(PathBuf::from("..")),
                Component::RootDir | Component::CurDir | Component::Prefix(_) => {}
            }
        }
    };
    let mut pending = Vec::new();
    queue(&mut pending, path);
    let mut at = PathBuf::from("/");
    let mut steps: Vec<Step> = Vec::new();
    let mut links = 0;
    while let Some(part) = pending.pop() {
        if part.as_os_str() == ".." {
            if at.parent().is_some() {
                steps.push(Step {
                    at: at.clone(),
                    part: Part::Turned,
                });
            }
            at.pop();
            continue;
        }
        let next = at.join(&part);
        let part = match std::fs::symlink_metadata(&next) {
            Ok(found) if found.file_type().is_symlink() => Part::Turned,
            Ok(_) if pending.is_empty() => Part::Reached,
            Ok(_) => Part::Passed,
            Err(error) => {
                let missing = [NotFound, NotADirectory, InvalidFilename].contains(&error.kind());
                if !(past_missing && missing) {
                    return None;
                }
                Part::Reached
            }
        };
        steps.push(Step {
            at: next.clone(),
            part,
        });
        if part != Part::Turned {
            at = next;
            continue;
        }
        if links == LINK_HOPS_MAX {
            return None;
        }
        links += 1;
        let target = std::fs::read_link(&next).ok()?;
        if target.is_absolute() {
            at = PathBuf::from("/");
        }
        queue(&mut pending, &target);
    }
    assert!(links <= LINK_HOPS_MAX);
    assert!(steps.len() >= links);
    Some(steps)
}

/// Reads no links off Unix, where the checks rest on the two ends of a chain as before.
/// Input: the path, unused. Output: no links.
#[cfg(not(unix))]
pub fn link_hops(_path: &Path) -> Option<Vec<PathBuf>> {
    Some(Vec::new())
}

/// Names no places off Unix, as [`link_hops`] does. Input: the path, unused. Output: no
/// places.
#[cfg(not(unix))]
pub fn steps(_path: &Path) -> Option<Vec<Step>> {
    Some(Vec::new())
}
