use super::below::passed_on_by;
use super::given::busy;
use super::list::{self, Fault};
use super::private::{info, user_sid};
use super::record::STOPPED_EXIT;
use super::turn::Files;
use super::walk::{
    Left, Seen, Stopped, Visited, above, gone, opened, opened_in_time, to_list, walked,
};
use super::{Words, failing};
use crate::back::{Reach, Root, Within, goes_in};
use crate::limit::Limit;
use crate::{front, private};
use std::cell::Cell;
use std::fs::File;
use std::io;
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_TAG_INFO, FILE_STANDARD_INFO, FileAttributeTagInfo, FileStandardInfo,
};

/// What [`clear`] found: what may still let agents in, for each root, and how many files and folders
/// keep an entry for every packaged program that the agent may have written.
pub(super) struct Cleared {
    pub(super) left: Vec<Left>,
    pub(super) shared: usize,
}

/// Takes back what [`Reach`] names from a folder or file, from all that lies below it and from the
/// roots in it ([`walked`]), whoever wrote the entries and however they came there. Each list is
/// changed through a handle of its own while no other helper changes it, and nothing above a change is
/// changed with it: a link or junction loses its own entries and is not gone into. Where the agent
/// could write, a list that cannot be looked at counts as left, also one of a file that a program is
/// deleting and is not done with in time ([`opened_in_time`]), and one that is missing, which lets
/// everyone in, is given again in the agent's own folder and counts elsewhere. Inputs: the roots, the
/// first one around the others, the container SID, the places of single files and what this pass may
/// still do. Output: what is left in each root, nothing for one that is gone.
pub(super) fn clear(
    roots: &[Root<'_>],
    container: &Words,
    files: &Files,
    limit: &mut Limit,
) -> Cleared {
    let taking = Taking {
        sid: container.bytes(),
        files: Some(files),
        shared: Cell::new(0),
    };
    let left = walked(roots, limit, &mut |seen| taking.visited(seen));
    Cleared {
        left,
        shared: taking.shared.get(),
    }
}

/// Takes the container off one folder alone: what is below keeps what it inherited from it. This
/// helper has the turn. Inputs: the folder's path, the container SID and whether the agent could write
/// there, which takes the entry for every agent off, too. Output: Ok, also for a folder that is gone,
/// or why it may name the container still.
pub(super) fn alone(path: &str, container: &Words, wrote: bool) -> Result<(), Stopped> {
    let Some((above, name)) = above(path, None)? else {
        return Ok(());
    };
    match opened(&above, name)? {
        Some((held, changeable)) => off(&held, changeable, container, wrote),
        None => Ok(()),
    }
}

/// The work of [`alone`] on what is open. Inputs: the handle, whether its list may be changed through it,
/// the container SID and whether the agent could write there. Output: as [`alone`].
pub(super) fn off(
    held: &File,
    changeable: bool,
    container: &Words,
    wrote: bool,
) -> Result<(), Stopped> {
    let taking = Taking {
        sid: container.bytes(),
        files: None,
        shared: Cell::new(0),
    };
    let reach = Reach {
        container: &taking.sid,
        wrote,
        own: false,
    };
    taking.taken_off(held, changeable, true, &reach).map(|_| ())
}

/// One container being taken off files and folders. Without the places of single files this helper has
/// the turn.
struct Taking<'f> {
    sid: Vec<u8>,
    files: Option<&'f Files>,
    shared: Cell<usize>,
}

