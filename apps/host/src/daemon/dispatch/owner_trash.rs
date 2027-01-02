use super::Dispatch;
use crate::daemon::requests::refused;
use crate::git_remote::command;
use crate::sdk_install::Task;
use crate::sdk_storage::{HostLog, StorageCaps};
use kernel_storage::fs_home::{held, home};
use rusqlite::Connection;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{PoisonError, mpsc};
use std::time::{Duration, Instant};

/// How long the owner waits for the Trash command, and how long it may take in all.
const TRASH_WAIT: Duration = Duration::from_secs(5);
const TRASH_MAX: Duration = Duration::from_secs(60);

/// The refusal of a move to the Trash that goes on after its answer.
const UNFINISHED: &str = "projects_trash_unfinished";

/// What keeps every start in a project refused until it is dropped.
type Taken = Box<dyn Send>;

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
    trasher().is_some_and(|command| succeeds_on(command, folder, TRASH_MAX))
}

/// Runs a command with the folder as its last argument, reading nothing and printing
/// nothing, and says whether it succeeded. One that runs for `most` is ended and did not.
fn succeeds_on(mut command: Command, folder: &Path, most: Duration) -> bool {
    command.arg(folder).stdout(Stdio::null());
    let since = Instant::now();
    let Some(child) = command::start(&mut command) else {
        return false;
    };
    let over = || (since.elapsed() >= most).then_some(UNFINISHED);
    matches!(command::wait(child, "projects_trash_failed", over), Ok(status) if status.success())
}

