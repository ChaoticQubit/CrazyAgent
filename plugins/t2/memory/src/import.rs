use alloc::string::String;
use alloc::vec::Vec;

use sdk::Refusal;
use sdk::generated::memory::{Found, Imported, LeftOut};

use crate::notes::{self, Store};

#[cfg(test)]
mod tests;

/// The largest file read: well past a note's bound with its blank ends.
const FILE_BYTES_MAX: u64 = 8 * 1024;
const MARKDOWN: [&str; 2] = [".md", ".markdown"];

/// The files of a picked folder, as the app keeps its copy of them.
pub(crate) trait Folder {
    /// Every file by its path below the folder, with its size.
    fn files(&self) -> Result<Vec<(String, u64)>, Refusal>;
    fn bytes(&self, path: &str) -> Result<Vec<u8>, Refusal>;
}

/// Whether a path is a markdown file that no part of hides.
fn markdown(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    MARKDOWN.iter().any(|end| lower.ends_with(end)) && !path.split('/').any(|p| p.starts_with('.'))
}

/// One file as a note's words, or why it is no note.
fn words(
    folder: &dyn Folder,
    path: &str,
    size: u64,
) -> Result<Result<String, &'static str>, Refusal> {
    if size > FILE_BYTES_MAX {
        return Ok(Err("too_long"));
    }
    let Ok(text) = String::from_utf8(folder.bytes(path)?) else {
        return Ok(Err("not_text"));
    };
    Ok(
        notes::words(text.strip_prefix('\u{feff}').unwrap_or(&text)).map_err(
            |refusal| match refusal {
                Refusal::Rejected { code } if code == "memory_note_blank" => "blank",
                Refusal::Rejected { code } if code == "memory_note_too_long" => "too_long",
                _ => "hidden",
            },
        ),
    )
}

/// What importing a folder into a project does, without doing it. Inputs: the store, the
/// project and the folder. Output: the files that become notes and their words, and the
/// files left out with why; or the refusal of the project or the folder.
fn planned(
    store: &dyn Store,
    project: &str,
    folder: &dyn Folder,
) -> Result<(Imported, Vec<String>), Refusal> {
    notes::place_of(Some(project))?;
    let records = notes::records(store)?;
    let there: Vec<&str> = records
        .iter()
        .filter(|record| record.project.as_deref() == Some(project))
        .map(|record| record.text.as_str())
        .collect();
    let mut files = folder.files()?;
    files.sort();
    let mut notes = Vec::new();
    let mut texts: Vec<String> = Vec::new();
    let mut left_out = Vec::new();
    for (path, size) in files.into_iter().filter(|(path, _)| markdown(path)) {
        let why = match words(folder, &path, size)? {
            Err(why) => why,
            Ok(text) if there.contains(&text.as_str()) || texts.contains(&text) => "duplicate",
            Ok(_) if !notes::fits(records.len(), there.len(), texts.len()) => "full",
            Ok(text) => {
                notes.push(Found {
                    name: path,
                    words: text.clone(),
                });
                texts.push(text);
                continue;
            }
        };
        left_out.push(LeftOut {
            name: path,
            why: why.into(),
        });
    }
    let found = Imported { notes, left_out };
    Ok((found, texts))
}

pub(crate) fn preview(
    store: &dyn Store,
    project: &str,
    folder: &dyn Folder,
) -> Result<Imported, Refusal> {
    Ok(planned(store, project, folder)?.0)
}

/// Adds a folder's notes to a project, approved, as the preview of it says. Inputs: the
/// store, the project and the folder. Output: what was added and left out, or the refusal.
pub(crate) fn import(
    store: &mut dyn Store,
    project: &str,
    folder: &dyn Folder,
) -> Result<Imported, Refusal> {
    let (done, texts) = planned(store, project, folder)?;
    notes::add_all(store, project, texts)?;
    Ok(done)
}
