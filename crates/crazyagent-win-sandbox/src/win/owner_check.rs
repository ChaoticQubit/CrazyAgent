use super::owner::{token_user, user_sid};
use std::os::windows::io::{FromRawHandle, OwnedHandle};
use windows_sys::Win32::Foundation::{ERROR_CANCELLED, HANDLE};
use windows_sys::Win32::Security::Credentials::{
    CREDUI_INFOW, CREDUIWIN_ENUMERATE_CURRENT_USER, CREDUIWIN_GENERIC,
    CredUIPromptForWindowsCredentialsW, CredUnPackAuthenticationBufferW,
};
use windows_sys::Win32::Security::{LOGON32_LOGON_NETWORK, LOGON32_PROVIDER_DEFAULT, LogonUserW};
use windows_sys::Win32::System::Com::CoTaskMemFree;

const NAME_MAX: usize = 514;
const SECRET_MAX: usize = 1024;

/// What the system's device owner check answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OwnerCheck {
    Passed,
    Failed,
    Unavailable,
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

/// Shows the credential prompt for the signed-in user with the reason, checks the typed
/// password with a network logon, and passes only when that logon is the engine's own
/// user. The password and every buffer are zeroed before returning; an account with no
/// password to type cannot pass. Safety contract of its unsafe calls: the prompt info, its
/// strings and every out pointer are locals that outlive the calls; the packed buffer is
/// read only within its returned length, zeroed and freed once with `CoTaskMemFree`; the
/// unpack writes at most the lengths given for each local buffer. Input: the reason.
/// Output: the answer.
#[allow(unsafe_code)]
pub fn owner_check(reason: &str) -> OwnerCheck {
    let caption = wide("CrazyAgent");
    let message = wide(reason);
    let info = CREDUI_INFOW {
        cbSize: size_of::<CREDUI_INFOW>() as u32,
        hwndParent: std::ptr::null_mut(),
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
        return OwnerCheck::Failed;
    }
    if shown != 0 || packed.is_null() {
        return OwnerCheck::Unavailable;
    }
    let mut name = [0u16; NAME_MAX];
    let mut domain = [0u16; NAME_MAX];
    let mut secret = [0u16; SECRET_MAX];
    let (mut name_len, mut domain_len, mut secret_len) =
        (NAME_MAX as u32, NAME_MAX as u32, SECRET_MAX as u32);
    let unpacked = unsafe {
        CredUnPackAuthenticationBufferW(
            0,
            packed,
            packed_len,
            name.as_mut_ptr(),
            &mut name_len,
            domain.as_mut_ptr(),
            &mut domain_len,
            secret.as_mut_ptr(),
            &mut secret_len,
        )
    };
    wipe(unsafe { std::slice::from_raw_parts_mut(packed.cast::<u8>(), packed_len as usize) });
    unsafe { CoTaskMemFree(packed) };
    let answer = if unpacked == 0 || secret_len <= 1 {
        OwnerCheck::Unavailable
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
        return OwnerCheck::Failed;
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
    use super::{OwnerCheck, PACKED_BYTES_MAX, check_packed};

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
}
