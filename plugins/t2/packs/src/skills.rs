use alloc::collections::BTreeSet;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use sdk::Refusal;
use sdk::json::{self, Json};
use sdk::launch::{Asked, Bundle, FolderId, Skill};
use sdk::text::coded;

use crate::{header, hooks};

#[cfg(test)]
pub(crate) mod tests;

/// Where each skill's record is stored, before its name.
const KEY: &str = "skill.";
/// Where the plugin's other records are stored: each plugin's hooks, which name a kept folder
/// too, and the places a hook is off in, which name none.
const HOOKS_KEY: &str = "hooks.";
const HOOKS_OFF_KEY: &str = "hooks_off.";
/// The one file every skill has.
const SKILL_FILE: &str = "SKILL.md";
/// The most skills the owner can add, all projects together: one reply lists them all.
pub(crate) const SKILLS_MAX: usize = 64;
/// The most bytes of a skill's own file.
pub(crate) const FILE_BYTES_MAX: usize = 128 * 1024;
/// The most bytes of that file one detail answers.
pub(crate) const TEXT_PART_BYTES: usize = 8000;
/// What one launch copies, over all skills together.
const LAUNCH_ENTRIES_MAX: u64 = 1800;
const LAUNCH_BYTES_MAX: u64 = 32 * 1024 * 1024;
/// The most projects one skill can be switched off in.
const OFF_MAX: usize = 256;
pub(crate) const PROJECT_BYTES_MAX: usize = 256;

/// The plugin's own store and the host's kept folders.
pub(crate) trait Store {
    fn get(&self, key: &str) -> Result<Option<Vec<u8>>, Refusal>;
    fn put(&mut self, key: &str, value: Vec<u8>) -> Result<(), Refusal>;
    fn remove(&mut self, key: &str) -> Result<(), Refusal>;
    /// Every stored key.
    fn keys(&self) -> Result<Vec<String>, Refusal>;
    /// Each file of a kept folder with its bytes.
    fn files(&self, folder: &str) -> Result<Vec<(String, u64)>, Refusal>;
    /// Bytes of one file from an offset, and whether more follow.
    fn read(&self, folder: &str, path: &str, from: u64) -> Result<(Vec<u8>, bool), Refusal>;
    fn drop_folder(&mut self, folder: &str) -> Result<(), Refusal>;
}

/// One skill as stored.
#[derive(Debug, Clone)]
pub(crate) struct Record {
    pub(crate) name: String,
    pub(crate) description: String,
    /// The one project it is for, none for every project.
    pub(crate) project: Option<String>,
    pub(crate) folder: String,
    on: bool,
    off_in: Vec<String>,
    /// The files and folders a launch copies for it, and their bytes.
    entries: u64,
    bytes: u64,
}

impl Record {
    /// Whether the skill is on for a project.
    pub(crate) fn reaches(&self, project: &str) -> bool {
        self.on
            && self.project.as_deref().is_none_or(|only| only == project)
            && !self.off_in.iter().any(|off| off == project)
    }
}

/// Whether a page lists something. Inputs: the one project it is for, none for every project,
/// and the project looked at, none in Settings.
pub(crate) fn shown_in(only: Option<&str>, looked: Option<&str>) -> bool {
    only.is_none() || looked.is_none() || only == looked
}

/// One skill as the owner's pages list it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Listed {
    pub(crate) name: String,
    pub(crate) description: String,
    pub(crate) project: Option<String>,
    pub(crate) on: bool,
    pub(crate) on_here: bool,
}

/// One part of a skill as the owner reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Detail {
    pub(crate) name: String,
    pub(crate) description: String,
    pub(crate) header: Vec<String>,
    pub(crate) text: String,
    /// Where the next part starts, none after the last.
    pub(crate) next: Option<u64>,
    pub(crate) files: Vec<(String, u64)>,
}

pub(crate) fn refused(code: &str) -> Refusal {
    Refusal::Failed {
        code: format!("packs_{code}"),
    }
}

fn written(record: &Record) -> Vec<u8> {
    let number = |value: u64| Json::number(i64::try_from(value).unwrap_or(i64::MAX));
    Json::object([
        ("description", Json::text(&record.description)),
        (
            "project",
            record
                .project
                .as_deref()
                .map_or_else(Json::null, Json::text),
        ),
        ("folder", Json::text(&record.folder)),
        ("on", Json::bool(record.on)),
        (
            "off_in",
            Json::list(record.off_in.iter().map(|project| Json::text(project))),
        ),
        ("entries", number(record.entries)),
        ("bytes", number(record.bytes)),
    ])
    .write()
}

