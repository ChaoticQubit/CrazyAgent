mod accounts;
mod elevate;
mod program;
mod registry;
mod sys;

use crate::request::{Access, Ended, Setup};
use crate::steps::{self, Computer, Drive, Left, Record, Spot, Trouble};
use crate::{task, text};
use crazyagent_win_sandbox::places::Kind;
use crazyagent_win_sandbox::{
    Place, PlaceError, closed_to_agents, elevated, fixed_drives, private, system_folder,
};
use program::Home;
use std::io;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Command, Output, Stdio};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// This computer, changed for real.
struct Windows {
    home: Home,
}

fn trouble(what: &str, error: impl std::fmt::Display) -> Trouble {
    Trouble {
        words: format!("{what}: {error}"),
        gone: false,
    }
}

impl From<PlaceError> for Trouble {
    fn from(error: PlaceError) -> Self {
        Self {
            words: error.to_string(),
            gone: error.gone(),
        }
    }
}

fn place(spot: &Spot) -> Result<Place, Trouble> {
    match spot {
        Spot::NullDevice => Ok(Place::null_device()),
        Spot::MountManager => Ok(Place::mount_manager()),
        Spot::UsersFolder => Ok(Place::users_folder()?),
        Spot::Drive(name) => {
            Place::volume(name).ok_or_else(|| trouble("a drive", "its name is not one"))
        }
    }
}

/// Runs Windows' own task tool by its full path with an environment of its own. Input: the
/// arguments. Output: how it ended, or the error.
fn tasks(args: &[&str]) -> io::Result<Output> {
    let system = system_folder()?;
    let root = system.parent().unwrap_or(&system).to_owned();
    Command::new(system.join("schtasks.exe"))
        .args(args)
        .env_clear()
        .env("SystemRoot", root)
        .current_dir(&system)
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .output()
}

fn said(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).trim().to_owned()
}

impl Computer for Windows {
    fn record(&self) -> Result<Record, Trouble> {
        registry::read().map_err(|error| trouble("the record cannot be read", error))
    }

    fn keep(&self, record: &Record) -> Result<(), Trouble> {
        registry::write(record).map_err(|error| trouble("the record cannot be written", error))
    }

    fn forget(&self) -> Result<(), Trouble> {
        registry::remove().map_err(|error| trouble("the record cannot be removed", error))
    }

    fn deleted(&self, account: &str) -> bool {
        accounts::deleted(account)
    }

    fn drives(&self) -> Vec<Drive> {
        fixed_drives()
            .iter()
            .filter_map(|drive| {
                Some(Drive {
                    volume: drive.path().to_owned(),
                    letter: drive.letter()?,
                })
            })
            .collect()
    }

    fn open(&self, spot: &Spot) -> Result<(), Trouble> {
        place(spot)?.open()?;
        Ok(())
    }

    fn close(&self, spot: &Spot) -> Result<(), Trouble> {
        place(spot)?.close()?;
        Ok(())
    }

    fn set_task(&self) -> Result<(), Trouble> {
        const WHAT: &str = "the start-up task was not set";
        self.remove_task()?;
        let program = self.home.trusted().map_err(|why| trouble(WHAT, why))?;
        let program = program
            .to_str()
            .ok_or_else(|| trouble(WHAT, "its program's path is not text"))?;
        let done = self
            .home
            .task_file(&task::file(&task::xml(program)))
            .and_then(|file| {
                let path = file.to_str().ok_or(io::ErrorKind::InvalidData)?;
                let done = tasks(&["/Create", "/TN", task::NAME, "/XML", path]);
                std::fs::remove_file(&file)?;
                done
            })
            .map_err(|error| trouble(WHAT, error))?;
        if done.status.success() {
            Ok(())
        } else {
            Err(trouble(WHAT, said(&done)))
        }
    }

    fn remove_task(&self) -> Result<(), Trouble> {
        const WHAT: &str = "the start-up task was not removed";
        let failed = |error| trouble(WHAT, error);
        let there = system_folder()
            .and_then(|system| system.join("Tasks").join(task::NAME).try_exists())
            .map_err(failed)?;
        if !there {
            return Ok(());
        }
        let done = tasks(&["/Delete", "/TN", task::NAME, "/F"]).map_err(failed)?;
        if done.status.success() {
            Ok(())
        } else {
            Err(trouble(WHAT, said(&done)))
        }
    }

    fn remove_program(&self) -> Result<(), Trouble> {
        self.home
            .remove()
            .map_err(|error| trouble("the program that opens the places stays", error))
    }
}

/// How a run ended and the lines that say more.
type Told = (Ended, String);

fn failed(why: impl std::fmt::Display) -> Told {
    (Ended::Failed, format!("{why}\n"))
}

fn listed(troubles: &[Trouble]) -> Told {
    let lines: String = troubles
        .iter()
        .map(|trouble| format!("{}\n", trouble.words))
        .collect();
    if troubles.is_empty() {
        (Ended::Done, lines)
    } else {
        (Ended::Partly, lines)
    }
}

/// The account this process runs as, when it is a person's. Output: its identifier, or why there
/// is none.
fn account() -> Result<String, String> {
    let sid = private::user_sid().map_err(|error| error.to_string())?;
    text::account(&sid)
        .filter(|text| crate::request::is_account(text))
        .ok_or_else(|| "this is not a person's Windows account".into())
}

/// Whether the step is still to be done for this account: a place is closed, the lasting program
/// is missing, or the account is not on the record. Output: the answer.
fn needed(home: &Home) -> Result<bool, String> {
    let account = account()?;
    let recorded = registry::read().is_ok_and(|record| record.accounts.contains(&account));
    Ok(!recorded
        || home.trusted().is_err()
        || closed_to_agents(std::iter::empty::<&Path>()).is_some()
        || fixed_drives()
            .iter()
            .any(|drive| !matches!(drive.is_open(), Ok(true))))
}

