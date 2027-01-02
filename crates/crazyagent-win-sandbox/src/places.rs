use crate::dacl::{DRIVE_ROOT_RIGHTS, holds_allow, spans, with_allow, without_allow};

/// The name of the one capability every agent's container carries and no other program's does.
/// It never changes: entries that name it stay on a computer until CrazyAgent is removed.
pub const CAPABILITY_NAME: &str = "crazyagent.agents";
/// The SID Windows derives from [`CAPABILITY_NAME`], the one an access entry names:
/// `S-1-15-3-1024-` and the SHA-256 of the name in capitals as eight numbers.
pub const CAPABILITY: [u8; 48] = [
    1, 10, 0, 0, 0, 0, 0, 15, 3, 0, 0, 0, 0, 4, 0, 0, 241, 45, 34, 4, 125, 146, 107, 161, 64, 233,
    54, 116, 90, 192, 186, 31, 52, 248, 87, 122, 23, 61, 104, 94, 102, 121, 137, 67, 245, 158, 174,
    137,
];

/// Reading and writing as a whole, which git asks of the null device.
const NULL_DEVICE_RIGHTS: u32 = 0x0012_019F;
/// Seeing that a folder or device is there and its dates, and waiting on it: no names in it,
/// no contents, no change.
const SEEN_ONLY: u32 = DRIVE_ROOT_RIGHTS;
/// The most characters a drive's lasting name takes.
const VOLUME_ROOT_CHARS: usize = 49;

/// The four kinds of place an administrator opens to CrazyAgent's agents.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    NullDevice,
    MountManager,
    UsersFolder,
    DriveRoot,
}

/// One kind of place, the rights agents get on the object itself, and its name for the owner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Opening {
    pub kind: Kind,
    pub rights: u32,
    pub what: &'static str,
}

/// Everything the administrator step opens, for [`CAPABILITY`] alone: each on the object
/// itself, inherited by nothing, never what is inside.
pub const OPENINGS: [Opening; 4] = [
    Opening {
        kind: Kind::NullDevice,
        rights: NULL_DEVICE_RIGHTS,
        what: "the null device",
    },
    Opening {
        kind: Kind::MountManager,
        rights: SEEN_ONLY,
        what: "the drive-letter service",
    },
    Opening {
        kind: Kind::UsersFolder,
        rights: SEEN_ONLY,
        what: "the Users folder itself",
    },
    Opening {
        kind: Kind::DriveRoot,
        rights: SEEN_ONLY,
        what: "the top folder of a drive itself",
    },
];

impl Kind {
    /// The kind's line of [`OPENINGS`]. Output: the line.
    pub fn opening(self) -> &'static Opening {
        OPENINGS
            .iter()
            .find(|opening| opening.kind == self)
            .expect("every kind has a line")
    }

    /// Whether the kind is a device, whose access list Windows makes anew at each restart.
    /// Output: the answer.
    pub fn device(self) -> bool {
        matches!(self, Self::NullDevice | Self::MountManager)
    }

    /// Whether the list lets a program in that carries [`CAPABILITY`]. Input: the list of a
    /// place of this kind. Output: the answer, false for a malformed list.
    pub fn is_open(self, list: &[u8]) -> bool {
        holds_allow(list, &CAPABILITY, self.opening().rights)
    }

    /// The list with this kind's one entry for [`CAPABILITY`] and nothing else changed. Input:
    /// the list. Output: the new list, none when it is open already, or why it cannot be read.
    pub fn opened(self, list: &[u8]) -> Result<Option<Vec<u8>>, &'static str> {
        with_allow(list, &CAPABILITY, self.opening().rights)
    }

    /// The list without the entry [`Self::opened`] adds and nothing else changed. Input: the
    /// list. Output: the new list, none when it holds no such entry, or why it cannot be read.
    pub fn closed(self, list: &[u8]) -> Result<Option<Vec<u8>>, &'static str> {
        without_allow(list, &CAPABILITY, self.opening().rights)
    }
}

/// Whether two lists hold the same entries, byte for byte and in the same order; the unused
/// room after them is not compared. Inputs: the lists. Output: the answer, false for a
/// malformed one.
pub fn same_entries(one: &[u8], other: &[u8]) -> bool {
    each(one).is_some_and(|entries| Some(entries) == each(other))
}

/// Whether two lists hold the same entries in the same order once each entry counts where it comes first:
/// the same one again changes nothing. Inputs: the lists. Output: the answer, false for a malformed one.
pub fn same_but_repeats(one: &[u8], other: &[u8]) -> bool {
    let first = |list: &[u8]| {
        each(list).map(|entries| {
            let mut kept: Vec<Vec<u8>> = Vec::new();
            for entry in entries {
                if !kept.contains(&entry) {
                    kept.push(entry);
                }
            }
            kept
        })
    };
    first(one).is_some_and(|entries| Some(entries) == first(other))
}

/// The entries of a list, none when it is malformed.
fn each(list: &[u8]) -> Option<Vec<Vec<u8>>> {
    let entries = spans(list).ok()?.into_iter();
    Some(entries.map(|span| list[span.range].to_vec()).collect())
}

