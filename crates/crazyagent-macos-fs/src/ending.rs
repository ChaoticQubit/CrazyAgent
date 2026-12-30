/// The `proc_pidinfo` flavor that reads why a process ended, `PROC_PIDEXITREASONINFO` in xnu's
/// private proc_info header; the macOS SDK leaves it out.
const EXIT_REASON: libc::c_int = 24;

/// The namespace of an ending by a signal, `OS_REASON_SIGNAL`; the others are the system's own,
/// as for memory, code signing or the sandbox.
const BY_SIGNAL: u32 = 2;

/// The bytes asked for the reason's records, above the most the kernel keeps of one.
const RECORDS_BYTES: usize = 8 * 1024;

/// A record's head: its kind and its body's length, 4 bytes each, then 8 bytes of flags. A
/// body is padded to a multiple of the same 16 bytes.
const HEAD_BYTES: usize = 16;

/// The kind of the record that starts with the sender's process number.
const SENDER_ID: u32 = 0x36;

/// The kind of the record that starts with the sender's program name, ended by NUL.
const SENDER_NAME: u32 = 0x37;

/// The most bytes read of a sender's name, as many as the kernel keeps of one.
const NAME_BYTES_MAX: usize = 32;

/// xnu's `proc_exitreasoninfo`: the reason's namespace, code and flags, the room for its
/// records, which comes back as their length, and where they go.
#[repr(C, packed)]
struct ReasonInfo {
    space: u32,
    code: u64,
    _flags: u64,
    size: u32,
    records: u64,
}

const _: () = assert!(std::mem::size_of::<ReasonInfo>() == 32);

/// Why a process ended, as the kernel keeps it until the process is reaped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExitReason {
    space: u32,
    code: u64,
    sender: Option<Sender>,
}

/// The process that sent the signal: its number, and its program's name.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Sender {
    pid: u32,
    name: String,
}

impl std::fmt::Display for ExitReason {
    fn fmt(&self, to: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.sender {
            Some(Sender { pid, name }) => write!(to, "sender={name}[{pid}]"),
            None if self.space == BY_SIGNAL => write!(to, "sender=unknown"),
            None => write!(to, "by_system={} reason={}", self.space, self.code),
        }
    }
}

/// Reads why a process that ended and is not yet reaped ended. The layout is not in the SDK, so
/// an answer of another shape reads as no sender. Safety contract of its one unsafe call:
/// `info` is a local of exactly the size passed, `records` is `RECORDS_BYTES` long, as `info`
/// tells the kernel, and both outlive the call. Input: the process id. Output: the reason, or
/// none for a process that runs, exited by itself, was reaped or is another user's.
#[allow(unsafe_code)]
#[must_use]
pub fn exit_reason(pid: i32) -> Option<ExitReason> {
    let mut records = vec![0_u8; RECORDS_BYTES];
    let mut info = ReasonInfo {
        space: 0,
        code: 0,
        _flags: 0,
        size: u32::try_from(RECORDS_BYTES).ok()?,
        records: records.as_mut_ptr() as u64,
    };
    let size = libc::c_int::try_from(std::mem::size_of::<ReasonInfo>()).ok()?;
    let read = unsafe { libc::proc_pidinfo(pid, EXIT_REASON, 0, (&raw mut info).cast(), size) };
    if read != size || info.space == 0 {
        return None;
    }
    let kept = usize::try_from(info.size).ok()?.min(RECORDS_BYTES);
    Some(ExitReason {
        space: info.space,
        code: info.code,
        sender: sender(&records[..kept]),
    })
}

/// The sender a reason's records name. Input: the records. Output: it, or none when either of
/// its two records is missing or cut.
fn sender(records: &[u8]) -> Option<Sender> {
    let pid = body(records, SENDER_ID)?.first_chunk::<4>()?;
    let name = body(records, SENDER_NAME)?;
    let name: String = name
        .iter()
        .take(NAME_BYTES_MAX)
        .take_while(|byte| **byte != 0)
        .map(|byte| match byte {
            b'!'..=b'~' => char::from(*byte),
            _ => '?',
        })
        .collect();
    Some(Sender {
        pid: u32::from_le_bytes(*pid),
        name,
    })
}

/// The body of the first record of a kind. Inputs: the records and the kind. Output: the body,
/// or none.
fn body(mut records: &[u8], wanted: u32) -> Option<&[u8]> {
    loop {
        let kind = u32::from_le_bytes(*records.first_chunk::<4>()?);
        let length = u32::from_le_bytes(*records.get(4..8)?.first_chunk::<4>()?);
        let length = usize::try_from(length).ok()?;
        let rest = records.get(HEAD_BYTES..)?;
        if kind == wanted {
            return rest.get(..length);
        }
        records = rest.get(length.checked_next_multiple_of(HEAD_BYTES)?..)?;
    }
}

#[cfg(test)]
#[path = "ending_tests.rs"]
mod tests;
