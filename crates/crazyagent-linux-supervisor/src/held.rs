#![forbid(unsafe_code)]

use crate::later;
use crate::rules::{folded, folded_parts};
use std::ffi::{OsStr, OsString};
use std::io;
use std::path::{Path, PathBuf};

/// The entries an agent may not write, truncate, move, link or remove (DEC-185 S2): each
/// path in `entries`, and each path in `trees` with everything below it; and the `stores`,
/// trees where no symlink is made and no symlink or folder is moved or linked in (S2b).
/// Each path in `openings` is one name directly in a held tree that the tree leaves free, spelled
/// exactly so, with everything below it. Each path in `begun` holds every name in its folder that
/// begins as its last name does, also one made later, with everything below it, but for a path
/// in `freed`: a beginning in the same folder and one name below it, left free as an opening is.
/// Each path in `fixed`, and in `fixed_in` with each entry directly in it, is made and written
/// freely, but what is there is not moved, replaced or removed. Paths are real and absolute, as
/// the engine names them from the launch's guarded list.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Held {
    pub entries: Vec<PathBuf>,
    pub trees: Vec<PathBuf>,
    pub stores: Vec<PathBuf>,
    pub openings: Vec<PathBuf>,
    pub begun: Vec<PathBuf>,
    pub freed: Vec<PathBuf>,
    pub fixed: Vec<PathBuf>,
    pub fixed_in: Vec<PathBuf>,
}

/// The held paths of [`Held`] as [`folded_parts`] spells them, one for one, each none for a path not
/// in that form: the entries, the trees, the stores and the places held by a shape, beginnings first.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Spelled {
    entries: Vec<Option<Vec<String>>>,
    trees: Vec<Option<Vec<String>>>,
    stores: Vec<Option<Vec<String>>>,
    shapes: Vec<Option<Vec<String>>>,
}

impl Spelled {
    /// Spells every held path once. Input: the held places.
    pub fn of(held: &Held) -> Self {
        let all = |paths: &[PathBuf]| paths.iter().map(|path| folded_parts(path)).collect();
        Self {
            entries: all(&held.entries),
            trees: all(&held.trees),
            stores: all(&held.stores),
            shapes: later::shapes(held).map(|path| folded_parts(path)).collect(),
        }
    }

    /// Stops a question about held places this is not the spelling of, whose paths would be passed
    /// over. Input: the held places.
    fn fits(&self, held: &Held) {
        assert_eq!(self.entries.len(), held.entries.len());
        assert_eq!(self.trees.len(), held.trees.len());
        assert_eq!(self.stores.len(), held.stores.len());
        assert_eq!(self.shapes.len(), later::shapes(held).count());
    }
}

impl Held {
    /// Tells whether nothing is held. Output: true with no entry, tree, store, beginning or fixed
    /// place, whatever the openings.
    pub fn is_empty(&self) -> bool {
        let none = self.entries.is_empty() && self.trees.is_empty() && self.stores.is_empty();
        none && later::shapes(self).next().is_none()
    }

    /// Tells whether a path is held, each name compared as the loosest folder compares it
    /// ([`folded`]). Input: the real, absolute path of an entry, its folder resolved.
    /// Output: true for an entry, a path in a tree, a name that begins as a held one or a path
    /// below it, and any path not in that form, and for every path while a held path is itself
    /// not in that form.
    pub fn holds(&self, real: &Path) -> bool {
        self.holds_as(real, &Spelled::of(self))
    }

    /// As [`Held::holds`], with the held paths spelled before. Inputs: the path and their spelling.
    pub fn holds_as(&self, real: &Path, spelled: &Spelled) -> bool {
        spelled.fits(self);
        let Some(path) = folded_parts(real) else {
            return true;
        };
        let entry = |held: &Option<Vec<String>>| held.as_ref().is_none_or(|held| *held == path);
        let opened = |tree: &Path| {
            let mut openings = self.openings.iter();
            openings.any(|free| free.parent() == Some(tree) && real.starts_with(free))
        };
        let tree = |(held, parts): (&PathBuf, &Option<Vec<String>>)| {
            parts.as_ref().is_none_or(|parts| path.starts_with(parts)) && !opened(held)
        };
        let begun = || {
            let mut beginnings = spelled.shapes[..self.begun.len()].iter();
            beginnings.any(Option::is_none)
                || later::begun(self, |folder| later::below(folder, real))
        };
        let mut trees = self.trees.iter().zip(&spelled.trees);
        spelled.entries.iter().any(entry) || trees.any(tree) || begun()
    }