fn parsed(name: &str, bytes: &[u8]) -> Option<Record> {
    let value = json::read(bytes).ok()?;
    let text = |field: &str| value.field(field)?.as_text().map(String::from);
    let project = value.field("project")?;
    Some(Record {
        name: name.into(),
        description: text("description")?,
        project: match project.is_null() {
            true => None,
            false => Some(project.as_text()?.into()),
        },
        folder: text("folder")?,
        on: value.field("on")?.as_bool()?,
        off_in: value
            .field("off_in")?
            .items()?
            .map(|item| item.as_text().map(String::from))
            .collect::<Option<_>>()?,
        entries: value.field("entries")?.as_unsigned()?,
        bytes: value.field("bytes")?.as_unsigned()?,
    })
}

/// Each stored value whose key starts so, with the rest of its key.
pub(crate) fn names_under(
    store: &dyn Store,
    start: &str,
) -> Result<Vec<(String, Vec<u8>)>, Refusal> {
    let mut found = Vec::new();
    for key in store.keys()? {
        if let Some(name) = key.strip_prefix(start) {
            found.extend(store.get(&key)?.map(|bytes| (name.into(), bytes)));
        }
    }
    Ok(found)
}

/// Every skill that can be read, in name order; a damaged record is left out.
pub(crate) fn records(store: &dyn Store) -> Result<Vec<Record>, Refusal> {
    let mut records = Vec::new();
    for (name, bytes) in names_under(store, KEY)? {
        records.extend(parsed(&name, &bytes));
    }
    records.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(records)
}

fn record(store: &dyn Store, name: &str) -> Result<Record, Refusal> {
    store
        .get(&format!("{KEY}{name}"))?
        .and_then(|bytes| parsed(name, &bytes))
        .ok_or_else(|| refused("skill_missing"))
}

/// The skills a project's page or, with no project, the settings page lists.
pub(crate) fn list(store: &dyn Store, project: Option<&str>) -> Result<Vec<Listed>, Refusal> {
    Ok(records(store)?
        .into_iter()
        .filter(|record| shown_in(record.project.as_deref(), project))
        .map(|record| Listed {
            on_here: project.is_none_or(|here| !record.off_in.iter().any(|off| off == here)),
            name: record.name,
            description: coded(&record.description),
            project: record.project,
            on: record.on,
        })
        .collect())
}

/// The whole of a kept file. Output: its text, none when it is not UTF-8.
pub(crate) fn text_of(
    store: &dyn Store,
    folder: &str,
    path: &str,
) -> Result<Option<String>, Refusal> {
    let mut bytes = Vec::new();
    loop {
        let (part, more) = store.read(folder, path, bytes.len() as u64)?;
        let grew = !part.is_empty();
        bytes.extend(part);
        if !more || !grew {
            break;
        }
    }
    Ok(String::from_utf8(bytes).ok())
}

/// The whole of a skill's own file.
fn skill_text(store: &dyn Store, folder: &str) -> Result<String, Refusal> {
    text_of(store, folder, SKILL_FILE)?.ok_or_else(|| refused("skill_header"))
}

/// What a launch copies of a folder: its files and folders, and their bytes. Input: its files.
fn size_of(files: &[(String, u64)]) -> (u64, u64) {
    let folders: BTreeSet<&str> = files
        .iter()
        .flat_map(|(path, _)| path.match_indices('/').map(|(at, _)| &path[..at]))
        .collect();
    let bytes = files.iter().map(|(_, size)| size).sum();
    ((files.len() + folders.len()) as u64, bytes)
}

/// What a launch copies of all that is added, over skills and hooks together. Input: the store
/// and its skills. Output: the files and folders, and their bytes.
fn used(store: &dyn Store, skills: &[Record]) -> Result<(u64, u64), Refusal> {
    let hooks = hooks::records(store)?;
    let hooks = hooks.iter().map(|record| (record.entries, record.bytes));
    let skills = skills.iter().map(|record| (record.entries, record.bytes));
    Ok(skills
        .chain(hooks)
        .fold((0, 0), |all, own| (all.0 + own.0, all.1 + own.1)))
}

