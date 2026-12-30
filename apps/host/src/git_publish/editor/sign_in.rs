//! How the owner signs in to a remote: the owner's own git settings, and of those only the ones
//! that name the way there and who signs in. A project cannot add to them.

use std::path::{Path, PathBuf};

use super::remote::Settings;

/// The start of every setting that is taken from the owner.
const TAKEN: [&str; 5] = [
    "credential.",
    "http.",
    "core.sshcommand",
    "ssh.variant",
    "url.",
];
/// The end of the settings that send git from the server the owner was shown to another.
const ELSEWHERE: &str = ".followredirects";
/// Stands for the owner's home while a shell's words are taken apart.
const HOME_MARK: &str = "\u{1}";

/// The owner's settings for reaching a remote.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct SignIn {
    kept: Vec<(String, Option<String>)>,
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

/// The words a shell makes of one plain command, with the owner's home where `$HOME` or `~` says
/// it. Inputs: the text and the home. Output: the words, or none when the text holds a pattern, a
/// second command, a way back up or anything else that the shell alone can work out.
fn words_of(text: &str, home: &str) -> Option<Vec<String>> {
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
    let unclear = |mark: char| "`\\*?[]{}();|&\n\r".contains(mark);
    let of_another = whole
        .split('~')
        .skip(1)
        .any(|rest| rest.starts_with(|next: char| !next.is_whitespace() && !"/\"'".contains(next)));
    if whole.contains(unclear) || whole.contains("..") || of_another {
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
    let words = words.iter().map(|word| word.replace(HOME_MARK, home));
    quote.is_none().then(|| words.collect())
}

/// The paths a text may name. A path starts at the first slash after a space or a mark, or at the
/// owner's home, and ends at the next space or mark, or goes on to the end of the text, since a
/// folder's name may have spaces in it. Inputs: the text and the owner's home.
fn named_in(text: &str, home: &Path) -> Vec<PathBuf> {
    let apart = |mark: char| mark.is_whitespace() || "\"'!=:;,<>()".contains(mark);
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

/// The paths a setting may have git or a shell open. Inputs: the setting and the owner's home.
/// Output: the paths, or none when only the shell or the system's list of users can say them.
fn paths_of(key: &str, value: &str, home: &Path) -> Option<Vec<PathBuf>> {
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
    Some(paths)
}

/// Keeps what decides how a remote is reached. Inputs: the owner's settings in order, the
/// folders an agent or the project's files are in, whether an agent can write a path elsewhere,
/// and the owner's home. Output: the settings, or the sentence for one that is in such a place,
/// names it, or runs shell code whose paths cannot be known.
pub(crate) fn kept(
    found: Vec<Found>,
    theirs: &[&Path],
    open: &dyn Fn(&Path) -> bool,
    home: &Path,
) -> Result<SignIn, String> {
    let mut kept = Vec::new();
    for Found { file, key, value } in found {
        if !TAKEN.iter().any(|start| key.starts_with(start)) || key.ends_with(ELSEWHERE) {
            continue;
        }
        let real = std::fs::canonicalize(&file).unwrap_or(file);
        let named = |folder: &&Path| {
            let whole = folder.to_string_lossy().into_owned();
            let short = folder.strip_prefix(home).ok();
            let short = short.map(|rest| format!("~/{}", rest.to_string_lossy()));
            [Some(whole), short].into_iter().flatten().any(|folder| {
                key.contains(&folder) || value.as_deref().is_some_and(|text| text.contains(&folder))
            })
        };
        let changeable =
            |path: &Path| open(path) || theirs.iter().any(|folder| path.starts_with(folder));
        let text = value.as_deref().unwrap_or_default();
        let Some(paths) = paths_of(&key, text, home) else {
            return Err(format!(
                "Your git setting `{key}` is more than one plain command or path, so the editor \
                 cannot be sure that no agent may change what it uses. Use your own terminal."
            ));
        };
        if theirs.iter().any(named)
            || changeable(&real)
            || paths.iter().any(|path| changeable(path))
        {
            return Err(format!(
                "Your git setting `{key}` is in a project's folder or uses something there, \
                 where an agent may change it. Use your own terminal."
            ));
        }
        kept.push((key, value));
    }
    Ok(SignIn { kept })
}

impl SignIn {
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
