use std::ffi::CStr;
use std::io;
use std::os::fd::{AsRawFd, BorrowedFd};

/// The bytes one call of the kernel may fill, in words of eight.
const WORDS: usize = 8 * 1024;

/// The attributes asked for of each entry, given back in the order of their bits.
const COMMON: [libc::attrgroup_t; 6] = [
    libc::ATTR_CMN_NAME,
    libc::ATTR_CMN_DEVID,
    libc::ATTR_CMN_OBJTYPE,
    libc::ATTR_CMN_OWNERID,
    libc::ATTR_CMN_FLAGS,
    libc::ATTR_CMN_FILEID,
];

/// What the kernel calls a folder.
const FOLDER: u32 = 2;

/// Where the attributes of an entry start: after its length and the set of those given.
const FIRST: usize = 4 + 20;

/// What a folder says of one entry in it, a link as itself.
#[derive(Debug, Clone, Copy)]
pub struct Listed<'a> {
    pub name: &'a CStr,
    pub disk: i32,
    pub number: u64,
    pub owner: u32,
    pub flags: u32,
    pub is_folder: bool,
    /// How many names the entry has, none for a folder and where the disk does not say.
    pub names: Option<u32>,
}

/// Reads one entry from its bytes, none where the disk left out one of the attributes every
/// entry needs.
fn read(entry: &[u8]) -> Option<Listed<'_>> {
    let word = |at: usize| Some(u32::from_ne_bytes(entry.get(at..at + 4)?.try_into().ok()?));
    let [common, _, _, file] = [4, 8, 12, 16].map(word);
    if COMMON
        .iter()
        .any(|one| common.is_none_or(|given| given & one == 0))
    {
        return None;
    }
    let name = FIRST + usize::try_from(word(FIRST)?).ok()?;
    let length = usize::try_from(word(FIRST + 4)?).ok()?;
    let at = FIRST + 8;
    let number = entry.get(at + 16..at + 24)?;
    let has_names = file? & libc::ATTR_FILE_LINKCOUNT != 0;
    Some(Listed {
        name: CStr::from_bytes_until_nul(entry.get(name..name + length)?).ok()?,
        disk: word(at)?.cast_signed(),
        is_folder: word(at + 4)? == FOLDER,
        owner: word(at + 8)?,
        flags: word(at + 12)?,
        number: u64::from_ne_bytes(number.try_into().ok()?),
        names: has_names.then(|| word(at + 24)).flatten(),
    })
}

/// Gives every entry of an open folder with what the folder's disk says of it, via
/// `getattrlistbulk`. It needs leave to list the folder and none of an entry, so one whose access
/// list lets nobody look at it is told as any other. Inputs: the folder, read from where its
/// handle stands, and what takes each entry.
///
/// # Errors
///
/// The system's, with some of the entries given.
#[allow(unsafe_code)]
pub fn each_listed(folder: BorrowedFd<'_>, mut each: impl FnMut(&Listed<'_>)) -> io::Result<()> {
    let mut list = libc::attrlist {
        bitmapcount: libc::ATTR_BIT_MAP_COUNT,
        reserved: 0,
        commonattr: COMMON
            .iter()
            .fold(libc::ATTR_CMN_RETURNED_ATTRS, |all, one| all | one),
        volattr: 0,
        dirattr: 0,
        fileattr: libc::ATTR_FILE_LINKCOUNT,
        forkattr: 0,
    };
    let mut room = vec![0_u64; WORDS];
    loop {
        // SAFETY: the handle is borrowed, so it stays open for the call. The list and the room are
        // locals that outlive it, and the kernel writes at most the bytes the room is said to have.
        let given = unsafe {
            libc::getattrlistbulk(
                folder.as_raw_fd(),
                (&raw mut list).cast(),
                room.as_mut_ptr().cast(),
                WORDS * size_of::<u64>(),
                0,
            )
        };
        let given = usize::try_from(given).map_err(|_| io::Error::last_os_error())?;
        if given == 0 {
            return Ok(());
        }
        let bytes: Vec<u8> = room.iter().flat_map(|word| word.to_ne_bytes()).collect();
        let mut rest = bytes.as_slice();
        for _ in 0..given {
            let length = rest
                .first_chunk::<4>()
                .map_or(0, |length| u32::from_ne_bytes(*length) as usize);
            if length < FIRST || length > rest.len() {
                return Err(io::ErrorKind::InvalidData.into());
            }
            let (entry, after) = rest.split_at(length);
            if let Some(listed) = read(entry) {
                each(&listed);
            }
            rest = after;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::fs::{self, File};
    use std::os::fd::AsFd as _;
    use std::os::macos::fs::MetadataExt as _;
    use std::os::unix::fs::MetadataExt as _;

    use super::each_listed;

    #[test]
    fn a_folder_tells_of_every_entry_what_a_look_at_it_does() {
        let held = tempfile::tempdir().expect("a folder");
        let at = |name: &str| held.path().join(name);
        for number in 0..3000 {
            fs::write(at(&format!("a file with a long name {number}")), "").expect("a file");
        }
        fs::hard_link(at("a file with a long name 7"), at("second")).expect("a second name");
        fs::create_dir(at("folder")).expect("a folder");
        std::os::unix::fs::symlink("nowhere", at("link")).expect("a link");
        crate::set_flags(File::open(at("second")).expect("a file").as_fd(), 0x8000)
            .expect("a flag");
        let mut found = BTreeMap::new();
        let folder = File::open(held.path()).expect("the folder");
        each_listed(folder.as_fd(), |entry| {
            let names = entry.names.map(u64::from);
            let told = (entry.number, entry.owner, entry.flags, entry.is_folder);
            let name = entry.name.to_str().expect("text").to_owned();
            assert!(found.insert(name, (entry.disk, told, names)).is_none());
        })
        .expect("listed");
        assert_eq!(found.len(), 3003);
        for (name, (disk, told, names)) in found {
            let now = fs::symlink_metadata(at(&name)).expect("an entry");
            assert_eq!(told, (now.ino(), now.uid(), now.st_flags(), now.is_dir()));
            assert_eq!(u64::try_from(disk).ok(), Some(now.dev()), "{name}");
            assert_eq!(names, (!now.is_dir()).then(|| now.nlink()), "{name}");
        }
    }
}
