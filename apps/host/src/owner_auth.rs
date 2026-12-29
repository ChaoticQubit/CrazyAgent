pub use bus_gateway::owner_client::{
    Identity, KEYS, KeyRoot, OwnerError, open_root, packet, read_capability,
};
use bus_gateway::owner_client::{failure, io};
#[cfg(windows)]
pub use bus_gateway::owner_client::{plain_entry, private_refusal};

use kernel_common::file_ext::FileExt;
use packet::{OWNER_PACKET_BYTES, OwnerToken, owner_token};
use std::fs::File;
use std::sync::Mutex;
use subtle::ConstantTimeEq;

/// What an owner slot admits: the engine's owner admission. Two admissions of the same
/// owner differ only in their epoch, and a newer epoch replaces an older one.
pub trait Admitted: Clone + PartialEq {
    /// Whether both admissions name the same owner of the same engine run.
    fn same_owner(&self, other: &Self) -> bool;

    /// The owner epoch of the admission.
    fn epoch(&self) -> i64;
}

/// One owner capability file this host made, for a failed start to unlink again.
pub struct Created {
    pub name: &'static str,
    pub identity: Identity,
    pub file: File,
}

/// The outcome of a publication: the slot kept its registration, or it changed, with the
/// admission it held before and whether a fresh capability was written.
pub enum Published<A> {
    Unchanged,
    Changed {
        previous: A,
        written: Result<(), OwnerError>,
    },
}

struct Slot<A> {
    active: bool,
    admission: A,
    token: OwnerToken,
    file: Option<File>,
    identity: Identity,
    closed: u64,
}

impl<A> Slot<A> {
    /// The slot's held capability file, which Windows cleanup closes after it marks the
    /// delete, so the name goes then. Output: the file, or `owner_authority_unavailable`
    /// once cleanup has closed it.
    fn held(&self) -> Result<&File, OwnerError> {
        self.file
            .as_ref()
            .ok_or_else(|| failure("owner_authority_unavailable"))
    }

    /// Whether the slot's capability file is still the recorded file and still holds the
    /// slot's token, compared in constant time. Inputs: the root and the slot index.
    /// Output: the answer, or the refusal or I/O error.
    fn held_unchanged(&self, root: &KeyRoot, index: usize) -> Result<bool, OwnerError> {
        let file = self.held()?;
        root.verify_key(KEYS[index], file, self.identity)?;
        let mut observed = owner_token();
        file.read_exact_at(&mut **observed, 0).map_err(io)?;
        Ok(bool::from(self.token.ct_eq(&**observed)))
    }
}

/// The two owner slots of one owner generation, the terminal's at index 0 and the desktop
/// app's at index 1, each with its registration, its capability and the held file, and the
/// generation folder the host holds for them, which every owner check reads.
pub struct OwnerKeys<A> {
    root: KeyRoot,
    slots: Mutex<[Slot<A>; 2]>,
}

impl<A: Admitted> OwnerKeys<A> {
    /// Makes both capability files new in the root, each with a fresh token, and holds them
    /// and a handle of the root of its own. Each file made is pushed to `created` first, so a
    /// failed start can unlink it.
    /// Inputs: the root, each slot's activity and admission, and the made list. Output:
    /// the keys, or the refusal or I/O error.
    pub fn create(
        root: &KeyRoot,
        registrations: [(bool, A); 2],
        created: &mut Vec<Created>,
    ) -> Result<Self, OwnerError> {
        let mut slots = Vec::with_capacity(KEYS.len());
        for (i, (active, admission)) in registrations.into_iter().enumerate() {
            let file = root.open_key(KEYS[i], true)?;
            created.push(Created {
                name: KEYS[i],
                identity: Identity::of_file(&file)?,
                file: file.try_clone().map_err(io)?,
            });
            let mut token = owner_token();
            getrandom::fill(&mut **token).map_err(|_| failure("owner_entropy_unavailable"))?;
            file.write_all_at(&**token, 0).map_err(io)?;
            file.sync_all().map_err(io)?;
            let identity = Identity::of_file(&file)?;
            root.verify_key(KEYS[i], &file, identity)?;
            slots.push(Slot {
                active,
                admission,
                token,
                file: Some(file),
                identity,
                closed: 0,
            });
        }
        root.verify()?;
        let slots: [Slot<A>; 2] = slots
            .try_into()
            .map_err(|_| failure("owner_registration_count"))?;
        Ok(Self {
            root: root.try_clone()?,
            slots: Mutex::new(slots),
        })
    }

    /// Admits one owner packet: the magic and tag name a slot, its capability file is still
    /// the recorded one holding the slot's token, the socket is unchanged, and the slot is
    /// active with the packet's token equal to its own, compared in constant time. Inputs:
    /// the packet and the socket check. Output: the slot's admission, or the refusal.
    pub fn authenticate(
        &self,
        packet: &[u8; OWNER_PACKET_BYTES],
        socket_unchanged: impl FnOnce() -> Result<bool, OwnerError>,
    ) -> Result<A, OwnerError> {
        let refused = || failure("owner_authentication_failed");
        let (mark, token) = packet.split_at(5);
        let named = match mark {
            [b'C', b'A', b'O', b'1', named @ (0 | 1)] => usize::from(*named),
            _ => return Err(refused()),
        };
        let slots = self.lock()?;
        let slot = &slots[named];
        if !slot.held_unchanged(&self.root, named)? {
            return Err(failure("owner_capability_content_changed"));
        }
        if !socket_unchanged()? {
            return Err(failure("owner_socket_replaced"));
        }
        let admitted = slot.active && bool::from(slot.token.ct_eq(token));
        if admitted {
            Ok(slot.admission.clone())
        } else {
            Err(refused())
        }
    }

