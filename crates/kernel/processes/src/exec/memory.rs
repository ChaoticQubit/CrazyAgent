#[cfg(any(target_os = "linux", target_os = "macos"))]
use super::locked;
use super::{Owner, RunId, Runs};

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
                if let Err(error) = prlimit(Some(leader), Resource::Data, limit) {
                    eprintln!("exec_memory_unlimited {error}");
                }
            }
        }
        #[cfg(not(target_os = "linux"))]
        let _ = (run, most);
        Ok(())
    }

    /// Whether the processes of a run's group hold more memory together than `most`, a file they
    /// only mapped not counted. Only macOS tells; elsewhere the answer is no. Inputs: the owner,
    /// the run and the bytes. Output: the answer, no for a run that has ended, or `RUN_UNKNOWN`.
    pub fn holds_over(&self, owner: Owner, id: RunId, most: u64) -> Result<bool, &'static str> {
        let run = self.found(owner, id)?;
        #[cfg(target_os = "macos")]
        {
            let life = locked(&run.life);
            let group = i32::try_from(life.group).ok().filter(|_| !life.reaped);
            let held = group.and_then(crazyagent_macos_fs::group_footprint);
            Ok(held.is_some_and(|held| held > most))
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (run, most);
            Ok(false)
        }
    }
}
