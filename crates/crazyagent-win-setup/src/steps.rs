/// The most accounts and the most drives the record names.
const NAMED_MAX: usize = 256;

/// What an administrator's record on the computer holds: the accounts that use the step and
/// the drives whose top folder was opened, each by its lasting name.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Record {
    pub accounts: Vec<String>,
    pub drives: Vec<String>,
}

/// One place to open or close.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Spot {
    NullDevice,
    MountManager,
    UsersFolder,
    Drive(String),
}

/// The two devices, whose lists Windows makes anew at each restart.
pub const DEVICES: [Spot; 2] = [Spot::NullDevice, Spot::MountManager];

/// Why something was left as it was, in words, and whether that is because it is not on this
/// computer any more.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trouble {
    pub words: String,
    pub gone: bool,
}

/// What the steps change on a computer. Each change can be done again without a second effect.
pub trait Computer {
    /// The record, empty when there is none. Output: the record, or why it cannot be read.
    fn record(&self) -> Result<Record, Trouble>;
    /// Writes the record. Input: the record. Output: nothing, or why it was not written.
    fn keep(&self, record: &Record) -> Result<(), Trouble>;
    /// Removes the record. Output: nothing, or why it is still there.
    fn forget(&self) -> Result<(), Trouble>;
    /// The lasting names of the fixed drives. Output: the names.
    fn drives(&self) -> Vec<String>;
    /// Lets agents in at a place. Input: the place. Output: nothing, or why it was left.
    fn open(&self, spot: &Spot) -> Result<(), Trouble>;
    /// Takes that back. Input: the place. Output: nothing, or why it was left.
    fn close(&self, spot: &Spot) -> Result<(), Trouble>;
    /// Sets the start-up task. Output: nothing, or why it is not set.
    fn set_task(&self) -> Result<(), Trouble>;
    /// Removes the start-up task. Output: nothing, or why it is still there.
    fn remove_task(&self) -> Result<(), Trouble>;
    /// Removes the lasting program. Output: nothing, or why it stays.
    fn remove_program(&self) -> Result<(), Trouble>;
}

/// What is left after an account was taken off the record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Left {
    /// Other accounts use the step, so everything stays.
    ForOthers,
    /// Nothing.
    Nothing,
    /// What could not be taken back; the record stays, so the next run tries again.
    Some(Vec<Trouble>),
}

/// Opens the four kinds of place and sets the start-up task for an account. The record is
/// written first, so a run that stops half way can always be taken back or done again, and a
/// place that cannot be opened does not keep the others closed. Inputs: the computer and the
/// account. Output: what was left as it was, or why nothing was begun.
pub fn apply(computer: &impl Computer, account: &str) -> Result<Vec<Trouble>, Trouble> {
    let mut record = computer.record()?;
    let drives = computer.drives();
    add(&mut record.accounts, account);
    for drive in &drives {
        add(&mut record.drives, drive);
    }
    if record.accounts.len().max(record.drives.len()) > NAMED_MAX {
        return Err(Trouble {
            words: "the record of accounts and drives is full".into(),
            gone: false,
        });
    }
    computer.keep(&record)?;
    let mut troubles = Vec::new();
    for spot in every_spot(&drives) {
        troubles.extend(computer.open(&spot).err());
    }
    troubles.extend(computer.set_task().err());
    Ok(troubles)
}

/// Opens the two devices again, which Windows closes at each restart. Input: the computer.
/// Output: what was left as it was.
pub fn devices(computer: &impl Computer) -> Vec<Trouble> {
    DEVICES
        .iter()
        .filter_map(|spot| computer.open(spot).err())
        .collect()
}

