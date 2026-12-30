use super::{BoundaryError, last_error, private, wide, windows};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::time::Duration;
use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, WAIT_ABANDONED, WAIT_OBJECT_0};
use windows_sys::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};

const NAME: &str = r"Global\crazyagent-access-lists-";
const WAIT_MS: u32 = 300_000;
const ATTEMPTS: u32 = 3000;
const PAUSE: Duration = Duration::from_millis(100);
const BUSY: &str = "another agent's launch is still setting access";

/// One helper's turn at changing access lists. Every helper of this user takes turns, whichever
/// grants folder it was given, so no change is made on a list another helper is changing.
pub(super) struct Turn {
    held: OwnedHandle,
}

impl Turn {
    /// Waits up to five minutes for the turn; a helper killed during its turn ends it. Relies on
    /// the name outliving the call that opens the lock, and on the turn staying on this thread, as
    /// a raw handle inside keeps it from moving. Output: the turn, or the refusal or failed step.
    pub(super) fn take() -> Result<Self, BoundaryError> {
        const STEP: &str = "take a turn at changing access lists";
        let user = private::user_sid()
            .map_err(|error| error.raw_os_error().map_or(0, i32::cast_unsigned))
            .map_err(windows("read this account's SID"))?;
        let user: String = user.iter().map(|byte| format!("{byte:02x}")).collect();
        let held = Self::named(&wide(&format!("{NAME}{user}")))?;
        // SAFETY: the handle is live for the call.
        match unsafe { WaitForSingleObject(held.as_raw_handle(), WAIT_MS) } {
            WAIT_OBJECT_0 | WAIT_ABANDONED => Ok(Self { held }),
            windows_sys::Win32::Foundation::WAIT_TIMEOUT => Err(BoundaryError::Refused(BUSY)),
            _ => Err(windows(STEP)(last_error())),
        }
    }

    /// Opens the lock, making it when no other helper has it open. One that runs with other
    /// rights keeps it closed to this one while it has its turn, so a refusal is tried again.
    fn named(name: &[u16]) -> Result<OwnedHandle, BoundaryError> {
        assert_eq!(name.last(), Some(&0));
        for attempt in 0..ATTEMPTS {
            if attempt > 0 {
                std::thread::sleep(PAUSE);
            }
            // SAFETY: the name ends in a zero and outlives the call.
            let handle = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
            if !handle.is_null() {
                // SAFETY: the handle was just opened and nothing else owns it.
                return Ok(unsafe { OwnedHandle::from_raw_handle(handle) });
            }
            let code = last_error();
            if code != ERROR_ACCESS_DENIED {
                return Err(windows("open the lock on changing access lists")(code));
            }
        }
        Err(BoundaryError::Refused(BUSY))
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        // SAFETY: the handle is live and this thread took the turn.
        let ended = unsafe { ReleaseMutex(self.held.as_raw_handle()) };
        assert_ne!(ended, 0, "the turn ends on the thread that took it");
    }
}
