use std::ffi::OsStr;
use std::io::Read;
use std::path::Path;

use rusqlite::{Connection, OptionalExtension};

use crate::embedding::valid_name;
use crate::manifest::{self, MANIFEST_BYTES_MAX, Manifest};
use crate::problem::Problem;
use crate::registry::folder::os::{self, Dir, Kind};
use crate::registry::folder::remove_tree_within;
use crate::registry::{MANIFEST_FILE, TREE_DEPTH_MAX, code_key};
use crate::store_log::{Event, in_capture, record};

/// The private folder of the engine root that holds every approved code plugin's copy.
pub const CODE_FOLDER: &str = "plugin-code";
/// The most bytes of one copied code plugin file.
pub const CODE_FILE_BYTES_MAX: u64 = 16 * 1024 * 1024;
/// The most bytes of one code plugin's copy, its `plugin.toml` included.
pub const CODE_BYTES_MAX: u64 = 64 * 1024 * 1024;
/// The name prefix of a copy being written, never loaded.
const STAGING: &str = ".staging-";
/// The name prefix of a copy being replaced, never loaded.
const RETIRED: &str = ".retired-";
/// The most entries one level of a copy holds: every listed file and the `plugin.toml`.
const COPY_ENTRIES_MAX: usize = manifest::FILES_MAX + 1;

/// Deletes one copy folder of the store, held to a copy's entry bound. Inputs: the store
/// folder and the name. Output: Ok, or `plugin_code_store_unavailable`.
fn remove_copy(store: &Dir, name: &str) -> Result<(), Problem> {
    remove_tree_within(store, name, COPY_ENTRIES_MAX).map_err(|_| unavailable())
}

/// The byte bounds a copy is held to: one file and the whole copy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bounds {
    pub file: u64,
    pub total: u64,
}

const BOUNDS: Bounds = Bounds {
    file: CODE_FILE_BYTES_MAX,
    total: CODE_BYTES_MAX,
};

/// What an approval recorded: the plugin and the SHA-256 of its whole copy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Approved {
    pub plugin: String,
    pub sha256: String,
}

/// An approved copy as a load read it: its manifest, the SHA-256 it matched and the bytes
/// of its module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Copy {
    pub manifest: Manifest,
    pub sha256: String,
    pub module: Vec<u8>,
}

fn problem(code: &'static str) -> Problem {
    Problem::new(code, None, None)
}

fn unsafe_file() -> Problem {
    problem("plugin_code_file_unsafe")
}

fn unavailable() -> Problem {
    problem("plugin_code_store_unavailable")
}

/// The line one file adds to the text a copy's SHA-256 is taken over: the file's SHA-256,
/// its length and its path. Inputs: the path and the bytes. Output: the line.
fn line(path: &str, bytes: &[u8]) -> String {
    assert!(
        !path.contains([' ', '\n']),
        "a hashed path holds no space or line break"
    );
    format!("{} {} {path}\n", kernel_common::hash(bytes), bytes.len())
}

/// The SHA-256 of a whole copy: one [`line`] per file, `plugin.toml` first, then the
/// listed files in manifest order. Input: the (path, bytes) pairs in that order. Output:
/// the hash.
#[cfg(test)]
pub(crate) fn bundle_sha(files: &[(&str, &[u8])]) -> String {
    let text: String = files
        .iter()
        .map(|(path, bytes)| line(path, bytes))
        .collect();
    kernel_common::hash(text.as_bytes())
}

/// Reads a code plugin's `plugin.toml` text. Input: the bytes. Output: the manifest, its
/// own refusal, or `plugin_manifest_invalid` at `kind` for a plugin with no code or an id
/// the store cannot name.
fn code_manifest(bytes: &[u8]) -> Result<Manifest, Problem> {
    let text = std::str::from_utf8(bytes)
        .map_err(|_| Problem::new("plugin_manifest_invalid", Some(1), None))?;
    let manifest = manifest::parse(text)
        .map_err(|refused| Problem::new(refused.code, u32::try_from(refused.line).ok(), None))?;
    if manifest.code.is_none() {
        return Err(Problem::new("plugin_manifest_invalid", None, Some("kind")));
    }
    if !valid_name(&manifest.plugin) {
        return Err(Problem::new("plugin_id_invalid", None, Some("plugin")));
    }
    Ok(manifest)
}