/// Runs a program with an administrator's approval for this account. Inputs: the folder where
/// that run leaves its lines, the program, which nobody else can change by now, and the word for
/// what it does. Output: how it ended.
fn approved(home: &Home, program: &Path, word: &str) -> Told {
    let run = || -> Result<Ended, String> {
        elevate::run(program, word, &account()?).map_err(|error| error.to_string())
    };
    match run() {
        Ok(ended @ (Ended::Partly | Ended::Failed)) => (ended, home.told()),
        Ok(ended) => (ended, String::new()),
        Err(why) => failed(why),
    }
}

/// Refuses a run without an administrator's rights. Output: nothing, or the refusal.
fn with_approval() -> Result<(), String> {
    match elevated() {
        Ok(true) => Ok(()),
        Ok(false) => Err("this needs an administrator's approval".into()),
        Err(error) => Err(error.to_string()),
    }
}

/// Leaves the reason a run stopped at for the program that waits for it, when the folder is
/// there to hold it. Inputs: the folder and the reason.
fn tell_why(home: &Home, why: &str) {
    let _ = home.tell(&format!("{why}\n"));
}

/// Does what the program inside the installer was asked for. Inputs: the request and the lasting
/// program it carries. Output: how it ended.
pub fn setup(request: &Setup, carried: &[u8]) -> Told {
    let run = || -> Result<Told, String> {
        sys::only_system_libraries().map_err(|error| error.to_string())?;
        let home = Home::new().map_err(|error| error.to_string())?;
        Ok(match request {
            Setup::Needed if needed(&home)? => (Ended::Needed, String::new()),
            Setup::Needed => (Ended::Done, String::new()),
            Setup::Offer => {
                let held = elevate::own_program().map_err(|error| error.to_string())?;
                approved(&home, held.path(), "place")
            }
            Setup::Place(account) => {
                with_approval()?;
                let program = home
                    .place(carried)
                    .inspect_err(|why| tell_why(&home, why))?;
                let system = system_folder().map_err(|error| error.to_string())?;
                let ended = Command::new(program)
                    .args(["apply", account])
                    .env_clear()
                    .env("SystemRoot", system.parent().unwrap_or(&system))
                    .current_dir(&system)
                    .creation_flags(CREATE_NO_WINDOW)
                    .status()
                    .map_err(|error| error.to_string())?;
                match ended.code() {
                    Some(0) => (Ended::Done, String::new()),
                    Some(2) => (Ended::Partly, String::new()),
                    _ => (Ended::Failed, String::new()),
                }
            }
        })
    };
    run().unwrap_or_else(failed)
}

/// Does what the lasting program was asked for. Input: the request. Output: how it ended.
pub fn access(request: &Access) -> Told {
    let run = || -> Result<Told, String> {
        sys::only_system_libraries().map_err(|error| error.to_string())?;
        let home = Home::new().map_err(|error| error.to_string())?;
        if *request == Access::Leave {
            return leave(&home);
        }
        with_approval()?;
        let _busy = home
            .alone()
            .map_err(|error| error.to_string())
            .inspect_err(|why| tell_why(&home, why))?;
        let computer = Windows { home };
        let told = match request {
            Access::Apply(account) => steps::apply(&computer, account)
                .map_or_else(|trouble| failed(trouble.words), |left| listed(&left)),
            Access::Devices => listed(&steps::devices(&computer)),
            Access::Withdraw(account) => match steps::withdraw(&computer, account) {
                Ok(Left::Nothing) => return Ok((Ended::Done, String::new())),
                Ok(Left::Away(letters)) => return Ok((Ended::Away, steps::away(&letters))),
                Ok(Left::ForOthers) => (Ended::Others, String::new()),
                Ok(Left::Some(troubles)) => listed(&troubles),
                Err(trouble) => failed(trouble.words),
            },
            Access::Leave => unreachable!("answered above"),
        };
        computer
            .home
            .tell(&told.1)
            .map_err(|error| error.to_string())?;
        Ok(told)
    };
    run().unwrap_or_else(failed)
}

/// Takes back what the step did for this account, when it did anything, with an administrator's
/// approval. The program asks only when nobody but an administrator could have changed it, and
/// does not hold it, since the approved run removes it. The drives that are not connected are
/// read before that run, which removes the record. Input: its folder. Output: how it ended.
fn leave(home: &Home) -> Result<Told, String> {
    let program = home.trusted()?;
    let record = registry::read().map_err(|error| error.to_string())?;
    if !steps::leaves_something(&record, &account()?, accounts::deleted) {
        return Ok((Ended::Others, String::new()));
    }
    let away: Vec<char> = record
        .drives
        .iter()
        .filter(|drive| {
            Place::volume(&drive.volume)
                .is_some_and(|place| place.is_open().is_err_and(|error| error.gone()))
        })
        .map(|drive| drive.letter)
        .collect();
    let (ended, lines) = approved(home, &program, "withdraw");
    if ended == Ended::Away && !away.is_empty() {
        return Ok((ended, steps::away(&away)));
    }
    Ok((ended, lines))
}

/// The kinds of place [`Spot`] stands for, so that neither list gains one the other lacks.
const _: fn(Kind) -> Spot = |kind| match kind {
    Kind::NullDevice => Spot::NullDevice,
    Kind::MountManager => Spot::MountManager,
    Kind::UsersFolder => Spot::UsersFolder,
    Kind::DriveRoot => Spot::Drive(String::new()),
};
