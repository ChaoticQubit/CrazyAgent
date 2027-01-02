use super::{all_pids, birth, signal_born};
use std::collections::HashMap;
use std::ffi::{CStr, CString};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

/// The operation a process is asked about, and the filter that names a path for it, with the flag
/// that keeps the question out of the system's log of denials.
const WRITE: &CStr = c"file-write-data";
const OF_A_PATH: libc::c_int = 1 | 0x4000_0000;

/// The wait between two looks, for signalled processes to be gone.
const PAUSE: Duration = Duration::from_millis(1);

/// The most bytes read of a program's name, twice as many as the kernel keeps of one.
const NAME_BYTES: usize = 64;

type Check =
    unsafe extern "C" fn(libc::pid_t, *const libc::c_char, libc::c_int, ...) -> libc::c_int;

/// A folder as the disk has it: its disk, its number and when it last changed.
#[derive(PartialEq)]
struct Seen(u64, u64, (i64, i64));

impl Seen {
    /// What is at a path now, none for anything but a real folder.
    fn at(path: &Path) -> Option<Self> {
        let found = std::fs::symlink_metadata(path).ok()?;
        let changed = (found.ctime(), found.ctime_nsec());
        found
            .is_dir()
            .then(|| Self(found.dev(), found.ino(), changed))
    }
}

/// A sandbox's own folder and the folder around it, which no process in that sandbox may write into.
#[derive(PartialEq)]
struct Folders {
    own: CString,
    around: CString,
    /// The sandbox's own folder, by its disk and number, and the one around it, which changes when
    /// another folder takes the place of the first.
    seen: ((u64, u64), Seen),
}

impl Folders {
    /// The folders of the sandbox whose own folder this is, none unless both are there as real
    /// folders, since a sandbox reads as closed to a path with nothing at it.
    fn of(own: &Path) -> Option<Self> {
        let around = own.parent()?;
        let outer = Seen::at(around)?;
        let Seen(disk, number, _) = Seen::at(own)?;
        let text = |path: &Path| {
            let path = path.canonicalize().ok()?;
            CString::new(path.as_os_str().as_bytes()).ok()
        };
        Some(Self {
            own: text(own)?,
            around: text(around)?,
            seen: ((disk, number), outer),
        })
    }
}

/// Where a process is, as the system tells it.
#[derive(Debug, PartialEq)]
enum Inside {
    /// In none of the sandboxes looked for. A process that is ending, or gone, reads so too.
    Outside,
    /// In the sandbox with this place among those looked for.
    In(usize),
    /// The system gave no plain answer.
    Untold,
}

/// What one look found.
#[derive(Default)]
struct Look {
    /// The processes found in a sandbox, by its place among those looked for and their number.
    found: Vec<(usize, i32)>,
    /// Whether a process was there that may be in one of the sandboxes, or may have started one in it
    /// since the list was made.
    unsure: bool,
}

/// Each process, by its number and unique id, that the look before found outside every sandbox it
/// looked for, or ended. Its end holds nothing up.
type Settled = HashMap<i32, u64>;

/// Ends every process in each of some sandboxes, also those that lost the process that started them,
/// and looks until none is left. A sandbox is told by its own folder: a process is in it when it is
/// sandboxed, may write into that folder and may not write into the folder around it. Inputs: those
/// folders and how long to try for all of them together. Output: the answer for each, in their order:
/// nothing when none of its processes runs any more, else the name and number of each that still does,
/// or no name when it cannot be told whether one does.
pub fn end_boxed(owns: &[PathBuf], wait: Duration) -> Vec<Result<(), Vec<String>>> {
    match check() {
        Some(check) => ended(check, owns, wait, |asked, settled| {
            look(|pid| inside(check, pid, asked), settled)
        }),
        None => vec![Err(Vec::new()); owns.len()],
    }
}

/// [`end_boxed`] with the system's check and what looks once.
fn ended(
    check: Check,
    owns: &[PathBuf],
    wait: Duration,
    mut look: impl FnMut(&[(usize, Folders)], &mut Settled) -> Option<Look>,
) -> Vec<Result<(), Vec<String>>> {
    let until = Instant::now() + wait;
    let mut settled = Settled::new();
    let mut answers: Vec<Option<Result<(), Vec<String>>>> = vec![None; owns.len()];
    loop {
        let mut asked = Vec::new();
        for (place, own) in owns.iter().enumerate() {
            if answers[place].is_some() {
                continue;
            }
            match Folders::of(own).filter(|folders| is_told(check, folders)) {
                Some(folders) => asked.push((place, folders)),
                None => answers[place] = Some(Err(Vec::new())),
            }
        }
        if asked.is_empty() {
            break;
        }
        let looked = look(&asked, &mut settled);
        let whole = looked.as_ref().is_some_and(|look| !look.unsure);
        let found = looked.unwrap_or_default().found;
        for (place, folders) in &asked {
            if Folders::of(&owns[*place]).as_ref() != Some(folders) {
                settled.clear();
            } else if whole && found.iter().all(|(of, _)| of != place) {
                answers[*place] = Some(Ok(()));
            }
        }
        if Instant::now() >= until {
            for (place, _) in asked {
                let there = found.iter().filter(|(of, _)| *of == place);
                let names = || there.filter_map(|(_, pid)| named(*pid)).collect();
                answers[place].get_or_insert_with(|| Err(names()));
            }
            break;
        }
        std::thread::sleep(PAUSE);
    }
    let told = answers.into_iter();
    told.map(|answer| answer.expect("each sandbox was answered for"))
        .collect()
}

