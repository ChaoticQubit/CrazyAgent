use alloc::collections::{BTreeMap, BTreeSet};
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use sdk::Refusal;
use sdk::generated::folders::{FoundFolder, FoundFolders, KeptFolder};
use sdk::generated::packs::{FoundSkill, FoundSkills, ImportedSkill, LeftSkill, WantedSkill};
use sdk::text::coded;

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

/// The most bytes the skills of one answer take when all are sent back to be imported. One
/// message to the host holds 64 KiB, its own frame included.
const SENT_BYTES_MAX: usize = 60_000;

/// The bytes one sent skill takes beside its texts.
const SENT_FRAME_BYTES: usize = 64;

/// Why one tool's skills cannot be read at all, which hides no other tool's.
const UNREAD: [&str; 3] = ["folders_failed", "folders_too_many", "folders_unsafe"];

/// The bytes a skill takes in the message that imports it, its quotes and backslashes
/// escaped.
fn sent_bytes(folder: &str, read: &Header) -> usize {
    let texts = [folder, read.name.as_str(), read.description.as_str()].into_iter();
    let texts = texts.map(|text| text.len() + text.matches(['"', '\\']).count());
    SENT_FRAME_BYTES + texts.sum::<usize>()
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

/// What a found folder's skill is, its description as the owner is shown it, or why it is not
/// offered. Inputs: the names already added, the skills offered so far and the folder.
fn offered(
    taken: &BTreeSet<String>,
    found: &FoundSkills,
    folder: &FoundFolder,
) -> Result<Header, String> {
    if let Some(problem) = &folder.problem {
        return Err(problem.clone());
    }
    let read = header::read(&folder.head).map_err(|code| format!("packs_{code}"))?;
    let read = Header {
        description: coded(&read.description),
        ..read
    };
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
    let mut sent = 0;
    let mut seen: BTreeMap<String, Option<usize>> = BTreeMap::new();
    for tool in TOOLS {
        let mut from = Some(0);
        while let Some(at) = from {
            let part = match tools.found(tool, at) {
                Ok(part) => part,
                Err(refusal) => {
                    let Refusal::Failed { code } = &refusal else {
                        return Err(refusal);
                    };
                    if !UNREAD.contains(&code.as_str()) {
                        return Err(refusal);
                    }
                    leave_out(&mut found, tool, String::new(), code.clone());
                    break;
                }
            };
            for folder in part.folders {
                if let Some(first) = seen.get(&folder.same).filter(|_| !folder.same.is_empty()) {
                    let row = first.map(|at| &mut found.skills[at].tools);
                    if let Some(tools) = row.filter(|tools| !tools.iter().any(|had| had == tool)) {
                        tools.push(tool.into());
                    }
                    continue;
                }
                let verdict = offered(&taken, &found, &folder);
                let bytes = verdict
                    .as_ref()
                    .map_or(0, |read| sent_bytes(&folder.folder, read));
                let fits = found.skills.len() < NAMED_MAX && sent + bytes <= SENT_BYTES_MAX;
                let place = (verdict.is_ok() && fits).then_some(found.skills.len());
                if folder.problem.as_deref() != Some("folders_name") {
                    seen.insert(folder.same, place);
                }
                match verdict {
                    Err(why) => leave_out(&mut found, tool, folder.folder, why),
                    Ok(_) if !fits => found.more += 1,
                    Ok(read) => {
                        sent += bytes;
                        found.skills.push(FoundSkill {
                            tools: vec![tool.into()],
                            folder: folder.folder,
                            name: read.name,
                            description: read.description,
                        });
                    }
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
/// name or description than was shown is not added, and one refused stops no other. Output:
/// what became of each, in order.
pub(crate) fn import(
    store: &mut dyn Store,
    tools: &mut dyn Tools,
    project: Option<&str>,
    wanted: &[WantedSkill],
) -> Vec<ImportedSkill> {
    let mut done = Vec::new();
    for skill in wanted {
        let ((left_out, left_out_count), problem) = match one(store, tools, project, skill) {
            Ok(left) => (left, None),
            Err(Refusal::Failed { code } | Refusal::Rejected { code }) => {
                ((Vec::new(), 0), Some(code))
            }
            Err(_) => ((Vec::new(), 0), Some("packs_skill_failed".into())),
        };
        done.push(ImportedSkill {
            name: skill.name.clone(),
            problem,
            left_out,
            left_out_count,
        });
    }
    done
}