/// Refuses what does not fit beside all that is added. Inputs: what is used and its own size.
fn fits(used: (u64, u64), own: (u64, u64)) -> Result<(), Refusal> {
    match used.0 + own.0 > LAUNCH_ENTRIES_MAX || used.1 + own.1 > LAUNCH_BYTES_MAX {
        true => Err(refused("skills_too_large")),
        false => Ok(()),
    }
}

/// What a launch copies of a kept folder: its files and folders, and their bytes. Input: its
/// files. Output: both, or the refusal when they do not fit beside all that is added.
pub(crate) fn room(store: &dyn Store, files: &[(String, u64)]) -> Result<(u64, u64), Refusal> {
    let own = size_of(files);
    fits(used(store, &records(store)?)?, own)?;
    Ok(own)
}

/// The record a kept folder makes, for every project, or why its files are no skill. A header
/// other than the one shown and a second file whose name some disks take for `SKILL.md` are
/// refused. Reads the folder alone, nothing of what is added.
pub(crate) fn content(
    store: &dyn Store,
    folder: &str,
    shown: Option<(&str, &str)>,
) -> Result<Record, Refusal> {
    let files = store.files(folder).map_err(|refusal| match refusal {
        Refusal::Failed { code } if code == "cap_output_too_large" => refused("skill_files"),
        other => other,
    })?;
    let spelled = |path: &str| path.to_uppercase().to_lowercase() == "skill.md";
    if files.iter().filter(|(path, _)| spelled(path)).count() > 1 {
        return Err(refused("skill_two_files"));
    }
    let size = files
        .iter()
        .find(|(path, _)| path == SKILL_FILE)
        .map(|(_, size)| *size)
        .ok_or_else(|| refused("skill_no_file"))?;
    if size > FILE_BYTES_MAX as u64 {
        return Err(refused("skill_file_too_large"));
    }
    let read = header::read(&skill_text(store, folder)?).map_err(refused)?;
    if shown.is_some_and(|shown| shown != (read.name.as_str(), coded(&read.description).as_str())) {
        return Err(refused("skill_differs"));
    }
    let (entries, bytes) = size_of(&files);
    Ok(Record {
        name: read.name,
        description: read.description,
        project: None,
        folder: folder.into(),
        on: true,
        off_in: Vec::new(),
        entries,
        bytes,
    })
}

/// Refuses a project's id that is empty or too long; none means every project.
fn project_fits(project: Option<&str>) -> Result<(), Refusal> {
    match project.is_none_or(|id| (1..=PROJECT_BYTES_MAX).contains(&id.len())) {
        true => Ok(()),
        false => Err(refused("project_invalid")),
    }
}

/// All that is added, read once, for the skills added to it one after another.
pub(crate) struct Added {
    names: BTreeSet<String>,
    used: (u64, u64),
}

impl Added {
    pub(crate) fn read(store: &dyn Store) -> Result<Self, Refusal> {
        let skills = records(store)?;
        Ok(Self {
            used: used(store, &skills)?,
            names: skills.into_iter().map(|record| record.name).collect(),
        })
    }

    /// Stores the record of a kept folder, for every project or one, unless its name is taken,
    /// the most skills are there or it does not fit beside the others. Output: its name.
    pub(crate) fn put(
        &mut self,
        store: &mut dyn Store,
        project: Option<&str>,
        record: Record,
    ) -> Result<String, Refusal> {
        project_fits(project)?;
        if self.names.contains(&record.name) {
            return Err(refused("skill_taken"));
        }
        if self.names.len() >= SKILLS_MAX {
            return Err(refused("skill_limit"));
        }
        let own = (record.entries, record.bytes);
        fits(self.used, own)?;
        let record = Record {
            project: project.map(String::from),
            ..record
        };
        store.put(&format!("{KEY}{}", record.name), written(&record))?;
        self.used = (self.used.0 + own.0, self.used.1 + own.1);
        self.names.insert(record.name.clone());
        Ok(record.name)
    }
}

/// The id of every kept folder a stored skill or hook names.
///
/// # Errors
///
/// `packs_records_unread` when a record cannot be read or is of a kind this does not know, for
/// then nobody can say what it names; else the store's refusal.
pub(crate) fn held(store: &dyn Store) -> Result<BTreeSet<String>, Refusal> {
    let mut held = BTreeSet::new();
    for key in store.keys()? {
        if key.starts_with(HOOKS_OFF_KEY) {
            continue;
        }
        let known = key.starts_with(KEY) || key.starts_with(HOOKS_KEY);
        let folder = store.get(&key)?.filter(|_| known).and_then(|bytes| {
            let value = json::read(&bytes).ok()?;
            value.field("folder")?.as_text().map(String::from)
        });
        held.insert(folder.ok_or_else(|| refused("records_unread"))?);
    }
    Ok(held)
}

