mod acl;
pub(crate) mod below;
mod boot;
pub(crate) mod bounded;
mod container;
mod exit_wait;
mod file_id;
mod given;
mod images;
mod job;
mod launch;
mod left;
mod list;
mod listeners;
mod name;
mod names;
mod owner;
pub(crate) mod pipe;
mod pipe_name;
mod places;
pub(crate) mod private;
mod pty;
mod record;
mod records;
mod spot;
mod system;
mod tree;
pub(crate) mod turn;
mod undo;
mod walk;
mod watch;
mod ways;

pub use boot::{boot_id, since_boot};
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
pub use system::{file_version, program_files, system_folder};
pub use tree::ProcessTree;
pub use turn::access_lock;
pub use ways::Blocked;

use crate::cuts::beside_a_guard;
use crate::limit::Reached;
use crate::plan::{nested_read_roots, plan, ways as ways_to};
use crate::profile::{BoundaryProfile, ProfileError};
use crate::request::Request;
use crate::wait::Wait;
use std::borrow::Cow;
use std::fmt;
use std::io;
use std::path::Path;
use std::time::Duration;
use windows_sys::Win32::Foundation::GetLastError;

/// Why the boundary did not start the agent: a refused profile, a refused launch with a plain
/// reason, a Windows call that failed at a named step with its error code, an access list
/// that could not be read or changed, with the path it belongs to (V244-WIN-NPM), or a read
/// root the grant around it does not reach, with its path (V244-WIN-NESTED-READ-ROOT), or a
/// path another program keeps a lock on, or a protected path that is a link or lies behind one the agent could go around by, with its path, or a
/// link above the agent's folders that an agent may have put there, with its path, or a folder above the agent's
/// own that could not be opened for it to pass, with its path, or the
/// folder of the lock all helpers of this user share, when it cannot be used. `Running` refuses a
/// release while a helper runs the agent. `Stays` says how many files and folders still let in an
/// agent that ended, the first of them, whether all of them are on drives that are not there and where
/// going through them ended when that came to its limit; `Kept` says the first two of a start, where the
/// agent had or has more access than it may have now, `Guarded` the folder in which it has that only since another
/// agent guards something there, and `Endless` the last one.
/// `Ended` alone means the agent ran: the boundary ended it for a plain reason.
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
    Locked(String),
    Linked(String),
    Astray(String),
    Way {
        path: String,
        why: Blocked,
    },
    Turn {
        path: String,
        why: io::Error,
    },
    Running,
    Stays {
        count: usize,
        first: String,
        away: bool,
        endless: Option<Reached>,
    },
    Endless(Reached),
    Kept {
        count: usize,
        first: String,
    },
    Guarded(String),
    Ended(Cow<'static, str>),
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
            Self::Locked(path) => write!(
                f,
                "agent not started: another program keeps a lock on {path} and does not give it back, so its \
                 access list cannot be changed; close that program and start this agent again"
            ),
            Self::Linked(path) => write!(
                f,
                "agent not started: the protected path {path} is a link or lies behind a link, so it \
                 cannot be protected; put the real file or folder there instead of the link, or take it out \
                 of the folders this agent may write in, and start the agent again"
            ),
            Self::Astray(link) => write!(
                f,
                "agent not started: {link}, on the way to this agent's folders, is a link that an agent \
                 working there may have made; put the real folder there, or end the agents that may \
                 write there, and start this agent again"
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
            Self::Running => write!(f, "agent not released: it still runs"),
            Self::Stays {
                count,
                first,
                endless,
                ..
            } => {
                write!(
                    f,
                    "{count} files or folders still let in an agent that ended, the first is {first}"
                )?;
                match endless {
                    Some(reached) => write!(f, "; going through them came to no end: {reached}"),
                    None => Ok(()),
                }
            }
            Self::Endless(reached) => write!(
                f,
                "agent not started: going through the files of this agent's folders came to no end: \
                 {reached}; move files out of there or end the other agents that work there, and \
                 start this agent again"
            ),
            Self::Kept { count, first } => write!(
                f,
                "agent not started: {count} files or folders still let this agent do more than it may \
                 now, the first is {first}; close the programs that use them and start this agent again"
            ),
            Self::Guarded(folder) => {
                write!(f, "agent not started: {}", beside_a_guard(folder))
            }
            Self::Ended(reason) => write!(f, "agent ended: {reason}"),
        }
    }
}