/// Reads one file of a held folder without following a link, at most `max` bytes. A file
/// with another name, which may sit anywhere on the volume, is refused. Inputs: the
/// folder, the name, whether it must be owned and the bound. Output: the bytes,
/// `plugin_code_file_missing`, `plugin_code_file_unsafe` or `plugin_code_too_large`.
fn read_file(folder: &Dir, name: &str, owned: bool, max: u64) -> Result<Vec<u8>, Problem> {
    let file = os::open_file(folder, OsStr::new(name), owned)
        .map_err(|()| unsafe_file())?
        .ok_or_else(|| problem("plugin_code_file_missing"))?;
    if os::links(&file).map_err(|()| unsafe_file())? != 1 {
        return Err(unsafe_file());
    }
    let mut bytes = Vec::new();
    file.take(max + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| unsafe_file())?;
    if bytes.len() as u64 > max {
        return Err(problem("plugin_code_too_large"));
    }
    Ok(bytes)
}

/// Reads one listed path below a held folder, opening each folder on the way without
/// following a link. Inputs: the folder, the path, whether it must be owned and the bound.
/// Output: the bytes, or the refusal of [`read_file`].
fn read_path(folder: &Dir, path: &str, owned: bool, max: u64) -> Result<Vec<u8>, Problem> {
    let mut parts: Vec<&str> = path.split('/').collect();
    let name = parts.pop().expect("a listed path names a file");
    let mut held: Option<Dir> = None;
    for part in parts {
        let next = os::open_folder(held.as_ref().unwrap_or(folder), OsStr::new(part), owned)
            .map_err(|()| unsafe_file())?;
        held = Some(next);
    }
    read_file(held.as_ref().unwrap_or(folder), name, owned, max)
}

/// Writes one listed path below the staged copy, making each folder on the way. Inputs:
/// the staged folder, the path and the bytes. Output: Ok, or
/// `plugin_code_store_unavailable`.
fn write_path(staged: &Dir, path: &str, bytes: &[u8]) -> Result<(), Problem> {
    let mut parts: Vec<&str> = path.split('/').collect();
    let name = parts.pop().expect("a listed path names a file");
    let mut held: Option<Dir> = None;
    for part in parts {
        let here = held.as_ref().unwrap_or(staged);
        match os::kind(here, OsStr::new(part)).map_err(|()| unavailable())? {
            None => {
                os::make_folder(here, OsStr::new(part)).map_err(|()| unavailable())?;
                os::sync(here).map_err(|()| unavailable())?;
            }
            Some(Kind::Folder) => {}
            Some(Kind::Other) => return Err(unavailable()),
        }
        let next = os::open_folder(here, OsStr::new(part), true).map_err(|()| unavailable())?;
        held = Some(next);
    }
    os::create_file(held.as_ref().unwrap_or(staged), OsStr::new(name), bytes)
        .map_err(|()| unavailable())
}

/// Opens the private code store folder. Inputs: the engine root and whether to create it.
/// Output: the held folder, none when missing, or `plugin_code_store_unavailable`.
fn open_store(root: &Path, create: bool) -> Result<Option<Dir>, Problem> {
    os::open_private(root, CODE_FOLDER, create).map_err(|_| unavailable())
}

