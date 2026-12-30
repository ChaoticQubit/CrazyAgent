use super::sys::wide;
use crate::text::{account, made_here};
use windows_sys::Win32::Foundation::{ERROR_NONE_MAPPED, GetLastError, LocalFree};
use windows_sys::Win32::Security::Authentication::Identity::{
    LSA_HANDLE, LSA_OBJECT_ATTRIBUTES, LsaClose, LsaFreeMemory, LsaOpenPolicy,
    LsaQueryInformationPolicy, POLICY_ACCOUNT_DOMAIN_INFO, POLICY_VIEW_LOCAL_INFORMATION,
    PolicyAccountDomainInformation,
};
use windows_sys::Win32::Security::Authorization::ConvertStringSidToSidW;
use windows_sys::Win32::Security::{GetLengthSid, LookupAccountSidW, PSID};

const NAME_UNITS: usize = 512;

/// Whether an account does not exist any more. Only an account this computer made itself can be
/// called deleted: its own list answers for it, while a domain or a Microsoft directory that is
/// out of reach gives the same answer as one that lost the account. Input: the account. Output:
/// the answer, false when anything is not certain.
pub fn deleted(text: &str) -> bool {
    this_computer().is_some_and(|computer| made_here(text, &computer)) && unknown(text)
}

/// The identifier of this computer's own list of accounts. Relies on the block Windows gives
/// being live until it is freed here. Output: the identifier, or none when Windows does not say.
fn this_computer() -> Option<String> {
    let attributes = LSA_OBJECT_ATTRIBUTES::default();
    let mut policy: LSA_HANDLE = 0;
    // SAFETY: no name means this computer, and the attributes and the answer outlive the call.
    let opened = unsafe {
        LsaOpenPolicy(
            std::ptr::null(),
            &attributes,
            POLICY_VIEW_LOCAL_INFORMATION.cast_unsigned(),
            &mut policy,
        )
    };
    if opened != 0 {
        return None;
    }
    let mut found = std::ptr::null_mut();
    // SAFETY: the policy is open and the answer outlives the call; the policy is closed once.
    let read = unsafe {
        let read = LsaQueryInformationPolicy(policy, PolicyAccountDomainInformation, &mut found);
        LsaClose(policy);
        read
    };
    if read != 0 || found.is_null() {
        return None;
    }
    // SAFETY: Windows wrote this structure there, and its identifier lies in the same live block,
    // which is freed once after the copy.
    unsafe {
        let sid = (*found.cast::<POLICY_ACCOUNT_DOMAIN_INFO>()).DomainSid;
        let text = (!sid.is_null()).then(|| {
            let length = GetLengthSid(sid) as usize;
            account(std::slice::from_raw_parts(sid.cast::<u8>(), length))
        });
        LsaFreeMemory(found);
        text.flatten()
    }
}

/// Whether Windows says that it has no account with this identifier. Input: the identifier.
/// Output: the answer, false for every other failure.
fn unknown(text: &str) -> bool {
    let mut sid: PSID = std::ptr::null_mut();
    // SAFETY: the text is zero-terminated and the answer outlives the call.
    if unsafe { ConvertStringSidToSidW(wide(text).as_ptr(), &mut sid) } == 0 {
        return false;
    }
    let (mut name, mut domain) = ([0_u16; NAME_UNITS], [0_u16; NAME_UNITS]);
    let (mut name_units, mut domain_units) = (NAME_UNITS as u32, NAME_UNITS as u32);
    let mut kind = 0;
    // SAFETY: the identifier is live until it is freed once below, and each buffer is writable
    // for the size passed.
    unsafe {
        let known = LookupAccountSidW(
            std::ptr::null(),
            sid,
            name.as_mut_ptr(),
            &mut name_units,
            domain.as_mut_ptr(),
            &mut domain_units,
            &mut kind,
        );
        let none = known == 0 && GetLastError() == ERROR_NONE_MAPPED;
        LocalFree(sid);
        none
    }
}