impl std::error::Error for BoundaryError {}

/// Test only: whether a row asks the helper to fail in one way. Without the feature it never does.
#[cfg(feature = "test-watch")]
fn failing(how: &str) -> bool {
    std::env::var_os("CRAZYAGENT_TEST_FAILING").is_some_and(|asked| asked == how)
}

#[cfg(not(feature = "test-watch"))]
const fn failing(_how: &str) -> bool {
    false
}

/// Test only: stops the helper at one point until a row lets it go on. In the folder the row names it makes
/// the file `POINT.here` and waits for the file `POINT.go`. Without the feature, or a folder, it goes on.
///
/// # Panics
///
/// When it is not let go on within two minutes.
#[cfg(feature = "test-watch")]
fn held_up(point: &str) {
    let Some(folder) = std::env::var_os("CRAZYAGENT_TEST_HELD_UP") else {
        return;
    };
    let file = |ends: &str| Path::new(&folder).join(format!("{point}.{ends}"));
    std::fs::write(file("here"), "").expect("the row's folder is there");
    let goes_on = || Ok::<_, std::convert::Infallible>(file("go").exists().then_some(()));
    let went = Wait::lasting(Duration::from_secs(120)).answer(goes_on);
    assert_eq!(went, Ok(Some(())), "the row lets the helper go on");
}

#[cfg(not(feature = "test-watch"))]
const fn held_up(_point: &str) {}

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
/// starts and as long again after it, and, before it waits for any, half a second at most for a program that
/// is deleting one of the protected paths. Input: the request. Output: the agent's exit code, why nothing
/// started, or why the boundary ended the agent.
pub fn run(request: &Request) -> Result<u32, BoundaryError> {
    let profile = BoundaryProfile::load(&request.profile).map_err(BoundaryError::Profile)?;
    let roots = profile.roots();
    let planned = || {
        spot::straight(&profile)?;
        let present = |path: &str| spot::present(path, &roots);
        plan(&profile, present).map_err(BoundaryError::Refused)
    };
    let look = || match planned() {
        Err(BoundaryError::Kept { .. }) => Ok(None),
        made => made.map(Some),
    };
    let aces = match Wait::lasting(bounded::ANSWER_WAIT).answer(look)? {
        Some(aces) => aces,
        None => planned()?,
    };
    let ways = ways_to(&profile, &ways::left_alone()?);
    let queue = turn::Queue::join()?;
    record::sweep(&profile.grants, &profile.container, &queue);
    let record = record::Record::open(&profile.grants, &profile.container, &queue)?;
    let container = container::open(&profile.container)?;
    let run = record.begin()?;
    let (plans, project) = ((&aces[..], &ways[..]), profile.project.as_deref());
    if let Err(refusal) = record.reconcile(&container, &planned, plans, project, &run, &queue) {
        run.end(&container, &queue);
        return Err(refusal);
    }
    let ended = confined(request, &profile, &container);
    run.end(&container, &queue.again());
    ended
}

