use crate::profile::{ACTIVE_PROCESSES_MAX, BoundaryProfile, Capability, check_container};
use crate::request::{ARGS_MAX, Request, parse};
use std::ffi::{OsStr, OsString};
use std::path::PathBuf;

/// How every variable that carries a word from the first helper to the second one starts.
const PREFIX: &str = "CRAZYAGENT_BOX_";
/// What follows the prefix in the variable that says how many words there are.
const COUNT: &str = "WORDS";
/// The words before the request: the logon, the folder, the container, the process limit and the
/// capabilities.
const OWN_WORDS: usize = 5;
/// The words of a request beside the agent's arguments, at most.
const REQUEST_WORDS: usize = 7;
const WORDS_MAX: usize = OWN_WORDS + REQUEST_WORDS + ARGS_MAX;
/// The words are missing, damaged or not all there.
pub const NOT_TOLD: &str = "the agent's helper was not told what to start";

/// What the first helper, which the host started and which opened the way to the agent's folders,
/// tells the second one, which starts the box in a logon of its own: the number of the first one's
/// logon, the folder to work in, the container with its capabilities and process limit as the first
/// one read them from the profile, and the request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Handover {
    pub logon: u64,
    pub folder: PathBuf,
    pub container: String,
    pub capabilities: Vec<Capability>,
    pub active_processes: u32,
    pub request: Request,
}

/// Whether a variable carries a word of a [`Handover`]. Windows does not tell large from small
/// letters in these names. Input: the variable's name.
pub fn carries(name: &OsStr) -> bool {
    let name = name.as_encoded_bytes();
    name.get(..PREFIX.len())
        .is_some_and(|start| start.eq_ignore_ascii_case(PREFIX.as_bytes()))
}

impl Handover {
    /// The first helper's words for one start. Inputs: its logon's number, its folder, the profile
    /// it judged and the request.
    pub fn new(logon: u64, folder: PathBuf, profile: &BoundaryProfile, request: &Request) -> Self {
        Self {
            logon,
            folder,
            container: profile.container.clone(),
            capabilities: profile.capabilities.clone(),
            active_processes: profile.active_processes,
            request: request.clone(),
        }
    }

    /// The variables that carry it: how many words there are, then one for each word. Output: name
    /// and value of each.
    pub fn variables(&self) -> Vec<(OsString, OsString)> {
        let capabilities: Vec<&str> = self.capabilities.iter().map(|one| one.name()).collect();
        let mut words: Vec<OsString> = vec![
            self.logon.to_string().into(),
            self.folder.clone().into(),
            self.container.clone().into(),
            self.active_processes.to_string().into(),
            capabilities.join(" ").into(),
        ];
        assert_eq!(words.len(), OWN_WORDS);
        words.extend(self.request.words());
        assert!(words.len() <= WORDS_MAX);
        let count = (COUNT.to_owned(), words.len().to_string().into());
        std::iter::once(count)
            .chain((0..).map(|at: usize| at.to_string()).zip(words))
            .map(|(name, word)| (format!("{PREFIX}{name}").into(), word))
            .collect()
    }

    /// Reads it back. Input: all variables of the second helper. Output: the handover, or why the
    /// agent cannot be started from it.
    pub fn read(
        variables: impl IntoIterator<Item = (OsString, OsString)>,
    ) -> Result<Self, &'static str> {
        let mut count = None;
        let mut words: Vec<Option<OsString>> = Vec::new();
        for (name, word) in variables.into_iter().filter(|(name, _)| carries(name)) {
            let name = name.to_str().ok_or(NOT_TOLD)?[PREFIX.len()..].to_ascii_uppercase();
            if name == COUNT {
                count = Some(number::<usize>(&word)?);
                continue;
            }
            let at = number::<usize>(OsStr::new(&name))?;
            if at >= WORDS_MAX {
                return Err(NOT_TOLD);
            }
            if words.len() <= at {
                words.resize(at + 1, None);
            }
            words[at] = Some(word);
        }
        if count != Some(words.len()) {
            return Err(NOT_TOLD);
        }
        let words: Option<Vec<OsString>> = words.into_iter().collect();
        let mut words = words.ok_or(NOT_TOLD)?.into_iter();
        let mut next = || words.next().ok_or(NOT_TOLD);
        let logon = number(&next()?)?;
        let folder = PathBuf::from(next()?);
        let container = next()?.into_string().map_err(|_| NOT_TOLD)?;
        check_container(&container)?;
        let active_processes = number(&next()?)?;
        if !(1..=ACTIVE_PROCESSES_MAX).contains(&active_processes) {
            return Err(NOT_TOLD);
        }
        let capabilities = next()?.into_string().map_err(|_| NOT_TOLD)?;
        let capabilities: Option<Vec<Capability>> = capabilities
            .split_whitespace()
            .map(Capability::parse)
            .collect();
        Ok(Self {
            logon,
            folder,
            container,
            capabilities: capabilities.ok_or(NOT_TOLD)?,
            active_processes,
            request: parse(words.collect())?,
        })
    }
}

