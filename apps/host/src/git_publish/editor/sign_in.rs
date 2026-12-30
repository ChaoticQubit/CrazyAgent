//! How the owner signs in to a remote: the owner's own git settings, and of those only the ones
//! that name the way there and who signs in. A project cannot add to them.

use std::cell::RefCell;
use std::collections::HashMap;
use std::fs;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};

use kernel_processes::finding::links::{self, Part, Step};

use super::address::Address;
use super::remote::{Scheme, Settings};
use super::ssh_settings;

/// The start of every setting that is taken from the owner.
const TAKEN: [&str; 5] = [
    "credential.",
    "http.",
    "core.sshcommand",
    "ssh.variant",
    "url.",
];
/// The end of the settings whose text goes to the server and names no file.
const TOLD_THE_SERVER: [&str; 2] = [".useragent", ".extraheader"];
/// The start of the settings that name more files of settings.
const MORE: [&str; 2] = ["include.", "includeif."];
/// The end of the settings that send git from the server the owner was shown to another.
const ELSEWHERE: &str = ".followredirects";
/// Stands for the owner's home while a shell's words are taken apart.
const HOME_MARK: &str = "\u{1}";
/// The options of ssh that something follows, all but the `F` that a file of settings follows.
const SSH_FOLLOWED: &str = "bceilmopBDEIJLOPQRSWw";

/// What decides whether an agent can change something the owner's git uses.
pub(crate) struct Trust<'t> {
    /// The folders an agent or the project's files are in.
    pub theirs: Vec<PathBuf>,
    /// Whether agents can write one place elsewhere.
    pub open: Box<dyn Fn(&Step) -> bool + 't>,
    pub home: PathBuf,
    /// The folders a program is looked for in.
    pub looked_in: Vec<PathBuf>,
    /// What was found out of each place.
    pub known: RefCell<HashMap<Step, bool>>,
}

impl Trust<'_> {
    /// Whether an agent can have a hand in what a path leads to, now or later: it can write a
    /// place the path's resolution comes to, or make one that is not there. An agent that can
    /// write none of them can turn the path nowhere else, so a path that is not changeable
    /// leads to the same file whenever git opens it, before this look and after it. Input: the
    /// path. Output: the answer, true for a path that cannot be followed.
    pub(super) fn changeable(&self, path: &Path) -> bool {
        let written = Step {
            at: path.to_owned(),
            part: Part::Reached,
        };
        let steps = path.is_absolute().then(|| links::steps(path)).flatten();
        steps.is_none_or(|steps| steps.iter().chain([&written]).any(|step| self.within(step)))
    }

    /// Whether an agent can write one place.
    fn within(&self, step: &Step) -> bool {
        let open =
            || self.theirs.iter().any(|folder| step.at.starts_with(folder)) || (self.open)(step);
        let mut known = self.known.borrow_mut();
        *known.entry(step.clone()).or_insert_with(open)
    }

    /// Whether an agent can have a hand in a file of settings: as [`Self::changeable`] says, or
    /// by a second name of the file, which may be anywhere. A file that the owner cannot change
    /// may have more names, since an agent runs as the owner. Inputs: the file and what the
    /// owner knows it as. Output: nothing, or the sentence that says why it is not used.
    pub(super) fn settings_file(&self, file: &Path, what: &str) -> Result<(), String> {
        if self.changeable(file) {
            return Err(theirs(what));
        }
        let own = |about: &fs::Metadata| {
            about.uid() == rustix::process::getuid().as_raw()
                || rustix::fs::access(file, rustix::fs::Access::WRITE_OK).is_ok()
        };
        let doubled = fs::metadata(file)
            .is_ok_and(|about| about.is_file() && about.nlink() > 1 && own(&about));
        match doubled {
            true => Err(format!(
                "{what} has a second name on this disk, by which an agent may change it. Replace \
                 it with a copy of itself, or use your own terminal."
            )),
            false => Ok(()),
        }
    }

    /// The files that may be started for a program's name: each of that name in the folders
    /// looked in, up to the first that can be started.
    fn started(&self, name: &str) -> Vec<PathBuf> {
        let mut files = Vec::new();
        for file in self.looked_in.iter().map(|folder| folder.join(name)) {
            if file.symlink_metadata().is_err() {
                continue;
            }
            let starts =
                file.is_file() && rustix::fs::access(&file, rustix::fs::Access::EXEC_OK).is_ok();
            files.push(file);
            if starts {
                break;
            }
        }
        files
    }

    /// Whether what git and its programs use of the owner without being told to is out of
    /// every agent's reach. Input: how the remote is reached. Output: nothing, or the sentence
    /// that says what is not.
    pub(crate) fn unasked(&self, scheme: Scheme) -> Result<(), String> {
        if scheme == Scheme::Https {
            return self.settings_file(&self.home.join(".netrc"), "Your file `~/.netrc`");
        }
        ssh_settings::judged(self.home.join(".ssh/config"), self)?;
        match self.started("ssh").iter().any(|file| self.changeable(file)) {
            true => Err(theirs("Your program `ssh`")),
            false => Ok(()),
        }
    }
}

