//! Three folders, the records of three helpers and the turn they share, as they are on a computer, and what one
//! step of a helper does to them.
use crate::cuts::{Wanted, lets_more};
use crate::dacl::{entries, list_from, spans, specific};
use crate::grants::Record;
use crate::handed::{follows, renewed, uncut};
use crate::plan::same;
use crate::snapshot::Snapshot;
use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hash, Hasher};
use std::rc::Rc;

/// The project, the guarded folder in it and a folder in that one.
pub const PATHS: [&str; 3] = [
    r"C:\mira\shop",
    r"C:\mira\shop\keys",
    r"C:\mira\shop\keys\old",
];
pub const GUARDED: usize = 1;
pub const CHILD: usize = 2;
pub const AGENTS: [[u8; 20]; 3] = [agent(7), agent(8), agent(6)];
pub const OWNER: [u8; 12] = [1, 1, 0, 0, 0, 0, 0, 5, 18, 0, 0, 0];
pub const FULL: u32 = 0x001f_01ff;
pub const NOBODY: u8 = 3;
/// Stands for a record that is not there.
pub const NONE: u32 = u32::MAX;

const INHERITED: u8 = 0x10;
const BELOW_ONLY: u8 = 0x08;
const PASSES_ON: u8 = 0x03;

const fn agent(number: u8) -> [u8; 20] {
    [
        1, 3, 0, 0, 0, 0, 0, 15, 2, 0, 0, 0, number, 0, 0, 0, 9, 0, 0, 0,
    ]
}

/// The place of a path among [`PATHS`].
pub fn place(path: &str) -> usize {
    let at = PATHS.iter().position(|known| same(known, path));
    at.expect("a path of the model")
}

pub fn entry(kind: u8, flags: u8, mask: u32, sid: &[u8]) -> Vec<u8> {
    let size = u16::try_from(8 + sid.len()).unwrap().to_le_bytes();
    [
        &[kind, flags, size[0], size[1]],
        &mask.to_le_bytes()[..],
        sid,
    ]
    .concat()
}

pub fn list(entries: &[Vec<u8>]) -> Vec<u8> {
    list_from(&[2, 0, 8, 0, 0, 0, 0, 0], entries).unwrap()
}

pub fn parts(list: &[u8]) -> Vec<Vec<u8>> {
    let spans = spans(list).unwrap().into_iter();
    spans.map(|span| list[span.range].to_vec()).collect()
}

/// What Windows passes on from a folder to a folder in it, for entries that are for files and folders alike.
pub fn passed(above: &[u8]) -> Vec<u8> {
    let mut all = parts(above);
    all.retain(|entry| entry[1] & PASSES_ON == PASSES_ON);
    for entry in &mut all {
        entry[1] = INHERITED | PASSES_ON;
    }
    list(&all)
}

/// The rights a list gives one container by entries of its own on the folder itself.
pub fn rights(list: &[u8], sid: &[u8]) -> u32 {
    let own = entries(list).unwrap().into_iter();
    let here = own.filter(|entry| entry.sid == sid && entry.flags & BELOW_ONLY == 0);
    here.fold(0, |rights, entry| {
        if !entry.allows && (entry.flags, entry.mask) == (0, crate::marks::RIGHTS) {
            return rights;
        }
        assert!(entry.allows, "no helper denies");
        rights | specific(entry.mask)
    })
}

/// A hash of few numbers that is quick without optimization.
#[derive(Default)]
pub struct Quick(u64);

impl Hasher for Quick {
    fn finish(&self) -> u64 {
        self.0 ^ (self.0 >> 29)
    }

    fn write(&mut self, bytes: &[u8]) {
        for eight in bytes.chunks(8) {
            let mut whole = [0; 8];
            whole[..eight.len()].copy_from_slice(eight);
            self.write_u64(u64::from_le_bytes(whole));
        }
    }

    fn write_u8(&mut self, value: u8) {
        self.write_u64(u64::from(value));
    }

    fn write_u32(&mut self, value: u32) {
        self.write_u64(u64::from(value));
    }

    fn write_usize(&mut self, value: usize) {
        self.write_u64(value as u64);
    }

    fn write_u64(&mut self, value: u64) {
        self.0 = (self.0.rotate_left(23) ^ value).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    }
}

pub type Map<K, V> = HashMap<K, V, BuildHasherDefault<Quick>>;

/// Values that are told apart by a number, each kept once.
pub struct Kept<T> {
    all: Vec<Rc<T>>,
    known: HashMap<Rc<T>, u32>,
}

impl<T: Eq + Hash> Default for Kept<T> {
    fn default() -> Self {
        Self {
            all: Vec::new(),
            known: HashMap::new(),
        }
    }
}