/// Settles a plugin's copies left by a run that stopped part way: a retired copy with no
/// copy in place goes back under the plugin's name, since it is the approved one, and any
/// other staged or retired copy is deleted. Inputs: the store folder and the plugin.
/// Output: Ok, or `plugin_code_store_unavailable`.
fn sweep(store: &Dir, plugin: &str) -> Result<(), Problem> {
    let retired = format!("{RETIRED}{plugin}");
    let kind = |name: &str| os::kind(store, OsStr::new(name)).map_err(|()| unavailable());
    if kind(plugin)?.is_none() && kind(&retired)? == Some(Kind::Folder) {
        os::rename(store, OsStr::new(&retired), OsStr::new(plugin)).map_err(|()| unavailable())?;
        os::sync(store).map_err(|()| unavailable())?;
    }
    for name in [format!("{STAGING}{plugin}"), retired] {
        match kind(&name)? {
            None => {}
            Some(Kind::Folder) => remove_copy(store, &name)?,
            Some(Kind::Other) => {
                os::unlink(store, OsStr::new(&name)).map_err(|()| unavailable())?;
            }
        }
    }
    Ok(())
}

/// Approves a code plugin's exact bytes: copies its `plugin.toml` and every listed file
/// from the source folder into the engine's private store, never following a link, hashes
/// the copy and records `AppPluginCodeApproved`. Inputs: the store connection inside the
/// engine's capture, the engine root, the source folder and the approval time. Output: the
/// approval, or the problem.
pub fn approve(
    db: &Connection,
    root: &Path,
    source: &Path,
    approved_ms: u64,
) -> Result<Approved, Problem> {
    approve_within(db, root, source, approved_ms, BOUNDS)
}

/// [`approve`] with the byte bounds given. Inputs: as [`approve`], and the bounds. Output:
/// as [`approve`].
pub(crate) fn approve_within(
    db: &Connection,
    root: &Path,
    source: &Path,
    approved_ms: u64,
    bounds: Bounds,
) -> Result<Approved, Problem> {
    in_capture(db).map_err(|_| unavailable())?;
    let folder = os::open_picked(source).map_err(|()| unsafe_file())?;
    let manifest_bytes = read_file(&folder, MANIFEST_FILE, false, MANIFEST_BYTES_MAX as u64)?;
    let manifest = code_manifest(&manifest_bytes)?;
    let code = manifest
        .code
        .as_ref()
        .expect("a code manifest holds its code");
    if code
        .files
        .iter()
        .any(|path| path.split('/').count() > TREE_DEPTH_MAX)
    {
        return Err(Problem::new("plugin_manifest_invalid", None, Some("files")));
    }
    let plugin = manifest.plugin.clone();
    let store = open_store(root, true)?.ok_or_else(unavailable)?;
    sweep(&store, &plugin)?;
    let staging = format!("{STAGING}{plugin}");
    os::make_folder(&store, OsStr::new(&staging)).map_err(|()| unavailable())?;
    let staged = os::open_folder(&store, OsStr::new(&staging), true).map_err(|()| unavailable());
    let copied = staged.and_then(|staged| {
        let mut text = line(MANIFEST_FILE, &manifest_bytes);
        let mut total = manifest_bytes.len() as u64;
        os::create_file(&staged, OsStr::new(MANIFEST_FILE), &manifest_bytes)
            .map_err(|()| unavailable())?;
        for path in &code.files {
            let bytes = read_path(&folder, path, false, bounds.file)?;
            total += bytes.len() as u64;
            if total > bounds.total {
                return Err(problem("plugin_code_too_large"));
            }
            write_path(&staged, path, &bytes)?;
            text.push_str(&line(path, &bytes));
        }
        os::sync(&staged).map_err(|()| unavailable())?;
        Ok(kernel_common::hash(text.as_bytes()))
    });
    let sha256 = match copied {
        Ok(sha256) => sha256,
        Err(refused) => {
            let _ = remove_copy(&store, &staging);
            return Err(refused);
        }
    };
    let approval = Event::CodeApproved {
        plugin: plugin.clone(),
        sha256: sha256.clone(),
        approved_ms,
    };
    if record(db, approval).is_err() {
        let _ = remove_copy(&store, &staging);
        return Err(unavailable());
    }
    swap(&store, &plugin, &staging)?;
    Ok(Approved { plugin, sha256 })
}

