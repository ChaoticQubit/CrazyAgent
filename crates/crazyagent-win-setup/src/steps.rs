/// The most accounts and the most drives the record names.
const NAMED_MAX: usize = 256;

/// A drive by its lasting name and by the letter its owner last saw it under.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Drive {
    pub volume: String,
    pub letter: char,
}

/// What an administrator's record on the computer holds: the accounts that use the step and
/// the drives whose top folder was opened.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Record {
    pub accounts: Vec<String>,
    pub drives: Vec<Drive>,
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
    /// Whether an account does not exist any more, for certain; one that is only out of reach
    /// does. Input: the account. Output: the answer.
    fn deleted(&self, account: &str) -> bool;
    /// The fixed drives that are connected. Output: the drives.
    fn drives(&self) -> Vec<Drive>;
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
    /// Only the entries on these drives, which are not connected, by their last letters.
    Away(Vec<char>),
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
    if !record.accounts.iter().any(|other| other == account) {
        record.accounts.push(account.to_owned());
    }
    add(&mut record.drives, &drives);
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

/// Takes an account and those Windows no longer has off the record and, when no other is left on
/// it, the start-up task and every opened place back, then the record and the program. A drive
/// that is not connected keeps its entry and holds up nothing else. Inputs: the computer and
/// the account. Output: what is left, or why nothing was begun.
pub fn withdraw(computer: &impl Computer, account: &str) -> Result<Left, Trouble> {
    let mut record = computer.record()?;
    let named = record.accounts.len();
    record
        .accounts
        .retain(|other| other != account && !computer.deleted(other));
    if record.accounts.len() != named {
        computer.keep(&record)?;
    }
    if !record.accounts.is_empty() {
        return Ok(Left::ForOthers);
    }
    let mut drives = record.drives;
    add(&mut drives, &computer.drives());
    let mut troubles: Vec<Trouble> = computer.remove_task().err().into_iter().collect();
    let mut away = Vec::new();
    for spot in every_spot(&drives) {
        match computer.close(&spot) {
            Ok(()) => {}
            Err(trouble) if trouble.gone => away.extend(letter_of(&drives, &spot)),
            Err(trouble) => troubles.push(trouble),
        }
    }
    if troubles.is_empty() {
        troubles.extend(computer.forget().err());
    }
    if troubles.is_empty() {
        troubles.extend(computer.remove_program().err());
    }
    Ok(if !troubles.is_empty() {
        Left::Some(troubles)
    } else if away.is_empty() {
        Left::Nothing
    } else {
        Left::Away(away)
    })
}

/// What the owner reads when the step was taken back but on drives that are not connected.
/// Input: their last letters. Output: the words.
pub fn away(letters: &[char]) -> String {
    assert!(!letters.is_empty());
    let named: Vec<String> = letters.iter().map(|letter| format!("{letter}:")).collect();
    format!(
        "CrazyAgent is removed, and the step an administrator approved was taken back, except on a \
         drive that is not connected: {}. Its top folder itself stays open to CrazyAgent's agents \
         only. To take that back, connect the drive, install CrazyAgent, choose Yes at the \
         administrator step, then remove CrazyAgent again.",
        named.join(", ")
    )
}

/// Whether removing CrazyAgent for an account has anything to take back: the account is on the
/// record, or no account that still exists is. Inputs: the record, the account and what says
/// that an account is deleted. Output: the answer; when false, the step stays for others.
pub fn leaves_something(record: &Record, account: &str, deleted: impl Fn(&str) -> bool) -> bool {
    record.accounts.iter().any(|other| other == account)
        || record.accounts.iter().all(|other| deleted(other))
}

fn letter_of(drives: &[Drive], spot: &Spot) -> Option<char> {
    let Spot::Drive(volume) = spot else {
        return None;
    };
    let drive = drives.iter().find(|drive| drive.volume == *volume)?;
    Some(drive.letter)
}

