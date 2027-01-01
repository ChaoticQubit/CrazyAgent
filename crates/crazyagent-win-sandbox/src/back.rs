use crate::dacl::{ALL_APPLICATION_PACKAGES, without, without_any};
use crate::places::CAPABILITY;
use crate::plan::{same, within};
use std::ffi::OsStr;

const DIRECTORY: u32 = 0x10;
const REPARSE_POINT: u32 = 0x400;
const RECALL_ON_OPEN: u32 = 0x0004_0000;
const RECALL_ON_DATA_ACCESS: u32 = 0x0040_0000;
/// The bit of a reparse tag that says it stands for another place, as a link or a junction does.
const STANDS_FOR_ANOTHER: u32 = 0x2000_0000;
/// The bit of a reparse tag that says a folder with it may hold files and folders.
const MAY_HOLD: u32 = 0x1000_0000;

/// A folder or file whose access entries are taken back, and whether the agent could write in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Root<'a> {
    pub path: &'a str,
    pub wrote: bool,
}

/// What is taken off every list at one place of a walk: always the container's entries; where the
/// agent could write, also those for the capability all agents carry, which nobody but an agent puts
/// there; and in a folder the host made for this agent alone, also those for ALL APPLICATION
/// PACKAGES, which every packaged program carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reach<'a> {
    pub container: &'a [u8],
    pub wrote: bool,
    pub own: bool,
}

impl Reach<'_> {
    /// The list without what [`Reach`] says is taken off, every other entry kept byte for byte and
    /// in order. An entry for ALL APPLICATION PACKAGES stays on a file with a second name, which may
    /// be the owner's elsewhere. Inputs: the list and how many names the file has. Output: the new
    /// list, none when it holds nothing of this, or why it is malformed.
    pub fn without(&self, list: &[u8], names: u32) -> Result<Option<Vec<u8>>, &'static str> {
        assert!(self.wrote || !self.own, "an agent writes in its own folder");
        let taken = [
            Some(self.container),
            self.wrote.then_some(&CAPABILITY[..]),
            (self.own && names == 1).then_some(&ALL_APPLICATION_PACKAGES[..]),
        ];
        let mut left = None;
        for sid in taken.into_iter().flatten() {
            let held = left.as_deref().unwrap_or(list);
            if let Some(fewer) = without_any(held, sid)? {
                left = Some(fewer);
            }
        }
        assert!(left.as_ref().is_none_or(|left| left.len() < list.len()));
        Ok(left)
    }

    /// Whether [`Self::without`] leaves an entry for ALL APPLICATION PACKAGES, one the file did not
    /// inherit, where the agent could have put it. Inputs: the list and how many names the file has.
    /// Output: the answer, or why the list is malformed.
    pub fn leaves(&self, list: &[u8], names: u32) -> Result<bool, &'static str> {
        if !self.wrote || (self.own && names == 1) {
            return Ok(false);
        }
        Ok(without(list, &ALL_APPLICATION_PACKAGES)?.is_some())
    }
}

/// Whether a walk goes into something.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Within {
    /// It is a folder that holds what it lists.
    Goes,
    /// It holds nothing here: a file, a link, a junction.
    Ends,
    /// It is a folder whose listing is fetched from elsewhere when it is asked for.
    Away,
}

/// Whether something stands for another place or holds nothing of its own: a link, a junction, or a folder with
/// a tag that forbids it to hold files. What another program only keeps in its own way, as a file of a cloud
/// drive, is none of these. Inputs: its attributes and, for a reparse point, its tag.
pub fn leads_elsewhere(attributes: u32, tag: u32) -> bool {
    let holds = attributes & DIRECTORY == 0 || tag & MAY_HOLD != 0;
    attributes & REPARSE_POINT != 0 && (tag & STANDS_FOR_ANOTHER != 0 || !holds)
}

/// Whether a walk goes into something, by its attributes and, for a reparse point, its tag. A folder
/// with a tag that neither stands for another place nor forbids it to hold files is gone into, unless
/// that would fetch it. Inputs: both, as Windows gives them for the open object itself.
pub fn goes_in(attributes: u32, tag: u32) -> Within {
    if attributes & DIRECTORY == 0 {
        return Within::Ends;
    }
    if leads_elsewhere(attributes, tag) {
        return Within::Ends;
    }
    if attributes & (RECALL_ON_OPEN | RECALL_ON_DATA_ACCESS) != 0 {
        return Within::Away;
    }
    Within::Goes
}

/// Which of some paths a walk can still meet below the folder it is in, each by its place in the
/// list they came from and the names still to come.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ahead<'a>(Vec<(usize, Vec<&'a str>)>);

