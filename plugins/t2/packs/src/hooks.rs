use alloc::collections::BTreeSet;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use sdk::Refusal;
use sdk::json::{self, Json};
use sdk::launch::{
    Asked, FolderId, Hook as Given, hook_event, hook_fault, runs_hook, takes_matcher,
};
use sdk::text::plain;

use crate::skills::{
    PROJECT_BYTES_MAX, Store, let_go, names_under, refused, room, shown_in, text_of,
};

#[cfg(test)]
mod tests;

/// Where each group's approved hooks are stored, before its name.
const KEY: &str = "hooks.";
/// Where a group's switches are stored, before its name.
const OFF_KEY: &str = "hooks_off.";
const MANIFEST: &str = ".claude-plugin/plugin.json";
const HOOKS_FILE: &str = "hooks/hooks.json";
const FILE_BYTES_MAX: usize = 128 * 1024;
const NAME_BYTES_MAX: usize = 64;
/// The most hooks of one group, which one reply lists.
const GROUP_MAX: usize = 64;
/// The most hooks of all groups together, which one launch takes.
pub(crate) const HOOKS_MAX: usize = 100;
/// The most bytes of one group's commands and matchers, so its record can be stored.
const GROUP_BYTES_MAX: usize = 12 * 1024;
/// The most bytes the hooks of all groups may take in one word of a launch, each escaped and
/// with the longest path in place of its folder's variable.
const WORD_BYTES_MAX: usize = 100_000;
const PATH_BYTES_MAX: usize = 1024;
/// The most switches of one group that are off.
const OFF_MAX: usize = 256;
const PROBLEMS_MAX: usize = 64;
const SHOWN_BYTES_MAX: usize = 200;
/// What ends a text that is not shown whole.
pub(crate) const CUT_HERE: &str = " (longer, cut here)";
/// The ways a command names the folder its files are in.
const ROOTS: [&str; 2] = ["${CLAUDE_PLUGIN_ROOT}", "$CLAUDE_PLUGIN_ROOT"];

/// One hook as its folder writes it and the owner approves it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Hook {
    pub(crate) event: String,
    pub(crate) matcher: Option<String>,
    pub(crate) command: String,
    pub(crate) timeout: Option<u32>,
}

/// One thing of a folder that is not taken: its kind and what it is called there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Problem {
    pub(crate) what: &'static str,
    pub(crate) name: String,
}

/// What a plugin folder's hooks are. Nothing of it can be added while it has a problem.
#[derive(Debug, Default)]
pub(crate) struct Folder {
    pub(crate) name: String,
    pub(crate) description: String,
    pub(crate) hooks: Vec<Hook>,
    pub(crate) problems: Vec<Problem>,
}

impl Folder {
    fn problem(&mut self, what: &'static str, name: &str) {
        self.problems.push(Problem {
            what,
            name: named_there(name),
        });
    }
}

/// One group as stored.
#[derive(Debug, Clone)]
pub(crate) struct Record {
    pub(crate) name: String,
    project: Option<String>,
    pub(crate) folder: String,
    hooks: Vec<Hook>,
    pub(crate) entries: u64,
    pub(crate) bytes: u64,
}

/// One switch that is off: a hook's place in its group, none for the group, and the project,
/// none for every one.
type Off = (Option<u32>, Option<String>);

impl Hook {
    /// Why it may not run, none when it may.
    pub(crate) fn fault(&self) -> Option<Problem> {
        let matcher = self.matcher.as_deref();
        let (what, name) = hook_fault(&self.event, matcher, &self.command, self.timeout)?;
        Some(Problem {
            what,
            name: named_there(name),
        })
    }
}

/// One group as the owner's pages list it, with no hook when its record cannot be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Listed {
    pub(crate) name: String,
    pub(crate) project: Option<String>,
    pub(crate) on: bool,
    pub(crate) on_here: bool,
    /// Each hook, whether it is on for every project and whether it is on in this one.
    pub(crate) hooks: Vec<(Hook, bool, bool)>,
}