    /// Tells whether moving a path away would carry a held entry with it. Input: the real,
    /// absolute source path. Output: true when it is held or a folder above a held entry or a
    /// fixed place, which alone may still be one a move makes.
    pub fn pins(&self, real: &Path) -> bool {
        self.pins_as(real, &Spelled::of(self))
    }

    /// As [`Held::pins`], with the held paths spelled before. Inputs: the path and their spelling.
    pub fn pins_as(&self, real: &Path, spelled: &Spelled) -> bool {
        spelled.fits(self);
        let Some(path) = folded_parts(real) else {
            return true;
        };
        let below =
            |held: &Option<Vec<String>>| held.as_ref().is_none_or(|held| held.starts_with(&path));
        let above = |held: &Option<Vec<String>>| below(held) && held.as_ref() != Some(&path);
        self.holds_as(real, spelled)
            || spelled.entries.iter().chain(&spelled.trees).any(below)
            || spelled.shapes.iter().any(above)
    }

    /// Tells whether an entry is what a held path names now, for an entry reached by another of its
    /// names. Inputs: the entry's node and a stat that follows no link, giving none for a path that
    /// is not there. Output: true also when a stat fails.
    pub fn linked<E>(&self, entry: Node, now: impl Fn(&Path) -> Result<Option<Node>, E>) -> bool {
        let mut paths = self.entries.iter().chain(&self.trees);
        paths.any(|path| !matches!(now(path), Ok(seen) if seen != Some(entry)))
    }

    /// Tells whether a path lies in a held store, where no symlink or folder may be put,
    /// each name compared as [`Held::holds`] compares it. Input: the real, absolute path of
    /// an entry. Output: true for a path in a store, and with any store held, for a path
    /// not in that form and for every path while a store is itself not in that form.
    pub fn stored(&self, real: &Path) -> bool {
        self.stored_as(real, &Spelled::of(self))
    }

    /// As [`Held::stored`], with the held paths spelled before. Inputs: the path and their spelling.
    pub fn stored_as(&self, real: &Path, spelled: &Spelled) -> bool {
        spelled.fits(self);
        if self.stores.is_empty() {
            return false;
        }
        let Some(path) = folded_parts(real) else {
            return true;
        };
        let store =
            |held: &Option<Vec<String>>| held.as_ref().is_none_or(|held| path.starts_with(held));
        spelled.stores.iter().any(store)
    }
}

/// Tells whether a held store takes an entry of a kind (DEC-185 S2b): every kind but a
/// symlink and a folder, either of which could carry git outside the store. Input: the
/// entry's mode as `stat` gives it. Output: true when the entry may be put there.
pub fn store_takes(mode: u32) -> bool {
    let (kind, symlink, folder) = (mode & 0o170_000, 0o120_000, 0o040_000);
    kind != symlink && kind != folder
}

/// One entry as the kernel knows it whatever its name: its device and inode numbers.
pub type Node = (u64, u64);

/// The held entries as the kernel knows them, taken once before the harness starts
/// (DEC-185 S2a): the node of each held entry and tree that exists, the node of each held
/// tree, the node of every folder above a held path, each held path's folder node with its
/// last name, for a name that does not exist yet, those of the trees alone in `grown`, the node
/// of each held store that exists (S2b), for each opening the node of its tree with its name, in
/// `shaped` the folder of each held beginning and fixed place, the node of the root every folder is
/// reached from, and the held paths as they are compared.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HeldNodes {
    pub nodes: Vec<Node>,
    pub trees: Vec<Node>,
    pub above: Vec<Node>,
    pub names: Vec<(Node, OsString)>,
    pub grown: Vec<(Node, OsString)>,
    pub stores: Vec<Node>,
    pub openings: Vec<(Node, OsString)>,
    pub shaped: Vec<(PathBuf, Node)>,
    pub root: Node,
    pub spelled: Spelled,
}