impl<'a> Ahead<'a> {
    /// The paths inside the first of some roots. Input: the roots, the first one around the others.
    pub fn of(roots: &[Root<'a>]) -> Self {
        let top = roots[0].path.split('\\').count();
        assert!(roots.iter().all(|root| within(root.path, roots[0].path)));
        let inner = roots.iter().enumerate().skip(1).map(|(index, root)| {
            let names: Vec<&str> = root.path.split('\\').skip(top).collect();
            assert!(!names.is_empty(), "each root is named once");
            (index, names)
        });
        Self(inner.collect())
    }

    /// Goes to one entry of the folder, whose name counts in any letter case. Input: its name.
    /// Output: which root it is, if any, and what is still ahead below it.
    pub fn enter(&self, name: &OsStr) -> (Option<usize>, Self) {
        let Some(name) = name.to_str() else {
            return (None, Self(Vec::new()));
        };
        let mut found = None;
        let mut ahead = Vec::new();
        for (index, names) in &self.0 {
            if !same(names[0], name) {
                continue;
            }
            match &names[1..] {
                [] => found = Some(*index),
                rest => ahead.push((*index, rest.to_vec())),
            }
        }
        assert!(ahead.len() <= self.0.len());
        (found, Self(ahead))
    }
}

/// The walks that take back some roots: each outermost root with the ones inside it after it, so
/// nothing is walked twice. A root around a path that must keep its list is not walked; a root in it
/// that is around no such path is walked by itself. Inputs: the roots and those paths. Output: the
/// walks.
pub fn walks<'a>(roots: &[Root<'a>], kept: &[&str]) -> Vec<Vec<Root<'a>>> {
    let mut free: Vec<Root<'a>> = Vec::new();
    for root in roots {
        let held = kept.iter().any(|path| within(path, root.path));
        if !held && !free.iter().any(|known| same(known.path, root.path)) {
            free.push(*root);
        }
    }
    let outer = free.iter().filter(|root| {
        !free
            .iter()
            .any(|around| within(root.path, around.path) && !same(root.path, around.path))
    });
    let walks: Vec<Vec<Root<'a>>> = outer
        .map(|top| {
            let inside = free
                .iter()
                .filter(|root| within(root.path, top.path) && !same(root.path, top.path));
            std::iter::once(top).chain(inside).copied().collect()
        })
        .collect();
    assert_eq!(walks.iter().map(Vec::len).sum::<usize>(), free.len());
    walks
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dacl::{OWNER_RIGHTS, SYSTEM, entries, list_from};
    use crate::places::same_entries;

    const CONTAINER: [u8; 20] = [1, 3, 0, 0, 0, 0, 0, 15, 2, 0, 0, 0, 7, 0, 0, 0, 9, 0, 0, 0];
    const OTHER: [u8; 20] = [1, 3, 0, 0, 0, 0, 0, 15, 2, 0, 0, 0, 8, 0, 0, 0, 9, 0, 0, 0];
    const PROJECT: &str = r"C:\Users\mira\shop";
    const WORKTREE: &str = r"C:\Users\mira\shop\.crazyagent\worktrees\one";
    const HOME: &str = r"C:\Users\mira\state\home";

    fn entry(kind: u8, flags: u8, sid: &[u8]) -> Vec<u8> {
        let length = u16::try_from(8 + sid.len()).unwrap().to_le_bytes();
        [&[kind, flags, length[0], length[1], 0xff, 1, 0x1f, 0], sid].concat()
    }

    fn list(entries: &[Vec<u8>]) -> Vec<u8> {
        list_from(&[2, 0, 8, 0, 0, 0, 0, 0], entries).unwrap()
    }

    fn reads(path: &str) -> Root<'_> {
        Root { path, wrote: false }
    }

    fn writes(path: &str) -> Root<'_> {
        Root { path, wrote: true }
    }

    /// Every entry of another stays, whatever is taken: the owner's, an OWNER RIGHTS one, another
    /// container's and one of an unknown type with nothing in it.
    #[test]
    fn what_is_taken_depends_on_what_the_agent_could_do_there() {
        let kept = [
            entry(0, 0, &SYSTEM),
            entry(0, 0, &OWNER_RIGHTS),
            entry(0, 0x10, &OTHER),
            vec![0x2a, 0, 4, 0],
        ];
        let own = entry(0, 0x13, &CONTAINER);
        let ours = entry(0, 0, &CAPABILITY);
        let all = entry(0, 0, &ALL_APPLICATION_PACKAGES);
        let held = list(&[&kept[..], &[own, ours.clone(), all.clone()]].concat());
        let after = |wrote, own, names| {
            let reach = Reach {
                container: &CONTAINER,
                wrote,
                own,
            };
            reach.without(&held, names).unwrap().unwrap()
        };
        let with = |more: &[Vec<u8>]| list(&[&kept[..], more].concat());
        assert!(same_entries(
            &after(false, false, 1),
            &with(&[ours, all.clone()])
        ));
        assert!(same_entries(
            &after(true, false, 1),
            &with(std::slice::from_ref(&all))
        ));
        assert!(same_entries(&after(true, true, 1), &with(&[])));
        assert!(same_entries(&after(true, true, 2), &with(&[all])));
        assert_eq!(entries(&with(&[])).unwrap().len(), 3);
    }

    /// An entry for every packaged program that stays is told only where the agent could write and the
    /// folder above did not hand it on.
    #[test]
    fn an_entry_for_every_program_that_stays_is_known() {
        let reach = |wrote, own| Reach {
            container: &CONTAINER,
            wrote,
            own,
        };
        let all = list(&[entry(0, 0, &ALL_APPLICATION_PACKAGES)]);
        assert_eq!(reach(true, false).leaves(&all, 1), Ok(true));
        assert_eq!(reach(true, true).leaves(&all, 2), Ok(true));
        assert_eq!(reach(true, true).leaves(&all, 1), Ok(false));
        assert_eq!(reach(false, false).leaves(&all, 1), Ok(false));
        let inherited = list(&[
            entry(0, 0x10, &ALL_APPLICATION_PACKAGES),
            entry(0, 0, &SYSTEM),
        ]);
        assert_eq!(reach(true, false).leaves(&inherited, 1), Ok(false));
    }

    #[test]
    fn a_list_without_any_of_it_is_left_alone_and_a_broken_one_is_told() {
        let reach = Reach {
            container: &CONTAINER,
            wrote: true,
            own: true,
        };
        let clean = list(&[entry(0, 0, &SYSTEM), entry(0, 0, &OTHER)]);
        assert_eq!(reach.without(&clean, 1), Ok(None));
        assert_eq!(reach.without(&list(&[]), 1), Ok(None));
        assert!(reach.without(&clean[..9], 1).is_err());
    }

    #[test]
    fn a_walk_goes_into_every_folder_that_holds_something_here() {
        const JUNCTION: u32 = 0xa000_0003;
        const SYMLINK: u32 = 0xa000_000c;
        const ONEDRIVE: u32 = 0x9000_601a;
        const ANOTHER_PROGRAMS_FOLDER: u32 = 0x1000_0042;
        const ANOTHER_PROGRAMS_FILE: u32 = 0x0000_0042;
        let linked = DIRECTORY | REPARSE_POINT;
        for (attributes, tag, wanted) in [
            (0x20, 0, Within::Ends),
            (REPARSE_POINT, ANOTHER_PROGRAMS_FOLDER, Within::Ends),
            (DIRECTORY, 0, Within::Goes),
            (linked, JUNCTION, Within::Ends),
            (linked, SYMLINK, Within::Ends),
            (linked, ANOTHER_PROGRAMS_FILE, Within::Ends),
            (linked, ANOTHER_PROGRAMS_FOLDER, Within::Goes),
            (linked, ONEDRIVE, Within::Goes),
            (linked | RECALL_ON_DATA_ACCESS, ONEDRIVE, Within::Away),
            (linked | RECALL_ON_OPEN, ONEDRIVE, Within::Away),
            (linked | RECALL_ON_OPEN, JUNCTION, Within::Ends),
        ] {
            assert_eq!(goes_in(attributes, tag), wanted, "{attributes:x} {tag:x}");
        }
        for (attributes, tag, wanted) in [
            (0x20, 0, false),
            (DIRECTORY, 0, false),
            (linked, JUNCTION, true),
            (linked, SYMLINK, true),
            (linked, ANOTHER_PROGRAMS_FILE, true),
            (linked, ONEDRIVE, false),
            (linked | RECALL_ON_OPEN, ONEDRIVE, false),
            (REPARSE_POINT, SYMLINK, true),
            (REPARSE_POINT, ONEDRIVE, false),
            (REPARSE_POINT, ANOTHER_PROGRAMS_FILE, false),
        ] {
            let told = leads_elsewhere(attributes, tag);
            assert_eq!(told, wanted, "{attributes:x} {tag:x}");
        }
    }

    /// Below the project the worktree is found in any letter case, also beside a folder whose name
    /// only starts the same.
    #[test]
    fn a_root_inside_another_is_known_when_the_walk_comes_to_it() {
        let ahead = Ahead::of(&[reads(PROJECT), writes(WORKTREE)]);
        let (_, state) = ahead.enter(OsStr::new(".CRAZYAGENT"));
        let (found, trees) = state.enter(OsStr::new("worktrees"));
        assert_eq!(found, None);
        assert_eq!(trees.enter(OsStr::new("ONE")), (Some(1), Ahead(Vec::new())));
        assert_eq!(trees.enter(OsStr::new("one-more")).0, None);
        assert_eq!(ahead.enter(OsStr::new("src")), (None, Ahead(Vec::new())));
    }

    #[test]
    fn each_root_is_walked_once_and_none_around_a_path_that_keeps_its_list() {
        let all = [
            writes(WORKTREE),
            writes(HOME),
            reads(PROJECT),
            reads(r"c:\users\mira\SHOP"),
        ];
        let project = vec![reads(PROJECT), writes(WORKTREE)];
        assert_eq!(walks(&all, &[]), [vec![writes(HOME)], project]);
        let guarded = r"C:\Users\mira\shop\context";
        let without = [vec![writes(WORKTREE)], vec![writes(HOME)]];
        assert_eq!(walks(&all, &[guarded]), without);
        let inner = r"C:\Users\mira\shop\.crazyagent\worktrees\one\.git";
        assert_eq!(walks(&all, &[inner]), [vec![writes(HOME)]]);
        assert!(walks(&[], &[guarded]).is_empty());
    }
}
