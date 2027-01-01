use super::{NOT_CONFINED, Owner, RunId, Runs, Size, Spawn, Streams, launch};
use std::path::Path;
use std::process::Command;

impl Runs {
    /// Starts a pipe run as [`Runs::start`] does, through another spawn than the table's. Inputs:
    /// the spawn, none for a run that nothing contains, and as `start` takes. Output: as there.
    pub fn start_by(
        &self,
        spawn: Option<Spawn>,
        owner: Owner,
        command: &mut Command,
        launcher: &Path,
        required: bool,
    ) -> Result<RunId, &'static str> {
        assert!(launcher.is_absolute());
        if required && command.get_program() != launcher.as_os_str() {
            return Err(NOT_CONFINED);
        }
        self.started(owner, |threads| {
            launch(command, &Streams::One, spawn, threads)
        })
    }

    /// Starts a terminal run as [`Runs::start_terminal`] does, through another spawn than the
    /// table's. Inputs: the spawn, none for a run that nothing contains, and as `start_terminal`
    /// takes. Output: as there.
    pub fn start_terminal_by(
        &self,
        spawn: Option<Spawn>,
        owner: Owner,
        command: &mut Command,
        launcher: &Path,
        required: bool,
        size: Size,
    ) -> Result<RunId, &'static str> {
        assert!(launcher.is_absolute());
        if required && command.get_program() != launcher.as_os_str() {
            return Err(NOT_CONFINED);
        }
        let size = size.checked()?;
        #[cfg(windows)]
        let (command, streams) = (
            &mut super::framed::on_terminal(command, size)?,
            Streams::Framed,
        );
        #[cfg(unix)]
        let streams = Streams::Terminal(size);
        self.started(owner, |threads| launch(command, &streams, spawn, threads))
    }
}
