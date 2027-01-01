use std::collections::VecDeque;
use std::io::{self, ErrorKind};

use kernel_storage::folder::{Below, Stood, folders_of};

/// The most folders that are kept open. A deeper one is reached from the last ones of these.
const OPEN_MAX: usize = 64;

/// A path as the folder it is in, empty for the top, and its last part.
pub(super) fn parted(path: &[u8]) -> (&[u8], &[u8]) {
    let at = path.iter().rposition(|byte| *byte == b'/');
    at.map_or((b"".as_slice(), path), |at| (&path[..at], &path[at + 1..]))
}

/// Whether a path is a folder or in it.
fn is_in(path: &[u8], folder: &[u8]) -> bool {
    let rest = path.strip_prefix(folder);
    rest.is_some_and(|rest| rest.is_empty() || rest[0] == b'/')
}

/// The folders on the way to the last path that was asked for, each opened from the one it is in,
/// so that going through paths in order opens a folder once and not again for each thing in it.
pub(in super::super) struct Way<'a> {
    top: &'a Below,
    open: VecDeque<(Vec<u8>, Below)>,
}

impl<'a> Way<'a> {
    pub(in super::super) fn new(top: &'a Below) -> Self {
        let open = VecDeque::new();
        Self { top, open }
    }

    /// Goes to a folder below the top. Inputs: its path, empty for the top, and what is done with
    /// each part that is not open yet: the folder it is in, its name and its path. Output: the
    /// folder, none when a part is absent or no folder.
    fn through(
        &mut self,
        folder: &[u8],
        before: impl Fn(&Below, &[u8], &[u8]) -> io::Result<()>,
    ) -> io::Result<Option<&Below>> {
        while self.open.back().is_some_and(|(at, _)| !is_in(folder, at)) {
            self.open.pop_back();
        }
        let known = self.open.back().map_or(0, |(at, _)| at.len());
        let parts = folders_of(folder).chain([folder]);
        for part in parts.filter(|part| part.len() > known) {
            let above = self.open.back().map_or(self.top, |(_, below)| below);
            let name = parted(part).1;
            before(above, name, part)?;
            let Some(next) = above.below(name)? else {
                return Ok(None);
            };
            if self.open.len() == OPEN_MAX {
                self.open.pop_front();
            }
            self.open.push_back((part.to_vec(), next));
        }
        Ok(Some(self.open.back().map_or(self.top, |(_, below)| below)))
    }

    /// The folder at a path. Output: it, none when a part is absent or no folder, or the error.
    pub(in super::super) fn to(&mut self, folder: &[u8]) -> io::Result<Option<&Below>> {
        self.through(folder, |_, _, _| Ok(()))
    }

    /// The folder at a path, made with those above it where it is absent. Inputs: the path and the
    /// mode each one that is made gets, none for the usual one.
    pub(super) fn made(
        &mut self,
        folder: &[u8],
        mode: impl Fn(&[u8]) -> Option<u32>,
    ) -> io::Result<&Below> {
        let made = |above: &Below, name: &[u8], path: &[u8]| above.make(name, |_| mode(path));
        self.through(folder, made)?
            .ok_or(ErrorKind::NotADirectory.into())
    }

    /// What stands at a path, a link as itself.
    pub(super) fn stood(&mut self, path: &[u8]) -> io::Result<Stood> {
        let (folder, name) = parted(path);
        let found = self.to(folder)?;
        found.map_or(Ok(Stood::Nothing), |folder| folder.stood(name))
    }

    /// Lets go of every folder, so that the next path is looked for from the top.
    pub(super) fn anew(&mut self) {
        self.open.clear();
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn folders_are_reached_in_any_order_however_deep_they_are() {
        let folder = tempfile::tempdir().expect("a folder");
        let deep = vec!["d"; OPEN_MAX + 10].join("/");
        fs::create_dir_all(folder.path().join(&deep)).expect("folders");
        fs::write(folder.path().join("d/file"), "").expect("a file");
        let top = Below::open(folder.path()).expect("open");
        let mut way = Way::new(&top);
        for path in [&deep, "d", "", &deep, "d/d"] {
            assert!(way.to(path.as_bytes()).expect("read").is_some(), "{path}");
            assert!(way.open.len() <= OPEN_MAX);
        }
        for path in ["d/file", "other", "dd", "d/d/other"] {
            assert!(way.to(path.as_bytes()).expect("read").is_none(), "{path}");
        }
        assert!(matches!(way.stood(b"d/file"), Ok(Stood::Thing(_))));
        assert_eq!(way.stood(b"d/none/file").expect("read"), Stood::Nothing);
        assert!(way.made(b"d/file/in", |_| None).is_err());
        way.made(b"dd/new", |_| Some(0o700)).expect("made");
        assert!(folder.path().join("dd/new").is_dir());
    }

    #[test]
    fn a_folder_opened_before_is_made_again_once_it_is_looked_for_anew() {
        let folder = tempfile::tempdir().expect("a folder");
        let top = Below::open(folder.path()).expect("open");
        let mut way = Way::new(&top);
        way.made(b"a/b", |_| None).expect("made");
        fs::remove_dir_all(folder.path().join("a")).expect("removed");
        way.anew();
        way.made(b"a/b", |_| None).expect("made again");
        assert!(folder.path().join("a/b").is_dir());
    }
}