/// A name from a folder as it can be shown: what cannot be seen as its number, and a long one
/// cut, saying so.
fn named_there(name: &str) -> String {
    let mut shown = String::new();
    for mark in name.chars() {
        if shown.len() > SHOWN_BYTES_MAX {
            return shown + CUT_HERE;
        }
        match plain(mark.encode_utf8(&mut [0; 4])) {
            true => shown.push(mark),
            false => shown.extend(mark.escape_unicode()),
        }
    }
    shown
}

/// The events of these hooks that Codex has not, each once.
pub(crate) fn claude_only<'a>(hooks: impl Iterator<Item = &'a Hook>) -> Vec<String> {
    let events: BTreeSet<&str> = hooks
        .map(|hook| hook.event.as_str())
        .filter(|event| !runs_hook("codex", event))
        .collect();
    events.into_iter().map(String::from).collect()
}

/// Whether some object of the text names a field twice, of which only the last would be read.
fn repeats(text: &str, value: &Json) -> bool {
    let (mut fields, mut quoted, mut escaped) = (0, false, false);
    for byte in text.bytes() {
        if quoted {
            quoted = escaped || byte != b'"';
            escaped = !escaped && byte == b'\\';
        } else if byte == b'"' {
            quoted = true;
        } else if byte == b':' {
            fields += 1;
        }
    }
    fields != fields_of(value)
}

fn fields_of(value: &Json) -> usize {
    let inner = |name: &str| value.field(name).map_or(0, fields_of);
    value.names().map(|name| 1 + inner(name)).sum::<usize>()
        + value
            .items()
            .into_iter()
            .flatten()
            .map(fields_of)
            .sum::<usize>()
}

/// One JSON file of a folder.
fn read(store: &dyn Store, folder: &str, path: &str, size: u64) -> Result<Json, Refusal> {
    if size > FILE_BYTES_MAX as u64 {
        return Err(refused("hooks_file_too_large"));
    }
    let unreadable = || refused("hooks_unreadable");
    let text = text_of(store, folder, path)?.ok_or_else(unreadable)?;
    let value = json::read(text.as_bytes()).map_err(|_| unreadable())?;
    match repeats(&text, &value) {
        true => Err(refused("hooks_repeated")),
        false => Ok(value),
    }
}

/// A path as its folder lists it, without empty and `.` steps.
fn step_by_step(path: &str) -> String {
    let steps: Vec<&str> = path
        .split('/')
        .filter(|step| !step.is_empty() && *step != ".")
        .collect();
    steps.join("/")
}

/// The files a command names in its own folder, but those it works out while it runs.
fn named_files(command: &str) -> Vec<String> {
    let mut named = Vec::new();
    for root in ROOTS {
        for (at, _) in command.match_indices(root) {
            let rest = &command[at + root.len()..];
            let rest = rest.strip_prefix(['"', '\'']).unwrap_or(rest);
            let Some(rest) = rest.strip_prefix('/') else {
                continue;
            };
            let end = rest.find(|mark: char| {
                mark.is_whitespace() || "\"'`;|&<>()$*?[]{}\\,=:".contains(mark)
            });
            let (path, next) = rest.split_at(end.unwrap_or(rest.len()));
            if next.starts_with(['$', '`', '*', '?', '[', '{', '\\']) {
                continue;
            }
            named.push(step_by_step(path));
        }
    }
    named
}

/// Reads one hook of an event into the folder, or why it is not taken.
fn entry(
    out: &mut Folder,
    files: &[(String, u64)],
    event: &str,
    matcher: Option<&str>,
    hook: &Json,
) {
    let known = ["type", "command", "timeout"];
    let others: Vec<&str> = hook.names().filter(|name| !known.contains(name)).collect();
    for name in &others {
        out.problem("field", name);
    }
    let kind = hook.field("type").and_then(Json::as_text).unwrap_or("none");
    if kind != "command" {
        return out.problem("type", kind);
    }
    let seconds = hook.field("timeout").map(|value| {
        let whole = value.as_unsigned().and_then(|n| u32::try_from(n).ok());
        whole.unwrap_or(0)
    });
    let command = hook.field("command").and_then(Json::as_text).unwrap_or("");
    if let Some((what, name)) = hook_fault(event, matcher, command, seconds) {
        out.problem(what, name);
        if what != "variable" {
            return;
        }
    }
    for path in named_files(command) {
        let under = format!("{path}/");
        if !path.is_empty()
            && !files
                .iter()
                .any(|(file, _)| *file == path || file.starts_with(&under))
        {
            out.problem("file", &path);
        }
    }
    out.hooks.push(Hook {
        event: event.into(),
        matcher: matcher.map(String::from),
        command: command.into(),
        timeout: seconds,
    });
}