/// Looks at every process once and kills those of the sandboxes. Inputs: what tells where a process
/// is, and what is settled, which is brought up to date. A settled process that still runs is asked
/// about again, since it may have entered a sandbox. Output: what it found, none when the processes
/// cannot be listed.
fn look(inside: impl Fn(i32) -> Inside, settled: &mut Settled) -> Option<Look> {
    let mut pids = all_pids().ok()?;
    pids.retain(|pid| *pid > 0);
    pids.sort_unstable_by_key(|pid| settled.contains_key(pid));
    let mut look = Look::default();
    let mut now = HashMap::with_capacity(pids.len());
    for pid in pids {
        let before = settled.get(&pid);
        let Some(born) = birth(pid) else {
            look.unsure |= before.is_none();
            continue;
        };
        let unique = born.ids.unique;
        let known = before == Some(&unique);
        if born.ended {
            look.unsure |= !known;
            now.insert(pid, unique);
            continue;
        }
        let same = || birth(pid).is_some_and(|after| after.ids.unique == unique && !after.ended);
        match inside(pid) {
            Inside::Outside if known => {
                now.insert(pid, unique);
            }
            _ if !same() => look.unsure = true,
            Inside::Outside => {
                now.insert(pid, unique);
            }
            Inside::Untold => look.unsure = true,
            Inside::In(place) => {
                look.found.push((place, pid));
                let _ = signal_born(pid, &born, libc::SIGKILL);
            }
        }
    }
    *settled = now;
    Some(look)
}

/// Finds `sandbox_check`, which the macOS SDK does not declare. Output: it, none on a macOS without.
#[allow(unsafe_code)]
fn check() -> Option<Check> {
    static CALL: OnceLock<Option<Check>> = OnceLock::new();
    *CALL.get_or_init(|| {
        // SAFETY: the name is a C string and the handle stands for every loaded library.
        let found = unsafe { libc::dlsym(libc::RTLD_DEFAULT, c"sandbox_check".as_ptr()) };
        if found.is_null() {
            return None;
        }
        // SAFETY: libsystem_sandbox defines the symbol with exactly this signature.
        Some(unsafe { std::mem::transmute::<*mut libc::c_void, Check>(found) })
    })
}

/// What the system says of a process and a path.
const MAY: libc::c_int = 0;
const MAY_NOT: libc::c_int = 1;

/// What the system says of a process and no operation: whether it is in any sandbox.
const IN_NONE: libc::c_int = 0;
const IN_ONE: libc::c_int = 1;

/// Asks whether a process may write into the sandbox's own folder and into the one around it.
/// Output: both answers, [`MAY`], [`MAY_NOT`] or an error's.
#[allow(unsafe_code)]
fn asked(check: Check, pid: i32, folders: &Folders) -> [libc::c_int; 2] {
    [&folders.own, &folders.around].map(|path| {
        // SAFETY: this filter takes one path, a C string that outlives the call, as is the operation.
        unsafe { check(pid, WRITE.as_ptr(), OF_A_PATH, path.as_ptr()) }
    })
}

/// Whether the question tells one sandbox from no sandbox: this process, which is in none, may write
/// into both folders. Without that a program outside would read as one inside.
fn is_told(check: Check, folders: &Folders) -> bool {
    asked(check, std::process::id().cast_signed(), folders) == [MAY, MAY]
}

/// Where a process is among the sandboxes looked for. Inputs: the system's check, its number and the
/// folders of each sandbox with its place.
#[allow(unsafe_code)]
fn inside(check: Check, pid: i32, asked: &[(usize, Folders)]) -> Inside {
    // SAFETY: with no operation the call reads no further argument.
    let boxed = unsafe { check(pid, std::ptr::null(), 0) };
    let each = asked.iter();
    judged(
        boxed,
        each.map(|(place, folders)| (*place, self::asked(check, pid, folders))),
    )
}

/// Where the system's answers put a process. Inputs: whether it is in any sandbox, and for each of
/// those looked for its place and the answers of [`asked`], read only for a process that is in one.
fn judged(boxed: libc::c_int, answers: impl Iterator<Item = (usize, [libc::c_int; 2])>) -> Inside {
    match boxed {
        IN_NONE => return Inside::Outside,
        IN_ONE => {}
        _ => return Inside::Untold,
    }
    let mut untold = false;
    for (place, answer) in answers {
        match answer {
            [MAY, MAY_NOT] => return Inside::In(place),
            [MAY | MAY_NOT, MAY | MAY_NOT] => {}
            _ => untold = true,
        }
    }
    match untold {
        true => Inside::Untold,
        false => Inside::Outside,
    }
}

/// A running process as the owner can find it: its program's name and its number. Output: none once
/// it ended.
#[must_use]
#[allow(unsafe_code)]
pub fn named(pid: i32) -> Option<String> {
    let mut name = [0_u8; NAME_BYTES];
    let size = u32::try_from(NAME_BYTES).expect("a small size");
    // SAFETY: `name` is a local of exactly the size passed, which outlives the call.
    let read = unsafe { libc::proc_name(pid, name.as_mut_ptr().cast(), size) };
    let read = usize::try_from(read).ok().filter(|read| *read > 0)?;
    let shown = name[..read.min(NAME_BYTES)].iter().map(|byte| match byte {
        b' '..=b'~' => char::from(*byte),
        _ => '?',
    });
    Some(format!("{} (process {pid})", shown.collect::<String>()))
}

#[cfg(test)]
#[path = "boxed_tests.rs"]
mod tests;
