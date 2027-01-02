#![forbid(unsafe_code)]

use crate::rules::{Held, HeldNodes, Node};
use rustix::fd::OwnedFd;
use rustix::fs::{CWD, Mode, OFlags};
use rustix::io::Errno;
use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

/// The most descriptors this process asks for, where its hard limit allows them.
const OPEN_MAX: u64 = 64 * 1024;

/// The descriptors kept free for the calls being answered and for all else this process opens.
pub(crate) const ROOM: u64 = 512;

/// Raises how many descriptors this process may hold, as far as its hard limit and [`OPEN_MAX`] go.
/// Output: the limit it had, which the harness is given back, and how many files may be pinned.
pub(crate) fn raised() -> io::Result<(Rlimit, usize)> {
    let before = getrlimit(Resource::Nofile);
    let most = before.maximum.unwrap_or(OPEN_MAX).min(OPEN_MAX);
    let current = before.current.unwrap_or(OPEN_MAX).max(most);
    if before.current.is_some_and(|had| had < current) {
        let raised = Rlimit {
            current: Some(current),
            maximum: before.maximum,
        };
        setrlimit(Resource::Nofile, raised)?;
    }
    let pinned = usize::try_from(current.saturating_sub(ROOM)).unwrap_or(usize::MAX);
    Ok((before, pinned))
}

/// Opens one path as itself, a link too, for its node alone. Output: none when it is not there.
fn opened(path: &Path) -> io::Result<Option<(Node, OwnedFd)>> {
    let flags = OFlags::PATH | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    match rustix::fs::openat(CWD, path, flags, Mode::empty()) {
        Ok(file) => {
            let stat = rustix::fs::fstat(&file)?;
            Ok(Some(((stat.st_dev, stat.st_ino), file)))
        }
        Err(Errno::NOENT) => Ok(None),
        Err(errno) => Err(errno.into()),
    }
}

/// Takes the nodes of the held places ([`HeldNodes::taken`]), each from a descriptor that is kept:
/// while it is open the disk gives the number of a held file to no other one, also once the file
/// was replaced. Inputs: the held places and how many files may be pinned, past which a place is
/// known by its number alone. Output: the nodes and the descriptors, which are to live as long.
pub(crate) fn taken(held: &Held, most: usize) -> io::Result<(HeldNodes, Vec<OwnedFd>)> {
    let paths = RefCell::new(BTreeMap::<PathBuf, Option<Node>>::new());
    let pins = RefCell::new(BTreeMap::<Node, OwnedFd>::new());
    let nodes = HeldNodes::taken(held, |path| {
        if let Some(known) = paths.borrow().get(path) {
            return Ok(*known);
        }
        let found = opened(path)?;
        let node = found.as_ref().map(|(node, _)| *node);
        if let Some((node, file)) = found
            && pins.borrow().len() < most
        {
            pins.borrow_mut().entry(node).or_insert(file);
        }
        paths.borrow_mut().insert(path.to_path_buf(), node);
        Ok(node)
    })?;
    Ok((nodes, pins.into_inner().into_values().collect()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::MetadataExt;

    /// How often a held file is replaced.
    const TIMES: usize = 200;

    /// A folder of a row's own, removed when it drops.
    struct Own(PathBuf);

    impl Own {
        fn new(name: &str) -> Self {
            let name = format!("crazyagent-pins-{name}-{}", std::process::id());
            let folder = std::env::temp_dir().canonicalize().unwrap().join(name);
            fs::create_dir(&folder).unwrap();
            Self(folder)
        }

        /// Replaces a file there by another many times. Output: how often the new one had this number.
        fn again(&self, number: u64) -> usize {
            let (file, next) = (self.0.join("file"), self.0.join("next"));
            let replaced = (0..TIMES).filter(|_| {
                fs::write(&next, "x").unwrap();
                fs::rename(&next, &file).unwrap();
                fs::metadata(&file).unwrap().ino() == number
            });
            replaced.count()
        }
    }

    impl Drop for Own {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn the_number_of_a_held_file_goes_to_no_other_file_while_it_is_pinned() {
        let own = Own::new("number");
        let file = own.0.join("file");
        fs::write(&file, "x").unwrap();
        let held = Held {
            entries: vec![file.clone(), own.0.join("absent")],
            ..Held::default()
        };
        let number = fs::metadata(&file).unwrap().ino();
        let (nodes, pins) = taken(&held, usize::MAX).unwrap();
        assert!(nodes.nodes.iter().any(|(_, node)| *node == number));
        assert_eq!(own.again(number), 0);
        drop(pins);
        println!("{} times with no pin", own.again(number));
    }

    #[test]
    fn each_held_place_is_pinned_once_and_past_the_room_known_all_the_same() {
        let own = Own::new("once");
        let entries: Vec<_> = (0..8).map(|at| own.0.join(at.to_string())).collect();
        for entry in &entries {
            fs::write(entry, "").unwrap();
        }
        let held = Held {
            entries,
            ..Held::default()
        };
        let (all, pins) = taken(&held, usize::MAX).unwrap();
        assert_eq!(pins.len(), 8 + own.0.ancestors().count());
        let (few, some) = taken(&held, 3).unwrap();
        assert_eq!((few, some.len()), (all, 3));
    }

    #[test]
    fn the_limit_goes_up_and_the_old_one_is_told() {
        let had = getrlimit(Resource::Nofile);
        let (before, room) = raised().unwrap();
        assert_eq!((before.current, before.maximum), (had.current, had.maximum));
        let now = getrlimit(Resource::Nofile);
        assert!(
            now.current
                .is_none_or(|now| had.current.is_some_and(|had| now >= had))
        );
        assert!(
            now.current
                .is_none_or(|now| room as u64 + ROOM <= now.max(ROOM))
        );
        setrlimit(Resource::Nofile, before).unwrap();
    }
}