fn every_spot(drives: &[Drive]) -> Vec<Spot> {
    DEVICES
        .into_iter()
        .chain([Spot::UsersFolder])
        .chain(drives.iter().map(|drive| Spot::Drive(drive.volume.clone())))
        .collect()
}

/// Adds drives to those recorded; one that is there gets its newest letter.
fn add(recorded: &mut Vec<Drive>, drives: &[Drive]) {
    for drive in drives {
        match recorded
            .iter_mut()
            .find(|other| other.volume == drive.volume)
        {
            Some(other) => other.letter = drive.letter,
            None => recorded.push(drive.clone()),
        }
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
        drives: RefCell<Vec<Drive>>,
        changes: Cell<usize>,
        fails_at: Cell<Option<usize>>,
        stuck: RefCell<Vec<Spot>>,
        deleted: RefCell<Vec<String>>,
        gone: RefCell<Vec<Spot>>,
    }

    impl Fake {
        fn new() -> Self {
            let fake = Self::default();
            fake.program.set(true);
            *fake.drives.borrow_mut() = vec![drive('C'), drive('D')];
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

    fn drive(letter: char) -> Drive {
        Drive {
            volume: format!("volume {letter}"),
            letter,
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
        fn deleted(&self, account: &str) -> bool {
            self.deleted.borrow().iter().any(|other| other == account)
        }
        fn drives(&self) -> Vec<Drive> {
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
        let left = |account| leaves_something(&computer.record().unwrap(), account, |_| false);
        assert!(!left("mira") && left("noor"));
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
            assert!(leaves_something(
                &computer.record().unwrap(),
                "mira",
                |_| false
            ));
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
        computer
            .stuck
            .borrow_mut()
            .push(Spot::Drive("volume D".into()));
        assert_eq!(apply(&computer, "mira").unwrap().len(), 1);
        assert_eq!(computer.open.borrow().len(), 4);
        assert!(computer.task.get());
    }

    #[test]
    fn a_drive_that_is_not_connected_is_named_and_does_not_keep_the_rest() {
        let computer = Fake::new();
        apply(&computer, "mira").unwrap();
        *computer.drives.borrow_mut() = vec![drive('C')];
        computer
            .gone
            .borrow_mut()
            .push(Spot::Drive("volume D".into()));
        assert_eq!(withdraw(&computer, "mira"), Ok(Left::Away(vec!['D'])));
        assert!(!computer.program.get() && computer.record.borrow().is_none());
        assert_eq!(*computer.open.borrow(), [Spot::Drive("volume D".into())]);
        let words = away(&['D', 'E']);
        assert!(
            words.contains("D:, E:") && words.contains("connect"),
            "{words}"
        );
    }

    #[test]
    fn a_drives_newest_letter_is_the_one_on_the_record() {
        let computer = Fake::new();
        apply(&computer, "mira").unwrap();
        computer.drives.borrow_mut()[1].letter = 'F';
        apply(&computer, "mira").unwrap();
        let letters: Vec<char> = computer
            .record()
            .unwrap()
            .drives
            .iter()
            .map(|drive| drive.letter)
            .collect();
        assert_eq!(letters, ['C', 'F']);
    }

    #[test]
    fn an_account_windows_no_longer_has_does_not_keep_the_step() {
        let computer = Fake::new();
        for account in ["mira", "noor", "omar"] {
            apply(&computer, account).unwrap();
        }
        computer.deleted.borrow_mut().push("noor".into());
        assert_eq!(withdraw(&computer, "mira"), Ok(Left::ForOthers));
        assert_eq!(computer.record().unwrap().accounts, ["omar"]);
        assert!(computer.whole());
        computer.deleted.borrow_mut().push("omar".into());
        let deleted = |account: &str| computer.deleted(account);
        assert!(leaves_something(
            &computer.record().unwrap(),
            "mira",
            deleted
        ));
        assert_eq!(withdraw(&computer, "mira"), Ok(Left::Nothing));
        assert!(computer.untouched());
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
