use super::Dispatch;
use crate::daemon::requests::refused;
use crate::sdk_storage::{HostLog, StorageCaps};
use kernel_processes::spawn_gate;
use kernel_storage::fs_home::{held, home};
use rusqlite::Connection;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::PoisonError;

/// The system's own command that moves a path to its Trash, none where this system has no
/// command that can only ever move there.
fn trasher() -> Option<Command> {
    if cfg!(target_os = "macos") {
        let program = Path::new("/usr/bin/trash");
        return program.is_file().then(|| Command::new(program));
    }
    if cfg!(target_os = "linux") {
        let program = Path::new("/usr/bin/gio");
        return program.is_file().then(|| {
            let mut command = Command::new(program);
            command.args(["trash", "--"]);
            command
        });
    }
    None
}

fn to_trash(folder: &Path) -> bool {
    trasher().is_some_and(|command| succeeds_on(command, folder))
}

/// Runs a command with the folder as its last argument, reading nothing and printing
/// nothing, and says whether it succeeded.
fn succeeds_on(mut command: Command, folder: &Path) -> bool {
    command.arg(folder);
    command.stdin(Stdio::null()).stdout(Stdio::null());
    matches!(spawn_gate::status(&mut command), Ok(status) if status.success())
}

/// A project's folder that may go to the Trash: a real folder of this user directly inside
/// the projects folder. Inputs: the projects folder and the project's folder.
fn trashable(home: &Path, folder: &Path) -> Result<PathBuf, &'static str> {
    let found = std::fs::symlink_metadata(folder).map_err(|_| "projects_trash_missing")?;
    if !found.is_dir() {
        return Err("projects_trash_not_folder");
    }
    let real = folder
        .canonicalize()
        .map_err(|_| "projects_trash_missing")?;
    let home = home.canonicalize().map_err(|_| "projects_home_missing")?;
    if real.parent() != Some(home.as_path()) {
        return Err("projects_trash_outside");
    }
    held::hold(&real).map_err(|_| "projects_trash_owner")?;
    Ok(real)
}

/// Moves the folder with `run` and checks it is gone from its place; nothing is ever
/// deleted here.
fn moved(folder: &Path, run: impl FnOnce(&Path) -> bool) -> Result<(), &'static str> {
    let ran = run(folder);
    let gone = std::fs::symlink_metadata(folder)
        .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound);
    (ran && gone).then_some(()).ok_or("projects_trash_failed")
}

/// The folder of a project, when it may go to the Trash as the store has it now.
fn trash_target(db: &mut Connection, project: &str) -> Result<PathBuf, &'static str> {
    let tx = db.transaction().map_err(|_| crate::session::STORE_FAILED)?;
    let log = HostLog::reading(&tx);
    let folder = crate::project_policy::project_folder(&StorageCaps::new(&log, 0), &tx, project)
        .map_err(|_| "projects_trash_missing")?;
    let home = home::home(&tx)
        .map_err(|_| crate::session::STORE_FAILED)?
        .ok_or("projects_home_unset")?;
    trashable(&home, &folder)
}