/// Reads one hooks file into the folder.
fn hooks_file(out: &mut Folder, files: &[(String, u64)], value: &Json) -> Result<(), Refusal> {
    let shape = || refused("hooks_shape");
    for name in value
        .names()
        .filter(|name| !["description", "hooks"].contains(name))
    {
        out.problem("field", name);
    }
    if let Some(words) = value.field("description") {
        let words = words.as_text().ok_or_else(shape)?;
        out.description = named_there(words);
    }
    let events = value.field("hooks").ok_or_else(shape)?;
    if !events.is_object() {
        return Err(shape());
    }
    for event in events.names() {
        if !hook_event(event) {
            out.problem("event", event);
            continue;
        }
        let groups = events
            .field(event)
            .and_then(Json::items)
            .ok_or_else(shape)?;
        for group in groups {
            for name in group
                .names()
                .filter(|name| !["matcher", "hooks"].contains(name))
            {
                out.problem("field", name);
            }
            let matcher = match group.field("matcher") {
                None => None,
                Some(matcher) => Some(matcher.as_text().ok_or_else(shape)?),
            };
            let matcher = matcher.filter(|matcher| !matcher.is_empty());
            if matcher.is_some() && !takes_matcher(event) {
                out.problem("matcher", event);
            }
            let matcher = matcher.filter(|_| takes_matcher(event));
            for hook in group
                .field("hooks")
                .and_then(Json::items)
                .ok_or_else(shape)?
            {
                entry(out, files, event, matcher, hook);
            }
        }
    }
    Ok(())
}

/// The hooks files a manifest names beside the one every plugin has.
fn named_hooks(out: &mut Folder, manifest: &Json) -> Vec<String> {
    let Some(named) = manifest.field("hooks") else {
        return Vec::new();
    };
    let mut paths = Vec::new();
    let one = core::slice::from_ref(named).iter();
    for path in named.items().unwrap_or(one) {
        match path.as_text() {
            Some(path) => paths.push(step_by_step(path)),
            None => out.problem("inline", "hooks"),
        }
    }
    paths
}

/// Reads a kept plugin folder. Output: its name, its hooks in the order they are written and
/// each thing of them that is not taken, or why it holds no hooks that can be read.
pub(crate) fn look(store: &dyn Store, folder: &str) -> Result<Folder, Refusal> {
    let files = store.files(folder).map_err(|refusal| match refusal {
        Refusal::Failed { code } if code == "cap_output_too_large" => refused("hooks_files"),
        other => other,
    })?;
    let size = |path: &str| {
        files
            .iter()
            .find(|(file, _)| file == path)
            .map(|(_, size)| *size)
    };
    let mut out = Folder::default();
    let manifest = size(MANIFEST).ok_or_else(|| refused("hooks_no_manifest"))?;
    let manifest = read(store, folder, MANIFEST, manifest)?;
    let name = manifest.field("name").and_then(Json::as_text).unwrap_or("");
    let marks = |mark: char| mark.is_ascii_alphanumeric() || "-_.".contains(mark);
    if !(1..=NAME_BYTES_MAX).contains(&name.len())
        || !name.starts_with(|mark: char| mark.is_ascii_alphanumeric())
        || !name.chars().all(marks)
    {
        return Err(refused("hooks_name"));
    }
    out.name = name.into();
    let mut paths = named_hooks(&mut out, &manifest);
    if size(HOOKS_FILE).is_some() {
        paths.insert(0, HOOKS_FILE.into());
    }
    let mut done = BTreeSet::new();
    for path in paths {
        if !done.insert(path.clone()) {
            continue;
        }
        match size(&path) {
            Some(size) => {
                let value = read(store, folder, &path, size)?;
                hooks_file(&mut out, &files, &value)?;
            }
            None => out.problem("file", &path),
        }
    }
    if out.hooks.is_empty() && out.problems.is_empty() {
        return Err(refused("hooks_none"));
    }
    if out.hooks.len() > GROUP_MAX {
        return Err(refused("hooks_group_limit"));
    }
    if out.problems.len() > PROBLEMS_MAX {
        let more = out.problems.len() - (PROBLEMS_MAX - 1);
        out.problems.truncate(PROBLEMS_MAX - 1);
        out.problem("more", &more.to_string());
    }
    Ok(out)
}

