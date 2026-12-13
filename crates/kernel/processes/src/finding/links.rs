use std::path::{Path, PathBuf};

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
    let mut hops = Vec::new();
    let mut links = 0;
    while let Some(part) = pending.pop() {
        if part.as_os_str() == ".." {
            if at.parent().is_some() {
                hops.push(at.clone());
            }
            at.pop();
            continue;
        }
        let next = at.join(&part);
        let kind = std::fs::symlink_metadata(&next).ok()?.file_type();
        if !kind.is_symlink() {
            at = next;
            continue;
        }
        if links == LINK_HOPS_MAX {
            return None;
        }
        links += 1;
        let target = std::fs::read_link(&next).ok()?;
        hops.push(next);
        if target.is_absolute() {
            at = PathBuf::from("/");
        }
        queue(&mut pending, &target);
    }
    assert!(links <= LINK_HOPS_MAX);
    assert!(hops.len() >= links);
    Some(hops)
}

/// Reads no links off Unix, where the checks rest on the two ends of a chain as before.
/// Input: the path, unused. Output: no links.
#[cfg(not(unix))]
pub fn link_hops(_path: &Path) -> Option<Vec<PathBuf>> {
    Some(Vec::new())
}