impl Dispatch {
    /// Runs `work` while nothing is at work in the project and nothing starts there. Refused with
    /// what is at work, an agent's work that waits before an open shell, or with
    /// `projects_trash_agents_unknown` when the agents cannot be asked.
    #[cfg(unix)]
    fn while_closed<T>(
        &self,
        project: &str,
        work: impl FnOnce() -> Result<T, &'static str>,
    ) -> Result<T, &'static str> {
        use crate::agents::project_move::AtWork;
        let agents = self.agents.as_ref();
        let agents = agents.ok_or("projects_trash_agents_unknown")?;
        match agents.while_closed(project, work) {
            Ok(done) => done,
            Err(AtWork::Agent) => Err("projects_trash_agents"),
            Err(AtWork::Shell) => Err("projects_trash_terminals"),
        }
    }

    /// Refused with `projects_trash_unsupported`: this system runs no agents and has no
    /// Trash command.
    #[cfg(not(unix))]
    fn while_closed<T>(
        &self,
        _: &str,
        _: impl FnOnce() -> Result<T, &'static str>,
    ) -> Result<T, &'static str> {
        Err("projects_trash_unsupported")
    }

    /// Does `work` with the folder of a project that may go to the Trash now, while nothing is at
    /// work there and nothing starts. The store is let go before the work.
    fn with_target<T>(
        &self,
        project: &str,
        work: impl FnOnce(&Path) -> Result<T, &'static str>,
    ) -> Result<T, &'static str> {
        if trasher().is_none() {
            return Err("projects_trash_unsupported");
        }
        let mut db = self.writer.lock().unwrap_or_else(PoisonError::into_inner);
        self.while_closed(project, move || {
            let target = trash_target(&mut db, project);
            drop(db);
            work(&target?)
        })
    }

    /// The path the owner is shown before a project's folder goes to the Trash. Input: the
    /// project id. Output: `{"path":".."}`, or the refusal.
    pub(super) fn plan_trash(&self, project: &str) -> Vec<u8> {
        match self.with_target(project, |path| Ok(path.to_owned())) {
            Ok(path) => serde_json::json!({ "path": path }).to_string().into_bytes(),
            Err(code) => refused(code),
        }
    }

    /// Moves a project's folder to the Trash once the owner confirmed its path, checked again
    /// as it stands now. Input: the JSON pair of project id and shown path. Output:
    /// `{"done":true}`, or the refusal.
    pub(super) fn trash(&self, value: &str) -> Vec<u8> {
        match self.trash_by(value, to_trash) {
            Ok(()) => br#"{"done":true}"#.to_vec(),
            Err(code) => refused(code),
        }
    }

    /// The work of [`Self::trash`] with the command that moves a folder to the Trash given.
    pub(super) fn trash_by(
        &self,
        value: &str,
        run: impl FnOnce(&Path) -> bool,
    ) -> Result<(), &'static str> {
        let (project, shown) = serde_json::from_str::<(String, String)>(value)
            .map_err(|_| "projects_trash_missing")?;
        self.with_target(&project, |path| match path == Path::new(&shown) {
            true => moved(path, run),
            false => Err("projects_trash_changed"),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{moved, trashable};
    use std::fs;

    #[test]
    fn only_a_folder_directly_in_the_projects_folder_may_go() {
        let temp = tempfile::tempdir().unwrap();
        let base = fs::canonicalize(temp.path()).unwrap();
        let home = base.join("home");
        for folder in ["home/app/inner", "outside"] {
            fs::create_dir_all(base.join(folder)).unwrap();
        }
        assert_eq!(trashable(&home, &home.join("app")), Ok(home.join("app")));
        for (folder, code) in [
            (home.join("gone"), "projects_trash_missing"),
            (home.clone(), "projects_trash_outside"),
            (home.join("app/inner"), "projects_trash_outside"),
            (base.join("outside"), "projects_trash_outside"),
        ] {
            assert_eq!(trashable(&home, &folder), Err(code), "{folder:?}");
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(base.join("outside"), home.join("link")).unwrap();
            assert_eq!(
                trashable(&home, &home.join("link")),
                Err("projects_trash_not_folder")
            );
        }
    }

    #[test]
    fn a_folder_still_in_its_place_is_a_failure_and_is_left_alone() {
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path().join("app");
        fs::create_dir(&folder).unwrap();
        assert_eq!(moved(&folder, |_| false), Err("projects_trash_failed"));
        assert_eq!(moved(&folder, |_| true), Err("projects_trash_failed"));
        assert!(folder.is_dir());
        let gone = temp.path().join("trash");
        assert_eq!(moved(&folder, |at| fs::rename(at, &gone).is_ok()), Ok(()));
        assert!(gone.is_dir());
    }
}

#[cfg(all(test, unix))]
mod command_tests {
    use super::{Command, succeeds_on};

    #[test]
    fn the_trash_command_gets_the_folder_last_and_its_exit_is_the_answer() {
        let folder = std::path::Path::new("/nonexistent/a b");
        let check = |script: &str| {
            let mut command = Command::new("/bin/sh");
            command.args(["-c", script, "sh", "-x"]);
            succeeds_on(command, folder)
        };
        assert!(check(
            r#"[ "$2" = "/nonexistent/a b" ] && [ $# = 2 ] && ! read line"#
        ));
        assert!(!check("exit 1"));
        assert!(!succeeds_on(Command::new("/nonexistent/program"), folder));
    }
}
