use std::path::{Path, PathBuf};

use super::hosts::More;
use super::sign_in::Trust;
use super::ssh_names::{self, CONTROL, IDENTITY, LIBRARY};

/// Stands for the owner's home while a shell's words are taken apart.
const HOME_MARK: char = '\u{1}';
/// The options of ssh that something follows.
const SSH_FOLLOWED: &str = "bceilmopBDEFIJLOPQRSWw";
/// The option by which git's own helper is told its file, which may be cut short.
const FILE_OPTION: &str = "--file";
/// The folder a command runs in, where a name without a slash is looked for.
pub(super) const RUNS_IN: &str = "/";
/// The server and port that `ssh -W` is told, as ssh's manual writes them, and the same without
/// the marks of a pattern, which leads to no file in the top folder.
const BRACKETED: [&str; 2] = ["[%h]:%p", "%h:%p"];
/// The marks by which a shell reads from or writes to a file.
const REDIRECTS: [char; 2] = ['<', '>'];

/// Why something a setting names is not used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Why {
    /// An agent may change it.
    Theirs,
    /// Only a shell or ssh can say what it is.
    Unclear,
    /// It is looked for from the folder the program runs in.
    Short,
    /// A part of it is what a variable holds.
    Variable,
}

impl Why {
    /// The sentence for the owner. Input: what names it, as a sentence starts with it.
    pub(super) fn said(self, what: &str) -> String {
        match self {
            Self::Theirs => format!(
                "{what} is in a project's folder or a temp folder, or uses something there, where \
                 an agent may change it. Use your own terminal."
            ),
            Self::Unclear => format!(
                "{what} is more than one plain command or path, so the editor cannot be sure that \
                 no agent may change what it uses. Use your own terminal."
            ),
            Self::Short => format!(
                "{what} names a file or program without its whole path, so the editor cannot be \
                 sure which one is used. Write the path from the first `/` on, or use your own \
                 terminal."
            ),
            Self::Variable => format!(
                "{what} names a file by a variable whose value the editor does not know. Write the \
                 file's whole path there, or use your own terminal."
            ),
        }
    }
}

/// Who runs a command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum By {
    /// git, to reach a remote over ssh.
    Ssh,
    /// git, for a name and a password.
    Helper,
    /// ssh or another command, where a percent sign may stand for something else.
    Another,
}

/// Whether a mark in a setting may stand between a path and what is before or after it.
fn apart(mark: char) -> bool {
    mark.is_whitespace() || "\"'!=:;,<>()".contains(mark)
}

/// The part of a word before a shell reads from or writes to a file.
fn before_redirect(word: &str) -> &str {
    word.split(REDIRECTS).next().unwrap_or_default()
}

/// A command with the server that `ssh -W` is told written without brackets.
fn without_brackets(text: &str) -> String {
    let mut told = false;
    let words = text.split(' ').map(|word| {
        if word.is_empty() {
            return word.to_owned();
        }
        let is_server = told && word.trim_matches(['"', '\'']) == BRACKETED[0];
        told = word.starts_with('-') && word.ends_with('W');
        match is_server {
            true => word.replace(BRACKETED[0], BRACKETED[1]),
            false => word.to_owned(),
        }
    });
    words.collect::<Vec<_>>().join(" ")
}

/// Whether a word is what one variable holds and nothing else. The owner's home is told apart.
fn is_variable(word: &str) -> bool {
    let quoted = word
        .strip_prefix('"')
        .and_then(|word| word.strip_suffix('"'));
    let name = quoted.unwrap_or(word).strip_prefix('$').map(|name| {
        let braced = name
            .strip_prefix('{')
            .and_then(|name| name.strip_suffix('}'));
        braced.unwrap_or(name)
    });
    name.is_some_and(|name| {
        let in_name = |mark: char| mark == '_' || mark.is_ascii_alphanumeric();
        name != "HOME"
            && name.starts_with(|mark: char| !mark.is_ascii_digit())
            && name.chars().all(in_name)
    })
}

/// The words of a `test …` or `[ … ]`, which a shell answers without another program, but for
/// those that are a variable. Input: the command. Output: the test, or none for another command
/// and for one that reads from or writes to a file.
pub(super) fn test_of(text: &str) -> Option<String> {
    let mut words: Vec<_> = text.trim_matches(' ').split(' ').collect();
    match (words.first(), words.last()) {
        (Some(&"["), Some(&"]")) => _ = words.pop(),
        (Some(&"test"), _) => {}
        _ => return None,
    }
    words[0] = "test";
    words.retain(|word| !is_variable(word));
    (!text.contains(REDIRECTS)).then(|| words.join(" "))
}