impl Taking<'_> {
    /// Takes back what is named on one file or folder and, when it is a folder that holds something
    /// here, opens it to be listed.
    fn visited<'a>(&self, seen: Seen<'_, 'a>) -> Visited<'a> {
        let mut place = seen.place;
        let (held, changeable) = match opened_in_time(seen.above, seen.name) {
            Ok(Some(opened)) => opened,
            Ok(None) => return (None, None),
            Err(Stopped::Unread(_)) if !place.wrote => return (None, None),
            Err(stopped) => return (None, Some(stopped)),
        };
        let reach = Reach {
            container: &self.sid,
            wrote: place.wrote,
            own: place.own,
        };
        let taken = self.taken_off(&held, changeable, seen.may_hold, &reach);
        let named = !matches!(taken, Ok(false));
        let mut stopped = taken.err();
        let mut entered = None;
        if seen.may_hold {
            if seen.root && place.wrote {
                place.own = passed_on_by(&held, None).is_ok();
            }
            match self.inside(&held, changeable, named, place.wrote) {
                Ok(folder) => entered = folder,
                Err(error) => stopped = stopped.or(Some(error)),
            }
        }
        let entered = entered.map(|folder| (folder, place));
        (
            entered,
            stopped.filter(|_| !gone(seen.above, seen.name, &held)),
        )
    }

    /// Does a step on the list of one file while no other helper changes it.
    fn step<T>(
        &self,
        held: &File,
        step: impl FnOnce() -> Result<T, Stopped>,
    ) -> Result<T, Stopped> {
        match self.files {
            Some(files) => files.alone(held, step).map_err(busy)?,
            None => step(),
        }
    }

    /// Takes back what is named on the list of one held file or folder. A look without any lock comes
    /// first: nobody but this helper gives the container an entry, so a list without one needs no
    /// change. Inputs: the handle, whether the list may be changed through it, whether it may be a
    /// folder and what is taken back. Output: whether anything was named, or why something may be
    /// still.
    fn taken_off(
        &self,
        held: &File,
        changeable: bool,
        folder: bool,
        reach: &Reach<'_>,
    ) -> Result<bool, Stopped> {
        const BARE: Stopped =
            Stopped::List(Fault::Unreadable("it has none, which lets everyone in"));
        let names = if reach.wrote {
            info::<FILE_STANDARD_INFO>(held, FileStandardInfo)?.NumberOfLinks
        } else {
            1
        };
        let Some(list) = list::read(held)?.list else {
            if !reach.wrote {
                return Ok(false);
            }
            if !changeable || !reach.own {
                return Err(BARE);
            }
            let private = private::list(&user_sid()?, folder);
            self.step(held, || Ok(list::give(held, &private)?))?;
            return Ok(true);
        };
        if reach.leaves(&list, names).map_err(Fault::Unreadable)? {
            self.shared.set(self.shared.get() + 1);
        }
        if reach
            .without(&list, names)
            .map_err(Fault::Unreadable)?
            .is_none()
        {
            return Ok(false);
        }
        if !changeable {
            return Err(Stopped::Fixed);
        }
        let listed = Cell::new(false);
        self.step(held, || {
            Ok(list::change(held, |list| {
                listed.set(true);
                reach.without(list, names)
            })?)
        })?;
        if listed.get() || !reach.wrote {
            return Ok(true);
        }
        Err(BARE)
    }

    /// Opens a held folder to be listed. When its owner may not list one the agent could write in, and
    /// the container was `named` on it, it has the private list from then on. Otherwise it gets one
    /// entry for its owner before all others while it is opened ([`front::let_in`]), so that a stop at
    /// any moment leaves its own list whole; one that a stop left is taken off here. Inputs: the
    /// folder, whether its list may be changed through the handle, `named` and whether the agent could
    /// write there. Output: the folder opened to list it, none for what holds nothing here and for a
    /// folder of the owner's that its owner may not list, or what failed.
    fn inside(
        &self,
        held: &File,
        changeable: bool,
        named: bool,
        wrote: bool,
    ) -> Result<Option<File>, Stopped> {
        let tag: FILE_ATTRIBUTE_TAG_INFO = info(held, FileAttributeTagInfo)?;
        match goes_in(tag.FileAttributes, tag.ReparseTag) {
            Within::Goes => {}
            Within::Away if wrote => return Err(Stopped::Elsewhere),
            Within::Ends | Within::Away => return Ok(None),
        }
        let refused = match to_list(held, 0) {
            Err(error) if error.kind() == io::ErrorKind::PermissionDenied => error,
            folder => {
                let folder = folder?;
                if wrote && changeable {
                    self.let_out(held)?;
                }
                return Ok(Some(folder));
            }
        };
        if !wrote {
            return Ok(None);
        }
        if !changeable {
            return Err(Stopped::Unread(refused));
        }
        let user = user_sid()?;
        if named {
            let own = private::list(&user, true);
            return self.step(held, || {
                list::change(held, |_| Ok(Some(own.clone())))?;
                Ok(Some(to_list(held, 0)?))
            });
        }
        self.step(held, || {
            list::change(held, |list| front::let_in(list, &user))?;
            let folder = to_list(held, 0);
            if failing("listing") {
                std::process::exit(STOPPED_EXIT);
            }
            list::change(held, |list| front::left_out(list, &user))?;
            Ok(Some(folder?))
        })
    }

    /// Takes off the entry an earlier release that was stopped left at the front of a folder's list.
    fn let_out(&self, held: &File) -> Result<(), Stopped> {
        let user = user_sid()?;
        let left = |list: &[u8]| front::left_out(list, &user);
        let found = list::read(held)?.list;
        let found = found.map(|list| left(&list)).transpose();
        if found.map_err(Fault::Unreadable)?.flatten().is_none() {
            return Ok(());
        }
        self.step(held, || Ok(list::change(held, left).map(drop)?))
    }
}
