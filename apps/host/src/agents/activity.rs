use std::fs;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use kernel_storage::private_files;
use landing::merges::Outside;
use sdk::generated::agents::{Activity, ActivityList};
use serde::{Deserialize, Serialize};

use super::records::{Record, State};
use super::writer::since_boot;

const FOLDER: &str = "activity";
const ACCEPTED: &str = "accepted";
const ROWS_MAX: usize = 10_000;
/// Room for [`ROWS_MAX`] rows of the longest goal and words.
const FILE_BYTES_MAX: u64 = 16 * 1024 * 1024;
const GOAL_BYTES_MAX: usize = 120;
const TEXT_BYTES_MAX: usize = 600;
const AGENT_BYTES_MAX: usize = 64;
/// The most bytes shown of what a merge says of itself or of a folder's path, and the most of
/// either named in a row.
const MERGE_BYTES_MAX: usize = 72;
const MERGES_NAMED_MAX: usize = 2;
const PAGE_ROWS: usize = 64;
const KINDS: [&str; 19] = [
    "started",
    "resumed",
    "finished",
    "failed",
    "stopped",
    "accepted",
    "undone",
    "discarded",
    "restored",
    "run_started",
    "run_saved",
    "run_failed",
    "landing_finished",
    "landing_undone",
    "files_kept",
    "files_left",
    "index_left",
    "not_accepted",
    "end_unknown",
];

/// How far a workflow run of a project is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RunStage {
    Started,
    Saved,
    Failed,
}

/// Why a run stopped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Stop {
    Failed,
    Owner,
    Access,
    Closed,
    Crashed,
}

/// What an agent did that the project's activity keeps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Event {
    Started,
    Resumed,
    Finished,
    Stopped(Stop),
    Accepted,
    Undone,
    Discarded,
    Restored,
}

impl Event {
    fn kind(self) -> &'static str {
        match self {
            Self::Started => "started",
            Self::Resumed => "resumed",
            Self::Finished => "finished",
            Self::Stopped(Stop::Failed) => "failed",
            Self::Stopped(_) => "stopped",
            Self::Accepted => "accepted",
            Self::Undone => "undone",
            Self::Discarded => "discarded",
            Self::Restored => "restored",
        }
    }

    fn words(self, name: &str, goal: &str) -> String {
        let stopped = |why: &str| format!("{name} was stopped on \"{goal}\" because {why}");
        match self {
            Self::Started => format!("{name} started \"{goal}\""),
            Self::Resumed => format!("{name} started again on \"{goal}\""),
            Self::Finished => format!("{name} finished \"{goal}\""),
            Self::Stopped(Stop::Failed) => format!("{name} stopped with an error on \"{goal}\""),
            Self::Stopped(Stop::Owner) => format!("You stopped {name} on \"{goal}\""),
            Self::Stopped(Stop::Access) => stopped("the project's access was lowered"),
            Self::Stopped(Stop::Closed) => stopped("CrazyAgent closed"),
            Self::Stopped(Stop::Crashed) => stopped("CrazyAgent closed unexpectedly"),
            Self::Accepted => format!("You accepted the changes for \"{goal}\""),
            Self::Undone => format!("You undid the accept of \"{goal}\""),
            Self::Discarded => format!("You discarded the changes for \"{goal}\""),
            Self::Restored => format!("You restored the changes for \"{goal}\""),
        }
    }
}

/// What the owner can do about files that no other try of the host's deletes.
const PART_LEFT_HELP: &str = if cfg!(target_os = "macos") {
    "If they stay, press Command-Shift-Period in Finder to see that folder, eject any disk in it and turn off Locked in Get Info for its locked files, then use Remove under Left over copies"
} else {
    "If they stay, unmount any disk in that folder and make sure you may delete the files there, then use Remove under Left over copies"
};