/// The sentence for something of the owner's that an agent may change.
pub(super) fn theirs(what: &str) -> String {
    format!(
        "{what} is in a project's folder or a temp folder, or uses something there, where an \
         agent may change it. Use your own terminal."
    )
}

/// A path as the owner knows it, with `~` for their home.
pub(super) fn shown(path: &Path, home: &Path) -> String {
    match path.strip_prefix(home) {
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => path.display().to_string(),
    }
}

/// The owner's settings for reaching a remote.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct SignIn {
    kept: Vec<(String, Option<String>)>,
    /// The sign-in settings git is not given, each with the sentence that says why.
    left_out: Vec<(String, String)>,
}

/// One setting of the owner's and the file it is in.
pub(crate) struct Found {
    pub file: PathBuf,
    pub key: String,
    pub value: Option<String>,
}

/// Reads the listing of git, where a zero byte ends each file's name and each setting. Output:
/// the settings that are in files, in order.
pub(crate) fn found(listing: &[u8]) -> Vec<Found> {
    let mut parts = listing.split(|byte| *byte == 0);
    let mut found = Vec::new();
    while let (Some(origin), Some(setting)) = (parts.next(), parts.next()) {
        let (origin, setting) = (
            String::from_utf8_lossy(origin),
            String::from_utf8_lossy(setting),
        );
        let Some(file) = origin.strip_prefix("file:") else {
            continue;
        };
        let (key, value) = match setting.split_once('\n') {
            Some((key, value)) => (key.to_owned(), Some(value.to_owned())),
            None => (setting.into_owned(), None),
        };
        found.push(Found {
            file: PathBuf::from(file),
            key,
            value,
        });
    }
    found
}

/// The files the owner's settings add for repositories in a folder, when the project is in it:
/// git's `includeIf "gitdir:…"` with a folder that ends in a slash. Inputs: the settings, the
/// project's git folder and the owner's home. Output: the files, in order.
pub(crate) fn added_for(found: &[Found], git: &Path, home: &Path) -> Vec<PathBuf> {
    let at_home = |path: &str| match path.strip_prefix("~/") {
        Some(rest) => home.join(rest),
        None => PathBuf::from(path),
    };
    found
        .iter()
        .filter_map(|one| {
            let rest = one.key.strip_prefix("includeif.gitdir")?;
            let (caseless, rest) = match rest.strip_prefix("/i:") {
                Some(rest) => (true, rest),
                None => (false, rest.strip_prefix(':')?),
            };
            let folder = at_home(rest.strip_suffix(".path")?.strip_suffix('/')?);
            let within = match caseless {
                true => PathBuf::from(git.to_string_lossy().to_lowercase())
                    .starts_with(folder.to_string_lossy().to_lowercase()),
                false => git.starts_with(&folder),
            };
            let file = at_home(one.value.as_deref()?);
            (within && folder.is_absolute() && file.is_absolute()).then_some(file)
        })
        .collect()
}

/// Whether git has a shell read a setting's value.
fn in_shell(key: &str) -> bool {
    key == "core.sshcommand" || (key.starts_with("credential.") && key.ends_with(".helper"))
}

/// Whether a mark in a setting may stand between a path and what is before or after it.
fn apart(mark: char) -> bool {
    mark.is_whitespace() || "\"'!=:;,<>()".contains(mark)
}

/// The words a shell makes of one plain command, with the owner's home where `$HOME` or `~` says
/// it. Inputs: the text and the home. Output: the words, or none when the text holds a pattern, a
/// second command, a way back up, a space that is none to a shell or anything else that the shell alone can work out.
fn words_of(text: &str, home: &str) -> Option<Vec<String>> {
    let unclear = |mark: char| {
        "`\\*?[]{}();|&\n\r".contains(mark) || (mark.is_whitespace() && !" \t".contains(mark))
    };
    if text.contains(HOME_MARK) {
        return None;
    }
    let mut parts = text.split('$');
    let mut whole = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        let named = part
            .strip_prefix("HOME")
            .filter(|rest| !rest.starts_with(|next: char| next == '_' || next.is_alphanumeric()));
        match (
            part.strip_prefix("{HOME}").or(named),
            part.strip_prefix('@'),
        ) {
            (Some(rest), _) => whole.extend([HOME_MARK, rest]),
            (None, Some(rest)) => whole.push_str(rest),
            (None, None) => return None,
        }
    }
    let of_another = whole
        .split('~')
        .skip(1)
        .any(|rest| rest.starts_with(|next: char| !next.is_whitespace() && !"/\"'".contains(next)));
    if whole.contains(unclear) || of_another {
        return None;
    }
    let (mut words, mut word, mut quote) = (Vec::new(), String::new(), None);
    for mark in whole.chars() {
        match quote {
            Some(open) if mark == open => quote = None,
            None if mark == '"' || mark == '\'' => quote = Some(mark),
            None if mark.is_whitespace() => words.push(std::mem::take(&mut word)),
            _ => word.push(mark),
        }
    }
    words.push(word);
    let back_up = |word: &String| {
        let mut parts = word.split(|mark| mark == '/' || apart(mark));
        parts.any(|part| part.ends_with(".."))
    };
    if words.iter().any(back_up) {
        return None;
    }
    let words = words.iter().map(|word| word.replace(HOME_MARK, home));
    quote.is_none().then(|| words.collect())
}

