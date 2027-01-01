#![forbid(unsafe_code)]

use crate::rules::Node;
use std::collections::BTreeSet;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

/// How the kernel spells a file that lives in memory alone, from its first byte.
const MEMORY_FILE: &[u8] = b"/memfd:";

/// The folders and files an agent may write, each as the kernel knows it: the very places its
/// file rules were made from.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Writes(BTreeSet<Node>);

impl Writes {
    /// Takes the nodes of the writable places. With none the agent writes nowhere.
    pub fn new(places: impl IntoIterator<Item = Node>) -> Self {
        Self(places.into_iter().collect())
    }

    /// Tells whether a file is a writable place or lies in one, as the kernel's file rules judge a
    /// write of it. Inputs: the file's node and the nodes of its folder and each folder above it.
    /// Output: the answer, false where there is no writable place.
    pub fn covers(&self, file: Node, chain: &[Node]) -> bool {
        self.0.contains(&file) || chain.iter().any(|folder| self.0.contains(folder))
    }
}

/// Tells whether an open file lies in no folder, so that only who holds it reaches it: a pipe, a
/// socket, another object the kernel spells without a path, or a memory file. Inputs: what the
/// kernel calls the open file and whether it has no name left. Output: the answer.
pub fn lies_nowhere(real: &Path, nameless: bool) -> bool {
    let memory = real.as_os_str().as_bytes().starts_with(MEMORY_FILE);
    !real.is_absolute() || (nameless && memory)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOT: Node = (1, 2);
    const OWNER: Node = (1, 10);
    const HOME: Node = (1, 11);
    const ONE_FILE: Node = (1, 12);
    const NULL: Node = (5, 4);

    fn writes() -> Writes {
        Writes::new([HOME, ONE_FILE, NULL])
    }

    #[test]
    fn a_file_is_written_only_in_a_writable_place_or_as_one() {
        for (what, file, chain) in [
            ("a file in the home", (1, 20), &[HOME, OWNER, ROOT][..]),
            (
                "a folder made later",
                (1, 21),
                &[(1, 30), (1, 31), HOME, ROOT],
            ),
            ("the home itself", HOME, &[OWNER, ROOT]),
            ("a mount below the home", (7, 2), &[HOME, OWNER, ROOT]),
            ("a file on that mount", (7, 9), &[(7, 2), HOME, OWNER, ROOT]),
            ("one writable file", ONE_FILE, &[OWNER, ROOT]),
            ("a device", NULL, &[(5, 1), ROOT]),
        ] {
            assert!(writes().covers(file, chain), "{what}");
        }
        for (what, file, chain) in [
            ("a file beside the home", (1, 20), &[OWNER, ROOT][..]),
            ("the folder above the home", OWNER, &[ROOT]),
            (
                "a neighbour of the one file",
                (1, 13),
                &[(1, 14), OWNER, ROOT],
            ),
            ("the root", ROOT, &[]),
            (
                "the home's number on another disk",
                (2, 20),
                &[(2, 11), (2, 2)],
            ),
        ] {
            assert!(!writes().covers(file, chain), "{what}");
        }
    }

    #[test]
    fn with_no_writable_place_nothing_is_written() {
        assert!(!Writes::new([]).covers(HOME, &[HOME, OWNER, ROOT]));
        assert_eq!(Writes::new([]), Writes::default());
    }

    #[test]
    fn only_an_object_without_a_folder_lies_nowhere() {
        for (real, nameless) in [
            ("pipe:[4026]", false),
            ("socket:[77]", false),
            ("anon_inode:[eventfd]", false),
            ("/memfd:work (deleted)", true),
        ] {
            assert!(lies_nowhere(Path::new(real), nameless), "{real}");
        }
        for (real, nameless) in [
            ("/home/one/file", false),
            ("/home/one/file (deleted)", true),
            ("/memfd:work", false),
            ("/home/memfd:work (deleted)", true),
            ("/dev/pts/3", false),
        ] {
            assert!(!lies_nowhere(Path::new(real), nameless), "{real}");
        }
    }
}