/// Puts a staged copy in place of the plugin's copy: the old copy moves to its retired
/// name first and back when the staged one cannot take its place, then the retired one is
/// deleted, or left for the next sweep. The retired copy goes before the engine commits, so
/// a rollback leaves the new copy under the old approval, which a load refuses as changed
/// until the plugin is approved again. Inputs: the store folder, the plugin and the staged
/// name. Output: Ok, or `plugin_code_store_unavailable`.
fn swap(store: &Dir, plugin: &str, staging: &str) -> Result<(), Problem> {
    let retired = format!("{RETIRED}{plugin}");
    let had = os::kind(store, OsStr::new(plugin))
        .map_err(|()| unavailable())?
        .is_some();
    if had {
        os::rename(store, OsStr::new(plugin), OsStr::new(&retired)).map_err(|()| unavailable())?;
    }
    if os::rename(store, OsStr::new(staging), OsStr::new(plugin)).is_err() {
        if had {
            let _ = os::rename(store, OsStr::new(&retired), OsStr::new(plugin));
        }
        return Err(unavailable());
    }
    if had {
        let _ = remove_copy(store, &retired);
    }
    os::sync(store).map_err(|()| unavailable())
}

/// Reads a plugin's approved copy and only that copy, never its source: every file through
/// held folders without following a link, the whole copy hashed again and matched against
/// the approval. Inputs: the store connection, the engine root and the plugin. Output: the
/// copy, `plugin_code_needs_approval` with no approval, `plugin_code_changed` when the
/// copy is gone, linked, past its bounds or differs, or `plugin_code_store_unavailable`.
pub fn load(db: &Connection, root: &Path, plugin: &str) -> Result<Copy, Problem> {
    load_within(db, root, plugin, BOUNDS)
}

/// [`load`] with the byte bounds given: no file is read past what the whole copy may still
/// hold. Inputs: as [`load`], and the bounds. Output: as [`load`].
pub(crate) fn load_within(
    db: &Connection,
    root: &Path,
    plugin: &str,
    bounds: Bounds,
) -> Result<Copy, Problem> {
    if !valid_name(plugin) {
        return Err(problem("plugin_code_needs_approval"));
    }
    let approved: Option<String> = db
        .query_row(
            "SELECT sha256 FROM app_plugin_trust WHERE name=?1",
            [code_key(plugin)],
            |row| row.get(0),
        )
        .optional()
        .map_err(|_| unavailable())?;
    let approved = approved.ok_or_else(|| problem("plugin_code_needs_approval"))?;
    let changed = || problem("plugin_code_changed");
    let store = open_store(root, false)?.ok_or_else(changed)?;
    sweep(&store, plugin)?;
    let copy = os::open_folder(&store, OsStr::new(plugin), true).map_err(|()| changed())?;
    let manifest_bytes =
        read_file(&copy, MANIFEST_FILE, true, MANIFEST_BYTES_MAX as u64).map_err(|_| changed())?;
    let manifest = code_manifest(&manifest_bytes).map_err(|_| changed())?;
    if manifest.plugin != plugin {
        return Err(changed());
    }
    let code = manifest
        .code
        .as_ref()
        .expect("a code manifest holds its code");
    assert!(code.files.contains(&code.module));
    let mut text = line(MANIFEST_FILE, &manifest_bytes);
    let mut total = manifest_bytes.len() as u64;
    let mut module: Option<Vec<u8>> = None;
    for path in &code.files {
        let left = bounds.total.checked_sub(total).ok_or_else(changed)?;
        let bytes = read_path(&copy, path, true, bounds.file.min(left)).map_err(|_| changed())?;
        total += bytes.len() as u64;
        assert!(total <= bounds.total);
        text.push_str(&line(path, &bytes));
        if *path == code.module {
            module = Some(bytes);
        }
    }
    let module = module.expect("the module is one of the listed files read");
    let sha256 = kernel_common::hash(text.as_bytes());
    if sha256 != approved {
        return Err(changed());
    }
    Ok(Copy {
        manifest,
        sha256,
        module,
    })
}
