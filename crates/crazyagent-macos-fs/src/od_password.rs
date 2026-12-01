use crate::cf::{self, CfRef};

/// The longest password the engine hands to the directory.
pub const PASSWORD_BYTES_MAX: usize = 1024;

/// The first and last OpenDirectory error codes that mean the credentials were wrong,
/// expired or refused, rather than the directory being out of reach.
const CREDENTIAL_ERRORS: std::ops::RangeInclusive<isize> = 5000..=5999;

/// The authentication search node, which holds the local and network user records.
const NODE_TYPE_AUTHENTICATION: u32 = 0x2201;

/// The longest passwd entry the engine reads for its own user.
const PASSWD_BUFFER_BYTES: usize = 16 * 1024;

/// What the directory said about a password for the engine's own user.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OdAnswer {
    Yes,
    No,
    NotOwner,
    Unavailable,
}

#[link(name = "OpenDirectory", kind = "framework")]
#[allow(unsafe_code)]
unsafe extern "C" {
    static kODSessionDefault: CfRef;
    static kODRecordTypeUsers: CfRef;
    fn ODNodeCreateWithNodeType(
        allocator: CfRef,
        session: CfRef,
        node_type: u32,
        error: *mut CfRef,
    ) -> CfRef;
    fn ODNodeCopyRecord(
        node: CfRef,
        record_type: CfRef,
        name: CfRef,
        attributes: CfRef,
        error: *mut CfRef,
    ) -> CfRef;
    fn ODRecordVerifyPassword(record: CfRef, password: CfRef, error: *mut CfRef) -> u8;
}

#[link(name = "CoreFoundation", kind = "framework")]
#[allow(unsafe_code)]
unsafe extern "C" {
    fn CFErrorGetCode(error: CfRef) -> isize;
}

/// The effective uid of this process, the user whose record the engine checks. Safety
/// contract of its unsafe call: geteuid takes nothing and cannot fail. Output: the uid.
#[allow(unsafe_code)]
pub fn own_uid() -> u32 {
    unsafe { libc::geteuid() }
}

/// Refuses an answer before any directory call: a client of another user than the
/// engine's, or a password that is empty, longer than [`PASSWORD_BYTES_MAX`], not UTF-8 or
/// holds a NUL. Inputs: the client's uid, the engine's uid and the password. Output: the
/// password text, or the refusal.
pub fn screen(peer_uid: u32, own: u32, password: &[u8]) -> Result<&str, OdAnswer> {
    if peer_uid != own {
        return Err(OdAnswer::NotOwner);
    }
    if password.is_empty() || password.len() > PASSWORD_BYTES_MAX || password.contains(&0) {
        return Err(OdAnswer::No);
    }
    std::str::from_utf8(password).map_err(|_| OdAnswer::No)
}

/// The login name of a uid from the passwd database, never from anything a client sent.
/// Safety contract of its unsafe call: every pointer is a local that outlives the call,
/// the buffer length is the buffer's, and the name points into that buffer, copied before
/// it is dropped. Input: the uid. Output: the name, none when the uid has no entry.
#[allow(unsafe_code)]
fn user_name(uid: u32) -> Option<String> {
    let mut entry = std::mem::MaybeUninit::<libc::passwd>::uninit();
    let mut buffer = vec![0 as libc::c_char; PASSWD_BUFFER_BYTES];
    let mut found: *mut libc::passwd = std::ptr::null_mut();
    let read = unsafe {
        libc::getpwuid_r(
            uid,
            entry.as_mut_ptr(),
            buffer.as_mut_ptr(),
            buffer.len(),
            &mut found,
        )
    };
    if read != 0 || found.is_null() {
        return None;
    }
    let name = unsafe { std::ffi::CStr::from_ptr((*found).pw_name) };
    name.to_str().ok().map(str::to_owned)
}

/// Takes ownership of an error a directory call returned, reading its code only, never
/// its text. Input: the error reference. Output: the code, none for no error.
#[allow(unsafe_code)]
pub(crate) fn error_code(error: CfRef) -> Option<isize> {
    let error = cf::Owned::new(error)?;
    Some(unsafe { CFErrorGetCode(error.get()) })
}

/// Checks a password for the engine's own user with OpenDirectory, after [`screen`]; the
/// record is the one of the engine's uid, never a name the client sent. The password is
/// read in place and never copied by this code. Safety contract of its unsafe calls: the
/// statics are the system's constants; every object passed is a live one this function
/// owns until its end; each out pointer is a local whose result is owned at once and
/// released once. Inputs: the client's uid and the password. Output: the answer.
#[allow(unsafe_code)]
pub fn verify_own(peer_uid: u32, password: &[u8]) -> OdAnswer {
    let own = own_uid();
    let password = match screen(peer_uid, own, password) {
        Ok(password) => password,
        Err(answer) => return answer,
    };
    let Some(name) = user_name(own).and_then(|name| cf::string(&name)) else {
        return OdAnswer::Unavailable;
    };
    let mut error: CfRef = std::ptr::null();
    let node = cf::Owned::new(unsafe {
        ODNodeCreateWithNodeType(
            std::ptr::null(),
            kODSessionDefault,
            NODE_TYPE_AUTHENTICATION,
            &mut error,
        )
    });
    let _ = error_code(error);
    let Some(node) = node else {
        return OdAnswer::Unavailable;
    };
    let mut error: CfRef = std::ptr::null();
    let record = cf::Owned::new(unsafe {
        ODNodeCopyRecord(
            node.get(),
            kODRecordTypeUsers,
            name.get(),
            std::ptr::null(),
            &mut error,
        )
    });
    let _ = error_code(error);
    let Some(record) = record else {
        return OdAnswer::Unavailable;
    };
    let Some(text) = cf::borrowed_string(password) else {
        return OdAnswer::Unavailable;
    };
    let mut error: CfRef = std::ptr::null();
    let verified = unsafe { ODRecordVerifyPassword(record.get(), text.get(), &mut error) };
    drop(text);
    let code = error_code(error);
    match (verified != 0, code) {
        (true, _) => OdAnswer::Yes,
        (false, None) => OdAnswer::No,
        (false, Some(code)) if CREDENTIAL_ERRORS.contains(&code) => OdAnswer::No,
        (false, Some(_)) => OdAnswer::Unavailable,
    }
}