/// Reads a number written as it is displayed.
fn number<T: std::str::FromStr + ToString>(word: &OsStr) -> Result<T, &'static str> {
    let text = word.to_str().ok_or(NOT_TOLD)?;
    text.parse::<T>()
        .ok()
        .filter(|number| number.to_string() == text)
        .ok_or(NOT_TOLD)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frames::Size;

    fn told(terminal: Option<Size>, args: Vec<OsString>) -> Handover {
        Handover {
            logon: 0x1_2345_6789,
            folder: PathBuf::from(r"D:\work\shop front"),
            container: "crazyagent.0123".into(),
            capabilities: vec![Capability::InternetClient, Capability::AgentPlaces],
            active_processes: 512,
            request: Request {
                profile: PathBuf::from(r"C:\p\a.profile"),
                terminal,
                pipes_checked: true,
                program: r"C:\bin\tool.exe".into(),
                args,
            },
        }
    }

    fn others() -> Vec<(OsString, OsString)> {
        [
            ("PATH", r"C:\bin"),
            ("CRAZYAGENT_BOX", "mine"),
            ("=C:", r"C:\"),
        ]
        .map(|(name, value)| (name.into(), value.into()))
        .to_vec()
    }

    #[test]
    fn the_second_helper_reads_what_the_first_one_told_it() {
        let long = "x".repeat(30_000);
        let args = ["", "--", "--terminal", "two words", "a=b\nc", &long];
        let args: Vec<OsString> = args.iter().map(OsString::from).collect();
        for terminal in [None, Size::new(80, 25).ok()] {
            for args in [Vec::new(), args.clone()] {
                let told = told(terminal, args);
                let mut variables = others();
                variables.extend(told.variables());
                assert_eq!(Handover::read(variables), Ok(told));
            }
        }
        let mut bare = told(None, Vec::new());
        bare.capabilities.clear();
        assert_eq!(Handover::read(bare.variables()), Ok(bare));
        let full = told(Size::new(80, 25).ok(), vec![OsString::from("x"); ARGS_MAX]);
        assert_eq!(Handover::read(full.variables()), Ok(full));
    }

    #[test]
    fn missing_and_damaged_words_start_nothing() {
        let whole = told(None, vec!["one".into(), "two".into()]).variables();
        assert_eq!(Handover::read(others()), Err(NOT_TOLD));
        for at in 0..whole.len() {
            let mut less = whole.clone();
            let (name, _) = less.remove(at);
            assert_eq!(Handover::read(less), Err(NOT_TOLD), "{name:?}");
        }
        let with = |at: usize, name: &str, value: &str| {
            let mut changed = whole.clone();
            changed[at] = (name.into(), value.into());
            Handover::read(changed)
        };
        for (at, name, value) in [
            (0, "CRAZYAGENT_BOX_WORDS", "+9"),
            (0, "CRAZYAGENT_BOX_WORDS", "99"),
            (1, "CRAZYAGENT_BOX_0", "-1"),
            (1, "CRAZYAGENT_BOX_0", ""),
            (4, "CRAZYAGENT_BOX_3", "0"),
            (4, "CRAZYAGENT_BOX_3", "4097"),
            (5, "CRAZYAGENT_BOX_4", "everything"),
            (5, "CRAZYAGENT_BOX_04", ""),
            (5, "CRAZYAGENT_BOX_9999999", ""),
            (5, "CRAZYAGENT_BOX_x", ""),
        ] {
            assert_eq!(with(at, name, value), Err(NOT_TOLD), "{name} {value}");
        }
        assert!(with(3, "CRAZYAGENT_BOX_2", "../up").is_err());
        assert!(with(9, "CRAZYAGENT_BOX_8", "tool.exe").is_err());
    }

    #[test]
    fn a_variable_is_one_of_ours_by_the_start_of_its_name_only() {
        for (name, ours) in [
            ("CRAZYAGENT_BOX_WORDS", true),
            ("crazyagent_box_12", true),
            ("CRAZYAGENT_BOX", false),
            ("MY_CRAZYAGENT_BOX_1", false),
            ("PATH", false),
        ] {
            assert_eq!(carries(OsStr::new(name)), ours, "{name}");
        }
    }
}