/// Deletes a kept folder no skill or hook holds; a copy that stays costs only its room.
pub(crate) fn let_go(store: &mut dyn Store, folder: &str) {
    let skills = records(store).is_ok_and(|all| all.iter().all(|record| record.folder != folder));
    let hooks =
        hooks::records(store).is_ok_and(|all| all.iter().all(|record| record.folder != folder));
    if skills && hooks {
        let _ = store.drop_folder(folder);
    }
}

/// Adds the skill of a kept folder, for every project or one. Output: its name, or why not,
/// after which the folder is deleted unless another skill holds it.
pub(crate) fn add(
    store: &mut dyn Store,
    project: Option<String>,
    folder: &str,
) -> Result<String, Refusal> {
    let mut added = Added::read(store)?;
    project_fits(project.as_deref())
        .and_then(|()| content(store, folder, None))
        .and_then(|record| added.put(store, project.as_deref(), record))
        .inspect_err(|_| let_go(store, folder))
}

/// Turns a skill on or off, for every project or in one.
pub(crate) fn switch(
    store: &mut dyn Store,
    name: &str,
    project: Option<&str>,
    on: bool,
) -> Result<(), Refusal> {
    let mut record = record(store, name)?;
    match project {
        None => record.on = on,
        Some(here) => {
            if !(1..=PROJECT_BYTES_MAX).contains(&here.len())
                || !shown_in(record.project.as_deref(), Some(here))
            {
                return Err(refused("skill_missing"));
            }
            record.off_in.retain(|off| off != here);
            if !on {
                if record.off_in.len() >= OFF_MAX {
                    return Err(refused("skill_off_limit"));
                }
                record.off_in.push(here.into());
            }
        }
    }
    store.put(&format!("{KEY}{name}"), written(&record))
}

/// Removes a skill and the app's copy of it.
pub(crate) fn remove(store: &mut dyn Store, name: &str) -> Result<(), Refusal> {
    let record = record(store, name)?;
    store.remove(&format!("{KEY}{name}"))?;
    let_go(store, &record.folder);
    Ok(())
}

/// A header line as the owner is shown it, one too long for a page cut, saying so.
fn header_line(line: &str) -> String {
    let whole = coded(line);
    if whole.len() <= sdk::TEXT_BYTES_MAX {
        return whole;
    }
    let mut shown = String::new();
    for mark in line.chars() {
        let next = coded(mark.encode_utf8(&mut [0; 4]));
        if shown.len() + next.len() + hooks::CUT_HERE.len() > sdk::TEXT_BYTES_MAX {
            break;
        }
        shown.push_str(&next);
    }
    shown + hooks::CUT_HERE
}

/// The part of a skill's text that starts at a byte of it, ending between characters.
pub(crate) fn detail(store: &dyn Store, name: &str, from: u64) -> Result<Detail, Refusal> {
    let record = record(store, name)?;
    let text = skill_text(store, &record.folder)?;
    let (header, body) = header::split(&text).ok_or_else(|| refused("skill_header"))?;
    let mut start = usize::try_from(from).unwrap_or(usize::MAX).min(body.len());
    while !body.is_char_boundary(start) {
        start -= 1;
    }
    let mut end = body.len().min(start + TEXT_PART_BYTES);
    while !body.is_char_boundary(end) {
        end -= 1;
    }
    Ok(Detail {
        files: store.files(&record.folder)?,
        name: record.name,
        description: coded(&record.description),
        header: header.into_iter().map(header_line).collect(),
        text: body[start..end].into(),
        next: (end < body.len()).then_some(end as u64),
    })
}

/// The owner's skills and hooks one launch is given. Inputs: the plugin's store and the
/// launch. Output: every one that is on, and on in the launch's project.
pub(crate) fn given(store: &dyn Store, asked: &Asked<'_>) -> Result<Bundle, Refusal> {
    let skills = records(store)?
        .into_iter()
        .filter(|record| record.reaches(asked.project))
        .map(|record| Skill {
            name: record.name,
            line: record.description,
            folder: FolderId(record.folder),
        })
        .collect();
    Ok(Bundle {
        skills,
        hooks: hooks::given(store, asked)?,
        ..Bundle::default()
    })
}
