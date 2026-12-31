#[cfg(windows)]
mod first {
    use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
    use windows_sys::Win32::Foundation::{
        CloseHandle, FILETIME, GetLastError, INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX,
    };
    use windows_sys::Win32::System::Pipes::{CreateNamedPipeW, PIPE_REJECT_REMOTE_CLIENTS};
    use windows_sys::Win32::System::SystemInformation::GetSystemTimePreciseAsFileTime;
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, GetCurrentProcessId, GetProcessTimes, WaitForSingleObject,
    };

    /// How long the program asks again when its first pipe was refused, in milliseconds.
    const PATIENCE: &str = "CRAZYAGENT_TEST_PATIENCE";
    const PATIENCE_USUAL: u64 = 8_000;
    const PER_MILLISECOND: u64 = 10_000;

    static CALLED: AtomicU64 = AtomicU64::new(0);
    static ANSWERED: AtomicU64 = AtomicU64::new(0);
    static CODE: AtomicU32 = AtomicU32::new(0);

    /// Has Windows run [`act`] before this program's own start-up and before `main`.
    #[used]
    #[unsafe(link_section = ".CRT$XCU")]
    static BEFORE_ALL: extern "C" fn() = act;

    /// The program's first act: one pipe by a plain name.
    extern "C" fn act() {
        CALLED.store(now(), Ordering::Relaxed);
        CODE.store(makes_a_pipe(), Ordering::Relaxed);
        ANSWERED.store(now(), Ordering::Relaxed);
    }

    fn whole(time: FILETIME) -> u64 {
        u64::from(time.dwHighDateTime) << 32 | u64::from(time.dwLowDateTime)
    }

    fn now() -> u64 {
        let mut now = FILETIME::default();
        // SAFETY: the answer outlives the call.
        unsafe { GetSystemTimePreciseAsFileTime(&mut now) };
        whole(now)
    }

    /// Makes one pipe named after this process and closes it. Output: 0, or the Windows error code.
    fn makes_a_pipe() -> u32 {
        let mut name = [0_u16; 48];
        let mut length = 0;
        for unit in r"\\.\pipe\crazyagent-first-".encode_utf16() {
            name[length] = unit;
            length += 1;
        }
        // SAFETY: the call takes nothing.
        let mut rest = unsafe { GetCurrentProcessId() };
        while rest > 0 {
            name[length] = u16::from(b'0') + (rest % 10) as u16;
            length += 1;
            rest /= 10;
        }
        // SAFETY: the name ends in a zero and outlives the call; no security means Windows' own.
        let pipe = unsafe {
            CreateNamedPipeW(
                name.as_ptr(),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE,
                PIPE_REJECT_REMOTE_CLIENTS,
                1,
                0,
                0,
                0,
                std::ptr::null(),
            )
        };
        if pipe == INVALID_HANDLE_VALUE {
            // SAFETY: the call takes nothing.
            return unsafe { GetLastError() };
        }
        // SAFETY: the pipe is new and nothing else owns it.
        unsafe { CloseHandle(pipe) };
        0
    }

    fn pause(milliseconds: u32) {
        // SAFETY: the handle stands for this process, which does not end meanwhile.
        unsafe { WaitForSingleObject(GetCurrentProcess(), milliseconds) };
    }

    fn started() -> u64 {
        let [mut made, mut ended, mut kernel, mut user] = [FILETIME::default(); 4];
        // SAFETY: the handle stands for this process and every answer outlives the call.
        unsafe {
            GetProcessTimes(
                GetCurrentProcess(),
                &mut made,
                &mut ended,
                &mut kernel,
                &mut user,
            )
        };
        whole(made)
    }

    /// Prints the number of this process, the code of its first try, how often it asked again, the
    /// code of the last try, and when it was made, asked first, was answered and was done, in 100
    /// nanoseconds. With the argument `stays` it then waits half a minute.
    pub fn told() {
        let first = CODE.load(Ordering::Relaxed);
        let called = CALLED.load(Ordering::Relaxed);
        let patience = std::env::var(PATIENCE).map_or(PATIENCE_USUAL, |ms| ms.parse().unwrap());
        let (mut last, mut again) = (first, 0);
        while last != 0 && now() < called + patience * PER_MILLISECOND {
            pause(1);
            last = makes_a_pipe();
            again += 1;
        }
        println!(
            "FIRST {} {first} {again} {last} {} {called} {} {}",
            std::process::id(),
            started(),
            ANSWERED.load(Ordering::Relaxed),
            now()
        );
        if std::env::args().nth(1).as_deref() == Some("stays") {
            pause(30_000);
        }
    }
}

/// Makes a pipe by a plain name before anything else and says how that went.
#[cfg(windows)]
fn main() {
    first::told();
}

#[cfg(not(windows))]
fn main() {}