/// Does a move on a thread of its own and waits for it. Inputs: how long to wait, what is held until
/// the move ended, and the move. Output: whether it succeeded, none for one that goes on.
pub(super) fn within(
    wait: Duration,
    taken: Taken,
    run: impl FnOnce() -> bool + Send + 'static,
) -> Option<bool> {
    let (done, waiting) = mpsc::channel();
    std::thread::spawn(move || {
        let succeeded = run();
        drop(taken);
        let _ = done.send(succeeded);
    });
    match waiting.recv_timeout(wait) {
        Ok(succeeded) => Some(succeeded),
        Err(mpsc::RecvTimeoutError::Timeout) => None,
        Err(mpsc::RecvTimeoutError::Disconnected) => Some(false),
    }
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

/// Moves the folder with `run`, which answers none for a move that goes on, and checks it is gone
/// from its place; nothing is ever deleted here.
fn moved(folder: &Path, run: impl FnOnce(&Path) -> Option<bool>) -> Result<(), &'static str> {
    let ran = run(folder);
    let gone = std::fs::symlink_metadata(folder)
        .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound);
    match ran {
        None | Some(true) if gone => Ok(()),
        None => Err(UNFINISHED),
        Some(_) => Err("projects_trash_failed"),
    }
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
    /// Runs `work`, with what keeps every start there refused, while nothing is at work in the
    /// project and nothing starts there. Refused with
    /// what is at work, an agent's work that waits before an open shell, or with
    /// `projects_trash_agents_unknown` when the agents cannot be asked.
    #[cfg(unix)]
    fn while_closed<T>(
        &self,
        project: &str,
        work: impl FnOnce(Taken) -> Result<T, &'static str>,
    ) -> Result<T, &'static str> {
        use crate::agents::project_move::AtWork;
        let agents = self.agents.as_ref();
        let agents = agents.ok_or("projects_trash_agents_unknown")?;
        match agents.while_closed(project, |taken| work(Box::new(taken))) {
            Ok(done) => done,
            Err(AtWork::Agent) => Err("projects_trash_agents"),
            Err(AtWork::Shell) => Err("projects_trash_terminals"),
            Err(AtWork::Unended) => Err("projects_terminals_unended"),
            Err(AtWork::Trash) => Err(UNFINISHED),
        }
    }

    /// Refused with `projects_trash_unsupported`: this system runs no agents and has no
    /// Trash command.
    #[cfg(not(unix))]
    fn while_closed<T>(
        &self,
        _: &str,
        _: impl FnOnce(Taken) -> Result<T, &'static str>,
    ) -> Result<T, &'static str> {
        Err("projects_trash_unsupported")
    }

    /// Does `work` with the folder of a project that may go to the Trash now, while nothing is at
    /// work there and nothing starts. The store is let go before the work.
    fn with_target<T>(
        &self,
        project: &str,
        work: impl FnOnce(&Path, Taken) -> Result<T, &'static str>,
    ) -> Result<T, &'static str> {
        if trasher().is_none() {
            return Err("projects_trash_unsupported");
        }
        let mut db = self.writer.lock().unwrap_or_else(PoisonError::into_inner);
        self.while_closed(project, move |taken| {
            let target = trash_target(&mut db, project);
            drop(db);
            work(&target?, taken)
        })
    }

    /// The path the owner is shown before a project's folder goes to the Trash. Input: the
    /// project id. Output: `{"path":".."}`, or the refusal.
    pub(super) fn plan_trash(&self, project: &str) -> Vec<u8> {
        match self.with_target(project, |path, _| Ok(path.to_owned())) {
            Ok(path) => serde_json::json!({ "path": path }).to_string().into_bytes(),
            Err(code) => refused(code),
        }
    }

    /// Moves a project's folder to the Trash once the owner confirmed its path, checked again
    /// as it stands now. A move that outlasts [`TRASH_WAIT`] goes on by itself, counted as work a
    /// stop of the host cuts off. Input: the JSON pair of project id and shown path. Output:
    /// `{"done":true}`, or the refusal.
    pub(super) fn trash(&self, value: &str) -> Vec<u8> {
        let installs = self.installs();
        let run = move |folder: &Path, taken: Taken| {
            let folder = folder.to_owned();
            within(TRASH_WAIT, taken, move || {
                let moving = installs.begin(Task::Moves);
                moving.is_some() && to_trash(&folder)
            })
        };
        match self.trash_by(value, run) {
            Ok(()) => br#"{"done":true}"#.to_vec(),
            Err(code) => refused(code),
        }
    }

    /// The work of [`Self::trash`] with the command that moves a folder to the Trash given.
    pub(super) fn trash_by(
        &self,
        value: &str,
        run: impl FnOnce(&Path, Taken) -> Option<bool>,
    ) -> Result<(), &'static str> {
        let (project, shown) = serde_json::from_str::<(String, String)>(value)
            .map_err(|_| "projects_trash_missing")?;
        self.with_target(&project, |path, taken| match path == Path::new(&shown) {
            true => moved(path, |folder| run(folder, taken)),
            false => Err("projects_trash_changed"),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{moved, trashable};
    use std::fs;
    use std::path::Path;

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
        assert_eq!(
            moved(&folder, |_| Some(false)),
            Err("projects_trash_failed")
        );
        assert_eq!(moved(&folder, |_| Some(true)), Err("projects_trash_failed"));
        assert_eq!(moved(&folder, |_| None), Err("projects_trash_unfinished"));
        assert!(folder.is_dir());
        let gone = temp.path().join("trash");
        let run = |at: &Path| Some(fs::rename(at, &gone).is_ok());
        assert_eq!(moved(&folder, run), Ok(()));
        assert!(gone.is_dir());
    }
}

#[cfg(all(test, unix))]
mod command_tests {
    use super::{Command, Duration, Instant, succeeds_on};

    const LONG: Duration = Duration::from_secs(60);

    #[test]
    fn the_trash_command_gets_the_folder_last_and_its_exit_is_the_answer() {
        let folder = std::path::Path::new("/nonexistent/a b");
        let check = |script: &str| {
            let mut command = Command::new("/bin/sh");
            command.args(["-c", script, "sh", "-x"]);
            succeeds_on(command, folder, LONG)
        };
        assert!(check(
            r#"[ "$2" = "/nonexistent/a b" ] && [ $# = 2 ] && ! read line"#
        ));
        assert!(!check("exit 1"));
        assert!(!succeeds_on(
            Command::new("/nonexistent/program"),
            folder,
            LONG
        ));
    }

    #[test]
    fn a_trash_command_that_takes_too_long_is_ended() {
        let mut command = Command::new("/bin/sleep");
        command.arg("600");
        let since = Instant::now();
        let folder = std::path::Path::new("0");
        assert!(!succeeds_on(command, folder, Duration::from_millis(200)));
        assert!(since.elapsed() < LONG);
    }
}
