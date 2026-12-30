mod acl;
mod container;
mod exit_wait;
mod file_id;
mod images;
mod job;
mod launch;
mod list;
mod listeners;
mod logon;
mod name;
mod owner;
pub(crate) mod pipe;
mod pipe_name;
mod places;
pub(crate) mod private;
mod pty;
mod record;
mod system;
mod tree;
mod turn;
mod ways;

pub use exit_wait::wait_for_exit;
pub use file_id::file_id;
pub use images::runs_under;
pub use listeners::listener_beside;
pub use name::final_name;
pub use owner::{
    administrators_only, changeable_part, elevated, elevated_on_request, owner_only,
    program_trusted, unreadable_drive_root, unreadable_read_root, unreadable_root,
};
pub use pipe_name::makes_a_pipe;
pub use places::{Place, PlaceError, closed_to_agents, fixed_drives};
pub use system::system_folder;
pub use tree::ProcessTree;
pub use turn::access_lock;
pub use ways::Blocked;

use crate::handover::Handover;
use crate::plan::{nested_read_roots, plan, ways as ways_to};
use crate::profile::{BoundaryProfile, ProfileError};
use crate::request::Request;
use std::fmt;
use std::io;
use std::path::Path;
use windows_sys::Win32::Foundation::GetLastError;

/// Why the boundary did not start the agent: a refused profile, a refused launch with a plain
/// reason, a Windows call that failed at a named step with its error code, an access list
/// that could not be read or changed, with the path it belongs to (V244-WIN-NPM), or a read
/// root the grant around it does not reach, with its path (V244-WIN-NESTED-READ-ROOT), or a
/// folder above the agent's own that could not be opened for it to pass, with its path, or the
/// folder of the lock all helpers of this user share, when it cannot be used, or the folder the agent
/// works in, when its own logon does not open it. `Ended` alone means
/// the agent ran: the boundary ended it for a plain reason.
#[derive(Debug)]
pub enum BoundaryError {
    Profile(ProfileError),
    Refused(&'static str),
    Windows {
        step: &'static str,
        code: u32,
    },
    AccessList {
        step: &'static str,
        path: String,
        code: u32,
    },
    Unreached(String),
    Way {
        path: String,
        why: Blocked,
    },
    Turn {
        path: String,
        why: io::Error,
    },
    Folder {
        path: String,
        code: u32,
    },
    Ended(&'static str),
}

impl fmt::Display for BoundaryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Profile(error) => write!(f, "{error}"),
            Self::Refused(reason) => write!(f, "agent not started: {reason}"),
            Self::Windows { step, code } => {
                write!(
                    f,
                    "agent not started: could not {step} (Windows error {code})"
                )
            }
            Self::AccessList { step, path, code } => {
                write!(
                    f,
                    "agent not started: could not {step} of {path} (Windows error {code})"
                )
            }
            Self::Unreached(path) => write!(
                f,
                "agent not started: app containers cannot read the read root {path}, and the grant on the folder around it does not reach it"
            ),
            Self::Way { path, why } => write!(
                f,
                "agent not started: the agent must pass through the folder {path}, {why}"
            ),
            Self::Turn { path, why } => {
                write!(
                    f,
                    "agent not started: the folder {path}, which keeps two agents from changing \
                     access at the same time, "
                )?;
                match why.raw_os_error() {
                    Some(code) => write!(f, "could not be used (Windows error {code})"),
                    None => write!(
                        f,
                        "cannot be used: {why}; if you delete that folder, CrazyAgent makes a new \
                         one at the next start"
                    ),
                }
            }
            Self::Folder { path, code } => write!(
                f,
                "agent not started: the folder {path} cannot be opened for the agent (Windows \
                 error {code}); agents see no drive letter you made yourself and no network drive"
            ),
            Self::Ended(reason) => write!(f, "agent ended: {reason}"),
        }
    }
}

impl std::error::Error for BoundaryError {}