/// Takes an account off the record and, when no other is left on it, the start-up task and
/// every opened place back, then the record and the program. Inputs: the computer and the
/// account. Output: what is left, or why nothing was begun.
pub fn withdraw(computer: &impl Computer, account: &str) -> Result<Left, Trouble> {
    let mut record = computer.record()?;
    let named = record.accounts.len();
    record.accounts.retain(|other| other != account);
    if record.accounts.len() != named {
        computer.keep(&record)?;
    }
    if !record.accounts.is_empty() {
        return Ok(Left::ForOthers);
    }
    let mut drives = record.drives;
    for drive in computer.drives() {
        add(&mut drives, &drive);
    }
    let mut troubles: Vec<Trouble> = computer.remove_task().err().into_iter().collect();
    for spot in every_spot(&drives) {
        troubles.extend(computer.close(&spot).err().filter(|trouble| !trouble.gone));
    }
    if troubles.is_empty() {
        troubles.extend(computer.forget().err());
    }
    if troubles.is_empty() {
        troubles.extend(computer.remove_program().err());
    }
    Ok(if troubles.is_empty() {
        Left::Nothing
    } else {
        Left::Some(troubles)
    })
}

/// Whether removing CrazyAgent for an account has anything to take back: the account is on the
/// record, or a run that stopped half way left a record with no account. Inputs: the record and
/// the account. Output: the answer.
pub fn leaves_something(record: &Record, account: &str) -> bool {
    record.accounts.is_empty() || record.accounts.iter().any(|other| other == account)
}

fn every_spot(drives: &[String]) -> Vec<Spot> {
    DEVICES
        .into_iter()
        .chain([Spot::UsersFolder])
        .chain(drives.iter().cloned().map(Spot::Drive))
        .collect()
}