impl<T: Eq + Hash> Kept<T> {
    pub fn number(&mut self, value: T) -> u32 {
        let value = Rc::new(value);
        if let Some(number) = self.known.get(&value) {
            return *number;
        }
        let number = u32::try_from(self.all.len()).unwrap();
        self.all.push(Rc::clone(&value));
        self.known.insert(value, number);
        number
    }

    pub fn get(&self, number: u32) -> Rc<T> {
        Rc::clone(&self.all[number as usize])
    }
}

/// The list of the folder above and the one of a folder, whether that one takes nothing from above, the agent,
/// how the folder follows, and the record of guarded paths where that counts, with the place of the folder.
type Following = (u32, u32, bool, u8, (bool, bool), Option<(u32, usize)>);

/// What lists and texts are known, by their numbers, and how folders follow.
#[derive(Default)]
pub struct Values {
    pub lists: Kept<Vec<u8>>,
    pub records: Kept<String>,
    follows: Map<Following, (u32, bool, bool)>,
}

/// The list of a folder and whether it takes nothing from above.
pub type Folder = (u32, bool);

/// Whether a helper gets to the folders now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Way {
    Free,
    /// A program holds the guarded folder for itself: its own list can be changed, and nobody can list it.
    Held,
    /// A program is deleting the folder in the guarded one, and takes that back later.
    Deleting,
    /// The drive they are on is not there.
    Away,
}

/// What a helper asks of the computer next. One of these is one step: nothing happens in the middle of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Ask {
    /// Looks whether the drive is there.
    There,
    /// Takes the shared lock and the turn.
    Take,
    /// Gives both back.
    Give,
    /// Reads the record of guarded paths.
    Shared,
    /// Replaces the record of guarded paths.
    SaveShared(u32),
    /// Reads the record of an agent.
    Record(u8),
    /// Replaces its own record.
    Save(u32),
    /// Removes its own record.
    Forget,
    /// Looks whether the file is there that says an agent was started.
    Started(u8),
    /// Makes or removes its own such file.
    Starts(bool),
    /// Reads the list of a folder.
    List(u8),
    /// Writes a list if the folder still has the one the new one was made from.
    Write(u8, Folder, How, u32),
    /// Takes the agent off one folder while nobody has the turn, if the folder it is in can be listed and nobody
    /// deletes the folder.
    Clear(u8, bool),
    /// Has one folder follow the one it is in, if that one can be listed and nobody deletes the folder, while
    /// nobody has the turn.
    Follow(u8, bool, bool),
    /// Says in the log that a folder something is kept for has its owner's list.
    Say,
    /// The lists are as the start wants them.
    Ready,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum How {
    Same,
    Cut,
    Own,
}

/// What a helper is told.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Told {
    Done,
    Yes(bool),
    Text(u32),
    List(Folder),
    /// Windows did not do it.
    Failed,
    /// Whether the folder takes from above and whether it lets the agent do more than that one passes on.
    Follows(bool, bool),
    /// A program is deleting the folder.
    Going,
}

/// What is on the computer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Disk {
    pub folders: [Folder; 3],
    pub shared: u32,
    pub records: [u32; 3],
    pub started: [bool; 3],
    pub turn: u8,
    pub way: Way,
    /// The log says that a folder something is kept for has its owner's list.
    pub told: bool,
}

impl Disk {
    /// The project as its owner made it. Input: the entries of their own the project, beside its owner's, and the
    /// guarded folder have.
    pub fn found(values: &mut Values, top: &[Vec<u8>], own: &[Vec<u8>]) -> Self {
        let project = list(&[&[entry(0, 3, FULL, &OWNER)], top].concat());
        let guarded = list(&[own, &parts(&passed(&project))].concat());
        let child = passed(&guarded);
        Self {
            folders: [project, guarded, child].map(|list| (values.lists.number(list), false)),
            shared: values.records.number(snapshots(&[])),
            records: [NONE; 3],
            started: [false; 3],
            turn: NOBODY,
            way: Way::Free,
            told: false,
        }
    }

