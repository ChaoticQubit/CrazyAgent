use std::path::Path;

use super::command::{self, By, Why, whole};
use super::hosts::More;
use super::pattern::is_pattern;
use super::sign_in::Trust;
use super::ssh_settings::{UNREAD, further_words, keyword_of, matching};

/// A keyword of ssh whose words are files.
pub(super) struct Files {
    keyword: &'static str,
    /// Whether ssh puts something for `~`, `%` and `${…}`.
    expands: bool,
    /// The words that name no file of the owner's.
    none: &'static [&'static str],
}

const fn files(keyword: &'static str, expands: bool, none: &'static [&'static str]) -> Files {
    Files {
        keyword,
        expands,
        none,
    }
}

pub(super) const IDENTITY: Files = files("identityfile", true, &["none"]);
pub(super) const CONTROL: Files = files("controlpath", true, &["none"]);
pub(super) const LIBRARY: Files = files("pkcs11provider", false, &["none"]);
const FILES: [Files; 13] = [
    IDENTITY,
    CONTROL,
    LIBRARY,
    files("identityfile2", true, &["none"]),
    files("smartcarddevice", false, &["none"]),
    files("certificatefile", true, &[]),
    files(
        "identityagent",
        true,
        &[
            "none",
            "SSH_AUTH_SOCK",
            "$SSH_AUTH_SOCK",
            "${SSH_AUTH_SOCK}",
        ],
    ),
    files("userknownhostsfile", true, &["none"]),
    files("revokedhostkeys", true, &["none"]),
    files("globalknownhostsfile", false, &[]),
    files("securitykeyprovider", false, &["internal"]),
    files("xauthlocation", false, &[]),
    files(
        "forwardagent",
        true,
        &["$SSH_AUTH_SOCK", "${SSH_AUTH_SOCK}"],
    ),
];
/// What `ForwardAgent` says in any case when it names no file.
const SWITCHES: [&str; 5] = ["yes", "no", "true", "false", "ask"];
/// The keywords of ssh whose words are ports or, with a slash, sockets, each with how many of the
/// words are of the remote.
const FORWARDS: [(&str, usize); 2] = [("localforward", 0), ("remoteforward", 1)];
/// A socket, where ssh takes a `~` as it is written.
const SOCKET: Files = files("", true, &[]);
/// The keywords of ssh whose text is a command on this computer.
const COMMANDS: [&str; 3] = ["proxycommand", "localcommand", "knownhostscommand"];
/// What ssh puts something of the remote or of this computer for.
const TOKENS: &str = "CLhilnpru";

/// Judges one file a keyword of ssh names, or every file that fits when a part of its name is only
/// known once ssh runs. Inputs: the keyword, the name and what decides whether an agent can change
/// something. Output: nothing, or why it is not used.
pub(super) fn file(files: &Files, name: &str, trust: &Trust<'_>) -> Result<(), Why> {
    if files.none.contains(&name) {
        return Ok(());
    }
    let judged = |path: &Path| match trust.changeable(path) {
        true => Err(Why::Theirs),
        false => Ok(()),
    };
    if name.contains(UNREAD) {
        return Err(Why::Unclear);
    }
    if !files.expands {
        return judged(whole(name)?);
    }
    let home = trust.home.to_str().ok_or(Why::Unclear)?;
    let below = ["~", "%d", "${HOME}"]
        .iter()
        .find_map(|start| name.strip_prefix(start))
        .filter(|rest| rest.is_empty() || rest.starts_with('/'));
    let (start, rest) = match below {
        Some(rest) => (home, rest),
        None => ("", name),
    };
    whole(&format!("{start}{rest}"))?;
    if rest.contains("${") {
        return Err(Why::Unclear);
    }
    if !rest.contains('%') {
        return judged(Path::new(&format!("{start}{rest}")));
    }
    if is_pattern(start) || is_pattern(rest) {
        return Err(Why::Unclear);
    }
    let (mut pattern, mut marks) = (start.to_owned(), rest.chars());
    while let Some(mark) = marks.next() {
        pattern.push(match mark {
            '%' => match marks.next() {
                Some('%') => '%',
                Some(token) if TOKENS.contains(token) => '*',
                _ => return Err(Why::Unclear),
            },
            mark => mark,
        });
    }
    let fitting = matching(&pattern, trust).map_err(|(why, _)| why.unwrap_or(Why::Unclear))?;
    fitting.iter().try_for_each(|path| judged(path))
}

/// Judges a command that ssh runs. Inputs: its text, none for one that is not there, and what
/// decides whether an agent can change something. Output: what it leads ssh to, or why it is not
/// used.
pub(super) fn run(text: Option<&str>, trust: &Trust<'_>) -> Result<More, Why> {
    let certain = text.filter(|text| !text.contains(UNREAD));
    command::judged(certain.ok_or(Why::Unclear)?, By::Another, trust)
}

/// Judges the files and commands one line of settings names, all but those of `Include` and
/// `Match`. Inputs: the line and what decides whether an agent can change something. Output: what
/// it leads ssh to, which is still to be judged, or why the line is not used.
pub(super) fn line(text: &str, trust: &Trust<'_>) -> Result<More, Why> {
    let mut more = More::default();
    let Some((keyword, rest)) = keyword_of(text) else {
        return Ok(more);
    };
    let keyword = keyword.to_ascii_lowercase();
    if COMMANDS.contains(&keyword.as_str()) {
        return run(Some(rest.trim_start_matches([' ', '\t', '='])), trust);
    }
    if ["hostname", "proxyjump", "canonicalizehostname"].contains(&keyword.as_str()) {
        more.hear(&keyword, &further_words(rest).ok_or(Why::Unclear)?);
        return Ok(more);
    }
    let names = FILES.iter().find(|files| files.keyword == keyword);
    let forward = FORWARDS.iter().find(|(forward, _)| *forward == keyword);
    if names.is_none() && forward.is_none() {
        return Ok(more);
    }
    let mut words = further_words(rest).ok_or(Why::Unclear)?;
    if let Some(files) = names {
        let switch = |word: &String| SWITCHES.iter().any(|it| it.eq_ignore_ascii_case(word));
        words.retain(|word| keyword != "forwardagent" || !switch(word));
        words.iter().try_for_each(|name| file(files, name, trust))?;
    }
    if let Some((_, remote)) = forward {
        for socket in words.iter().skip(*remote).filter(|word| word.contains('/')) {
            if socket.starts_with('~') {
                return Err(Why::Short);
            }
            file(&SOCKET, socket, trust)?;
        }
    }
    Ok(more)
}
