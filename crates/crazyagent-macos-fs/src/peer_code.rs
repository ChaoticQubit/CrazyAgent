use crate::cf::{self, CfRef};
pub use crate::team_id::team_id_valid;
use std::os::fd::{AsRawFd, BorrowedFd};

/// The release build's Apple Developer Team ID, set by the release workflow; a build
/// without it has no requirement any app meets.
pub const RELEASE_TEAM: Option<&str> = option_env!("CRAZYAGENT_RELEASE_TEAM_ID");

/// The bundle identifier of the signed CrazyAgent desktop app.
pub const RELEASE_IDENTIFIER: &str = "dev.crazyagent.desktop";

const SUCCESS: i32 = 0;

/// What the code signature check of the process on the other end of a socket found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PeerCode {
    Valid,
    Invalid,
    Unavailable,
}

/// Who is on the other end of a local socket, from its audit token: the effective uid, the
/// pid and the pid's version, which changes when the pid is reused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PeerToken {
    pub uid: u32,
    pub pid: u32,
    pub version: u32,
}

#[link(name = "Security", kind = "framework")]
#[allow(unsafe_code)]
unsafe extern "C" {
    static kSecGuestAttributeAudit: CfRef;
    fn SecCodeCopyGuestWithAttributes(
        host: CfRef,
        attributes: CfRef,
        flags: u32,
        guest: *mut CfRef,
    ) -> i32;
    fn SecRequirementCreateWithString(text: CfRef, flags: u32, requirement: *mut CfRef) -> i32;
    fn SecCodeCheckValidity(code: CfRef, flags: u32, requirement: CfRef) -> i32;
}

/// Reads the audit token of the process on the other end of a local socket with
/// `LOCAL_PEERTOKEN`. Safety contract of its unsafe call: the socket is borrowed for the
/// call, and the kernel writes at most the given length into the local token. Input: the
/// socket. Output: the eight token words, none when the socket has no peer token.
#[allow(unsafe_code)]
fn audit_token(socket: BorrowedFd<'_>) -> Option<[u32; 8]> {
    let mut token = [0u32; 8];
    let mut length = std::mem::size_of_val(&token) as libc::socklen_t;
    let read = unsafe {
        libc::getsockopt(
            socket.as_raw_fd(),
            libc::SOL_LOCAL,
            libc::LOCAL_PEERTOKEN,
            token.as_mut_ptr().cast(),
            &mut length,
        )
    };
    (read == 0 && length as usize == std::mem::size_of_val(&token)).then_some(token)
}

/// Who is on the other end of a local socket, by its audit token. Input: the socket.
/// Output: the peer, none when the socket has no peer token.
pub fn peer_token(socket: BorrowedFd<'_>) -> Option<PeerToken> {
    audit_token(socket).map(|token| PeerToken {
        uid: token[1],
        pid: token[5],
        version: token[7],
    })
}

/// The code requirement the signed release desktop app meets: Apple's anchor, the app's
/// identifier, a Developer ID leaf certificate and the team. Input: the team id. Output: the
/// requirement, none when the team id is missing or not a Team ID.
pub fn release_requirement(team: Option<&str>) -> Option<String> {
    let team = team.filter(|team| team_id_valid(team))?;
    Some(format!(
        "anchor apple generic and identifier \"{RELEASE_IDENTIFIER}\" and certificate leaf[field.1.2.840.113635.100.6.1.13] exists and certificate leaf[subject.OU] = \"{team}\""
    ))
}

/// Checks the process on the other end of a local socket against a code requirement, found
/// by its audit token and never by its pid. Safety contract of its unsafe calls: the
/// attribute static is the system's constant; every object passed is a live one this
/// function owns until its end; each out pointer is a local, and what it receives is owned
/// at once and released once. Inputs: the socket and the requirement text. Output: valid,
/// invalid when the signature or requirement fails, or unavailable when the peer cannot be
/// found.
#[allow(unsafe_code)]
pub fn check(socket: BorrowedFd<'_>, requirement: &str) -> PeerCode {
    let Some(token) = audit_token(socket) else {
        return PeerCode::Unavailable;
    };
    let token_bytes: Vec<u8> = token.iter().flat_map(|word| word.to_ne_bytes()).collect();
    let (Some(token_data), Some(text)) = (cf::data(&token_bytes), cf::string(requirement)) else {
        return PeerCode::Unavailable;
    };
    let Some(attributes) =
        cf::dictionary(&[(unsafe { kSecGuestAttributeAudit }, token_data.get())])
    else {
        return PeerCode::Unavailable;
    };
    let mut guest: CfRef = std::ptr::null();
    let copied = unsafe {
        SecCodeCopyGuestWithAttributes(std::ptr::null(), attributes.get(), 0, &mut guest)
    };
    let guest = cf::Owned::new(guest);
    let Some(guest) = guest.filter(|_| copied == SUCCESS) else {
        return PeerCode::Unavailable;
    };
    let mut parsed: CfRef = std::ptr::null();
    let created = unsafe { SecRequirementCreateWithString(text.get(), 0, &mut parsed) };
    let parsed = cf::Owned::new(parsed);
    let Some(parsed) = parsed.filter(|_| created == SUCCESS) else {
        return PeerCode::Invalid;
    };
    match unsafe { SecCodeCheckValidity(guest.get(), 0, parsed.get()) } {
        SUCCESS => PeerCode::Valid,
        _ => PeerCode::Invalid,
    }
}

/// Checks the process on the other end of a local socket against the release requirement
/// for the team. Inputs: the socket and the team id, [`RELEASE_TEAM`] in the engine. Output:
/// as [`check`], and invalid for every peer when there is no valid team id.
pub fn check_release(socket: BorrowedFd<'_>, team: Option<&str>) -> PeerCode {
    release_requirement(team).map_or(PeerCode::Invalid, |requirement| check(socket, &requirement))
}
