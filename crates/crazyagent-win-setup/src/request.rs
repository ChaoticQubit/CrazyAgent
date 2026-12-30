use std::ffi::OsString;

/// How a run of either program ended, as its exit code. The installer reads the number.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ended {
    /// Everything asked for is so.
    Done = 0,
    /// Nothing was begun.
    Failed = 1,
    /// Some of it is so; the next run does the rest.
    Partly = 2,
    /// The step has not been done for this account.
    Needed = 3,
    /// The administrator's approval was not given; nothing changed.
    Declined = 4,
    /// This account is off the record; the step stays for the other accounts on it.
    Others = 5,
    /// All of it is taken back but on a drive that is not connected.
    Away = 6,
}

impl Ended {
    /// How a run with an administrator's approval ended. Input: its exit code. Output: that
    /// ending, [`Self::Failed`] for any code such a run does not choose itself.
    pub fn of_an_approved_run(code: u32) -> Self {
        [Self::Done, Self::Partly, Self::Others, Self::Away]
            .into_iter()
            .find(|ended| *ended as u32 == code)
            .unwrap_or(Self::Failed)
    }
}

/// What the program inside the installer is asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Setup {
    /// Say whether the step is still to be done, changing nothing.
    Needed,
    /// Ask Windows for an administrator's approval and run [`Setup::Place`] with it.
    Offer,
    /// With approval: put the lasting program in its folder and run it for this account.
    Place(String),
}

/// What the lasting program in its administrators' folder is asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Access {
    /// With approval: open the four places and set the start-up task, for this account.
    Apply(String),
    /// At each start of Windows: open the two devices again.
    Devices,
    /// Ask Windows for an administrator's approval and run [`Access::Withdraw`] with it, when
    /// there is anything to take back for this account.
    Leave,
    /// With approval: take this account off the record, and everything back with the last one.
    Withdraw(String),
}

const UNKNOWN: &str = "it was started with words it does not know";

/// Reads what the program inside the installer is asked for. Input: its arguments. Output: the
/// request, or why it is none.
pub fn setup(args: &[OsString]) -> Result<Setup, &'static str> {
    match words(args)?[..] {
        ["needed"] => Ok(Setup::Needed),
        ["offer"] => Ok(Setup::Offer),
        ["place", account] => Ok(Setup::Place(checked(account)?)),
        _ => Err(UNKNOWN),
    }
}

/// Reads what the lasting program is asked for. Input: its arguments. Output: the request, or
/// why it is none.
pub fn access(args: &[OsString]) -> Result<Access, &'static str> {
    match words(args)?[..] {
        ["apply", account] => Ok(Access::Apply(checked(account)?)),
        ["devices"] => Ok(Access::Devices),
        ["leave"] => Ok(Access::Leave),
        ["withdraw", account] => Ok(Access::Withdraw(checked(account)?)),
        _ => Err(UNKNOWN),
    }
}

fn words(args: &[OsString]) -> Result<Vec<&str>, &'static str> {
    args.iter().map(|arg| arg.to_str().ok_or(UNKNOWN)).collect()
}

fn checked(account: &str) -> Result<String, &'static str> {
    if is_account(account) {
        Ok(account.to_owned())
    } else {
        Err("it was given something that is not a Windows account")
    }
}

/// Whether a text is the identifier of a person's Windows account, of this computer, a domain
/// or a Microsoft directory: `S-1-5-21-` or `S-1-12-1-` and four numbers. Input: the text.
/// Output: the answer.
pub fn is_account(text: &str) -> bool {
    let numbers = ["S-1-5-21-", "S-1-12-1-"]
        .iter()
        .find_map(|start| text.strip_prefix(start));
    numbers.is_some_and(|numbers| {
        let parts: Vec<&str> = numbers.split('-').collect();
        parts.len() == 4
            && parts.iter().all(|part| {
                part.bytes().all(|byte| byte.is_ascii_digit())
                    && part
                        .parse::<u32>()
                        .is_ok_and(|number| number.to_string() == **part)
            })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIRA: &str = "S-1-5-21-1004336348-1177238915-682003330-1001";

    fn args(text: &str) -> Vec<OsString> {
        text.split(' ').map(OsString::from).collect()
    }

    #[test]
    fn each_program_takes_its_own_words_and_no_others() {
        assert_eq!(setup(&args("needed")), Ok(Setup::Needed));
        assert_eq!(setup(&args("offer")), Ok(Setup::Offer));
        assert_eq!(
            setup(&args(&format!("place {MIRA}"))),
            Ok(Setup::Place(MIRA.into()))
        );
        assert_eq!(access(&args("devices")), Ok(Access::Devices));
        assert_eq!(access(&args("leave")), Ok(Access::Leave));
        assert_eq!(
            access(&args(&format!("apply {MIRA}"))),
            Ok(Access::Apply(MIRA.into()))
        );
        assert_eq!(
            access(&args(&format!("withdraw {MIRA}"))),
            Ok(Access::Withdraw(MIRA.into()))
        );
        for bad in [
            "",
            "devices now",
            "apply",
            "place",
            "offer offer",
            "Devices",
        ] {
            assert!(setup(&args(bad)).is_err(), "{bad:?}");
            assert!(access(&args(bad)).is_err(), "{bad:?}");
        }
        assert!(setup(&[]).is_err() && access(&[]).is_err());
        assert!(setup(&args("devices")).is_err());
        assert!(access(&args("needed")).is_err());
    }

    #[test]
    fn a_run_says_how_it_ended_in_a_number_that_reads_back() {
        for (code, ended) in [
            (0, Ended::Done),
            (2, Ended::Partly),
            (5, Ended::Others),
            (6, Ended::Away),
            (1, Ended::Failed),
            (0xC000_0005, Ended::Failed),
        ] {
            assert_eq!(Ended::of_an_approved_run(code), ended);
        }
        assert_eq!((Ended::Others as u8, Ended::Away as u8), (5, 6));
    }

    #[test]
    fn only_a_persons_account_is_taken_as_one() {
        assert!(is_account(MIRA));
        assert!(is_account("S-1-12-1-1-2-3-4294967295"));
        for bad in [
            "S-1-5-18",
            "S-1-5-32-544",
            "S-1-1-0",
            "S-1-5-21-1-2-3",
            "S-1-5-21-1-2-3-4-5",
            "S-1-5-21-1-2-3-4294967296",
            "S-1-5-21-1-2-3-04",
            "S-1-5-21-1-2-3-+4",
            "S-1-5-21-1-2--4",
            "S-1-5-21-1-2-3-4 ",
            "S-1-5-21-1-2-3-4\" & calc",
        ] {
            assert!(!is_account(bad), "{bad:?}");
            assert!(access(&["apply".into(), bad.into()]).is_err(), "{bad:?}");
        }
    }
}