    /// Confirms an admission is still the one an active slot holds, its capability file is
    /// unchanged and the socket is the one bound. Inputs: the admission and the
    /// socket check. Output: Ok, `owner_grant_stale_or_revoked`, or
    /// `owner_capability_content_changed`.
    pub fn verify_admitted(
        &self,
        admission: &A,
        socket_unchanged: impl FnOnce() -> Result<bool, OwnerError>,
    ) -> Result<(), OwnerError> {
        let slots = self.lock()?;
        let (index, slot) = slots
            .iter()
            .enumerate()
            .find(|(_, slot)| slot.active && &slot.admission == admission)
            .ok_or_else(|| failure("owner_grant_stale_or_revoked"))?;
        if !slot.held_unchanged(&self.root, index)? || !socket_unchanged()? {
            return Err(failure("owner_capability_content_changed"));
        }
        Ok(())
    }

    /// Makes a committed registration the one a slot admits, with a fresh capability when it
    /// is active. A late one never replaces a newer epoch of the same owner nor reopens a
    /// slot closed at its own epoch, and one from a control sent before the slot's last
    /// close is adopted closed. Inputs: the slot, the activity, the admission and
    /// the control's place in submit order. Output: the outcome, or the lock refusal.
    pub fn publish(
        &self,
        index: usize,
        active: bool,
        admission: A,
        submitted: u64,
    ) -> Result<Published<A>, OwnerError> {
        assert!(index < KEYS.len());
        let root = &self.root;
        let mut slots = self.lock()?;
        let slot = &mut slots[index];
        let active = active && submitted > slot.closed;
        if slot.admission == admission && slot.active == active {
            return Ok(Published::Unchanged);
        }
        if slot.admission.same_owner(&admission)
            && (admission.epoch() < slot.admission.epoch()
                || admission.epoch() == slot.admission.epoch() && active && !slot.active)
        {
            return Ok(Published::Unchanged);
        }
        let previous = slot.admission.clone();
        let written = (|| {
            slot.active = false;
            if active {
                let mut token = owner_token();
                getrandom::fill(&mut **token).map_err(|_| failure("owner_entropy_unavailable"))?;
                let file = slot.held()?;
                root.verify_key(KEYS[index], file, slot.identity)?;
                file.write_all_at(&**token, 0).map_err(io)?;
                file.sync_all().map_err(io)?;
                root.verify_key(KEYS[index], file, slot.identity)?;
                slot.token = token;
            }
            slot.active = active;
            slot.admission = admission;
            Ok(())
        })();
        Ok(Published::Changed { previous, written })
    }

    /// Refuses one slot at once and keeps its epoch; only a control sent after the close
    /// opens it again. Inputs: the slot and the close's place in submit order. Output: the
    /// admission the slot held, or the lock refusal.
    pub fn close(&self, index: usize, submitted: u64) -> Result<A, OwnerError> {
        assert!(index < KEYS.len());
        let mut slots = self.lock()?;
        let slot = &mut slots[index];
        let before = slot.closed;
        slot.active = false;
        slot.closed = slot.closed.max(submitted);
        assert!(slot.closed >= before);
        Ok(slot.admission.clone())
    }

    /// Unlinks both capability files, each only while it is still the file this host made,
    /// trying both even after one fails; Windows then closes each held file so its name
    /// goes. Output: Ok, or the first failure.
    pub fn cleanup(&self) -> Result<(), OwnerError> {
        let mut slots = self.lock()?;
        KEYS.iter()
            .zip(slots.iter_mut())
            .map(|(name, slot)| {
                let unlinked =
                    self.root
                        .unlink_owned(name, slot.identity, false, slot.file.as_ref());
                #[cfg(windows)]
                drop(slot.file.take());
                unlinked
            })
            .fold(Ok(()), Result::and)
    }

    /// Each slot's activity and admission, in slot order, with no token. Output: the
    /// registrations, or the lock refusal.
    pub fn registrations(&self) -> Result<[(bool, A); 2], OwnerError> {
        let slots = self.lock()?;
        Ok([0, 1].map(|i| (slots[i].active, slots[i].admission.clone())))
    }

    /// The size of the type a slot holds its token in, read from the slot's own field.
    /// Output: the size in bytes.
    #[cfg(test)]
    fn token_size() -> usize {
        fn field<S, T>(_: for<'a> fn(&'a S) -> &'a T) -> usize {
            size_of::<T>()
        }
        field::<Slot<A>, _>(|slot| &slot.token)
    }

    /// The slots, locked. Output: the guard, or `owner_authority_unavailable` once a holder
    /// panicked.
    fn lock(&self) -> Result<std::sync::MutexGuard<'_, [Slot<A>; 2]>, OwnerError> {
        self.slots
            .lock()
            .map_err(|_| failure("owner_authority_unavailable"))
    }
}

#[cfg(test)]
mod tests;
