use super::last_error;
use super::owner::{token_user, user_sid};
use std::os::windows::io::{FromRawHandle, OwnedHandle};
use windows_sys::Win32::Foundation::{ERROR_CANCELLED, ERROR_LOGON_FAILURE, HANDLE};
#[cfg(feature = "test-principals")]
use windows_sys::Win32::Security::Credentials::CredPackAuthenticationBufferW;
use windows_sys::Win32::Security::Credentials::{
    CREDUI_INFOW, CREDUIWIN_ENUMERATE_CURRENT_USER, CREDUIWIN_GENERIC,
    CredUIPromptForWindowsCredentialsW, CredUnPackAuthenticationBufferW,
};
use windows_sys::Win32::Security::{LOGON32_LOGON_NETWORK, LOGON32_PROVIDER_DEFAULT, LogonUserW};
use windows_sys::Win32::System::Com::CoTaskMemFree;

const NAME_MAX: usize = 514;
const SECRET_MAX: usize = 1024;

/// What the system's device owner check answered: passed, a wrong name or password, an
/// account the system will not log on here, or no check could run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OwnerCheck {
    Passed,
    Failed,
    AccountRefused,
    Unavailable,
}

/// Names a failed logon by its error: a wrong name or password, or any other refusal of
/// the account. Both are counted the same way by the caller. Input: the logon's last
/// error. Output: `Failed` or `AccountRefused`.
fn logon_failure(code: u32) -> OwnerCheck {
    if code == ERROR_LOGON_FAILURE {
        OwnerCheck::Failed
    } else {
        OwnerCheck::AccountRefused
    }
}