/// What the owner is told of a change of the project's files that did not run to its end.
#[derive(Clone, Copy, Debug)]
pub(super) enum Told<'a> {
    /// It was cut short, and it was finished or undone afterwards. `stays` says that the
    /// branch of one that was undone is where the owner moved it since.
    Settled { done: bool, stays: bool },
    /// Newer files of the owner's are in these folders, given from the project's.
    Kept(&'a [PathBuf]),
    /// Files of the owner's could not be put back and are in these folders, none when only
    /// files of the agent's could not be taken out.
    Left(&'a [PathBuf]),
    /// Files git ignores that are still out of the agent's copy, in this folder of the project's.
    Aside(&'a Path),
    /// The change is on its branch, and the project's index could not be brought up to it.
    OldIndex,
    /// The agent's copy was written to since its accept, or not all of it can be looked at, so
    /// it is not removed.
    CopyStays,
    /// The deletion of the agent's copy failed, and a part of it may be gone.
    CopyInPart,
    /// The agent's copy could not be moved out of its place, so all of it is still there.
    CopyUnremoved,
    /// A disk is mounted in the agent's copy, so all of the copy is still there.
    CopyHoldsDisk,
    /// Something was written into the agent's copy after it was decided on, or not all of it could be
    /// looked at, so it is not deleted and is at this place, given from the project's folder.
    CopyAside(&'a Path),
    /// Some of what was made for the agent could not be deleted and is at this place, given from
    /// the project's folder.
    PartLeft(&'a Path),
    /// The agent merged these from outside the project's branch, so nothing was accepted.
    Merged(&'a [Outside]),
    /// Git holds a link in place of these folders of the agent's copy, whose files or commits an
    /// accept would leave behind, so nothing was accepted.
    Behind(&'a [Vec<u8>]),
    /// The project holds a link in place of these folders of the agent's copy, which were left out
    /// of an accept, so the copy is not removed.
    LeftOut(&'a [Vec<u8>]),
    /// The files in these folders of the agent's copy were accepted, but not the repositories there,
    /// so the copy is not removed.
    Beside(&'a [Vec<u8>]),
    /// The project moved, and a git link of the agent's copy still names its old folder.
    Unlinked,
}

/// The first merges of a row, each with the first commits it brought in, and how many more
/// there are, in words.
fn merges(all: &[Outside]) -> String {
    let named = all.iter().take(MERGES_NAMED_MAX).map(|merge| {
        let mut said = goal(&merge.subject);
        said.truncate(said.floor_char_boundary(MERGE_BYTES_MAX));
        let brought = merge.brought.iter().take(MERGES_NAMED_MAX);
        let brought: Vec<&str> = brought.map(|commit| &commit[..8]).collect();
        format!("\"{said}\" (brought in {})", brought.join(", "))
    });
    let mut names: Vec<String> = named.collect();
    match all.len().saturating_sub(MERGES_NAMED_MAX) {
        0 => {}
        1 => names.push("1 more merge".to_owned()),
        more => names.push(format!("{more} more merges")),
    }
    names.join(" and ")
}

/// The first folders of an agent's copy and how many more there are, in words.
fn folders(all: &[Vec<u8>]) -> String {
    let named = all.iter().take(MERGES_NAMED_MAX).map(|folder| {
        let path = String::from_utf8_lossy(folder).replace(char::is_control, " ");
        let mut said = goal(&path);
        if said.len() > MERGE_BYTES_MAX {
            said.truncate(said.floor_char_boundary(MERGE_BYTES_MAX));
            said.push_str("...");
        }
        format!("{said}/")
    });
    let mut names: Vec<String> = named.collect();
    match all.len().saturating_sub(MERGES_NAMED_MAX) {
        0 => {}
        1 => names.push("1 more folder".to_owned()),
        more => names.push(format!("{more} more folders")),
    }
    names.join(" and ")
}

/// The folders of a row, in words.
fn named(places: &[PathBuf]) -> String {
    let names: Vec<String> = places
        .iter()
        .map(|place| place.display().to_string())
        .collect();
    names.join(" and ")
}

impl Told<'_> {
    fn kind(self) -> &'static str {
        match self {
            Self::Settled { done: true, .. } => "landing_finished",
            Self::Settled { done: false, .. } => "landing_undone",
            Self::Kept(_)
            | Self::CopyStays
            | Self::CopyUnremoved
            | Self::CopyHoldsDisk
            | Self::CopyAside(_)
            | Self::LeftOut(_)
            | Self::Beside(_) => "files_kept",
            Self::Left(_)
            | Self::Aside(_)
            | Self::Unlinked
            | Self::CopyInPart
            | Self::PartLeft(_) => "files_left",
            Self::OldIndex => "index_left",
            Self::Merged(_) | Self::Behind(_) => "not_accepted",
        }
    }

    fn words(self, goal: &str, agent: &str) -> String {
        match self {
            Self::Settled { done: true, .. } => {
                format!("Changing your files for \"{goal}\" was cut short. It is now complete")
            }
            Self::Settled { stays: true, .. } => format!(
                "Changing your files for \"{goal}\" was cut short. Your files were put back, but your branch stays where you moved it, so git status can show the change as staged"
            ),
            Self::Settled { .. } => {
                format!(
                    "Changing your files for \"{goal}\" was cut short. The change was taken back"
                )
            }
            Self::Kept(places) => format!(
                "Files you saved while your files were changing for \"{goal}\" are in {} in the project's folder",
                named(places)
            ),
            Self::Left([]) => format!(
                "Some of the agent's files could not be taken out of your project after \"{goal}\". CrazyAgent tries again when it starts"
            ),
            Self::OldIndex => format!(
                "Your branch changed for \"{goal}\", but Git's list of the project's files could not be updated. Before you commit, run git reset -- followed by the files the agent changed, in the project's folder. A bare git reset would also unstage your own staged files"
            ),
            Self::Merged(all) => format!(
                "The changes for \"{goal}\" were not accepted, because the agent merged work your branch does not have: {}. Nothing in your project was changed",
                merges(all)
            ),
            Self::Behind(all) => format!(
                "The changes for \"{goal}\" were not accepted, because Git holds only a link in place of {} in the agent's copy, and the files and commits in there would have stayed behind. Nothing in your project was changed",
                folders(all)
            ),
            Self::LeftOut(all) => format!(
                "The accepted changes for \"{goal}\" are without what is in {}, because your project holds only a link there. The agent's copy was kept for it. It is in {}/worktrees/{agent} in the project's folder. Remove copy on the agent deletes it",
                folders(all),
                kernel_common::names::CRAZYAGENT_DIRECTORY
            ),
            Self::Beside(all) => {
                let (left, of) = match all {
                    [_] => ("repository", "it"),
                    _ => ("repositories", "them"),
                };
                format!(
                    "The accepted changes for \"{goal}\" have the files in {}, but not the Git {left} there, nor any commits in {of}. The agent's copy was kept for {of}. It is in {}/worktrees/{agent} in the project's folder. Remove copy on the agent deletes it",
                    folders(all),
                    kernel_common::names::CRAZYAGENT_DIRECTORY
                )
            }
            Self::CopyStays => format!(
                "Files in the agent's copy for \"{goal}\" changed after you accepted it, or could not all be checked, so the copy was kept. It is in {}/worktrees/{agent} in the project's folder. Remove copy on the agent deletes it",
                kernel_common::names::CRAZYAGENT_DIRECTORY
            ),
            Self::CopyInPart => format!(
                "The agent's copy for \"{goal}\" could not be deleted. What is left of it is in {}/worktrees/{agent} in the project's folder. Remove copy on the agent deletes it",
                kernel_common::names::CRAZYAGENT_DIRECTORY
            ),
            Self::CopyUnremoved => format!(
                "The agent's copy for \"{goal}\" could not be deleted after you accepted it, so all of it is still there. It is in {}/worktrees/{agent} in the project's folder. Remove copy on the agent tries again",
                kernel_common::names::CRAZYAGENT_DIRECTORY
            ),
            Self::CopyHoldsDisk => format!(
                "A disk is mounted in the agent's copy for \"{goal}\", so the copy was not deleted. It is in {}/worktrees/{agent} in the project's folder. Eject the disk, then use Remove copy on the agent",
                kernel_common::names::CRAZYAGENT_DIRECTORY
            ),
            Self::CopyAside(place) => format!(
                "Files in the agent's copy for \"{goal}\" changed when it was about to be deleted, or could not all be checked, so the copy was kept. It is in {} in the project's folder. Remove under Left over copies deletes it",
                place.display()
            ),
            Self::PartLeft(place) => format!(
                "Some files of the agent's copy for \"{goal}\" could not be deleted. They are in {} in the project's folder. CrazyAgent tries again when it starts. {PART_LEFT_HELP}",
                place.display()
            ),
            Self::Unlinked => format!(
                "Your project's folder moved, but the agent's copy for \"{goal}\" could not be pointed to the new place, so Git may not work in it. It is in {}/worktrees/{agent} in the project's folder",
                kernel_common::names::CRAZYAGENT_DIRECTORY
            ),
            Self::Aside(place) => format!(
                "Some of the files Git ignores are not back in the agent's copy for \"{goal}\" yet. Nothing was deleted: they are in {} in the project's folder, and CrazyAgent tries again when it next starts. A file the copy has already is not replaced",
                place.display()
            ),
            Self::Left(places) => format!(
                "Some of your files could not be put back after \"{goal}\". They are in {} in the project's folder",
                named(places)
            ),
        }
    }
}

/// The event a saved record makes. Inputs: the record before and after, and why a run that
/// stopped did, none when the stop is part of an act that has its own row. Output: the
/// event, or none. A session's first start is not one: it starts when first typed in.
pub(super) fn change(before: &Record, after: &Record, stop: Option<Stop>) -> Option<Event> {
    match (before.state, after.state) {
        (State::Accepted, State::Accepted) | (State::Discarded, State::Discarded) => None,
        (State::Accepted, _) => Some(Event::Undone),
        (_, State::Accepted) => Some(Event::Accepted),
        (_, State::Discarded) => Some(Event::Discarded),
        (State::Discarded, State::Stopped) => Some(Event::Restored),
        (State::Running, State::Finished) => Some(Event::Finished),
        (State::Running, State::Stopped) => stop.map(Event::Stopped),
        (State::Stopped | State::Finished, State::Running) => {
            if before.started_ms != after.started_ms {
                Some(Event::Resumed)
            } else {
                (!after.is_session()).then_some(Event::Started)
            }
        }
        _ => None,
    }
}

#[derive(Serialize)]
struct Row<'a> {
    at_ms: u64,
    agent: &'a str,
    kind: &'static str,
    goal: String,
    text: String,
}

/// The first line of a task that shows anything, without hidden characters, cut short.
fn goal(task: &str) -> String {
    let mut line = task
        .lines()
        .map(|line| {
            let shown = ui::without_hidden(line);
            shown.split_whitespace().collect::<Vec<_>>().join(" ")
        })
        .find(|line| !line.is_empty())
        .unwrap_or_default();
    line.truncate(line.floor_char_boundary(GOAL_BYTES_MAX));
    line
}

/// Adds a workflow run's row to its project's file, in words of the app alone. A run is
/// logged as started once. Inputs: the host's state folder, the project, the run, its
/// workflow, how far it is and when.
pub(crate) fn note_run(
    state_root: &Path,
    project: &str,
    run: u64,
    workflow: &str,
    stage: RunStage,
    at_ms: u64,
) {
    let Some(file) = file_of(state_root, project) else {
        return;
    };
    let goal = match workflow {
        "research" => "Research".to_owned(),
        "overview" => "Overview".to_owned(),
        "planning" => "Planning".to_owned(),
        other => goal(other),
    };
    let agent = format!("run-{run}");
    let (kind, word) = match stage {
        RunStage::Started => ("run_started", "started"),
        RunStage::Saved => ("run_saved", "finished"),
        RunStage::Failed => ("run_failed", "failed"),
    };
    if stage == RunStage::Started && holds(&file, &agent, kind, None, 0) {
        return;
    }
    let row = Row {
        at_ms,
        agent: &agent,
        kind,
        text: format!("{goal} {word}"),
        goal,
    };
    if let Err(error) = append(&file, &row) {
        eprintln!("agents_activity_write_failed {}", error.kind());
    }
}

/// Whether a project's file has a row. Inputs: the file, whom the row is on, its kind, its text, none
/// for any, and the earliest time it may be of.
fn holds(file: &Path, agent: &str, kind: &str, text: Option<&str>, since_ms: u64) -> bool {
    tail(file).is_ok_and(|(held, _)| {
        held.split(|byte| *byte == b'\n')
            .filter_map(row)
            .any(|row| {
                row.agent == agent
                    && row.kind == kind
                    && row.at_ms >= since_ms
                    && text.is_none_or(|text| row.text == text)
            })
    })
}

fn file_of(state_root: &Path, project: &str) -> Option<PathBuf> {
    crazyagent_plugin_context::project_id(project).ok()?;
    Some(state_root.join(FOLDER).join(format!("{project}.jsonl")))
}

/// Adds a row on a change of the project's files. Inputs: the host's state folder, the
/// agent's record, what is told and when. A folder and a merge are named once. A row that cannot be
/// written is reported and left out.
pub(super) fn tell(state_root: &Path, record: &Record, told: Told<'_>, at_ms: u64) {
    let Some(file) = file_of(state_root, &record.project) else {
        return;
    };
    let goal = goal(&record.task);
    let row = Row {
        at_ms,
        agent: &record.id,
        kind: told.kind(),
        text: told.words(&goal, &record.id),
        goal,
    };
    let once = matches!(
        told,
        Told::Kept(_)
            | Told::Left(_)
            | Told::Aside(_)
            | Told::Unlinked
            | Told::Merged(_)
            | Told::Behind(_)
            | Told::LeftOut(_)
            | Told::Beside(_)
    );
    if once && holds(&file, row.agent, row.kind, Some(&row.text), 0) {
        return;
    }
    if let Err(error) = append(&file, &row) {
        eprintln!("agents_activity_write_failed {}", error.kind());
    }
}

/// The harness's name as the owner reads it.
fn harness_name(record: &Record) -> &str {
    match record.harness.as_str() {
        "claude-code" => "Claude Code",
        "codex" => "Codex",
        other => other,
    }
}

/// An agent as the owner knows it: its harness and, when it has one, the first line of its
/// task.
pub(super) fn who(record: &Record) -> String {
    let (name, goal) = (harness_name(record), goal(&record.task));
    match goal.is_empty() {
        true => name.to_owned(),
        false => format!("{name}: {goal}"),
    }
}

/// Adds a row to its project's file. Inputs: the host's state folder, the agent's record,
/// what it did and when. A row that cannot be written is reported and left out.
pub(super) fn note(state_root: &Path, record: &Record, event: Event, at_ms: u64) {
    let Some(file) = file_of(state_root, &record.project) else {
        return;
    };
    if matches!(event, Event::Accepted) {
        note_accepted(state_root, &record.project, at_ms);
    }
    let name = harness_name(record);
    let goal = goal(&record.task);
    let row = Row {
        at_ms,
        agent: &record.id,
        kind: event.kind(),
        text: event.words(name, &goal),
        goal,
    };
    if let Err(error) = append(&file, &row) {
        eprintln!("agents_activity_write_failed {}", error.kind());
    }
}

/// What ends a program that may still run.
const RESTART: &str = "Restart this computer to end it for sure";

/// Adds a row on an agent or a terminal that was stopped as its project's access was lowered,
/// whose end is not known. Inputs: the host's state folder, the project, the id of what was
/// stopped, the agent's record, none for a terminal, and when. A row that cannot be written is
/// reported and left out.
pub(super) fn note_unknown_end(
    state_root: &Path,
    project: &str,
    id: &str,
    agent: Option<&Record>,
    at_ms: u64,
) {
    let Some(file) = file_of(state_root, project) else {
        return;
    };
    let goal = agent.map(|record| goal(&record.task)).unwrap_or_default();
    let what = match agent.map(harness_name) {
        Some(name) if goal.is_empty() => format!("stopped {name}"),
        Some(name) => format!("stopped {name} on \"{goal}\""),
        None => "closed a terminal of the project".to_owned(),
    };
    let row = Row {
        at_ms,
        agent: id,
        kind: "end_unknown",
        text: format!(
            "The project's access was lowered, so CrazyAgent {what}, but it can't tell whether everything that was started there has ended, so a program may still be running. {RESTART}"
        ),
        goal,
    };
    if let Err(error) = append(&file, &row) {
        eprintln!("agents_activity_write_failed {}", error.kind());
    }
}

/// What a program that still runs was started from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Leaver {
    Terminal,
    Editor,
}

impl Leaver {
    /// The word a row stands under and how its text names it.
    fn named(self) -> (&'static str, &'static str) {
        match self {
            Self::Terminal => ("terminal", "a closed terminal of this project"),
            Self::Editor => ("editor", "this project's editor"),
        }
    }
}

/// The most programs a row names.
const LEFT_NAMED_MAX: usize = 3;

/// Names programs something left running. Inputs: what left them, and their names and numbers, at
/// least one. Output: them with what left them, the word for them and what the owner does.
fn found(from: Leaver, programs: &[String]) -> (String, &'static str, &'static str) {
    assert!(!programs.is_empty(), "a row names a program");
    let (_, what) = from.named();
    let may = match from {
        Leaver::Terminal => "left",
        Leaver::Editor => "may have left",
    };
    let mut names = programs[..programs.len().min(LEFT_NAMED_MAX)].join(", ");
    if programs.len() > LEFT_NAMED_MAX {
        names.push_str(&format!(" and {} more", programs.len() - LEFT_NAMED_MAX));
    }
    let (them, they, quit) = match programs.len() {
        1 => ("a program", "It", "Quit it"),
        _ => ("programs", "They", "Quit them"),
    };
    let found = format!("{them} that {what} {may} running: {names}");
    (found, they, quit)
}

/// Adds a row on what a closed terminal or a stopped editor of a project started, which is not known
/// to have ended though the project allows less now, once for the same words until this computer starts
/// again. Inputs: the host's state
/// folder, the project, what started it, the name and number of each program that still runs, none
/// when it cannot be told whether one does, and when. A row that cannot be written is reported and
/// left out.
pub(crate) fn note_keeps_access(
    state_root: &Path,
    project: &str,
    from: Leaver,
    programs: &[String],
    at_ms: u64,
) {
    let (agent, what) = from.named();
    let text = match programs {
        [] => format!(
            "CrazyAgent can't tell whether everything that {what} started has ended, so a program may still be running with the access the project had before. {RESTART}"
        ),
        _ => {
            let (found, they, quit) = found(from, programs);
            format!(
                "CrazyAgent found {found}. {they} may still have the access the project had before. {quit}, or restart this computer to end it for sure"
            )
        }
    };
    put_once(state_root, project, agent, "end_unknown", text, at_ms);
}

/// Adds a row on the open sandboxed terminals of a project, closed since something one of them had
/// left running has more than the project allows now. Inputs: the host's state folder, the project
/// and when. A row that cannot be written is reported and left out.
pub(super) fn note_closed_terminals(state_root: &Path, project: &str, at_ms: u64) {
    let text = "CrazyAgent closed this project's sandboxed terminals, because a program that one of them had left running with the access from before could only be ended together with them";
    put(
        state_root,
        project,
        "terminal",
        "stopped",
        text.to_owned(),
        at_ms,
    );
}

/// [`put`] for a row the project's file does not hold yet from since this computer last started, which
/// ended every program an earlier row is about.
fn put_once(
    state_root: &Path,
    project: &str,
    agent: &str,
    kind: &'static str,
    text: String,
    at_ms: u64,
) {
    let up = u64::try_from(since_boot().as_millis()).unwrap_or(u64::MAX);
    let started = at_ms.saturating_sub(up);
    let held = |file: PathBuf| holds(&file, agent, kind, Some(&text), started);
    if !file_of(state_root, project).is_some_and(held) {
        put(state_root, project, agent, kind, text, at_ms);
    }
}

/// Adds a row on no agent's task.
fn put(
    state_root: &Path,
    project: &str,
    agent: &str,
    kind: &'static str,
    text: String,
    at_ms: u64,
) {
    let Some(file) = file_of(state_root, project) else {
        return;
    };
    let row = Row {
        at_ms,
        agent,
        kind,
        text,
        goal: String::new(),
    };
    if let Err(error) = append(&file, &row) {
        eprintln!("agents_activity_write_failed {}", error.kind());
    }
}

/// Adds a row that names the programs a closed terminal or a stopped editor of a project left
/// running, once for the same ones until this computer starts again. Inputs: the host's state folder, the project, what left them,
/// their names and numbers, none adding no row, and when. A row that cannot be written is reported
/// and left out.
pub(crate) fn note_left(
    state_root: &Path,
    project: &str,
    from: Leaver,
    programs: &[String],
    at_ms: u64,
) {
    if programs.is_empty() {
        return;
    }
    let (agent, _) = from.named();
    let (found, _, quit) = found(from, programs);
    let text = format!("CrazyAgent found {found}. {quit}, then try again");
    put_once(state_root, project, agent, "end_unknown", text, at_ms);
}

/// Keeps when a project last had changes accepted. Inputs: the host's state folder, the
/// project and the time. A time that cannot be written is reported.
pub(crate) fn note_accepted(state_root: &Path, project: &str, at_ms: u64) {
    let Some(file) = file_of(state_root, project) else {
        return;
    };
    let file = file.with_extension(ACCEPTED);
    let written = private_files::make_folder(file.parent().unwrap_or(state_root))
        .and_then(|()| private_files::emptied(&file)?.write_all(at_ms.to_string().as_bytes()));
    if let Err(error) = written {
        eprintln!("agents_activity_write_failed {}", error.kind());
    }
}

/// Each project that had changes accepted, with when it last did.
pub(crate) fn accepted(state_root: &Path) -> Vec<(String, u64)> {
    let Ok(entries) = fs::read_dir(state_root.join(FOLDER)) else {
        return Vec::new();
    };
    entries
        .filter_map(|entry| {
            let file = entry.ok()?.path();
            if file.extension()? != ACCEPTED {
                return None;
            }
            let project = file.file_stem()?.to_str()?.to_owned();
            let at_ms = String::from_utf8(private_files::read(&file).ok()?).ok()?;
            let at_ms = at_ms.parse().ok()?;
            Some((project, at_ms))
        })
        .collect()
}

/// The end of a regular file, at most [`FILE_BYTES_MAX`], and its whole length.
fn tail(file: &Path) -> io::Result<(Vec<u8>, u64)> {
    match fs::symlink_metadata(file) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok((Vec::new(), 0)),
        Err(error) => return Err(error),
        Ok(found) if !found.is_file() => return Err(io::ErrorKind::InvalidData.into()),
        Ok(_) => {}
    }
    let mut open = private_files::opened(file)?;
    let length = open.metadata()?.len();
    open.seek(SeekFrom::Start(length.saturating_sub(FILE_BYTES_MAX)))?;
    let mut bytes = Vec::new();
    open.take(FILE_BYTES_MAX).read_to_end(&mut bytes)?;
    Ok((bytes, length))
}

/// Held while a row is added, which may write the whole file again.
static APPENDING: Mutex<()> = Mutex::new(());

fn append(file: &Path, row: &Row<'_>) -> io::Result<()> {
    let _alone = APPENDING.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(folder) = file.parent() {
        private_files::make_folder(folder)?;
    }
    let (mut held, length) = tail(file)?;
    let mut line = serde_json::to_vec(row)?;
    line.push(b'\n');
    let torn = held.last().is_some_and(|byte| *byte != b'\n');
    let lines = held.iter().filter(|byte| **byte == b'\n').count() + usize::from(torn) + 1;
    let full = lines > ROWS_MAX || length + line.len() as u64 > FILE_BYTES_MAX;
    if !full {
        let mut open = private_files::append(file)?;
        if torn {
            line.insert(0, b'\n');
        }
        return open.write_all(&line);
    }
    if torn {
        held.push(b'\n');
    }
    let older = held.split_inclusive(|byte| *byte == b'\n');
    let dropped = older.clone().count().saturating_sub(ROWS_MAX - 1);
    private_files::replace(file, &file.with_extension("next"), |open| {
        for kept in older.skip(dropped) {
            open.write_all(kept)?;
        }
        open.write_all(&line)
    })
}

/// A saved row, or none for a line that is broken or holds what the host never writes.
fn row(line: &[u8]) -> Option<Activity> {
    #[derive(Deserialize)]
    struct Saved {
        at_ms: u64,
        agent: String,
        kind: String,
        goal: String,
        text: String,
    }
    let saved: Saved = serde_json::from_slice(line).ok()?;
    let fits = saved.agent.len() <= AGENT_BYTES_MAX
        && KINDS.contains(&saved.kind.as_str())
        && saved.goal.len() <= GOAL_BYTES_MAX
        && saved.text.len() <= TEXT_BYTES_MAX;
    fits.then_some(Activity {
        at_ms: saved.at_ms,
        agent: saved.agent,
        kind: saved.kind,
        goal: saved.goal,
        text: saved.text,
    })
}

/// One page of a project's rows, the newest first. Inputs: the host's state folder, the
/// project and how many rows to pass over. Output: the rows and whether older ones follow,
/// none for a project with no file.
///
/// # Errors
///
/// `agents_activity_unreadable` for a file that cannot be read.
pub(crate) fn page(
    state_root: &Path,
    project: &str,
    after: u32,
) -> Result<ActivityList, &'static str> {
    let held = match file_of(state_root, project) {
        None => Vec::new(),
        Some(file) => {
            let read = tail(&file).map_err(|error| {
                eprintln!("agents_activity_read_failed {}", error.kind());
                "agents_activity_unreadable"
            });
            read?.0
        }
    };
    let mut rows = held
        .rsplit(|byte| *byte == b'\n')
        .filter_map(row)
        .skip(usize::try_from(after).unwrap_or(usize::MAX));
    let items = rows.by_ref().take(PAGE_ROWS).collect();
    Ok(ActivityList {
        items,
        more: rows.next().is_some(),
    })
}

/// Removes a project's file. Inputs: the host's state folder and the project.
pub(super) fn forget(state_root: &Path, project: &str) {
    let Some(file) = file_of(state_root, project) else {
        return;
    };
    for path in [
        file.with_extension("next"),
        file.with_extension(ACCEPTED),
        file,
    ] {
        match fs::remove_file(path) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => {
                eprintln!("agents_activity_remove_failed {}", error.kind());
            }
            _ => {}
        }
    }
}

#[cfg(test)]
#[path = "activity/tests.rs"]
mod tests;