/// Whether a text is the lasting name of a drive's top folder, which stays the same when the
/// drive gets another letter: `\\?\Volume{`, an identifier and `}\`. Input: the text. Output:
/// the answer.
pub fn is_volume_root(text: &str) -> bool {
    let id = text
        .strip_prefix(r"\\?\Volume{")
        .and_then(|rest| rest.strip_suffix(r"}\"));
    text.len() == VOLUME_ROOT_CHARS
        && id.is_some_and(|id| {
            id.bytes().enumerate().all(|(at, byte)| match at {
                8 | 13 | 18 | 23 => byte == b'-',
                _ => byte.is_ascii_hexdigit(),
            })
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dacl::{ALL_APPLICATION_PACKAGES, SYSTEM, entries, list_from, package};
    use sha2::{Digest, Sha256};

    #[test]
    fn the_capabilitys_identifier_is_the_one_windows_derives_from_its_name() {
        let name: Vec<u8> = CAPABILITY_NAME
            .to_uppercase()
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        assert_eq!(CAPABILITY[16..], Sha256::digest(name)[..]);
        assert_eq!(
            CAPABILITY[..16],
            [1, 10, 0, 0, 0, 0, 0, 15, 3, 0, 0, 0, 0, 4, 0, 0]
        );
        assert!(package(&CAPABILITY));
    }

    /// A list with room left at its end, holding a deny, an allow and an inherited allow.
    fn held() -> Vec<u8> {
        let entry = |kind: u8, flags: u8, mask: u32, sid: &[u8]| {
            let length = u16::try_from(8 + sid.len()).unwrap();
            let mut bytes = vec![kind, flags];
            bytes.extend(length.to_le_bytes());
            bytes.extend(mask.to_le_bytes());
            bytes.extend_from_slice(sid);
            bytes
        };
        let mut list = list_from(
            &[2, 0, 8, 0, 0, 0, 0, 0],
            &[
                entry(1, 0, 2, &ALL_APPLICATION_PACKAGES),
                entry(0, 0, 0x001F_01FF, &SYSTEM),
                entry(0, 0x10, 0x0012_0089, &ALL_APPLICATION_PACKAGES),
            ],
        )
        .unwrap();
        list.extend([0; 12]);
        let size = u16::try_from(list.len()).unwrap();
        list[2..4].copy_from_slice(&size.to_le_bytes());
        list
    }

    #[test]
    fn the_step_opens_four_kinds_of_place_with_the_rights_the_owner_agreed_to() {
        let table = OPENINGS.map(|opening| (opening.kind, opening.rights));
        assert_eq!(
            table,
            [
                (Kind::NullDevice, 0x0012_019F),
                (Kind::MountManager, 0x0010_0080),
                (Kind::UsersFolder, 0x0010_0080),
                (Kind::DriveRoot, 0x0010_0080),
            ]
        );
        assert_eq!(
            OPENINGS.map(|opening| opening.kind.device()),
            [true, true, false, false]
        );
    }

    #[test]
    fn opening_a_place_adds_one_entry_for_the_object_itself_and_closing_it_gives_the_list_back() {
        for opening in OPENINGS {
            let before = held();
            assert!(!opening.kind.is_open(&before));
            let after = opening.kind.opened(&before).unwrap().unwrap();
            assert!(opening.kind.is_open(&after));
            assert_eq!(opening.kind.opened(&after), Ok(None), "a second run");
            let found = entries(&after).unwrap();
            assert_eq!(found.len(), 4);
            assert_eq!(
                (found[2].allows, found[2].flags, found[2].mask, found[2].sid),
                (true, 0, opening.rights, &CAPABILITY[..])
            );
            let mut others = found.clone();
            others.remove(2);
            assert_eq!(others, entries(&before).unwrap());
            assert_eq!(opening.kind.closed(&after).unwrap().unwrap(), before);
            assert_eq!(opening.kind.closed(&before), Ok(None));
        }
    }

    #[test]
    fn a_list_that_cannot_be_read_is_never_open_and_never_rewritten() {
        let mut broken = held();
        broken[10] = 0xFF;
        for opening in OPENINGS {
            assert!(!opening.kind.is_open(&broken));
            assert!(opening.kind.opened(&broken).is_err());
            assert!(opening.kind.closed(&broken).is_err());
        }
        assert!(!same_entries(&broken, &broken));
    }

    #[test]
    fn lists_are_the_same_when_every_entry_is_whatever_room_is_left() {
        let list = held();
        let mut short = list[..list.len() - 12].to_vec();
        let size = u16::try_from(short.len()).unwrap();
        short[2..4].copy_from_slice(&size.to_le_bytes());
        assert!(same_entries(&list, &short));
        let opened = Kind::DriveRoot.opened(&list).unwrap().unwrap();
        assert!(!same_entries(&list, &opened));
    }

    #[test]
    fn only_the_lasting_name_of_a_drives_top_folder_is_one() {
        let good = r"\\?\Volume{0a1b2c3d-1122-3344-5566-77889900aabb}\";
        assert!(is_volume_root(good));
        for bad in [
            "",
            r"C:\",
            r"\\?\C:\",
            r"\\?\Volume{0a1b2c3d-1122-3344-5566-77889900aabb}",
            r"\\?\Volume{0a1b2c3d-1122-3344-5566-77889900aabb}\a",
            r"\\?\Volume{0a1b2c3d-1122-3344-5566-77889900aab\}\",
            r"\\.\Volume{0a1b2c3d-1122-3344-5566-77889900aabb}\",
        ] {
            assert!(!is_volume_root(bad), "{bad}");
        }
    }
}