    /// Does one step of an agent's helper. Output: what the helper is told, none when it has to wait.
    pub fn step(&mut self, values: &mut Values, me: u8, ask: Ask) -> Option<Told> {
        let own = usize::from(me);
        let on_it = matches!(
            ask,
            Ask::List(_) | Ask::Write(..) | Ask::Clear(..) | Ask::Follow(..)
        );
        assert!(
            !on_it || self.way != Way::Away,
            "nothing is done to what is not there"
        );
        match ask {
            Ask::There => return Some(Told::Yes(self.way != Way::Away)),
            Ask::Take if self.turn != NOBODY => return None,
            Ask::Take => self.turn = me,
            Ask::Give => {
                assert_eq!(self.turn, me);
                self.turn = NOBODY;
            }
            Ask::Shared => return Some(Told::Text(self.shared)),
            Ask::SaveShared(text) => {
                assert_eq!(self.turn, me, "the record all share is written in the turn");
                self.shared = text;
            }
            Ask::Record(agent) => return Some(Told::Text(self.records[usize::from(agent)])),
            Ask::Save(text) => self.records[own] = text,
            Ask::Forget => self.records[own] = NONE,
            Ask::Started(agent) => return Some(Told::Yes(self.started[usize::from(agent)])),
            Ask::Starts(there) => self.started[own] = there,
            Ask::List(at) => return Some(Told::List(self.folders[usize::from(at)])),
            Ask::Write(at, from, how, to) => {
                assert_eq!(self.turn, me, "a list is written in the turn");
                let at = usize::from(at);
                if self.folders[at] != from {
                    return Some(Told::Yes(false));
                }
                self.folders[at] = match how {
                    How::Same => (to, from.1),
                    How::Cut => (to, true),
                    How::Own => {
                        let above = passed(&values.lists.get(self.folders[at - 1].0));
                        let (list, _) = uncut(&values.lists.get(to), &above).unwrap();
                        (values.lists.number(list), false)
                    }
                };
                return Some(Told::List(self.folders[at]));
            }
            Ask::Clear(..) | Ask::Follow(..) if self.turn != NOBODY => return None,
            Ask::Follow(at, ..) if self.way == Way::Deleting && usize::from(at) == CHILD => {
                return Some(Told::Going);
            }
            Ask::Clear(at, _) | Ask::Follow(at, ..)
                if self.way != Way::Free && usize::from(at) == CHILD =>
            {
                return Some(Told::Yes(false));
            }
            Ask::Clear(at, wrote) => {
                let (number, cut) = self.folders[usize::from(at)];
                let reach = crate::back::Reach {
                    container: &AGENTS[own],
                    wrote,
                    own: false,
                };
                if let Some(left) = reach.without(&values.lists.get(number), 1).unwrap() {
                    self.folders[usize::from(at)] = (values.lists.number(left), cut);
                }
                return Some(Told::Yes(true));
            }
            Ask::Follow(at, whole, strict) => {
                let at = usize::from(at);
                let ((above, _), (held, cut)) = (self.folders[at - 1], self.folders[at]);
                let shared = (cut && strict).then_some((self.shared, at));
                let key = (above, held, cut, me, (whole, strict), shared);
                let (now, takes, more) = match values.follows.get(&key) {
                    Some(known) => *known,
                    None => {
                        let told = followed(values, key);
                        values.follows.insert(key, told);
                        told
                    }
                };
                self.folders[at].0 = now;
                return Some(Told::Follows(takes, more));
            }
            Ask::Say => self.told = true,
            Ask::Ready => {}
        }
        Some(Told::Done)
    }

    /// The owner changes one folder in a program that has all below it follow. Inputs: the place of the folder, its
    /// entries then and whether it takes nothing from above.
    pub fn changed(&mut self, values: &mut Values, at: usize, (all, cut): (&[Vec<u8>], bool)) {
        self.folders[at] = (values.lists.number(list(all)), cut);
        for below in at + 1..self.folders.len() {
            let (held, apart) = self.folders[below];
            if apart {
                return;
            }
            let above = passed(&values.lists.get(self.folders[below - 1].0));
            if let Some(now) = renewed(&values.lists.get(held), &above, true).unwrap() {
                self.folders[below].0 = values.lists.number(now);
            }
        }
    }
}

/// What a walk below a changed folder does with one folder (`given` in `win/given.rs`).
fn followed(
    values: &mut Values,
    (above, held, cut, me, (whole, strict), shared): Following,
) -> (u32, bool, bool) {
    let sid = &AGENTS[usize::from(me)];
    let (above, list) = (passed(&values.lists.get(above)), values.lists.get(held));
    let now = follows(&list, (cut, true), &above, sid, whole).unwrap();
    let now = now.map_or(held, |now| values.lists.number(now));
    let saved = || {
        let (shared, at) = shared.expect("a cut folder below a strict one");
        let all = crate::snapshot::decode(&values.records.get(shared)).unwrap();
        Ok(all
            .snapshots
            .into_iter()
            .find(|saved| same(&saved.path, PATHS[at])))
    };
    let list = values.lists.get(now);
    let more = strict && lets_more(&list, (cut, true), &above, sid, saved).unwrap();
    (now, !cut, more)
}

pub fn snapshots(all: &[Snapshot]) -> String {
    crate::snapshot::encode(all).unwrap()
}

pub fn record(record: &Record) -> String {
    crate::grants::encode(record).unwrap()
}

/// How a wanted list is written and its entries.
pub fn how(wanted: Wanted) -> (How, Vec<u8>) {
    match wanted {
        Wanted::Same(list) => (How::Same, list),
        Wanted::Cut(list) => (How::Cut, list),
        Wanted::Own(list) => (How::Own, list),
    }
}
