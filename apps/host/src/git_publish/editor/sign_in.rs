//! How the owner signs in to a remote: the owner's own git settings, and of those only the ones
//! that name the way there and who signs in. A project cannot add to them.

use std::cell::RefCell;
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::Read as _;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};

use kernel_processes::finding::links::{self, Part, Step};

use super::address::Address;
use super::command::{self, By, Why};
use super::hosts::{Hosts, More};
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
/// The end of the settings for https that name a file, each with whether git puts the owner's home
/// for a `~` in it.
const HTTPS_FILES: [(&str, bool); 9] = [
    ("sslcert", true),
    ("sslkey", true),
    ("sslcainfo", true),
    ("sslcapath", true),
    ("cookiefile", true),
    ("pinnedpubkey", true),
    ("proxysslcert", false),
    ("proxysslkey", false),
    ("proxysslcainfo", false),
];

/// The most bytes of a program that are looked through for the name of its settings file.
const PROGRAM_BYTES_MAX: u64 = 64 << 20;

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
    /// The usual file ssh takes settings for the whole computer from, when they count.
    pub all_ssh: Option<PathBuf>,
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
    pub(super) fn started(&self, name: &str) -> Vec<PathBuf> {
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

    /// The files an ssh may take settings for the whole computer from, when they count: the usual
    /// one and each its program has the name of. Input: the program, by a path or a name.
    pub(super) fn all_ssh_of(&self, program: &Path) -> Vec<PathBuf> {
        let Some(usual) = &self.all_ssh else {
            return Vec::new();
        };
        let programs = match program.to_str().filter(|name| !name.contains('/')) {
            Some(name) => self.started(name),
            None => vec![program.to_owned()],
        };
        let mut files = vec![usual.clone()];
        for program in programs {
            let mut text = Vec::new();
            let read = File::open(program)
                .and_then(|file| file.take(PROGRAM_BYTES_MAX).read_to_end(&mut text));
            files.extend(read.into_iter().flat_map(|_| settings_in(&text)));
        }
        files
    }

    /// Whether what git and its programs use of the owner without being told to is out of
    /// every agent's reach. Inputs: the remote's address and the settings git is given. Output:
    /// nothing, or the sentence that says what is not.
    pub(crate) fn unasked(&self, address: &Address, sign_in: &SignIn) -> Result<(), String> {
        if address.scheme() == Scheme::Https {
            return self.settings_file(&self.home.join(".netrc"), "Your file `~/.netrc`");
        }
        let mut ssh = sign_in.ssh.clone();
        ssh.programs.push("ssh".into());
        let mut hosts = Hosts::of(address.server());
        hosts.add(&ssh);
        ssh_settings::judged(&ssh, hosts, self)?;
        match self.started("ssh").iter().any(|file| self.changeable(file)) {
            true => Err(theirs("Your program `ssh`")),
            false => Ok(()),
        }
    }
}

/// The paths of a file `ssh_config` in the text of a program, where a zero byte ends each text.
fn settings_in(program: &[u8]) -> Vec<PathBuf> {
    let parts = program.split(|byte| *byte == 0);
    let paths = parts.filter_map(|part| {
        let folder = part.strip_suffix(b"/ssh_config")?;
        let mut before = folder.rsplit(|byte| *byte != b' ' && !byte.is_ascii_graphic());
        let text = before.next()?;
        let start = text.iter().position(|byte| *byte == b'/')?;
        let folder = Path::new(std::str::from_utf8(&text[start..]).ok()?);
        Some(folder.join("ssh_config"))
    });
    paths.collect()
}

