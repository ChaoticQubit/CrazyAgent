//! What the records of the other containers say to a helper that decides whose a change of a list is.
use crate::back::Reach;
use crate::plan::{Ace, same, within};

/// A container whose access is being taken back: no helper runs its agent, and none will before its
/// next start gives it its entries again.
#[derive(Debug, Clone)]
struct Leaving {
    sid: Vec<u8>,
    wrote: Vec<String>,
}

/// What the other containers' records say: the guarded paths they name, none of which is told when one
/// of them cannot be read, so a release never brings back an original list another container may still rely
/// on; and the containers whose access is being taken back.
#[derive(Debug, Clone)]
pub struct Others {
    guarded: Option<Vec<String>>,
    leaving: Vec<Leaving>,
}

impl Default for Others {
    /// What is known where there is no other record.
    fn default() -> Self {
        Self {
            guarded: Some(Vec::new()),
            leaving: Vec::new(),
        }
    }
}

impl Others {
    /// Takes note of one record. Inputs: the container's SID, the entries its record has and whether the file
    /// is there that a start makes and a release removes before it takes anything back.
    pub fn add(&mut self, sid: Vec<u8>, entries: &[Ace], started: bool) {
        let of = |wanted: fn(&Ace) -> bool| {
            let entries = entries.iter().filter(move |entry| wanted(entry));
            entries.map(|entry| entry.path.clone()).collect::<Vec<_>>()
        };
        if !started {
            self.leaving.push(Leaving {
                sid,
                wrote: of(|entry| entry.access.writes_below()),
            });
        }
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

    /// What the containers leave at a path whose access is being taken back. Input: the path.
    pub fn leaving<'a>(&'a self, path: &str) -> Vec<Reach<'a>> {
        let leaving = self.leaving.iter().map(|leaving| Reach {
            container: &leaving.sid,
            wrote: leaving.wrote.iter().any(|root| within(path, root)),
            own: false,
        });
        leaving.collect()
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