fn written(record: &Record) -> Vec<u8> {
    let number = |value: u64| Json::number(i64::try_from(value).unwrap_or(i64::MAX));
    let or_null = |text: Option<&str>| text.map_or_else(Json::null, Json::text);
    let hooks = record.hooks.iter().map(|hook| {
        Json::object([
            ("event", Json::text(&hook.event)),
            ("matcher", or_null(hook.matcher.as_deref())),
            ("command", Json::text(&hook.command)),
            (
                "timeout",
                hook.timeout.map_or_else(Json::null, |n| number(n.into())),
            ),
        ])
    });
    Json::object([
        ("project", or_null(record.project.as_deref())),
        ("folder", Json::text(&record.folder)),
        ("hooks", Json::list(hooks)),
        ("entries", number(record.entries)),
        ("bytes", number(record.bytes)),
    ])
    .write()
}

/// A field that is a text or null. Output: none when it is neither.
fn text_or_null(value: &Json, field: &str) -> Option<Option<String>> {
    let value = value.field(field)?;
    match value.is_null() {
        true => Some(None),
        false => Some(Some(value.as_text()?.into())),
    }
}

/// A field that is a small whole number or null. Output: none when it is neither.
fn number_or_null(value: &Json, field: &str) -> Option<Option<u32>> {
    let value = value.field(field)?;
    match value.is_null() {
        true => Some(None),
        false => Some(Some(u32::try_from(value.as_unsigned()?).ok()?)),
    }
}

fn parsed(name: &str, bytes: &[u8]) -> Option<Record> {
    let value = json::read(bytes).ok()?;
    let hook = |hook: &Json| {
        let event = hook.field("event")?.as_text()?;
        Some(Hook {
            event: event.into(),
            matcher: text_or_null(hook, "matcher")?.filter(|_| takes_matcher(event)),
            command: hook.field("command")?.as_text()?.into(),
            timeout: number_or_null(hook, "timeout")?,
        })
    };
    let record = Record {
        name: name.into(),
        project: text_or_null(&value, "project")?,
        folder: value.field("folder")?.as_text()?.into(),
        hooks: value
            .field("hooks")?
            .items()?
            .map(hook)
            .collect::<Option<_>>()?,
        entries: value.field("entries")?.as_unsigned()?,
        bytes: value.field("bytes")?.as_unsigned()?,
    };
    (1..=GROUP_MAX)
        .contains(&record.hooks.len())
        .then_some(record)
}

/// Every stored group in name order, by its name, none for a damaged record.
fn stored(store: &dyn Store) -> Result<Vec<(String, Option<Record>)>, Refusal> {
    let mut stored: Vec<_> = names_under(store, KEY)?
        .into_iter()
        .map(|(name, bytes)| {
            let record = parsed(&name, &bytes);
            (name, record)
        })
        .collect();
    stored.sort_by(|(a, _), (b, _)| a.cmp(b));
    Ok(stored)
}

/// Every group that can be read, in name order; a damaged record is left out.
pub(crate) fn records(store: &dyn Store) -> Result<Vec<Record>, Refusal> {
    let stored = stored(store)?.into_iter();
    Ok(stored.filter_map(|(_, record)| record).collect())
}