/// The words a shell makes of one plain command, with the owner's home where the shell puts it for
/// `$HOME` or `~`. Inputs: the text and the home. Output: the words, or none when the text holds a
/// pattern, a second command, a way back up, a space that is none to a shell or anything else that
/// the shell alone can work out.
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
            (Some(rest), _) => {
                whole.push(HOME_MARK);
                whole.push_str(rest);
            }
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
    let (mut words, mut word, mut quote) = (Vec::new(), None::<String>, None);
    let mut marks = whole.chars().peekable();
    while let Some(mark) = marks.next() {
        let ends = marks
            .peek()
            .is_none_or(|next| *next == '/' || next.is_whitespace());
        match quote {
            Some(open) if mark == open => quote = None,
            Some('\'') if mark == HOME_MARK => return None,
            None if mark == '"' || mark == '\'' => {
                quote = Some(mark);
                word.get_or_insert_default();
            }
            None if mark.is_whitespace() => words.extend(word.take()),
            None if mark == '~' && word.is_none() && ends => word = Some(HOME_MARK.to_string()),
            _ => word.get_or_insert_default().push(mark),
        }
    }
    words.extend(word);
    let back_up = |word: &String| {
        let mut parts = word.split(|mark| mark == '/' || apart(mark));
        parts.any(|part| part.ends_with(".."))
    };
    if quote.is_some() || words.iter().any(back_up) {
        return None;
    }
    let words = words.iter().map(|word| word.replace(HOME_MARK, home));
    Some(words.collect())
}

