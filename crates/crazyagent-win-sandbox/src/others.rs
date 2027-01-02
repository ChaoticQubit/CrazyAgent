//! What the records of the other containers say to a helper that decides whose a change of a list is.
use crate::back::Reach;
use crate::grants::{Clearing, Record};
use crate::plan::{Ace, same, within};

/// A container whose access is being taken back in some folders: a helper may be at it right now, or was
/// stopped, so each of its entries there is still on a list or is not.
#[derive(Debug, Clone)]
struct Leaving {
    sid: Vec<u8>,
    /// None where it is everywhere: no helper runs its agent, and none will before its next start gives it its
    /// entries again.
    clearing: Option<Vec<Clearing>>,
    wrote: Vec<String>,
}

impl Leaving {
    /// What the container leaves at a path, none where its access stays.
    fn at(&self, path: &str) -> Option<Reach<'_>> {
        let inside = |root: &&Clearing| within(path, &root.path);
        let clearing = self.clearing.as_deref();
        if clearing.is_some_and(|roots| !roots.iter().any(|root| inside(&root))) {
            return None;
        }
        let mut cleared = clearing.unwrap_or_default().iter().filter(inside);
        let wrote = cleared.any(|root| root.wrote);
        let everywhere = clearing.is_none() && self.wrote.iter().any(|root| within(path, root));
        Some(Reach {
            container: &self.sid,
            wrote: wrote || everywhere,
            own: false,
        })
    }
}

/// What the other containers' records say: the guarded paths they name, none of which is told when one
/// of them cannot be read, so a release never brings back an original list another container may still rely
/// on; and the containers whose access is being taken back.
#[derive(Debug, Clone)]
pub struct Others {
    guarded: Option<Vec<String>>,
    /// The ones among them in which nobody makes anything.
    shut: Vec<String>,
    leaving: Vec<Leaving>,
    agents: Vec<Vec<u8>>,
}

/// Whether other containers guard a path itself, and whether they guard a folder around it in which nobody makes
/// anything; both where one of their records cannot be read.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Standing {
    pub here: bool,
    pub around: bool,
}

impl From<bool> for Standing {
    /// How a path stands where only the path itself is asked for.
    fn from(here: bool) -> Self {
        Self {
            here,
            around: false,
        }
    }
}

impl Default for Others {
    /// What is known where there is no other record.
    fn default() -> Self {
        Self {
            guarded: Some(Vec::new()),
            shut: Vec::new(),
            leaving: Vec::new(),
            agents: Vec::new(),
        }
    }
}

impl Others {
    /// Takes note of one record. Inputs: the container's SID, its record and whether the file
    /// is there that a start makes and a release removes before it takes anything back.
    pub fn add(&mut self, sid: Vec<u8>, record: &Record, started: bool) {
        let of = |wanted: fn(&Ace) -> bool| {
            let entries = record.entries.iter().filter(move |entry| wanted(entry));
            entries.map(|entry| entry.path.clone()).collect::<Vec<_>>()
        };
        self.agents.push(sid.clone());
        if !started || !record.clearing.is_empty() {
            self.leaving.push(Leaving {
                sid,
                clearing: started.then(|| record.clearing.clone()),
                wrote: of(|entry| entry.access.writes_below()),
            });
        }
        self.shut.extend(of(|entry| entry.access.shuts()));
        if let Some(guarded) = &mut self.guarded {
            guarded.extend(of(|entry| entry.access.cuts()));
        }
    }

    /// Takes note that a record cannot be read.
    pub fn unread(&mut self) {
        self.guarded = None;
    }

    /// Whether another container still guards `path`.
    pub fn guard(&self, path: &str) -> bool {
        let guards = |paths: &Vec<String>| paths.iter().any(|guarded| same(guarded, path));
        self.guarded.as_ref().is_none_or(guards)
    }

    /// How other containers still guard a path and the folders around it. Input: the path.
    pub fn standing(&self, path: &str) -> Standing {
        let mut shut = self.shut.iter();
        let around = shut.any(|guarded| within(path, guarded) && !same(path, guarded));
        Standing {
            here: self.guard(path),
            around: self.guarded.is_none() || around,
        }
    }

    /// The containers of all agents that have a record. Input: the SID of this one's.
    pub fn agents<'a>(&'a self, sid: &'a [u8]) -> Vec<&'a [u8]> {
        let others = self.agents.iter().map(Vec::as_slice);
        others.chain([sid]).collect()
    }

    /// What the containers leave at a path whose access is being taken back. Input: the path.
    pub fn leaving<'a>(&'a self, path: &str) -> Vec<Reach<'a>> {
        self.leaving.iter().filter_map(|one| one.at(path)).collect()
    }

    /// What is taken off the saved list of a path: first what the container being taken off leaves there, and
    /// then what those leave whose access is being taken back beside it. Inputs: the path, that container's
    /// SID and whether its agent could write there.
    pub fn reaches<'a>(&'a self, path: &str, sid: &'a [u8], wrote: bool) -> Vec<Reach<'a>> {
        let own = Reach {
            container: sid,
            wrote,
            own: false,
        };
        std::iter::once(own).chain(self.leaving(path)).collect()
    }
}