fn record(store: &dyn Store, name: &str) -> Result<Record, Refusal> {
    store
        .get(&format!("{KEY}{name}"))?
        .and_then(|bytes| parsed(name, &bytes))
        .ok_or_else(|| refused("hooks_missing"))
}

/// The switches of a group that are off; a damaged record is the whole group off.
fn off(store: &dyn Store, name: &str) -> Result<Vec<Off>, Refusal> {
    let Some(bytes) = store.get(&format!("{OFF_KEY}{name}"))? else {
        return Ok(Vec::new());
    };
    let one = |item: &Json| Some((number_or_null(item, "at")?, text_or_null(item, "project")?));
    let read = json::read(&bytes)
        .ok()
        .and_then(|value| value.items()?.map(one).collect::<Option<Vec<Off>>>());
    Ok(read.unwrap_or_else(|| Vec::from([(None, None)])))
}

/// Whether a switch is on for every project, or in one.
fn is_on(off: &[Off], at: Option<u32>, project: Option<&str>) -> bool {
    !off.iter()
        .any(|(place, inside)| *place == at && inside.as_deref() == project)
}

/// Each hook with its place in the group.
fn placed(hooks: Vec<Hook>) -> impl Iterator<Item = (u32, Hook)> {
    (0..).zip(hooks)
}

/// The groups a project's page or, with no project, the settings page lists. A damaged one is
/// on every page, off and with no hook.
pub(crate) fn list(store: &dyn Store, project: Option<&str>) -> Result<Vec<Listed>, Refusal> {
    let mut listed = Vec::new();
    for (name, record) in stored(store)? {
        let Some(record) = record else {
            listed.push(Listed {
                name,
                project: None,
                on: false,
                on_here: false,
                hooks: Vec::new(),
            });
            continue;
        };
        if !shown_in(record.project.as_deref(), project) {
            continue;
        }
        let off = off(store, &record.name)?;
        let here = |at| project.is_none() || is_on(&off, at, project);
        listed.push(Listed {
            on: is_on(&off, None, None),
            on_here: here(None),
            hooks: placed(record.hooks)
                .map(|(at, hook)| (hook, is_on(&off, Some(at), None), here(Some(at))))
                .collect(),
            name: record.name,
            project: record.project,
        });
    }
    Ok(listed)
}

/// The bytes a hook takes at most in one word of a launch.
fn word_bytes(hook: &Hook) -> usize {
    let roots = hook.command.matches(ROOTS[0]).count() + 1;
    let text = hook.command.len() + hook.matcher.as_deref().map_or(0, str::len);
    300 + 2 * text + roots * PATH_BYTES_MAX
}

fn checked(
    store: &dyn Store,
    project: Option<String>,
    folder: &str,
    name: &str,
    approved: &[Hook],
) -> Result<Record, Refusal> {
    let found = look(store, folder)?;
    if !found.problems.is_empty() {
        return Err(refused("hooks_refused"));
    }
    if found.name != name || found.hooks != approved {
        return Err(refused("hooks_differ"));
    }
    let bytes = |hook: &Hook| hook.command.len() + hook.matcher.as_deref().map_or(0, str::len);
    if found.hooks.iter().map(bytes).sum::<usize>() > GROUP_BYTES_MAX {
        return Err(refused("hooks_too_long"));
    }
    let taken = records(store)?;
    if taken.iter().any(|record| record.name == found.name) {
        return Err(refused("hooks_taken"));
    }
    let all = || {
        taken
            .iter()
            .flat_map(|record| &record.hooks)
            .chain(&found.hooks)
    };
    if all().count() > HOOKS_MAX || all().map(word_bytes).sum::<usize>() > WORD_BYTES_MAX {
        return Err(refused("hooks_limit"));
    }
    let (entries, bytes) = room(store, &store.files(folder)?)?;
    Ok(Record {
        name: found.name,
        project,
        folder: folder.into(),
        hooks: found.hooks,
        entries,
        bytes,
    })
}