/// Zeroes a buffer with writes the compiler keeps. Safety contract: each write goes to an
/// element of the borrowed slice, which is valid and aligned for its type. Input: the
/// buffer. Output: none.
#[allow(unsafe_code)]
fn wipe<T: Copy + Default>(buffer: &mut [T]) {
    for slot in buffer.iter_mut() {
        unsafe { std::ptr::write_volatile(slot, T::default()) };
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// The largest packed credential buffer the engine reads from a client.
pub const PACKED_BYTES_MAX: usize = 8192;

/// Packs a name and password the way the credential prompt does, for rows that test the
/// owner check with a real packed buffer; only rows build one, behind a feature no release
/// build turns on. Safety contract of its unsafe calls: both strings are zero-terminated
/// locals that outlive each call, and the buffer is a local of the length the first call
/// asked for. Inputs: the account and the password. Output: the packed bytes, zeroed on
/// drop.
#[cfg(feature = "test-principals")]
#[allow(unsafe_code)]
pub fn pack_for_rows(name: &str, password: &str) -> zeroize::Zeroizing<Vec<u8>> {
    let name = wide(name);
    let mut secret = wide(password);
    let mut size = 0u32;
    let sized = unsafe {
        CredPackAuthenticationBufferW(
            0,
            name.as_ptr(),
            secret.as_ptr(),
            std::ptr::null_mut(),
            &mut size,
        )
    };
    assert_eq!(sized, 0, "the first call only asks for the length");
    assert!(size > 0 && size as usize <= PACKED_BYTES_MAX);
    let mut packed = zeroize::Zeroizing::new(vec![0u8; size as usize]);
    let filled = unsafe {
        CredPackAuthenticationBufferW(
            0,
            name.as_ptr(),
            secret.as_ptr(),
            packed.as_mut_ptr(),
            &mut size,
        )
    };
    wipe(&mut secret);
    assert_ne!(filled, 0, "the packed buffer is filled");
    assert!(size as usize <= packed.len());
    packed.truncate(size as usize);
    packed
}

/// Shows the credential prompt for the signed-in user with the reason, parented to the
/// client's own window so it opens where the owner is working, and hands back the packed
/// buffer for the engine to check. The system's copy is zeroed and freed before returning.
/// Safety contract of its unsafe calls: the prompt info, its strings and every out pointer
/// are locals that outlive the call; the packed buffer is read only within its returned
/// length, zeroed and freed once with `CoTaskMemFree`. Inputs: the parent window, null for
/// none, and the reason. Output: the packed buffer, or `Failed` when the owner cancelled
/// and `Unavailable` when no prompt could be shown.
#[allow(unsafe_code)]
pub fn prompt_packed(parent: *mut core::ffi::c_void, reason: &str) -> Result<Vec<u8>, OwnerCheck> {
    let caption = wide("CrazyAgent");
    let message = wide(reason);
    let info = CREDUI_INFOW {
        cbSize: size_of::<CREDUI_INFOW>() as u32,
        hwndParent: parent,
        pszMessageText: message.as_ptr(),
        pszCaptionText: caption.as_ptr(),
        hbmBanner: std::ptr::null_mut(),
    };
    let mut package = 0u32;
    let mut packed: *mut core::ffi::c_void = std::ptr::null_mut();
    let mut packed_len = 0u32;
    let mut save = 0;
    let shown = unsafe {
        CredUIPromptForWindowsCredentialsW(
            &info,
            0,
            &mut package,
            std::ptr::null(),
            0,
            &mut packed,
            &mut packed_len,
            &mut save,
            CREDUIWIN_GENERIC | CREDUIWIN_ENUMERATE_CURRENT_USER,
        )
    };
    if shown == ERROR_CANCELLED {
        return Err(OwnerCheck::Failed);
    }
    if shown != 0 || packed.is_null() {
        return Err(OwnerCheck::Unavailable);
    }
    let system =
        unsafe { std::slice::from_raw_parts_mut(packed.cast::<u8>(), packed_len as usize) };
    let copy = (system.len() <= PACKED_BYTES_MAX).then(|| system.to_vec());
    wipe(system);
    unsafe { CoTaskMemFree(packed) };
    copy.ok_or(OwnerCheck::Unavailable)
}

/// Checks a packed credential buffer a client sent: unpacks the typed account, logs it on
/// over the network and passes only when that logon is the engine's own user. The buffer
/// and every unpacked string are zeroed before returning, whatever the answer; an empty,
/// oversized or malformed buffer and an account with no password to type fail. Safety
/// contract of its unsafe call: the packed buffer is borrowed for the call and read within
/// its length; the unpack writes at most the lengths given for each local buffer. Input:
/// the packed buffer. Output: the answer.
#[allow(unsafe_code)]
pub fn check_packed(packed: &mut [u8]) -> OwnerCheck {
    if packed.is_empty() || packed.len() > PACKED_BYTES_MAX {
        wipe(packed);
        return OwnerCheck::Failed;
    }
    let mut name = [0u16; NAME_MAX];
    let mut domain = [0u16; NAME_MAX];
    let mut secret = [0u16; SECRET_MAX];
    let (mut name_len, mut domain_len, mut secret_len) =
        (NAME_MAX as u32, NAME_MAX as u32, SECRET_MAX as u32);
    let unpacked = unsafe {
        CredUnPackAuthenticationBufferW(
            0,
            packed.as_mut_ptr().cast(),
            packed.len() as u32,
            name.as_mut_ptr(),
            &mut name_len,
            domain.as_mut_ptr(),
            &mut domain_len,
            secret.as_mut_ptr(),
            &mut secret_len,
        )
    };
    wipe(packed);
    let answer = if unpacked == 0 || secret_len <= 1 {
        OwnerCheck::Failed
    } else {
        same_user(&name, &domain, &secret)
    };
    wipe(&mut secret);
    wipe(&mut name);
    wipe(&mut domain);
    answer
}

/// Logs the typed account on over the network and compares its user SID with the
/// engine's. Safety contract of its unsafe calls: the three strings are zero-terminated
/// locals of the caller that outlive the call, and the token handle is owned at once so it
/// is closed exactly once. Inputs: the name, domain and password. Output: the answer.
#[allow(unsafe_code)]
fn same_user(name: &[u16], domain: &[u16], secret: &[u16]) -> OwnerCheck {
    let mut logon: HANDLE = std::ptr::null_mut();
    let logged = unsafe {
        LogonUserW(
            name.as_ptr(),
            if domain[0] == 0 {
                std::ptr::null()
            } else {
                domain.as_ptr()
            },
            secret.as_ptr(),
            LOGON32_LOGON_NETWORK,
            LOGON32_PROVIDER_DEFAULT,
            &mut logon,
        )
    };
    if logged == 0 {
        return logon_failure(last_error());
    }
    let logon = unsafe { OwnedHandle::from_raw_handle(logon) };
    match (token_user(&logon), user_sid()) {
        (Ok(typed), Ok(engine)) if typed == engine => OwnerCheck::Passed,
        (Ok(_), Ok(_)) => OwnerCheck::Failed,
        _ => OwnerCheck::Unavailable,
    }
}

#[cfg(test)]
mod tests {
    use super::{OwnerCheck, PACKED_BYTES_MAX, check_packed, logon_failure};

    #[test]
    fn a_malformed_packed_buffer_is_refused_and_wiped() {
        let mut packed = vec![0xAB_u8; 64];
        assert_eq!(check_packed(&mut packed), OwnerCheck::Failed);
        assert!(packed.iter().all(|byte| *byte == 0), "the buffer is wiped");
    }

    #[test]
    fn an_empty_packed_buffer_is_refused() {
        assert_eq!(check_packed(&mut []), OwnerCheck::Failed);
    }

    #[test]
    fn an_oversized_packed_buffer_is_refused_and_wiped() {
        let mut packed = vec![0xCD_u8; PACKED_BYTES_MAX + 1];
        assert_eq!(check_packed(&mut packed), OwnerCheck::Failed);
        assert!(packed.iter().all(|byte| *byte == 0), "the buffer is wiped");
    }

    /// A wrong name or password is a wrong password; any other logon failure is an account
    /// that cannot sign in here. Both count toward the backoff alike, so no logon error
    /// gives a guesser free tries.
    #[test]
    fn a_logon_failure_is_a_wrong_password_and_any_other_an_account_refused() {
        assert_eq!(logon_failure(1326), OwnerCheck::Failed);
        for code in [1385, 1327, 1909, 1331, 1330, 1793, 1907, 0, 5, 87, u32::MAX] {
            assert_eq!(logon_failure(code), OwnerCheck::AccountRefused, "{code}");
        }
    }
}