impl HeldNodes {
    /// Takes the nodes of the held paths. Inputs: the held paths and a stat that does not
    /// follow a link, giving none for a path that does not exist. Output: the nodes, or an
    /// error when a path is not absolute, a stat fails otherwise, the folder of a held
    /// entry or tree does not exist or an opening does not lie directly in a held tree; a
    /// store, and the tree of an opening, that does not exist has no node. What is held by a
    /// shape is refused as [`later::folders`] says.
    pub fn taken(
        held: &Held,
        stat: impl Fn(&Path) -> io::Result<Option<Node>>,
    ) -> io::Result<Self> {
        let root = stat(Path::new("/"))?.ok_or(io::ErrorKind::NotFound)?;
        let mut nodes = Self {
            root,
            spelled: Spelled::of(held),
            ..Self::default()
        };
        let entries = held.entries.iter().map(|path| (path, false));
        for (path, tree) in entries.chain(held.trees.iter().map(|path| (path, true))) {
            let (Some(folder), Some(name)) = (path.parent(), path.file_name()) else {
                return Err(io::ErrorKind::InvalidInput.into());
            };
            if !path.is_absolute() {
                return Err(io::ErrorKind::InvalidInput.into());
            }
            if let Some(node) = stat(path)? {
                nodes.nodes.push(node);
                if tree {
                    nodes.trees.push(node);
                }
            }
            let there =
                |path: &Path| stat(path)?.ok_or_else(|| io::Error::from(io::ErrorKind::NotFound));
            let named = (there(folder)?, name.to_os_string());
            if tree {
                nodes.grown.push(named.clone());
            }
            nodes.names.push(named);
            for above in path.ancestors().skip(1) {
                nodes.above.push(there(above)?);
            }
        }
        for store in &held.stores {
            if !store.is_absolute() || store.file_name().is_none() {
                return Err(io::ErrorKind::InvalidInput.into());
            }
            nodes.stores.extend(stat(store)?);
        }
        for opening in &held.openings {
            let (Some(tree), Some(name)) = (opening.parent(), opening.file_name()) else {
                return Err(io::ErrorKind::InvalidInput.into());
            };
            if !held.trees.iter().any(|held| held == tree) {
                return Err(io::ErrorKind::InvalidInput.into());
            }
            let node = stat(tree)?.map(|node| (node, name.to_os_string()));
            nodes.openings.extend(node);
        }
        nodes.shaped = later::folders(held, &stat)?;
        for (folder, _) in &nodes.shaped {
            for above in folder.ancestors() {
                nodes
                    .above
                    .push(stat(above)?.ok_or(io::ErrorKind::NotFound)?);
            }
        }
        nodes.above.sort_unstable();
        nodes.above.dedup();
        assert_eq!(nodes.names.len(), held.entries.len() + held.trees.len());
        assert_eq!(nodes.grown.len(), held.trees.len());
        assert!(nodes.stores.len() <= held.stores.len());
        assert!(nodes.trees.iter().all(|tree| nodes.nodes.contains(tree)));
        Ok(nodes)
    }

    /// Tells whether a target is held. Inputs: the target's node, none when it does not
    /// exist, and the nodes of its folder and each folder above it, nearest first. Output:
    /// true for a held node, or when a folder on that chain is a held tree.
    pub fn holds(&self, target: Option<Node>, chain: &[Node]) -> bool {
        target.is_some_and(|node| self.nodes.contains(&node))
            || chain.iter().any(|folder| self.trees.contains(folder))
    }

    /// Tells whether a name in a folder is a held one, whether or not anything has it yet and
    /// whatever path reached the folder. Inputs: the folder's node and the name. Output: true when
    /// some folder reads the name as one held there.
    pub fn named(&self, folder: Node, name: &OsStr) -> bool {
        let name = folded(name);
        let mut names = self.names.iter();
        names.any(|(parent, held)| *parent == folder && folded(held) == name)
    }

    /// Tells whether a folder leads up to the root the held paths start at. Input: its node and
    /// that of each folder above it, nearest first. Output: false for a folder of a mount that is
    /// placed nowhere under that root, whose chain shows no held folder above it.
    pub fn leads_up(&self, chain: &[Node]) -> bool {
        chain.last() == Some(&self.root)
    }