/// Adds the hooks of a kept folder, for every project or one, on. Inputs: the project, the
/// folder, and the name and hooks the owner approved. Output: nothing, or why not, as when
/// the folder's hooks are not exactly the approved ones; the folder is then deleted unless
/// something added holds it.
pub(crate) fn add(
    store: &mut dyn Store,
    project: Option<String>,
    folder: &str,
    name: &str,
    approved: &[Hook],
) -> Result<(), Refusal> {
    let project_fits = project
        .as_deref()
        .is_none_or(|id| (1..=PROJECT_BYTES_MAX).contains(&id.len()));
    let checked = match project_fits {
        true => checked(store, project, folder, name, approved),
        false => Err(refused("project_invalid")),
    };
    let record = checked.inspect_err(|_| let_go(store, folder))?;
    store.remove(&format!("{OFF_KEY}{}", record.name))?;
    store.put(&format!("{KEY}{}", record.name), written(&record))
}

/// Turns a group, or one hook of it by its place, on or off, for every project or in one.
pub(crate) fn switch(
    store: &mut dyn Store,
    name: &str,
    at: Option<u32>,
    project: Option<&str>,
    on: bool,
) -> Result<(), Refusal> {
    let record = record(store, name)?;
    let there = at.is_none_or(|at| (at as usize) < record.hooks.len());
    let here = project.is_none_or(|here| {
        (1..=PROJECT_BYTES_MAX).contains(&here.len())
            && shown_in(record.project.as_deref(), Some(here))
    });
    if !there || !here {
        return Err(refused("hooks_missing"));
    }
    let mut off = off(store, name)?;
    off.retain(|(place, inside)| (*place, inside.as_deref()) != (at, project));
    if !on {
        off.push((at, project.map(String::from)));
    }
    let written = Json::list(off.iter().map(|(at, project)| {
        Json::object([
            (
                "at",
                at.map_or_else(Json::null, |at| Json::number(at.into())),
            ),
            (
                "project",
                project.as_deref().map_or_else(Json::null, Json::text),
            ),
        ])
    }))
    .write();
    if off.len() > OFF_MAX || written.len() > 32_000 {
        return Err(refused("hooks_off_limit"));
    }
    store.put(&format!("{OFF_KEY}{name}"), written)
}

/// Removes a group and the app's copy of its folder, which a damaged record does not name.
pub(crate) fn remove(store: &mut dyn Store, name: &str) -> Result<(), Refusal> {
    let bytes = store.get(&format!("{KEY}{name}"))?;
    let record = parsed(name, &bytes.ok_or_else(|| refused("hooks_missing"))?);
    store.remove(&format!("{KEY}{name}"))?;
    store.remove(&format!("{OFF_KEY}{name}"))?;
    if let Some(record) = record {
        let_go(store, &record.folder);
    }
    Ok(())
}

/// The approved hooks one launch is given: those on, and on in the launch's project, whose
/// event the launch's harness has or none has. One that may not run as it is stored is among
/// them, for the host to leave out and name to the owner.
pub(crate) fn given(store: &dyn Store, asked: &Asked<'_>) -> Result<Vec<Given>, Refusal> {
    let mut given = Vec::new();
    for record in records(store)? {
        if record
            .project
            .as_deref()
            .is_some_and(|only| only != asked.project)
        {
            continue;
        }
        let off = off(store, &record.name)?;
        let on = |at| is_on(&off, at, None) && is_on(&off, at, Some(asked.project));
        if !on(None) {
            continue;
        }
        given.extend(
            placed(record.hooks)
                .filter(|(at, hook)| {
                    let placed = runs_hook(asked.harness, &hook.event) || !hook_event(&hook.event);
                    on(Some(*at)) && placed
                })
                .map(|(_, hook)| Given {
                    event: hook.event,
                    matcher: hook.matcher,
                    command: hook.command,
                    timeout: hook.timeout,
                    folder: FolderId(record.folder.clone()),
                }),
        );
    }
    Ok(given)
}