/// The sentence for something of the owner's that an agent may change.
pub(super) fn theirs(what: &str) -> String {
    Why::Theirs.said(what)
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
    /// What the command that starts ssh leads it to.
    ssh: More,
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

/// Judges the file a setting for https names. Inputs: the setting and what decides whether an
/// agent can change something. Output: nothing, or why it is not used.
fn https_file(key: &str, value: &str, trust: &Trust<'_>) -> Result<(), Why> {
    let name = key.rsplit('.').next().unwrap_or_default();
    let Some((_, expands)) = HTTPS_FILES.iter().find(|(file, _)| *file == name) else {
        return Ok(());
    };
    let path = match expands {
        true => value.strip_prefix(":(optional)").unwrap_or(value),
        false => value,
    };
    let no_file = path.is_empty() || (name == "pinnedpubkey" && path.starts_with("sha256//"));
    if no_file {
        return Ok(());
    }
    let path = match path.strip_prefix("~/").filter(|_| *expands) {
        Some(rest) => trust.home.join(rest),
        None => command::whole(path)?.to_owned(),
    };
    match trust.changeable(&path) {
        true => Err(Why::Theirs),
        false => Ok(()),
    }
}

/// Judges what a setting names. Inputs: the setting and what decides whether an agent can change
/// something. Output: what it leads ssh to, which is still to be judged, or why the setting is not
/// used.
fn named_by(key: &str, value: &str, trust: &Trust<'_>) -> Result<More, Why> {
    let https = key.starts_with("http.");
    if https && TOLD_THE_SERVER.iter().any(|end| key.ends_with(end)) {
        return Ok(More::default());
    }
    if key == "core.sshcommand" {
        return command::judged(value, By::Ssh, trust);
    }
    if key.starts_with("credential.") && key.ends_with(".helper") {
        return command::judged(value, By::Helper, trust);
    }
    let path = value.strip_prefix(":(optional)").unwrap_or(value);
    if https && path.starts_with('~') && !path.starts_with("~/") {
        return Err(Why::Unclear);
    }
    let named = command::named_in(value, &trust.home);
    if named.iter().any(|path| trust.changeable(path)) {
        return Err(Why::Theirs);
    }
    if https {
        https_file(key, value, trust)?;
    }
    Ok(More::default())
}

/// Judges what one setting names. Inputs: the setting and what decides whether an agent can
/// change something. Output: what the command that starts ssh leads it to, which only counts for a
/// remote over ssh, or the sentence for a setting that names a place an agent can write, a file by
/// less than its whole path, or shell code whose paths cannot be known.
fn judged(key: &str, value: &str, trust: &Trust<'_>) -> Result<More, String> {
    let named = |folder: &PathBuf| {
        let whole = folder.to_string_lossy().into_owned();
        let short = folder.strip_prefix(&trust.home).ok();
        let short = short.map(|rest| format!("~/{}", rest.to_string_lossy()));
        let mut spelled = [Some(whole), short].into_iter().flatten();
        spelled.any(|folder| key.contains(&folder) || value.contains(&folder))
    };
    let what = format!("Your git setting `{key}`");
    let more = named_by(key, value, trust);
    if more != Err(Why::Unclear) && trust.theirs.iter().any(named) {
        return Err(theirs(&what));
    }
    let more = more.map_err(|why| why.said(&what))?;
    if key == "core.sshcommand" {
        return Ok(more);
    }
    ssh_settings::judged(&more, Hosts::any(), trust)?;
    Ok(More::default())
}

/// Keeps what decides how a remote is reached. Inputs: the owner's settings in order and what
/// decides whether an agent can change something. Output: the settings, or the sentence for one
/// that is in a file an agent can write or that [`judged`] refuses. A sign-in setting it refuses
/// is left out, for [`SignIn::fits`] to say so. A file an agent can write may not name more
/// files of settings either.
pub(crate) fn kept(found: Vec<Found>, trust: &Trust<'_>) -> Result<SignIn, String> {
    let (mut kept, mut left_out, mut ssh) = (Vec::new(), Vec::new(), More::default());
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
                ssh.add(judged?);
                kept.push((key, value));
            }
        }
    }
    Ok(SignIn {
        kept,
        ssh,
        left_out,
    })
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
