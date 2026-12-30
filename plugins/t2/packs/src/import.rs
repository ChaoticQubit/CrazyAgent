use alloc::collections::{BTreeMap, BTreeSet};
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use sdk::Refusal;
use sdk::generated::folders::{FoundFolder, FoundFolders, KeptFolder};
use sdk::generated::packs::{FoundSkill, FoundSkills, ImportedSkill, LeftSkill, WantedSkill};

use crate::header::{self, Header};
use crate::skills::{self, Store};

#[cfg(test)]
mod tests;

/// The skills of the owner's own coding tools, as the host reads them.
pub(crate) trait Tools {
    /// A part of one tool's skills, from a place on.
    fn found(&self, tool: &str, from: u32) -> Result<FoundFolders, Refusal>;
    /// Keeps the app's own copy of one of them.
    fn keep(&mut self, tool: &str, folder: &str) -> Result<KeptFolder, Refusal>;
}

/// The tools skills are looked for in, in the order they are listed.
const TOOLS: [&str; 2] = ["claude", "codex"];

/// The most skills and the most left-out folders one answer names.
const NAMED_MAX: usize = 64;

/// Why one tool's skills cannot be read at all, which hides no other tool's.
const UNREAD: [&str; 3] = ["folders_failed", "folders_too_many", "folders_unsafe"];

fn code_of(refusal: Refusal) -> Result<String, Refusal> {
    match refusal {
        Refusal::Failed { code } => Ok(code),
        other => Err(other),
    }
}

fn leave_out(found: &mut FoundSkills, tool: &str, folder: String, why: String) {
    match found.left.len() < NAMED_MAX {
        true => found.left.push(LeftSkill {
            tool: tool.into(),
            folder,
            why,
        }),
        false => found.left_more += 1,
    }
}

/// What a found folder's skill is, or why it is not offered. Inputs: the names already added,
/// the skills offered so far and the folder.
fn offered(
    taken: &BTreeSet<String>,
    found: &FoundSkills,
    folder: &FoundFolder,
) -> Result<Header, String> {
    if let Some(problem) = &folder.problem {
        return Err(problem.clone());
    }
    let read = header::read(&folder.head).map_err(|code| format!("packs_{code}"))?;
    if taken.contains(&read.name) {
        return Err("packs_skill_taken".into());
    }
    match found.skills.iter().any(|skill| skill.name == read.name) {
        true => Err("packs_skill_twice".into()),
        false => Ok(read),
    }
}

/// Looks for the skills of the owner's own tools, copying none. Output: those that can be
/// imported, one both tools have at one place once, and the others with why not.
pub(crate) fn find(store: &dyn Store, tools: &dyn Tools) -> Result<FoundSkills, Refusal> {
    let added = skills::records(store)?.into_iter();
    let taken: BTreeSet<String> = added.map(|record| record.name).collect();
    let mut found = FoundSkills {
        skills: Vec::new(),
        more: 0,
        left: Vec::new(),
        left_more: 0,
    };
    let mut seen: BTreeMap<String, Option<usize>> = BTreeMap::new();
    for tool in TOOLS {
        let mut from = Some(0);
        while let Some(at) = from {
            let part = match tools.found(tool, at) {
                Ok(part) => part,
                Err(refusal) => {
                    let code = code_of(refusal)?;
                    if !UNREAD.contains(&code.as_str()) {
                        return Err(Refusal::Failed { code });
                    }
                    leave_out(&mut found, tool, String::new(), code);
                    break;
                }
            };
            for folder in part.folders {
                if let Some(first) = seen.get(&folder.same).filter(|_| !folder.same.is_empty()) {
                    if let Some(at) = first {
                        found.skills[*at].tools.push(tool.into());
                    }
                    continue;
                }
                let verdict = offered(&taken, &found, &folder);
                let fits = found.skills.len() < NAMED_MAX;
                let place = (verdict.is_ok() && fits).then_some(found.skills.len());
                seen.insert(folder.same, place);
                match verdict {
                    Err(why) => leave_out(&mut found, tool, folder.folder, why),
                    Ok(_) if !fits => found.more += 1,
                    Ok(read) => found.skills.push(FoundSkill {
                        tools: vec![tool.into()],
                        folder: folder.folder,
                        name: read.name,
                        description: read.description,
                    }),
                }
            }
            from = part.next.filter(|next| *next > at);
        }
    }
    Ok(found)
}

/// Keeps a copy of one skill and adds it. Output: the paths that are not in the copy and how
/// many there are, or the refusal.
fn one(
    store: &mut dyn Store,
    tools: &mut dyn Tools,
    project: Option<&str>,
    skill: &WantedSkill,
) -> Result<(Vec<String>, u32), Refusal> {
    let kept = tools.keep(&skill.tool, &skill.folder)?;
    let shown = (skill.name.as_str(), skill.description.as_str());
    skills::add_shown(store, project.map(String::from), &kept.id, Some(shown))?;
    Ok((kept.left_out, kept.left_out_count))
}

/// Adds the skills the owner confirmed, for every project or one. One whose copy has another
/// name or description than was shown is not added. Output: what became of each, in order.
pub(crate) fn import(
    store: &mut dyn Store,
    tools: &mut dyn Tools,
    project: Option<&str>,
    wanted: &[WantedSkill],
) -> Result<Vec<ImportedSkill>, Refusal> {
    let mut done = Vec::new();
    for skill in wanted {
        let ((left_out, left_out_count), problem) = match one(store, tools, project, skill) {
            Ok(left) => (left, None),
            Err(refusal) => ((Vec::new(), 0), Some(code_of(refusal)?)),
        };
        done.push(ImportedSkill {
            name: skill.name.clone(),
            problem,
            left_out,
            left_out_count,
        });
    }
    Ok(done)
}
