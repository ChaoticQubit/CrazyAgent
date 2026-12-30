use alloc::collections::{BTreeMap, BTreeSet};
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use sdk::Refusal;
use sdk::generated::folders::{FoundFolder, FoundFolders, KeptFolder, LookedFolder};
use sdk::generated::packs::{
    FoundSkill, FoundSkills, ImportedSkill, LeftSkill, LookedSkill, WantedSkill,
};
use sdk::text::coded;

use crate::header::{self, Header};
use crate::skills::{self, Added, Record, Store};

#[cfg(test)]
mod tests;

/// The skills of the owner's own coding tools, as the host reads them.
pub(crate) trait Tools {
    /// A part of one tool's skills, from a place on.
    fn found(&self, tool: &str, from: u32) -> Result<FoundFolders, Refusal>;
    /// What a copy of one of them would hold and where it lies, copying nothing.
    fn look(&self, tool: &str, folder: &str) -> Result<LookedFolder, Refusal>;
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

/// The bytes one sent skill takes beside its texts: the names of its fields, its tool, the
/// digest of its files and its empty reason, with a backslash before each quote.
const SENT_FRAME_BYTES: usize = 169;

/// Why one tool's skills cannot be read at all, which hides no other tool's.
const UNREAD: [&str; 3] = ["folders_failed", "folders_too_many", "folders_unsafe"];

/// The bytes a skill takes in the message that imports it. Its quotes and backslashes are
/// escaped twice there, once in the call's input and once more as the message holds that.
fn sent_bytes(folder: &str, read: &Header) -> usize {
    let texts = [folder, read.name.as_str(), read.description.as_str()].into_iter();
    let texts = texts.map(|text| text.len() + 3 * text.matches(['"', '\\']).count());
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

/// The code of a refusal of one skill.
fn code_of(refusal: Refusal) -> String {
    match refusal {
        Refusal::Failed { code } | Refusal::Rejected { code } => code,
        _ => "packs_skill_failed".into(),
    }
}

/// Looks at the skills the owner picked, copying none. Output: for each, in order, the digest of
/// all a copy would hold and the place a link leads to, or why it cannot be read.
pub(crate) fn look(tools: &dyn Tools, wanted: &[WantedSkill]) -> Vec<LookedSkill> {
    let looked = wanted
        .iter()
        .map(|skill| tools.look(&skill.tool, &skill.folder));
    looked
        .map(|seen| match seen {
            Ok(seen) => LookedSkill {
                digest: Some(seen.digest),
                place: seen.place,
                problem: None,
            },
            Err(refusal) => LookedSkill {
                digest: None,
                place: None,
                problem: Some(code_of(refusal)),
            },
        })
        .collect()
}

/// A skill the owner confirmed once its copy was made and checked, not yet added.
pub struct Copied {
    name: String,
    /// The id of the copy, none when none was made.
    folder: Option<String>,
    left_out: Vec<String>,
    left_out_count: u32,
    /// What the copy adds, or the code of why it may not.
    record: Result<Record, String>,
}

/// Copies the skills the owner confirmed and checks each copy, reading and writing nothing of
/// what is added. One whose copy has another name or description than was shown, or another
/// digest than was looked at, may not be added, and one with no digest is not copied and keeps
/// the reason its look gave. Output: what became of each, in order.
pub(crate) fn copy(
    store: &dyn Store,
    tools: &mut dyn Tools,
    wanted: &[WantedSkill],
) -> Vec<Copied> {
    let one = |skill: &WantedSkill| {
        let nothing = |refusal| Copied {
            name: skill.name.clone(),
            folder: None,
            left_out: Vec::new(),
            left_out_count: 0,
            record: Err(code_of(refusal)),
        };
        let Some(seen) = &skill.digest else {
            return nothing(match &skill.problem {
                Some(code) => Refusal::Failed { code: code.clone() },
                None => skills::refused("skill_unlooked"),
            });
        };
        let kept = match tools.keep(&skill.tool, &skill.folder) {
            Ok(kept) => kept,
            Err(refusal) => return nothing(refusal),
        };
        let shown = (skill.name.as_str(), skill.description.as_str());
        let record = match *seen == kept.id {
            true => skills::content(store, &kept.id, Some(shown)),
            false => Err(skills::refused("skill_differs")),
        };
        Copied {
            name: skill.name.clone(),
            folder: Some(kept.id),
            left_out: kept.left_out,
            left_out_count: kept.left_out_count,
            record: record.map_err(code_of),
        }
    };
    wanted.iter().map(one).collect()
}

/// Adds the skills whose copies may be, for every project or one. One refused stops no other,
/// and its copy is deleted unless something else holds it. Output: what became of each, in
/// order.
pub(crate) fn add(
    store: &mut dyn Store,
    project: Option<&str>,
    copied: Vec<Copied>,
) -> Result<Vec<ImportedSkill>, Refusal> {
    let mut added = Added::read(store)?;
    let mut done = Vec::new();
    let mut unwanted = Vec::new();
    for one in copied {
        let put = one
            .record
            .and_then(|record| added.put(store, project, record).map_err(code_of));
        let fine = put.is_ok();
        if !fine {
            unwanted.extend(one.folder);
        }
        done.push(ImportedSkill {
            name: one.name,
            problem: put.err(),
            left_out: if fine { one.left_out } else { Vec::new() },
            left_out_count: if fine { one.left_out_count } else { 0 },
        });
    }
    if !unwanted.is_empty()
        && let Ok(held) = skills::held(store)
    {
        for folder in unwanted.iter().filter(|folder| !held.contains(*folder)) {
            let _ = store.drop_folder(folder);
        }
    }
    Ok(done)
}