fn windows(step: &'static str) -> impl FnOnce(u32) -> BoundaryError {
    move |code| BoundaryError::Windows { step, code }
}

/// The failure of an access-list step on one path, so the refusal names the folder an owner
/// would look at. Inputs: the step and the path. Output: the mapping from the Windows error.
fn access_list(step: &'static str, path: &str) -> impl FnOnce(u32) -> BoundaryError {
    let path = path.to_owned();
    move |code| BoundaryError::AccessList { step, path, code }
}

/// Starts one agent inside its boundary and waits for it. It takes back the ways that killed
/// helpers left open for their agents, then what an earlier profile of this AppContainer granted
/// and this one does not. It lets the container pass through the folders above the ones it is
/// granted, for an agent only ([`ways_to`]), puts the planned entries in place and runs the agent ([`confined`]).
/// When the agent ended or did not start, it closes the container's ways again, unless another
/// run of the same agent is there. It waits for other helpers at most five minutes before the agent
/// starts and as long again after it. Input: the request. Output: the agent's exit code, why nothing
/// started, or why the boundary ended the agent.
pub fn run(request: &Request) -> Result<u32, BoundaryError> {
    let profile = BoundaryProfile::load(&request.profile).map_err(BoundaryError::Profile)?;
    let aces = plan(&profile, acl::present).map_err(BoundaryError::Refused)?;
    let ways = ways_to(&profile, &ways::left_alone()?);
    let container = container::open(&profile.container)?;
    let queue = turn::Queue::join()?;
    record::sweep(&profile.grants, &profile.container, &queue);
    let record = record::Record::open(&profile.grants, &profile.container, &queue)?;
    let run = record.begin()?;
    if let Err(refusal) = record.reconcile(&container, &aces, &ways, &run, &queue) {
        run.end(&container, &queue);
        return Err(refusal);
    }
    let ended = confined(request, &profile, &container);
    run.end(&container, &queue.again());
    ended
}

/// Runs the agent once its access is in place: refuses a read root the grant around it does not
/// reach ([`reach`]), then starts the second helper in a logon of its own ([`run_in_own_logon`]) and
/// waits for it. This helper keeps the ways and the record. Inputs: the request, its profile and the
/// container SID. Output: as [`run`]; a refusal of the second helper, which says it itself, is its
/// exit code.
fn confined(
    request: &Request,
    profile: &BoundaryProfile,
    container: &Words,
) -> Result<u32, BoundaryError> {
    reach(profile, container)?;
    let folder = std::env::current_dir().map_err(|error| BoundaryError::Windows {
        step: "find the agent's folder",
        code: error.raw_os_error().map_or(0, |code| code.cast_unsigned()),
    })?;
    logon::start(&Handover::new(logon::number()?, folder, profile, request))
}

/// The second helper's work: takes what the first one told it out of its variables, leads the box's
/// pipes into the box ([`pipe_name::led_into_the_box`]) until all in it has ended, has a program of
/// ours make a pipe there unless the host says that was seen, then starts the program suspended in
/// the container, in a job that kills what is left when this returns or this
/// helper exits, and resumes it. A request with a terminal size runs it on a terminal of its own.
/// Output: the agent's exit code, why nothing started, or why the boundary ended the agent.
pub fn run_in_own_logon() -> Result<u32, BoundaryError> {
    let told = logon::told()?;
    let _name = pipe_name::led_into_the_box()?;
    let container = container::sid(&told.container)?;
    let capabilities = container::capabilities(&told.capabilities)?;
    let job = job::Job::new(told.active_processes)?;
    if !told.request.pipes_checked {
        pipe_name::checked_in_the_box(&container, &capabilities, &job)?;
    }
    match told.request.terminal {
        Some(size) => pty::start(&told.request, size, &container, &capabilities, job),
        None => launch::start(&told.request, &container, &capabilities, &job),
    }
}