/// The paths a text may name. A path starts at the first slash after a space or a mark, or at the
/// owner's home, and ends at the next space or mark, or goes on to the end of the text, since a
/// folder's name may have spaces in it. Inputs: the text and the owner's home.
fn named_in(text: &str, home: &Path) -> Vec<PathBuf> {
    let first = |at: &usize| {
        let before = text[..*at].rsplit(apart).next();
        text[*at..].starts_with("~/") || !before.unwrap_or_default().contains('/')
    };
    let starts = text.match_indices(['/', '~']).map(|(at, _)| at);
    let paths = starts.filter(first).flat_map(|at| {
        let whole = &text[at..];
        [whole.split(apart).next().unwrap_or_default(), whole]
    });
    paths
        .filter_map(|path| match path.strip_prefix('~') {
            Some("") => Some(home.to_owned()),
            Some(rest) => Some(home.join(rest.strip_prefix('/')?)),
            None => Some(PathBuf::from(path)),
        })
        .collect()
}

/// The files of settings a command gives ssh with `-F`. Inputs: the command and the owner's home.
fn ssh_settings_in(command: &str, home: &Path) -> Vec<PathBuf> {
    let words = home.to_str().and_then(|home| words_of(command, home));
    let words = words.unwrap_or_default();
    let mut files = Vec::new();
    for (at, word) in words.iter().enumerate() {
        let options = word.strip_prefix('-').unwrap_or_default();
        let end = options.find(|option| option == 'F' || SSH_FOLLOWED.contains(option));
        let named = end.and_then(|end| options[end..].strip_prefix('F'));
        let next = || words.get(at + 1).map(String::as_str);
        let named = named.and_then(|rest| Some(rest).filter(|rest| !rest.is_empty()).or_else(next));
        files.extend(named.into_iter().flat_map(|name| named_in(name, home)));
    }
    files
}

/// The paths a setting may have git or a shell open, those of the programs it names among them.
/// Inputs: the setting and what is known of the owner. Output: the paths, or none when only the
/// shell or the system's list of users can say them.
fn paths_of(key: &str, value: &str, trust: &Trust<'_>) -> Option<Vec<PathBuf>> {
    let home = trust.home.as_path();
    if key.starts_with("http.") && TOLD_THE_SERVER.iter().any(|end| key.ends_with(end)) {
        return Some(Vec::new());
    }
    if !in_shell(key) {
        let path = value.strip_prefix(":(optional)").unwrap_or(value);
        let of_another = path.starts_with('~') && !path.starts_with("~/");
        return (!key.starts_with("http.") || !of_another).then(|| named_in(value, home));
    }
    let words = words_of(value.strip_prefix('!').unwrap_or(value), home.to_str()?)?;
    let mut paths: Vec<_> = words.iter().flat_map(|word| named_in(word, home)).collect();
    let within: Vec<_> = paths
        .iter()
        .flat_map(|folder| words.iter().map(|word| folder.join(word)))
        .collect();
    paths.extend(within);
    let helper = words.first().map(|name| format!("git-credential-{name}"));
    let between = |mark: char| mark.is_whitespace() || "=\"'".contains(mark);
    let names = words.iter().flat_map(|word| word.split(between));
    let names = names.chain(helper.as_deref());
    let names = names.filter(|name| !name.is_empty() && !name.contains('/'));
    paths.extend(names.flat_map(|name| trust.started(name)));
    Some(paths)
}