fn add(names: &mut Vec<String>, name: &str) {
    if !names.iter().any(|other| other == name) {
        names.push(name.to_owned());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    /// A computer in memory that fails, or stops the run, at a chosen change.
    #[derive(Default)]
    struct Fake {
        record: RefCell<Option<Record>>,
        open: RefCell<Vec<Spot>>,
        task: Cell<bool>,
        program: Cell<bool>,
        drives: RefCell<Vec<String>>,
        changes: Cell<usize>,
        fails_at: Cell<Option<usize>>,
        stuck: RefCell<Vec<Spot>>,
        gone: RefCell<Vec<Spot>>,
    }

    impl Fake {
        fn new() -> Self {
            let fake = Self::default();
            fake.program.set(true);
            *fake.drives.borrow_mut() = vec!["c".into(), "d".into()];
            fake
        }

        fn change(&self) -> Result<(), Trouble> {
            let at = self.changes.get();
            self.changes.set(at + 1);
            if self.fails_at.get() == Some(at) {
                return Err(trouble(false));
            }
            Ok(())
        }

        fn untouched(&self) -> bool {
            self.open.borrow().is_empty() && !self.task.get() && self.record.borrow().is_none()
        }

        fn whole(&self) -> bool {
            self.open.borrow().len() == 5 && self.task.get()
        }
    }

    fn trouble(gone: bool) -> Trouble {
        Trouble {
            words: "no".into(),
            gone,
        }
    }

    impl Computer for Fake {
        fn record(&self) -> Result<Record, Trouble> {
            Ok(self.record.borrow().clone().unwrap_or_default())
        }
        fn keep(&self, record: &Record) -> Result<(), Trouble> {
            self.change()?;
            *self.record.borrow_mut() = Some(record.clone());
            Ok(())
        }
        fn forget(&self) -> Result<(), Trouble> {
            self.change()?;
            *self.record.borrow_mut() = None;
            Ok(())
        }
        fn drives(&self) -> Vec<String> {
            self.drives.borrow().clone()
        }
        fn open(&self, spot: &Spot) -> Result<(), Trouble> {
            self.change()?;
            if self.stuck.borrow().contains(spot) {
                return Err(trouble(false));
            }
            assert!(self.record.borrow().is_some(), "recorded before it is open");
            let mut open = self.open.borrow_mut();
            if !open.contains(spot) {
                open.push(spot.clone());
            }
            Ok(())
        }
        fn close(&self, spot: &Spot) -> Result<(), Trouble> {
            self.change()?;
            if self.gone.borrow().contains(spot) {
                return Err(trouble(true));
            }
            self.open.borrow_mut().retain(|other| other != spot);
            Ok(())
        }
        fn set_task(&self) -> Result<(), Trouble> {
            self.change()?;
            self.task.set(true);
            Ok(())
        }
        fn remove_task(&self) -> Result<(), Trouble> {
            self.change()?;
            self.task.set(false);
            Ok(())
        }
        fn remove_program(&self) -> Result<(), Trouble> {
            self.change()?;
            self.program.set(false);
            Ok(())
        }
    }

    #[test]
    fn a_second_run_changes_nothing_and_the_last_account_takes_everything_back() {
        let computer = Fake::new();
        assert_eq!(apply(&computer, "mira"), Ok(vec![]));
        assert!(computer.whole());
        let (record, open) = (computer.record(), computer.open.borrow().clone());
        assert_eq!(apply(&computer, "mira"), Ok(vec![]));
        assert_eq!(
            (computer.record(), computer.open.borrow().clone()),
            (record, open)
        );
        assert_eq!(apply(&computer, "noor"), Ok(vec![]));
        assert_eq!(withdraw(&computer, "mira"), Ok(Left::ForOthers));
        assert!(computer.whole());
        assert!(!leaves_something(&computer.record().unwrap(), "mira"));
        assert!(leaves_something(&computer.record().unwrap(), "noor"));
        assert_eq!(withdraw(&computer, "noor"), Ok(Left::Nothing));
        assert!(computer.untouched());
        assert!(!computer.program.get());
    }

    #[test]
    fn a_run_that_fails_at_any_change_is_repaired_by_the_next_run_or_taken_back() {
        for at in 0..7 {
            for take_back in [false, true] {
                let computer = Fake::new();
                computer.fails_at.set(Some(at));
                let ended = apply(&computer, "mira");
                assert!(ended != Ok(vec![]), "change {at}");
                assert_eq!(ended.is_err(), at == 0, "only the record stops the run");
                if at == 0 {
                    assert!(computer.untouched());
                }
                computer.fails_at.set(None);
                if take_back {
                    assert_eq!(withdraw(&computer, "mira"), Ok(Left::Nothing));
                    assert!(computer.untouched(), "change {at}");
                } else {
                    assert_eq!(apply(&computer, "mira"), Ok(vec![]));
                    assert!(computer.whole(), "change {at}");
                }
            }
        }
    }

    #[test]
    fn a_removal_that_fails_at_any_change_is_finished_by_the_next_one() {
        for at in 0..9 {
            let computer = Fake::new();
            apply(&computer, "mira").unwrap();
            computer.changes.set(0);
            computer.fails_at.set(Some(at));
            let ended = withdraw(&computer, "mira");
            assert!(ended != Ok(Left::Nothing), "change {at}");
            computer.fails_at.set(None);
            assert!(leaves_something(&computer.record().unwrap(), "mira"));
            assert_eq!(withdraw(&computer, "mira"), Ok(Left::Nothing));
            assert!(
                computer.untouched() && !computer.program.get(),
                "change {at}"
            );
        }
    }

    #[test]
    fn a_place_that_cannot_be_opened_leaves_the_others_open_and_is_told() {
        let computer = Fake::new();
        computer.stuck.borrow_mut().push(Spot::Drive("d".into()));
        assert_eq!(apply(&computer, "mira").unwrap().len(), 1);
        assert_eq!(computer.open.borrow().len(), 4);
        assert!(computer.task.get());
    }

    #[test]
    fn a_drive_that_was_taken_out_does_not_keep_the_rest_from_being_removed() {
        let computer = Fake::new();
        apply(&computer, "mira").unwrap();
        *computer.drives.borrow_mut() = vec!["c".into()];
        computer.gone.borrow_mut().push(Spot::Drive("d".into()));
        assert_eq!(withdraw(&computer, "mira"), Ok(Left::Nothing));
        assert!(!computer.program.get());
    }

    #[test]
    fn only_the_two_devices_are_opened_after_a_restart() {
        let computer = Fake::new();
        apply(&computer, "mira").unwrap();
        computer.open.borrow_mut().clear();
        assert_eq!(devices(&computer), vec![]);
        assert_eq!(*computer.open.borrow(), DEVICES);
    }
}
