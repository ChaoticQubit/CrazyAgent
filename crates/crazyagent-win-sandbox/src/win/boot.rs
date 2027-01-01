use std::mem::{offset_of, size_of_val};
use std::time::Duration;
use windows_sys::Wdk::System::SystemInformation::{
    NtQuerySystemInformation, SystemProcessInformation,
};
use windows_sys::Win32::Foundation::STATUS_INFO_LENGTH_MISMATCH;
use windows_sys::Win32::System::SystemInformation::GetTickCount64;
use windows_sys::Win32::System::WindowsProgramming::SYSTEM_PROCESS_INFORMATION;

/// The id Windows gives the process its kernel starts with, which lives as long as that kernel.
const SYSTEM: u64 = 4;

/// Where an entry of the process list holds its id, and when it was made.
const ID: usize = offset_of!(SYSTEM_PROCESS_INFORMATION, UniqueProcessId);
const MADE: usize = offset_of!(SYSTEM_PROCESS_INFORMATION, Reserved1) + 24;
const _: () = assert!(ID.is_multiple_of(8) && MADE.is_multiple_of(8));

/// The words of the first buffer for the process list, and how often a longer one is tried.
const FIRST_WORDS: usize = 64 * 1024;
const TRIES: usize = 8;

/// Which start of this computer's kernel this is: when its System process was made, which is
/// written once and is another after each restart. A shutdown that keeps the kernel for a
/// fast start keeps the value, as sleep and hibernation do. Output: the text, or none when it
/// cannot be read.
pub fn boot_id() -> Option<String> {
    let made = made(&processes()?, SYSTEM)?;
    (made > 0).then(|| made.to_string())
}

/// How long ago this computer's kernel started, the time it slept included. No change of the
/// clock moves it.
pub fn since_boot() -> Duration {
    // SAFETY: the call takes nothing and only reads the system's own count.
    Duration::from_millis(unsafe { GetTickCount64() })
}

/// The system's list of processes as it gives it, or none when it does not.
fn processes() -> Option<Vec<u64>> {
    let mut list = vec![0_u64; FIRST_WORDS];
    for _ in 0..TRIES {
        let size = u32::try_from(size_of_val(list.as_slice())).ok()?;
        let mut needed = 0;
        // SAFETY: `list` is writable for `size` bytes, aligned for the entries, and `needed`
        // is a live u32, both for the length of the call.
        let status = unsafe {
            NtQuerySystemInformation(
                SystemProcessInformation,
                list.as_mut_ptr().cast(),
                size,
                &mut needed,
            )
        };
        if status >= 0 {
            return Some(list);
        }
        if status != STATUS_INFO_LENGTH_MISMATCH {
            return None;
        }
        let longer = (needed as usize / 8).max(list.len()) * 2;
        list = vec![0; longer];
    }
    None
}

/// When the process of an id was made, in the ticks of the system's clock. Inputs: the process
/// list and the id. Output: it, or none for a list without that process.
fn made(list: &[u64], process: u64) -> Option<u64> {
    let mut at = 0;
    loop {
        let word = |offset: usize| list.get((at + offset) / 8).copied();
        if word(ID)? == process {
            return word(MADE);
        }
        let next = usize::try_from(word(0)? & u64::from(u32::MAX)).ok()?;
        if next == 0 {
            return None;
        }
        at += next;
    }
}