/// Judges what one setting names. Inputs: the setting and what decides whether an agent can
/// change something. Output: nothing, or the sentence for one that names a place an agent can
/// write or runs shell code whose paths cannot be known.
fn judged(key: &str, value: &str, trust: &Trust<'_>) -> Result<(), String> {
    let named = |folder: &PathBuf| {
        let whole = folder.to_string_lossy().into_owned();
        let short = folder.strip_prefix(&trust.home).ok();
        let short = short.map(|rest| format!("~/{}", rest.to_string_lossy()));
        let mut spelled = [Some(whole), short].into_iter().flatten();
        spelled.any(|folder| key.contains(&folder) || value.contains(&folder))
    };
    let Some(paths) = paths_of(key, value, trust) else {
        return Err(format!(
            "Your git setting `{key}` is more than one plain command or path, so the editor \
             cannot be sure that no agent may change what it uses. Use your own terminal."
        ));
    };
    if trust.theirs.iter().any(named) || paths.iter().any(|path| trust.changeable(path)) {
        return Err(theirs(&format!("Your git setting `{key}`")));
    }
    if key == "core.sshcommand" {
        for file in ssh_settings_in(value, &trust.home) {
            ssh_settings::judged(file, trust)?;
        }
    }
    Ok(())
}

/// Keeps what decides how a remote is reached. Inputs: the owner's settings in order and what
/// decides whether an agent can change something. Output: the settings, or the sentence for one
/// that is in a file an agent can write or that [`judged`] refuses. A sign-in setting it refuses
/// is left out, for [`SignIn::fits`] to say so. A file an agent can write may not name more
/// files of settings either.
pub(crate) fn kept(found: Vec<Found>, trust: &Trust<'_>) -> Result<SignIn, String> {
    let (mut kept, mut left_out) = (Vec::new(), Vec::new());
    for Found { file, key, value } in found {
        let starts = |all: &[&str]| all.iter().any(|start| key.starts_with(start));
        let taken = starts(&TAKEN) && !key.ends_with(ELSEWHERE);
        if !taken && !starts(&MORE) {
            continue;
        }
        if trust.changeable(&file) {
            return Err(theirs(&format!("Your git setting `{key}`")));
        }
        let name = shown(&file, &trust.home);
        trust.settings_file(&file, &format!("Your file `{name}`"))?;
        if !taken {
            continue;
        }
        match judged(&key, value.as_deref().unwrap_or_default(), trust) {
            Err(why) if key.starts_with("credential.") => left_out.push((key, why)),
            judged => {
                judged?;
                kept.push((key, value));
            }
        }
    }
    Ok(SignIn { kept, left_out })
}

impl SignIn {
    /// Whether git signs in to an address with nothing left out that it would use there. Input:
    /// the address. Output: nothing, or the sentence for the first setting it lacks.
    pub(crate) fn fits(&self, address: &Address) -> Result<(), String> {
        let missing = self.left_out.iter().find(|(key, _)| {
            let setting = key.strip_prefix("credential.").unwrap_or(key);
            match setting.rsplit_once('.') {
                Some((place, _)) => address.signs_in_by(place),
                None => address.scheme() == Scheme::Https,
            }
        });
        missing.map_or(Ok(()), |(_, why)| Err(why.clone()))
    }

    /// Where an address leads once the owner's `insteadOf` settings are followed, the longest
    /// match first. Inputs: the address, whether it is pushed to, and whether the project names
    /// it for pushes alone, where git leaves `pushInsteadOf` out.
    pub(crate) fn leads(&self, address: &str, push: bool, named: bool) -> String {
        let rewritten = |last: &str| {
            let rules = self.kept.iter().filter_map(|(key, value)| {
                let base = key.strip_prefix("url.")?.strip_suffix(last)?;
                Some((base, value.as_deref()?))
            });
            rules
                .filter(|(_, start)| address.starts_with(start))
                .max_by_key(|(_, start)| start.len())
                .map(|(base, start)| format!("{base}{}", &address[start.len()..]))
        };
        let pushed = (push && !named).then(|| rewritten(".pushinsteadof"));
        let found = pushed.flatten().or_else(|| rewritten(".insteadof"));
        found.unwrap_or_else(|| address.to_owned())
    }

    /// The settings as a git config of their own, without those [`Self::leads`] followed.
    pub(crate) fn config(&self) -> String {
        let settings: Vec<_> = self
            .kept
            .iter()
            .filter(|(key, _)| !key.starts_with("url."))
            .cloned()
            .collect();
        written(&settings)
    }
}

/// Writes settings as a git config. Output: the text, which git reads back as they were.
fn written(settings: &Settings) -> String {
    let quoted = |text: &str| text.replace('\\', "\\\\").replace('"', "\\\"");
    let mut text = String::new();
    for (key, value) in settings {
        let Some((section, rest)) = key.split_once('.') else {
            continue;
        };
        match rest.rsplit_once('.') {
            Some((part, last)) => {
                text.push_str(&format!("[{section} \"{}\"]\n\t{last}", quoted(part)));
            }
            None => text.push_str(&format!("[{section}]\n\t{rest}")),
        }
        if let Some(value) = value {
            let value = quoted(value).replace('\n', "\\n").replace('\t', "\\t");
            text.push_str(&format!(" = \"{value}\""));
        }
        text.push('\n');
    }
    text
}
