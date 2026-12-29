//! A rebase, cherry-pick or patch series stopped part way: the files git goes on from, kept
//! only while none of them has git start a program.

use std::os::fd::{AsFd as _, BorrowedFd};

use super::RUNS_PROGRAMS;
use super::files::{self, Kind};

/// The steps of a plan that git carries out by itself.
const STEPS: [&str; 26] = [
    "pick",
    "p",
    "revert",
    "reword",
    "r",
    "edit",
    "e",
    "squash",
    "s",
    "fixup",
    "f",
    "label",
    "l",
    "reset",
    "t",
    "merge",
    "m",
    "update-ref",
    "u",
    "noop",
    "drop",
    "d",
    "break",
    "b",
    "#",
    "",
];

/// The merge strategies inside git; another name is a program git looks for.
const STRATEGIES: [&str; 6] = ["ort", "recursive", "resolve", "octopus", "ours", "subtree"];

const OPTIONS: [&str; 14] = [
    "allow-empty",
    "allow-empty-message",
    "allow-ff",
    "allow-rerere-auto",
    "default-msg-cleanup",
    "drop-redundant-commits",
    "edit",
    "keep-redundant-commits",
    "mainline",
    "no-commit",
    "record-origin",
    "signoff",
    "strategy",
    "strategy-option",
];

/// The files of a rebase that hold no plan and name no program.
const REBASE: [&str; 33] = [
    "amend",
    "author-script",
    "allow_rerere_autoupdate",
    "cdate_is_adate",
    "current-fixups",
    "done",
    "drop_redundant_commits",
    "end",
    "git-rebase-todo.backup",
    "head-name",
    "ignore_date",
    "interactive",
    "keep_redundant_commits",
    "message",
    "message-fixup",
    "message-squash",
    "msgnum",
    "no-reschedule-failed-exec",
    "onto",
    "orig-head",
    "patch",
    "quiet",
    "refs-to-delete",
    "reschedule-failed-exec",
    "rewritten-list",
    "rewritten-pending",
    "signoff",
    "squash-onto",
    "stopped-sha",
    "strategy_opts",
    "update-refs",
    "verbose",
    "dropped",
];

/// The files of a patch series, beside the numbered patches.
const PATCHES: [&str; 27] = [
    "abort-safety",
    "allow_rerere_autoupdate",
    "applying",
    "author-script",
    "dirtyindex",
    "final-commit",
    "head-name",
    "info",
    "keep",
    "last",
    "messageid",
    "msg",
    "msg-clean",
    "next",
    "no-reschedule-failed-exec",
    "onto",
    "orig-head",
    "original-commit",
    "patch",
    "quiet",
    "quoted-cr",
    "rebasing",
    "rewritten",
    "scissors",
    "sign",
    "threeway",
    "utf8",
];

type Fits = fn(&str, &str) -> bool;

/// Each folder git keeps such work in, with what says whether a file of it may stay.
const FOLDERS: [(&str, Fits); 3] = [
    ("rebase-merge", rebase),
    ("rebase-apply", patches),
    ("sequencer", sequence),
];

fn plan(text: &str) -> bool {
    text.lines().all(|line| {
        let line = line.trim_start();
        let step = line.split_whitespace().next().unwrap_or_default();
        STEPS.contains(&step) || line.starts_with('#')
    })
}

fn rebase(name: &str, text: &str) -> bool {
    match name {
        "git-rebase-todo" => plan(text),
        "strategy" => STRATEGIES.contains(&text.trim_end()),
        "autostash" => super::ids(text.as_bytes()),
        _ => REBASE.contains(&name),
    }
}

fn patches(name: &str, text: &str) -> bool {
    match name {
        "apply-opt" => text.trim().is_empty(),
        "autostash" => super::ids(text.as_bytes()),
        _ => PATCHES.contains(&name) || name.bytes().all(|byte| byte.is_ascii_digit()),
    }
}

fn sequence(name: &str, text: &str) -> bool {
    match name {
        "todo" => plan(text),
        "head" | "abort-safety" => true,
        "opts" => text.lines().all(option),
        _ => false,
    }
}

fn option(line: &str) -> bool {
    if line == "[options]" {
        return true;
    }
    let Some((key, value)) = line.trim_start().split_once(" = ") else {
        return false;
    };
    let kept = OPTIONS.contains(&key) && !value.contains(['\\', '\r']);
    kept && (key != "strategy" || STRATEGIES.contains(&value))
}

/// Looks through the work under way in a git folder and copies it when there is a folder to
/// copy it to.
///
/// # Errors
///
/// [`RUNS_PROGRAMS`] when going on with it could start a program, or when a file of it is not
/// one git is known to go on from; `agents_copy_unsafe` for a link.
pub(super) fn keep(from: BorrowedFd<'_>, to: Option<BorrowedFd<'_>>) -> Result<(), &'static str> {
    for (folder, fits) in FOLDERS {
        let Some(at) = files::inside(from, folder)? else {
            continue;
        };
        let into = to.map(|to| files::made(to, folder)).transpose()?;
        for (name, kind) in files::entries(at.as_fd())? {
            if kind != Kind::File {
                return Err(RUNS_PROGRAMS);
            }
            let bytes = files::read(at.as_fd(), &name)?.unwrap_or_default();
            let text = String::from_utf8_lossy(&bytes);
            if !name.to_str().is_ok_and(|name| fits(name, &text)) {
                return Err(RUNS_PROGRAMS);
            }
            if let Some(into) = &into {
                files::write(into.as_fd(), &name, &bytes)?;
            }
        }
    }
    Ok(())
}
