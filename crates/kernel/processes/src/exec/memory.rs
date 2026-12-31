#[cfg(any(target_os = "linux", target_os = "macos"))]
use super::locked;
use super::{Owner, RunId, Runs};

/// The code of a run whose memory limit the system refused to set.
#[cfg(any(target_os = "linux", test))]
pub(super) const MEMORY_UNLIMITED: &str = "exec_memory_unlimited";

/// What setting a run's limit means for the run: a process that ended needs none, and any
/// other refusal leaves it without a limit. Input: what the system said. Output: go on, or
/// [`MEMORY_UNLIMITED`].
#[cfg(any(target_os = "linux", test))]
pub(super) fn limited(set: Result<(), rustix::io::Errno>) -> Result<(), &'static str> {
    match set {
        Ok(()) | Err(rustix::io::Errno::SRCH) => Ok(()),
        Err(error) => {
            eprintln!("{MEMORY_UNLIMITED} {error}");
            Err(MEMORY_UNLIMITED)
        }
    }
}

impl Runs {
    /// Has the system refuse each process of a run that has just started more memory of its own
    /// than `most`; what it maps of a file does not count. Only Linux does, for the processes
    /// the run starts from then on too. macOS has no such limit, so its caller asks
    /// [`Runs::holds_over`] while the run goes on. Inputs: the owner, the run and the bytes.
    /// Output: done, also for a run that has ended, or `RUN_UNKNOWN`.
    pub fn limit_memory(&self, owner: Owner, id: RunId, most: u64) -> Result<(), &'static str> {
        let run = self.found(owner, id)?;
        #[cfg(target_os = "linux")]
        {
            use rustix::process::{Pid, Resource, Rlimit, prlimit};
            let life = locked(&run.life);
            let leader = i32::try_from(life.group).ok().and_then(Pid::from_raw);
            if let Some(leader) = leader.filter(|_| !life.reaped) {
                let limit = Rlimit {
                    current: Some(most),
                    maximum: Some(most),
                };
                limited(prlimit(Some(leader), Resource::Data, limit).map(drop))?;
            }
        }
        #[cfg(not(target_os = "linux"))]
        let _ = (run, most);
        Ok(())
    }

    /// Whether the processes of a run's group hold more memory together than `most`, a file they
    /// only mapped not counted. A group that cannot be read whole counts as holding more, so no
    /// run goes on unmeasured. Only macOS tells; elsewhere the answer is no. Inputs: the owner,
    /// the run and the bytes. Output: the answer, no for a run that has ended, or `RUN_UNKNOWN`.
    pub fn holds_over(&self, owner: Owner, id: RunId, most: u64) -> Result<bool, &'static str> {
        let run = self.found(owner, id)?;
        #[cfg(target_os = "macos")]
        {
            let life = locked(&run.life);
            let group = i32::try_from(life.group).ok().filter(|_| !life.reaped);
            Ok(group.is_some_and(|group| {
                let held = crazyagent_macos_fs::group_footprint(group);
                if held.is_none() {
                    eprintln!("exec_memory_unread");
                }
                held.is_none_or(|held| held > most)
            }))
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (run, most);
            Ok(false)
        }
    }
}