    /// The chain of a target as [`HeldNodes::holds`] judges it: without a held tree that the
    /// target's path enters through the tree's opening. Inputs: the nodes of the target's folder
    /// and each folder above it, nearest first, and the target's real path. Output: the chain
    /// left.
    pub fn entered(&self, chain: &[Node], real: &Path) -> Vec<Node> {
        let below: Vec<Option<&OsStr>> = real.ancestors().map(Path::file_name).collect();
        let opened = |at: usize, folder: Node| {
            let name = below.get(at).copied().flatten();
            let mut openings = self.openings.iter();
            openings.any(|(tree, free)| *tree == folder && name == Some(free.as_os_str()))
        };
        let left = chain.iter().copied().enumerate();
        left.filter(|(at, folder)| !opened(*at, *folder))
            .map(|(_, folder)| folder)
            .collect()
    }

    /// Tells whether a target is, or lies in, what a held name has come to be since the nodes
    /// were taken, whatever spelling reached it. Inputs: the target's node, none when it does not
    /// exist, the nodes of its folder and each folder above it, nearest first, and a stat of a
    /// name in the folder that many steps up that chain, giving none for a name that is not
    /// there. Output: true for the entry of a held name or a target in the folder of a held tree,
    /// and when a stat fails.
    pub fn late<E>(
        &self,
        target: Option<Node>,
        chain: &[Node],
        now: impl Fn(usize, &OsStr) -> Result<Option<Node>, E>,
    ) -> bool {
        let is = |at: usize, name: &OsStr, reached: Node| match now(at, name) {
            Ok(seen) => seen == Some(reached) && !self.nodes.contains(&reached),
            Err(_) => true,
        };
        let here = |(folder, name): &(Node, OsString)| {
            let reached = target.filter(|_| chain.first() == Some(folder));
            reached.is_some_and(|reached| is(0, name, reached))
        };
        let above = |(folder, name): &(Node, OsString)| {
            let mut steps = chain.windows(2).enumerate();
            steps.any(|(at, pair)| pair[1] == *folder && is(at + 1, name, pair[0]))
        };
        self.names.iter().any(here) || self.grown.iter().any(above)
    }

    /// Tells whether a target is held by the shape of its name, whether or not anything had the
    /// name at the start, by its path and by the folders it was reached through. Inputs: the held
    /// places, the nodes of the target's folder and of each folder above it, nearest first, its
    /// real path, and whether it is there and would be moved, replaced or removed. Output: true for
    /// a name that begins as a held one or a target below it, and then for a fixed place too.
    pub fn shaped(&self, held: &Held, chain: &[Node], real: &Path, leaves: bool) -> bool {
        let known = |folder: &Path| {
            let mut all = self.shaped.iter();
            let (_, node) = all.find(|(at, _)| at == folder)?;
            later::reached(*node, chain, real)
        };
        let named = |folder: &Path| later::below(folder, real);
        let begun = || later::begun(held, named) || later::begun(held, known);
        let fixed = || later::fixed(held, named) || later::fixed(held, known);
        !self.shaped.is_empty() && (begun() || (leaves && fixed()))
    }

    /// Tells whether moving a target away would carry a held entry with it. Inputs: as
    /// [`HeldNodes::holds`]. Output: true when it is held or a folder above a held path.
    pub fn pins(&self, target: Option<Node>, chain: &[Node]) -> bool {
        self.holds(target, chain) || target.is_some_and(|node| self.above.contains(&node))
    }

    /// The held names that live in one folder, which a new entry there must not turn out to
    /// be. Input: the folder's node. Output: those last names.
    pub fn names_in(&self, folder: Node) -> Vec<&OsStr> {
        let here = self.names.iter().filter(|(parent, _)| *parent == folder);
        here.map(|(_, name)| name.as_os_str()).collect()
    }

    /// Tells whether a folder lies in a held store. Input: the nodes of the folder and of
    /// each folder above it, nearest first. Output: true when one of them is a store.
    pub fn stored(&self, chain: &[Node]) -> bool {
        chain.iter().any(|folder| self.stores.contains(folder))
    }
}
