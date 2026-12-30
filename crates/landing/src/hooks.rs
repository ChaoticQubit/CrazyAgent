//! Switching off the hooks a repository's settings name, which git runs whatever
//! `core.hooksPath` says.

use std::collections::BTreeSet;

/// A repository names more hooks than [`NAMED_MAX`], or one whose name no setting on a command
/// line can hold.
pub const UNSWITCHABLE: &str = "landing_hook_unswitchable";

/// The most hooks one git run switches off by name.
pub const NAMED_MAX: usize = 64;

/// Every event git's hook manual names. A git that knows `hook.<event>.enabled` runs no hook of
/// an event switched off, whoever names it; an older one reads it as a hook of that name.
pub const EVENTS: [&str; 28] = [
    "applypatch-msg",
    "pre-applypatch",
    "post-applypatch",
    "pre-commit",
    "pre-merge-commit",
    "prepare-commit-msg",
    "commit-msg",
    "post-commit",
    "pre-rebase",
    "post-checkout",
    "post-merge",
    "pre-push",
    "pre-receive",
    "update",
    "proc-receive",
    "post-receive",
    "post-update",
    "reference-transaction",
    "push-to-checkout",
    "pre-auto-gc",
    "post-rewrite",
    "sendemail-validate",
    "fsmonitor-watchman",
    "p4-changelist",
    "p4-prepare-changelist",
    "p4-post-changelist",
    "p4-pre-submit",
    "post-index-change",
];

/// Reads the names of the hooks a repository's settings hold, each `hook.<name>.<key>` with its
/// case kept. Input: a `config --null --list` output, as git reads the settings where the next
/// run stands. Output: each name once.
///
/// # Errors
///
/// [`UNSWITCHABLE`] for a name that is not UTF-8 or holds `=`, where git ends the key of a
/// setting on its command line, and for more than [`NAMED_MAX`] names.
pub fn named(settings: &[u8]) -> Result<Vec<String>, &'static str> {
    let mut names = BTreeSet::new();
    for entry in settings.split(|byte| *byte == 0) {
        let key = entry.split(|byte| *byte == b'\n').next();
        let Some(rest) = key.and_then(|key| key.strip_prefix(b"hook.")) else {
            continue;
        };
        let Some(end) = rest.iter().rposition(|byte| *byte == b'.') else {
            continue;
        };
        let name = std::str::from_utf8(&rest[..end]).map_err(|_| UNSWITCHABLE)?;
        names.insert(switchable(name)?);
    }
    if names.len() > NAMED_MAX {
        return Err(UNSWITCHABLE);
    }
    Ok(names.into_iter().map(str::to_owned).collect())
}

/// The words that switch off every event's hooks and each named one. Input: the names.
/// Output: the words, or [`UNSWITCHABLE`].
pub(crate) fn off(names: &[String]) -> Result<Vec<String>, &'static str> {
    if names.len() > NAMED_MAX {
        return Err(UNSWITCHABLE);
    }
    let names = names.iter().map(|name| switchable(name));
    let mut words = Vec::new();
    for hook in EVENTS.into_iter().map(Ok).chain(names) {
        words.extend(["-c".to_owned(), format!("hook.{}.enabled=false", hook?)]);
    }
    assert!(words.len() <= WORDS_MAX);
    Ok(words)
}

/// The most words [`off`] makes.
pub(crate) const WORDS_MAX: usize = 2 * (EVENTS.len() + NAMED_MAX);

fn switchable(name: &str) -> Result<&str, &'static str> {
    (!name.contains(['=', '\0', '\n']))
        .then_some(name)
        .ok_or(UNSWITCHABLE)
}

#[cfg(all(test, unix))]
mod tests;
