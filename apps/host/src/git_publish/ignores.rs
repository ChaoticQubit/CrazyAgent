//! What stays out of a publish whatever the project's own files say: the app's folder, and
//! what the owner's own git would ignore: whether names match in
//! any case, and the ignore file for all projects. git reads private copies of the settings
//! with every include left out, and of all they name only the ignore file is opened.

use std::fs::File;
use std::io::Read as _;
use std::os::fd::AsFd as _;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};

use super::confined::{Call, STORE, Work};
use super::files::{self, Repository};
use super::{FAILED, OwnerGit};

const IGNORE_INVALID: &str = "github_publish_ignore_file_invalid";
const CONFIG: &str = "config";
const IGNORE: &str = "ignore";
const IGNORE_BYTES_MAX: u64 = 1 << 20;
const FALSE: [&str; 5] = ["", "false", "no", "off", "0"];

/// The folder of a project that is the app's own, and the one below it the owner may choose
/// to publish.
const APP_FOLDER: &[u8] = b".crazyagent";
const DOCS: &[u8] = b".crazyagent/context/";

/// Whether a path is the app's own and stays out. Inputs: the path from the project's folder
/// and whether the owner chose to publish the docs.
pub(super) fn private(path: &[u8], docs: bool) -> bool {
    if docs && let Some(below) = path.strip_prefix(DOCS) {
        return private(below, false);
    }
    path.split(|byte| *byte == b'/')
        .any(|part| part.eq_ignore_ascii_case(APP_FOLDER))
}

/// The keys and values of a git config, in order. A key with no value has none. Inputs: the
/// work and the config's bytes, of which no copy is left.
pub(super) fn settings_of(
    work: &Work<'_>,
    config: &[u8],
) -> Result<Vec<(String, Option<String>)>, &'static str> {
    work.write(CONFIG, config)?;
    let listing = ["config", "--file", "-", "--no-includes", "-z", "--list"];
    let listed = work.read(Call::new(STORE, &listing).reading(CONFIG));
    std::fs::remove_file(work.path(CONFIG)).map_err(|_| FAILED)?;
    Ok(listed?
        .split(|byte| *byte == 0)
        .filter(|entry| !entry.is_empty())
        .map(|entry| {
            let entry = String::from_utf8_lossy(entry);
            match entry.split_once('\n') {
                Some((key, value)) => (key.to_owned(), Some(value.to_owned())),
                None => (entry.into_owned(), None),
            }
        })
        .collect())
}

/// The bytes of a file of the owner's, or none when nothing is there.
pub(super) fn own(path: &Path) -> Result<Option<Vec<u8>>, &'static str> {
    let opened = File::options()
        .read(true)
        .custom_flags(rustix::fs::OFlags::NONBLOCK.bits().cast_signed())
        .open(path);
    let file = match opened {
        Ok(file) => file,
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
            ) =>
        {
            return Ok(None);
        }
        Err(_) => return Err(IGNORE_INVALID),
    };
    let found = file.metadata().map_err(|_| IGNORE_INVALID)?;
    if !found.is_file() || found.len() > IGNORE_BYTES_MAX {
        return Err(IGNORE_INVALID);
    }
    let mut bytes = Vec::new();
    file.take(IGNORE_BYTES_MAX)
        .read_to_end(&mut bytes)
        .map_err(|_| IGNORE_INVALID)?;
    Ok(Some(bytes))
}

fn last<'s>(settings: &'s [(String, Option<String>)], name: &str) -> Option<&'s Option<String>> {
    settings
        .iter()
        .rfind(|(key, _)| key == name)
        .map(|(_, value)| value)
}

/// The settings a listing runs with, so it ignores what the owner's git ignores. Inputs: the
/// work, the repository, if there is one, and where the owner's git keeps its settings. Output:
/// them, or the refusal when an ignore file is named that cannot be read alone.
pub(super) fn settings(
    work: &Work<'_>,
    repository: Option<&Repository>,
    owner: Option<&OwnerGit>,
) -> Result<Vec<String>, &'static str> {
    let config = |repository: &Repository| {
        let (git, max) = (repository.git.as_fd(), files::CONFIG_BYTES_MAX);
        files::read(git, "config", max, files::NOT_PLAIN)
    };
    let config = repository.map(config).transpose()?.flatten();
    let project = settings_of(work, &config.unwrap_or_default())?;
    if last(&project, "core.excludesfile").is_some() {
        return Err(IGNORE_INVALID);
    }
    let mut global = Vec::new();
    let mut ignore = None;
    if let Some(owner) = owner {
        for place in [
            owner.config.join("git/config"),
            owner.home.join(".gitconfig"),
        ] {
            if let Some(bytes) = own(&place)? {
                global.extend(settings_of(work, &bytes)?);
            }
        }
        ignore = match last(&global, "core.excludesfile") {
            None => own(&owner.config.join("git/ignore"))?,
            Some(named) => match place(&owner.home, named.as_deref().ok_or(IGNORE_INVALID)?)? {
                Some(place) => own(&place)?,
                None => None,
            },
        };
    }
    let any_case = last(&project, "core.ignorecase")
        .or_else(|| last(&global, "core.ignorecase"))
        .is_some_and(|value| {
            value
                .as_ref()
                .is_none_or(|value| !FALSE.contains(&value.to_ascii_lowercase().as_str()))
        });
    work.write(IGNORE, &ignore.unwrap_or_default())?;
    let copy = work.path(IGNORE);
    let copy = copy.to_str().ok_or(FAILED)?;
    Ok(vec![
        format!("core.ignoreCase={any_case}"),
        format!("core.excludesFile={copy}"),
    ])
}

/// The file a setting names, or none for an empty one.
fn place(home: &Path, named: &str) -> Result<Option<PathBuf>, &'static str> {
    let place = match named.strip_prefix("~/") {
        Some(rest) => home.join(rest),
        None => PathBuf::from(named),
    };
    match (named.is_empty(), place.is_absolute()) {
        (true, _) => Ok(None),
        (false, true) => Ok(Some(place)),
        (false, false) => Err(IGNORE_INVALID),
    }
}