/// The paths a text may name. A path starts at the first slash after a space or a mark, or at the
/// owner's home, and ends at the next space or mark, or goes on to the end of the text, since a
/// folder's name may have spaces in it. Inputs: the text and the owner's home.
pub(super) fn named_in(text: &str, home: &Path) -> Vec<PathBuf> {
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

/// The whole paths the words of a command may have a program open, those of a word without a slash
/// in the folder it runs in among them, and the programs they name.
/// Inputs: the words and what is known of the owner.
fn paths_of(words: &[String], trust: &Trust<'_>) -> Vec<PathBuf> {
    let named = |word: &String| named_in(word, &trust.home);
    let mut paths: Vec<_> = words.iter().flat_map(named).collect();
    let within: Vec<_> = paths
        .iter()
        .flat_map(|folder| words.iter().map(|word| folder.join(word)))
        .collect();
    paths.extend(within);
    let helper = words.first().map(|name| format!("git-credential-{name}"));
    let between = |mark: char| mark.is_whitespace() || "=:\"'<>".contains(mark);
    let names = words.iter().flat_map(|word| word.split(between));
    let names = names.chain(helper.as_deref());
    let names = names.filter(|name| !name.is_empty() && !name.contains('/'));
    paths.extend(names.flat_map(|name| {
        let mut files = trust.started(name);
        files.push(Path::new(RUNS_IN).join(name));
        files
    }));
    paths
}

/// A path that says where its file is by itself. Input: the name. Output: the path, or why a
/// shorter name is not used.
pub(super) fn whole(name: &str) -> Result<&Path, Why> {
    let path = Path::new(name);
    path.is_absolute().then_some(path).ok_or(Why::Short)
}

/// Judges a word that is no option of ssh: the files its parts name and those a shell writes to or
/// reads from for it. Inputs: the word, the one after it and who runs the command.
fn plain(word: &str, next: Option<&str>, by: By) -> Result<(), Why> {
    let mut parts = word.split(REDIRECTS);
    let first = parts.next().unwrap_or_default();
    let mut redirected = parts.peekable();
    while let Some(part) = redirected.next() {
        match (part, redirected.peek()) {
            ("", Some(_)) => {}
            ("", None) => _ = whole(next.unwrap_or_default())?,
            (file, _) => _ = whole(file)?,
        }
    }
    let (option, value) = match first.split_once('=') {
        Some((option, value)) => (option, Some(value)),
        None => (first, None),
    };
    if option.len() > 2 && FILE_OPTION.starts_with(option) {
        whole(value.or(next).unwrap_or_default())?;
    }
    for part in first.split('=') {
        let attached = part.starts_with('-') && part.get(2..).is_some_and(|at| at.starts_with('/'));
        let elsewhere = part.contains("://");
        if part.contains('/') && !elsewhere {
            if !part.starts_with('/') && !attached {
                return Err(Why::Short);
            }
            if by == By::Another && part.contains('%') {
                return Err(Why::Unclear);
            }
        }
        if part == "." {
            return Err(Why::Short);
        }
    }
    Ok(())
}

/// Judges what a command names. Inputs: the command, who runs it and what decides whether an agent
/// can change something. Output: what it leads ssh to, which is still to be judged, or why the
/// command is not used.
pub(super) fn judged(text: &str, by: By, trust: &Trust<'_>) -> Result<More, Why> {
    let program = text.strip_prefix('!').filter(|_| by == By::Helper);
    let by_name = by == By::Helper && program.is_none() && !text.starts_with('/');
    let home = trust.home.to_str().ok_or(Why::Unclear)?;
    let text = without_brackets(program.unwrap_or(text));
    let words = words_of(&text, home).ok_or(Why::Unclear)?;
    if paths_of(&words, trust)
        .iter()
        .any(|path| trust.changeable(path))
    {
        return Err(Why::Theirs);
    }
    if by_name && words.first().is_some_and(|name| name.contains('/')) {
        return Err(Why::Short);
    }
    let is_ssh = |word: &String| {
        let name = before_redirect(word).rsplit('/').next();
        name.is_some_and(|name| name.eq_ignore_ascii_case("ssh"))
    };
    let ssh = match by {
        By::Ssh => Some(0),
        By::Helper | By::Another => words.iter().position(is_ssh),
    };
    let started = words.iter().enumerate();
    let started = started.filter(|(at, word)| ssh == Some(*at) || is_ssh(word));
    let mut more = More {
        programs: started
            .map(|(_, word)| before_redirect(word).into())
            .collect(),
        ..More::default()
    };
    let mut jumps = by != By::Ssh;
    let mut at = 0;
    while let Some(word) = words.get(at) {
        let next = words.get(at + 1).map(String::as_str);
        let options = word
            .strip_prefix('-')
            .filter(|_| ssh.is_some_and(|ssh| ssh <= at));
        let followed = options.and_then(|options| {
            let end = before_redirect(options).find(|option| SSH_FOLLOWED.contains(option))?;
            let option = options[end..].chars().next()?;
            Some((option, &options[end + 1..]))
        });
        let before = at.checked_sub(1).and_then(|before| words.get(before));
        at += 1;
        if let Some((option, attached)) = followed {
            let value = match attached {
                "" => {
                    at += 1;
                    next.ok_or(Why::Short)?
                }
                attached => attached,
            };
            let of_command = option == 'o' && ssh_names::is_command(value);
            if value.contains(REDIRECTS) && !of_command {
                return Err(Why::Unclear);
            }
            match option {
                'F' if value.eq_ignore_ascii_case("none") => {}
                'F' => more.settings.push(whole(value)?.to_owned()),
                'E' => _ = whole(value)?,
                'i' => ssh_names::file(&IDENTITY, value, trust)?,
                'S' => ssh_names::file(&CONTROL, value, trust)?,
                'I' => ssh_names::file(&LIBRARY, value, trust)?,
                'o' => more.add(ssh_names::line(value, trust)?),
                'J' => more.hear("proxyjump", &[value.to_owned()]),
                _ => plain(value, None, by)?,
            }
            continue;
        }
        let script = before.is_some_and(|word| word.starts_with('-') && word.ends_with('c'));
        let several = word.contains([' ', '\t']) && !word.starts_with(['/', '-']);
        match script || several {
            true => more.add(judged(word, By::Another, trust)?),
            false => plain(word, next, by)?,
        }
        let name = before_redirect(word);
        let redirects = name.len() < word.len() && name.bytes().all(|mark| mark.is_ascii_digit());
        let redirected = before.is_some_and(|word| word.ends_with(REDIRECTS));
        let is_server = !word.starts_with('-') && !redirects && !redirected;
        if jumps && ssh.is_some_and(|ssh| ssh + 1 < at) && is_server {
            jumps = false;
            more.jumps.push(name.to_owned());
        }
    }
    Ok(more)
}