/// Runs the agent once its access is in place: refuses a read root the grant around it does not
/// reach ([`reach`]) and, unless the host says pipes were checked, a box in which no program can make
/// a pipe ([`pipe_name::checked_in_the_box`]). Then it starts the program suspended in the container,
/// in a job that kills what is left when this returns or the helper exits, and resumes it. A request
/// with a terminal size runs it on a terminal of its own. An agent that was ended because one of its programs had no pipe
/// names is an error. Inputs: the request, its profile and the container SID.
/// Output: as [`run`].
fn confined(
    request: &Request,
    profile: &BoundaryProfile,
    container: &Words,
) -> Result<u32, BoundaryError> {
    reach(profile, container)?;
    let capabilities = container::capabilities(&profile.capabilities)?;
    let job = job::Job::new(profile.active_processes)?;
    if !request.pipes_checked {
        pipe_name::checked_in_the_box(container, &capabilities, &job)?;
    }
    let watched = job.watched();
    let ended = match request.terminal {
        Some(size) => pty::start(request, size, container, &capabilities, job),
        None => launch::start(request, container, &capabilities, &job),
    };
    match watched.get() {
        Some(Some(why)) => Err(BoundaryError::Ended(why.clone().into())),
        Some(None) | None => ended,
    }
}

/// Refuses, by name, the first read root the helper does not grant itself
/// ([`nested_read_roots`]) whose list lets neither every app container nor this one read it
/// once the grant is written. A missing one, a link or a junction is skipped, as the plan skips
/// such a guarded path (V244-WIN-NESTED-READ-ROOT). Inputs: the profile and the container SID.
/// Output: Ok, or the refusal or the failed read.
fn reach(profile: &BoundaryProfile, container: &Words) -> Result<(), BoundaryError> {
    for root in nested_read_roots(profile) {
        if !acl::reached(container, root)? {
            return Err(BoundaryError::Unreached(root.to_owned()));
        }
    }
    Ok(())
}

/// Takes back every access entry the boundary recorded for the profile's container, removes
/// the record, then deletes the container's AppContainer profile and its folder; a later launch
/// grants afresh. A profile naming another container than the caller derived is refused first.
/// Inputs: the profile file and that container. Output: as [`release_run`], within five minutes.
pub fn release(profile: &Path, container: &str) -> Result<(), BoundaryError> {
    let profile = BoundaryProfile::load(profile).map_err(BoundaryError::Profile)?;
    if profile.container != container {
        return Err(BoundaryError::Refused(
            "the profile names another container than the engine derives for it",
        ));
    }
    given_back(&profile, record::RUN_ENDS, &turn::Queue::join()?)
}

/// Releases as [`release`] does the container that a profile names, for a profile no agent can write.
/// The agent's own lock orders it with a start of the same agent: one that began has this
/// refused as [`BoundaryError::Running`] and keeps its access, one that comes after is granted afresh. Inputs: the
/// profile file and the longest wait for other helpers in all, to which a helper of this agent that
/// was killed right now adds two seconds at most. It waits as long once more when it went through the
/// agent's folders. Going through the agent's folders adds the time
/// that takes, during which no other agent waits. Output: Ok, also when nothing was granted, or why
/// it stopped, with what is left kept in the record for [`release_left`].
pub fn release_run(profile: &Path, longest: Duration) -> Result<(), BoundaryError> {
    let profile = BoundaryProfile::load(profile).map_err(BoundaryError::Profile)?;
    given_back(
        &profile,
        record::KILLED_ENDS,
        &turn::Queue::within(longest)?,
    )
}

fn given_back(
    profile: &BoundaryProfile,
    ends: Duration,
    queue: &turn::Queue,
) -> Result<(), BoundaryError> {
    plan(profile, |_| true).map_err(BoundaryError::Refused)?;
    let sid = container::sid(&profile.container)?;
    let record = record::Record::open(&profile.grants, &profile.container, queue)?;
    record.release(&sid, ends, queue)
}

/// Releases every container a grants folder has a record of, but for those an agent runs or starts
/// in right now. Inputs: the grants folder and the longest wait for other helpers in all. Output: the
/// containers that could not be released and why, each with its record kept, or why the folder cannot
/// be listed.
pub fn release_left(
    grants: &Path,
    longest: Duration,
) -> Result<Vec<(String, BoundaryError)>, BoundaryError> {
    record::release_left(grants, &turn::Queue::within(longest)?)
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
