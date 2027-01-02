use super::{all_pids, birth, signal_born};
use std::collections::HashMap;
use std::ffi::{CStr, CString};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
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

/// A sandbox's own folder and the folder around it, which no process in that sandbox may write into.
struct Folders {
    own: CString,
    around: CString,
}

impl Folders {
    /// The folders of the sandbox whose own folder this is, none unless both are there as real
    /// folders, since a sandbox reads as closed to a path with nothing at it.
    fn of(own: &Path) -> Option<Self> {
        let real = |path: &Path| std::fs::symlink_metadata(path).is_ok_and(|found| found.is_dir());
        let around = own.parent().filter(|around| real(around) && real(own))?;
        let text = |path: &Path| {
            let path = path.canonicalize().ok()?;
            CString::new(path.as_os_str().as_bytes()).ok()
        };
        Some(Self {
            own: text(own)?,
            around: text(around)?,
        })
    }
}

/// What one look found.
#[derive(Default)]
struct Look {
    /// The processes of the sandbox, by their number.
    found: Vec<i32>,
    /// Whether a process was there that may have been one of the sandbox, or may have started one
    /// since the list was made.
    unsure: bool,
}

/// Ends every process in one sandbox, also those that lost the process that started them, and looks
/// until none is left. The sandbox is told by its own folder: a process is in it when it is
/// sandboxed, may write into that folder and may not write into the folder around it. Inputs: the
/// folder and how long to try.
///
/// # Errors
///
/// The name and number of each process of the sandbox that still runs, or none when it cannot be
/// told whether one does.
pub fn end_boxed(own: &Path, wait: Duration) -> Result<(), Vec<String>> {
    let Some(check) = check() else {
        return Err(Vec::new());
    };
    let until = Instant::now() + wait;
    let mut settled = HashMap::new();
    loop {
        let Some(folders) = Folders::of(own).filter(|folders| is_told(check, folders)) else {
            return Err(Vec::new());
        };
        let look = look(check, &folders, &mut settled);
        if look.as_ref().is_some_and(|look| !look.unsure) && Folders::of(own).is_some() {
            return Ok(());
        }
        if Instant::now() >= until {
            let found = look.unwrap_or_default().found;
            return Err(found.into_iter().filter_map(named).collect());
        }
        std::thread::sleep(PAUSE);
    }
}

/// Looks at every process once and kills those of the sandbox. Inputs: the system's check, the
/// sandbox's folders, and each process, by its number and unique id, that an earlier look found
/// outside the sandbox or ended, which is brought up to date. Output: what it found, none when the
/// processes cannot be listed.
fn look(check: Check, folders: &Folders, settled: &mut HashMap<i32, u64>) -> Option<Look> {
    let mut pids = all_pids().ok()?;
    pids.retain(|pid| *pid > 0);
    pids.sort_unstable_by_key(|pid| settled.contains_key(pid));
    let mut look = Look::default();
    let mut now = HashMap::with_capacity(pids.len());
    for pid in pids {
        let known = settled.get(&pid);
        let Some(born) = birth(pid) else {
            look.unsure |= known.is_none();
            continue;
        };
        let unique = born.ids.unique;
        if known == Some(&unique) {
            now.insert(pid, unique);
        } else if born.ended {
            look.unsure = true;
            now.insert(pid, unique);
        } else {
            let inside = is_inside(check, pid, folders);
            let same = birth(pid).is_some_and(|after| after.ids.unique == unique && !after.ended);
            if same && !inside {
                now.insert(pid, unique);
                continue;
            }
            look.unsure = true;
            if same {
                look.found.push(pid);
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

/// Whether a process is in the sandbox of the given folders. One that is gone, and one the system
/// gives no plain answer for, reads as outside.
#[allow(unsafe_code)]
fn is_inside(check: Check, pid: i32, folders: &Folders) -> bool {
    // SAFETY: with no operation the call reads no further argument.
    let boxed = unsafe { check(pid, std::ptr::null(), 0) } == 1;
    boxed && asked(check, pid, folders) == [MAY, MAY_NOT]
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