/// Refuses, by name, the first read root the helper does not grant itself
/// ([`nested_read_roots`]) whose list lets neither every app container nor this one read it
/// once the grant is written. A missing one, a link or a junction is skipped, as the plan skips
/// such a guarded path (V244-WIN-NESTED-READ-ROOT). Inputs: the profile and the container SID.
/// Output: Ok, or the refusal or the failed read.
fn reach(profile: &BoundaryProfile, container: &Words) -> Result<(), BoundaryError> {
    for root in nested_read_roots(profile) {
        if acl::present(root) && !acl::reached(container, root)? {
            return Err(BoundaryError::Unreached(root.to_owned()));
        }
    }
    Ok(())
}

/// Takes back every access entry the boundary recorded for the profile's container, removes
/// the record, then deletes the container's AppContainer profile and its folder; a later launch
/// grants afresh. A profile naming another container than the caller derived is refused first.
/// Inputs: the profile file and that container. Output: Ok, or why it stopped, with the record
/// and container kept.
pub fn release(profile: &Path, container: &str) -> Result<(), BoundaryError> {
    let profile = BoundaryProfile::load(profile).map_err(BoundaryError::Profile)?;
    if profile.container != container {
        return Err(BoundaryError::Refused(
            "the profile names another container than the engine derives for it",
        ));
    }
    plan(&profile, |_| true).map_err(BoundaryError::Refused)?;
    let sid = container::sid(&profile.container)?;
    let queue = turn::Queue::join()?;
    record::Record::open(&profile.grants, &profile.container, &queue)?.release(&sid, &queue)?;
    container::delete(&profile.container)
}

/// The SID of the agent container named `name` as bytes in the form `dacl::entries` reads,
/// for a caller that must tell this agent's container from another's (PLAN-0402 Q9): the
/// name passes [`crate::profile::check_container`] first, then the SID is derived from it as
/// Windows does, and no profile is created or opened. Input: the name. Output: the SID, or
/// the refusal or failed step.
pub fn container_sid(name: &str) -> Result<Vec<u8>, BoundaryError> {
    crate::profile::check_container(name).map_err(BoundaryError::Refused)?;
    let sid = container::sid(name)?.bytes();
    assert!(
        sid.len() >= 8 && sid.len() == 8 + 4 * usize::from(sid[1]) && sid[0] == 1,
        "a derived SID is one revision 1 SID"
    );
    Ok(sid)
}

/// Bytes Windows wrote, such as a SID or an access list, kept in 4-byte words so they stay
/// aligned when passed back to Windows.
pub(crate) struct Words {
    words: Vec<u32>,
    len: usize,
}

impl Words {
    fn from_bytes(bytes: &[u8]) -> Self {
        let mut words = vec![0u32; bytes.len().div_ceil(4)];
        for (word, chunk) in words.iter_mut().zip(bytes.chunks(4)) {
            let mut four = [0u8; 4];
            four[..chunk.len()].copy_from_slice(chunk);
            *word = u32::from_ne_bytes(four);
        }
        Self {
            words,
            len: bytes.len(),
        }
    }

    fn bytes(&self) -> Vec<u8> {
        let mut bytes: Vec<u8> = self
            .words
            .iter()
            .flat_map(|word| word.to_ne_bytes())
            .collect();
        bytes.truncate(self.len);
        bytes
    }

    /// Copies `len` bytes Windows wrote at `source` into owned words.
    /// Safety: `source` must point at `len` readable bytes that stay valid for this call.
    unsafe fn copy_from(source: *const u8, len: usize) -> Self {
        let bytes = unsafe { std::slice::from_raw_parts(source, len) };
        Self::from_bytes(bytes)
    }
}

fn wide(text: &str) -> Vec<u16> {
    let units: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    assert_eq!(units.iter().filter(|unit| **unit == 0).count(), 1);
    units
}

/// The calling thread's last Windows error code. Relies on being called right after the
/// failed call, before anything else on this thread can change it.
fn last_error() -> u32 {
    unsafe { GetLastError() }
}
