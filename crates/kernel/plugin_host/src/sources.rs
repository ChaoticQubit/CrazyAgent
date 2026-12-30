use std::ffi::OsStr;
use std::io::Read;
use std::path::Path;
use std::sync::{Mutex, MutexGuard, PoisonError};

use rusqlite::{Connection, OptionalExtension};

use crate::Refused;
use crate::embedding::valid_name;
use crate::generated::permissions::PERMISSIONS;
use crate::grants::tier_word;
use crate::manifest::{self, MANIFEST_BYTES_MAX, Manifest, OUTSIDE_REVISION, Ui};
use crate::problem::Problem;
use crate::registry::folder::os::{self, Dir, Kind};
use crate::registry::folder::remove_tree;
use crate::registry::{self, CODE_KEY_PREFIX, MANIFEST_FILE, NAME_SHARED, code_key};
use crate::store::{refused, sqlite};
use crate::store_log::{Event, in_capture, record, valid_sha};

/// The private folder of the engine root that holds the app's own copy of every plugin added
/// from a folder: each approved copy under `<plugin>.<sha256>`, so the approval in the store
/// alone decides which copy runs, and the one copy waiting for the owner's answer.
pub const CODE_FOLDER: &str = "plugin-code";
/// The most bytes of one plugin's page module.
pub const MODULE_BYTES_MAX: u64 = 1024 * 1024;
/// The most plugins added from a folder that are approved at once.
pub const APPROVED_MAX: usize = 64;
/// The name of the copy being written, never read.
const STAGING: &str = ".staging";
/// The name of the one copy waiting for the owner's answer, never run.
const WAITING: &str = ".waiting";
/// The name a copy keeps its page module under, whatever path the manifest lists.
const PAGE_FILE: &str = "page.js";
/// The most copies one pass over the store folder collects before it deletes them.
const DROPPED_AT_ONCE: usize = 64;
/// The start of every name the app keeps for itself.
const APP_PREFIX: &str = "crazyagent";
/// The ids the app keeps for itself beside those of its bundled plugins.
const APP_IDS: [&str; 2] = ["host", "questions"];

/// What an approval recorded: the plugin and the SHA-256 of its whole copy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Approved {
    pub plugin: String,
    pub sha256: String,
}

/// One copy as it was read: its manifest, the bytes of its `plugin.toml` and of its module,
/// and the SHA-256 over both.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Copy {
    pub manifest: Manifest,
    pub text: Vec<u8>,
    pub module: Vec<u8>,
    pub sha256: String,
}

/// How a reviewed file stands against the approved copy; every file is added when there is no
/// approved copy that still reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum FileChange {
    Added,
    Changed,
    Same,
}

/// One file of a reviewed plugin: the path its manifest lists, its size, its SHA-256 and how
/// it stands against the approved copy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewFile {
    pub path: String,
    pub bytes: u64,
    pub sha256: String,
    pub change: FileChange,
}

/// One permission a reviewed plugin asks for: its name, the highest tier among the
/// capabilities it opens, and whether it has grown: the approved copy did not hold it, or was
/// approved under an older revision of the outside list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewPermission {
    pub name: String,
    pub tier: String,
    pub added: bool,
}

/// Everything the owner would approve, read from the app's own copy: what the plugin is, the
/// folder it came from, whether it replaces an approved one and which version that was, every
/// file and permission with what is new or changed first, the files that went, and the SHA-256
/// an approval must name, which covers every byte of every file listed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Review {
    pub plugin: String,
    pub kind: String,
    pub tier: String,
    pub version: i64,
    pub source: String,
    pub sha256: String,
    pub replaces: bool,
    pub approved_version: Option<i64>,
    pub files: Vec<ReviewFile>,
    pub removed_files: Vec<String>,
    pub permissions: Vec<ReviewPermission>,
}

static FILES: Mutex<()> = Mutex::new(());

/// Holds the copies for one change at a time, so a new pick never takes the place of the copy
/// an approval is reading. Output: the hold.
fn hold() -> MutexGuard<'static, ()> {
    FILES.lock().unwrap_or_else(PoisonError::into_inner)
}

fn problem(code: &'static str) -> Problem {
    Problem::new(code, None, None)
}

fn unavailable() -> Problem {
    problem("plugin_code_store_unavailable")
}

fn restated(refusal: Refused) -> Problem {
    problem(refusal.code)
}

/// The line one file adds to the text a copy's SHA-256 is taken over. Inputs: the file's
/// SHA-256, its length and its path. Output: the line.
fn line(sha256: &str, bytes: u64, path: &str) -> String {
    assert!(
        !path.contains([' ', '\n']),
        "a hashed path holds no space or line break"
    );
    format!("{sha256} {bytes} {path}\n")
}

/// The SHA-256 of a whole copy: one [`line`] per file, `plugin.toml` first, then the module.
/// Input: the (path, bytes) pairs in that order. Output: the hash.
pub(crate) fn bundle_sha(files: &[(&str, &[u8])]) -> String {
    let text: String = files
        .iter()
        .map(|(path, bytes)| line(&kernel_common::hash(bytes), bytes.len() as u64, path))
        .collect();
    kernel_common::hash(text.as_bytes())
}

/// Whether a character shows nothing, reorders what stands around it, or breaks a line where a
/// reader sees none, the rule for every text a review takes in: a control but a tab and a line
/// feed; a Unicode default ignorable code point, which holds the soft hyphen, fillers,
/// zero-width and direction marks, variation selectors and shorthand, music and tag controls;
/// a line or paragraph separator; an interlinear annotation mark; and a code point drawn blank
/// or as nothing without being ignorable, which are the blank braille pattern, the object
/// replacement mark, the Egyptian hieroglyph format controls and blanks, the Khitan filler and
/// the null notehead. Input: the character. Output: the answer.
fn hides(mark: char) -> bool {
    (mark.is_control() && mark != '\n' && mark != '\t')
        || matches!(
            mark,
            '\u{00AD}'
                | '\u{034F}'
                | '\u{061C}'
                | '\u{115F}'
                | '\u{1160}'
                | '\u{17B4}'
                | '\u{17B5}'
                | '\u{180B}'..='\u{180F}'
                | '\u{200B}'..='\u{200F}'
                | '\u{2028}'..='\u{202E}'
                | '\u{2060}'..='\u{206F}'
                | '\u{2800}'
                | '\u{3164}'
                | '\u{FE00}'..='\u{FE0F}'
                | '\u{FEFF}'
                | '\u{FFA0}'
                | '\u{FFF0}'..='\u{FFFC}'
                | '\u{13430}'..='\u{13442}'
                | '\u{16FE4}'
                | '\u{1BCA0}'..='\u{1BCA3}'
                | '\u{1D159}'
                | '\u{1D173}'..='\u{1D17A}'
                | '\u{E0000}'..='\u{E0FFF}'
        )
}

/// Reads one file's bytes as text that shows all it holds; a carriage return counts only as
/// part of a line end. Inputs: the bytes and the file they are from. Output: the text, or
/// `plugin_code_hidden_text` naming the file.
fn shown<'t>(bytes: &'t [u8], file: &str) -> Result<&'t str, Problem> {
    let hidden = || Problem::new("plugin_code_hidden_text", None, Some(file));
    let text = std::str::from_utf8(bytes).map_err(|_| hidden())?;
    let mut marks = text.chars().peekable();
    while let Some(mark) = marks.next() {
        let line_end = mark == '\r' && marks.peek() == Some(&'\n');
        if hides(mark) && !line_end {
            return Err(hidden());
        }
    }
    Ok(text)
}

/// Whether a character stands in a block Unicode gives to right-to-left scripts, whose
/// letters, digits and marks reorder the text around them on screen. Input: the character.
/// Output: the answer.
fn right_to_left(mark: char) -> bool {
    matches!(
        mark,
        '\u{0590}'..='\u{08FF}'
            | '\u{FB1D}'..='\u{FDFF}'
            | '\u{FE70}'..='\u{FEFF}'
            | '\u{10800}'..='\u{10FFF}'
            | '\u{1E800}'..='\u{1EFFF}'
    )
}

/// The picked folder as a review names it, one line read left to right with U+0020 as its
/// only space. Input: the path. Output: its text, or `plugin_code_hidden_text` for one that is
/// not UTF-8 or holds a character that does not show, a control, any other space or a
/// right-to-left character.
fn shown_folder(source: &Path) -> Result<String, Problem> {
    let misleads = |mark: char| {
        mark.is_control()
            || hides(mark)
            || right_to_left(mark)
            || (mark.is_whitespace() && mark != ' ')
    };
    source
        .to_str()
        .filter(|path| !path.chars().any(misleads))
        .map(str::to_owned)
        .ok_or_else(|| Problem::new("plugin_code_hidden_text", None, Some("folder")))
}

/// Reads a page plugin's `plugin.toml`. Input: the bytes. Output: the manifest, its own
/// refusal, `plugin_code_hidden_text`, `plugin_id_invalid` for an id the store cannot name, or
/// the refusal of a plugin no folder may bring.
fn page_manifest(bytes: &[u8]) -> Result<Manifest, Problem> {
    let text = shown(bytes, MANIFEST_FILE)?;
    let manifest = manifest::parse(text)
        .map_err(|refused| Problem::new(refused.code, u32::try_from(refused.line).ok(), None))?;
    if !valid_name(&manifest.plugin) {
        return Err(Problem::new("plugin_id_invalid", None, Some("plugin")));
    }
    if manifest.ui.is_none() {
        return Err(Problem::new("plugin_outside_kind", None, Some("kind")));
    }
    Ok(manifest)
}

fn page(manifest: &Manifest) -> &Ui {
    manifest
        .ui
        .as_ref()
        .expect("a page manifest holds its module")
}

/// Whether a plugin may come from outside the app as the app stands now: what
/// [`manifest::check_outside`] allows, under a name the app does not hold itself: none of a
/// bundled plugin, none of [`APP_IDS`] and none starting with [`APP_PREFIX`]. Input: the
/// manifest. Output: Ok, or the refusal.
fn allowed(manifest: &Manifest) -> Result<(), Problem> {
    let plugin = manifest.plugin.as_str();
    if registry::name_taken(plugin) || APP_IDS.contains(&plugin) || plugin.starts_with(APP_PREFIX) {
        return Err(Problem::new("plugin_outside_name", None, Some("plugin")));
    }
    manifest::check_outside(manifest).map_err(|(code, key)| Problem::new(code, None, Some(key)))
}

/// Whether a plugin may be approved next to what the owner added already: [`allowed`], no
/// other added plugin holds its name, and one more fits under [`APPROVED_MAX`]. Inputs: the
/// store connection, the engine root and the manifest. Output: Ok, or the refusal.
fn admit(db: &Connection, root: &Path, manifest: &Manifest) -> Result<(), Problem> {
    allowed(manifest)?;
    let plugin = manifest.plugin.as_str();
    if registry::user_holds(db, root, plugin).map_err(restated)? {
        return Err(Problem::new(NAME_SHARED, None, Some("plugin")));
    }
    let approved = approvals(db).map_err(restated)?;
    let others = approved.iter().filter(|held| held.plugin != plugin).count();
    if others >= APPROVED_MAX {
        return Err(problem("plugin_code_past_cap"));
    }
    Ok(())
}

/// The SHA-256 the owner approved a plugin's copy at. Inputs: the store connection and the
/// plugin. Output: the hash, none without an approval of one, or `app_plugins_unavailable`.
pub fn approval(db: &Connection, plugin: &str) -> Result<Option<String>, Refused> {
    let approved: Option<String> = db
        .query_row(
            "SELECT sha256 FROM app_plugin_trust WHERE name=?1",
            [code_key(plugin)],
            |row| row.get(0),
        )
        .optional()
        .map_err(sqlite)?;
    Ok(approved.filter(|sha256| valid_name(plugin) && valid_sha(sha256)))
}

/// Every approved plugin with the SHA-256 it was approved at, by name; an approval under a name
/// a bundled plugin holds is left out. Input: the store connection. Output: the approvals, or
/// `app_plugins_unavailable`.
pub fn approvals(db: &Connection) -> Result<Vec<Approved>, Refused> {
    let mut statement = db
        .prepare("SELECT name, sha256 FROM app_plugin_trust WHERE name LIKE 'code:%' ORDER BY name")
        .map_err(sqlite)?;
    let kept: Vec<Approved> = statement
        .query_map([], |row| {
            let key: String = row.get(0)?;
            Ok(Approved {
                plugin: key
                    .strip_prefix(CODE_KEY_PREFIX)
                    .unwrap_or_default()
                    .to_owned(),
                sha256: row.get(1)?,
            })
        })
        .map_err(sqlite)?
        .collect::<Result<_, _>>()
        .map_err(sqlite)?;
    Ok(kept
        .into_iter()
        .filter(|held| !registry::name_taken(&held.plugin))
        .collect())
}

/// Whether an approval was made under an older revision of the outside list than the app
/// holds. Inputs: the store connection and the plugin. Output: the answer, true where the row
/// names no revision, or `app_plugins_unavailable`.
fn outgrown(db: &Connection, plugin: &str) -> Result<bool, Refused> {
    let kept: Option<String> = db
        .query_row(
            "SELECT hosts FROM app_plugin_trust WHERE name=?1",
            [code_key(plugin)],
            |row| row.get(0),
        )
        .optional()
        .map_err(sqlite)?;
    Ok(kept.is_some_and(|text| text.parse().unwrap_or(0) < OUTSIDE_REVISION))
}

/// Reads one file of a held folder without following a link, at most `max` bytes. A file with
/// another name, which may sit anywhere on the volume, is refused. Inputs: the folder, the
/// name, the path a refusal names, whether it must be owned and the bound. Output: the bytes,
/// `plugin_code_file_missing`, `plugin_code_file_unsafe` or `plugin_code_too_large`.
fn read_file(
    folder: &Dir,
    name: &str,
    path: &str,
    owned: bool,
    max: u64,
) -> Result<Vec<u8>, Problem> {
    let refuse = |code| Problem::new(code, None, Some(path));
    let file = os::open_file(folder, OsStr::new(name), owned)
        .map_err(|()| refuse("plugin_code_file_unsafe"))?
        .ok_or_else(|| refuse("plugin_code_file_missing"))?;
    if os::links(&file) != Ok(1) {
        return Err(refuse("plugin_code_file_unsafe"));
    }
    let mut bytes = Vec::new();
    file.take(max + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| refuse("plugin_code_file_unsafe"))?;
    if bytes.len() as u64 > max {
        return Err(refuse("plugin_code_too_large"));
    }
    Ok(bytes)
}

/// Reads the page module below a picked folder, opening each folder on the way without
/// following a link. Inputs: the folder and the listed path. Output: the bytes, or the refusal
/// of [`read_file`].
fn read_picked(folder: &Dir, path: &str) -> Result<Vec<u8>, Problem> {
    let mut parts: Vec<&str> = path.split('/').collect();
    let name = parts.pop().expect("a listed path names a file");
    let mut held: Option<Dir> = None;
    for part in parts {
        let next = os::open_folder(held.as_ref().unwrap_or(folder), OsStr::new(part), false)
            .map_err(|()| Problem::new("plugin_code_file_unsafe", None, Some(path)))?;
        held = Some(next);
    }
    let inside = held.as_ref().unwrap_or(folder);
    read_file(inside, name, path, false, MODULE_BYTES_MAX)
}

/// Puts what was read together. Inputs: the `plugin.toml` bytes, the manifest they hold and
/// the module's bytes. Output: the copy with its SHA-256, or `plugin_code_hidden_text`.
fn whole(text: Vec<u8>, manifest: Manifest, module: Vec<u8>) -> Result<Copy, Problem> {
    let path = page(&manifest).module.as_str();
    shown(&module, path)?;
    let sha256 = bundle_sha(&[(MANIFEST_FILE, &text), (path, &module)]);
    Ok(Copy {
        manifest,
        text,
        module,
        sha256,
    })
}

/// Reads a picked folder's plugin into memory, each file once, so what is hashed, shown and
/// kept are the same bytes however the folder changes meanwhile. Inputs: the store connection,
/// the engine root and the folder. Output: the plugin, or the refusal.
fn read_plugin(db: &Connection, root: &Path, source: &Path) -> Result<Copy, Problem> {
    let folder = os::open_picked(source)
        .map_err(|()| Problem::new("plugin_code_file_unsafe", None, Some("folder")))?;
    let max = MANIFEST_BYTES_MAX as u64;
    let text = read_file(&folder, MANIFEST_FILE, MANIFEST_FILE, false, max)?;
    let manifest = page_manifest(&text)?;
    admit(db, root, &manifest)?;
    let module = read_picked(&folder, &page(&manifest).module)?;
    whole(text, manifest, module)
}

/// Reads one of the app's own copies: every file owned, plain and of one name. Inputs: the
/// store folder and the copy's name. Output: the copy as it is now, or why it does not read.
fn read_copy(store: &Dir, name: &str) -> Result<Copy, Problem> {
    let folder = os::open_folder(store, OsStr::new(name), true).map_err(|()| unavailable())?;
    let max = MANIFEST_BYTES_MAX as u64;
    let text = read_file(&folder, MANIFEST_FILE, MANIFEST_FILE, true, max)?;
    let manifest = page_manifest(&text)?;
    let path = page(&manifest).module.clone();
    let module = read_file(&folder, PAGE_FILE, &path, true, MODULE_BYTES_MAX)?;
    whole(text, manifest, module)
}

/// Opens the private store folder. Inputs: the engine root and whether to create it. Output:
/// the held folder, none when missing, or `plugin_code_store_unavailable`.
fn open_store(root: &Path, create: bool) -> Result<Option<Dir>, Problem> {
    os::open_private(root, CODE_FOLDER, create).map_err(|_| unavailable())
}

/// The name an approved copy is kept under. Inputs: the plugin and its SHA-256. Output: the
/// folder name.
fn copy_name(plugin: &str, sha256: &str) -> String {
    assert!(valid_name(plugin) && valid_sha(sha256));
    format!("{plugin}.{sha256}")
}

/// Deletes one entry of the store folder, a link itself and never its target. Inputs: the
/// store folder and the name. Output: Ok once it is gone, or `plugin_code_store_unavailable`.
fn clear(store: &Dir, name: &str) -> Result<(), Problem> {
    match os::kind(store, OsStr::new(name)).map_err(|()| unavailable())? {
        None => Ok(()),
        Some(Kind::Folder) => remove_tree(store, name).map_err(|_| unavailable()),
        Some(Kind::Other) => os::unlink(store, OsStr::new(name))
            .map(drop)
            .map_err(|()| unavailable()),
    }
}

/// Deletes every kept copy an answer lets go, a bounded number at a time. Inputs: the store
/// folder and whether a plugin's copy of one SHA-256 goes. Output: Ok once all are gone, or
/// `plugin_code_store_unavailable`.
fn drop_copies(store: &Dir, goes: impl Fn(&str, &str) -> bool) -> Result<(), Problem> {
    loop {
        let mut gone: Vec<String> = Vec::new();
        os::each(store, |file| {
            if let Some(name) = file.to_str()
                && let Some((plugin, sha256)) = name.split_once('.')
                && valid_name(plugin)
                && valid_sha(sha256)
                && goes(plugin, sha256)
            {
                gone.push(name.to_owned());
            }
            gone.len() < DROPPED_AT_ONCE
        })
        .map_err(|()| unavailable())?;
        if gone.is_empty() {
            return os::sync(store).map_err(|()| unavailable());
        }
        for name in &gone {
            clear(store, name)?;
        }
    }
}

/// Moves a finished copy to another name of the store folder. Inputs: the folder and both
/// names. Output: Ok, or `plugin_code_store_unavailable`.
fn rename(store: &Dir, from: &str, to: &str) -> Result<(), Problem> {
    os::rename(store, OsStr::new(from), OsStr::new(to))
        .and_then(|()| os::sync(store))
        .map_err(|()| unavailable())
}

/// Writes a copy under the staging name, every file and the folder on disk when it returns.
/// Inputs: the store folder and the plugin read. Output: Ok, or `plugin_code_store_unavailable`.
fn write_staged(store: &Dir, copy: &Copy) -> Result<(), Problem> {
    clear(store, STAGING)?;
    os::make_folder(store, OsStr::new(STAGING))
        .and_then(|()| os::open_folder(store, OsStr::new(STAGING), true))
        .and_then(|staged| {
            os::create_file(&staged, OsStr::new(MANIFEST_FILE), &copy.text)?;
            os::create_file(&staged, OsStr::new(PAGE_FILE), &copy.module)
        })
        .map_err(|()| unavailable())
}

/// The highest tier among the capabilities one permission opens. Input: the permission.
/// Output: the tier word.
fn tier_of(permission: &str) -> String {
    let highest = PERMISSIONS
        .iter()
        .filter(|row| row.needs == permission)
        .map(|row| row.tier)
        .max();
    tier_word(highest.expect("a manifest asks only for permissions a capability needs")).to_owned()
}

/// Says what an approval of one copy would approve. Inputs: the copy, the folder it came from,
/// whether it replaces an approved one, that one when it still reads, and whether that approval
/// is [`outgrown`]. Output: the review.
fn review(
    copy: &Copy,
    source: String,
    replaces: bool,
    earlier: Option<&Copy>,
    regrown: bool,
) -> Review {
    let manifest = &copy.manifest;
    let files_of = |copy: &Copy| {
        [
            (MANIFEST_FILE.to_owned(), kernel_common::hash(&copy.text)),
            (
                page(&copy.manifest).module.clone(),
                kernel_common::hash(&copy.module),
            ),
        ]
    };
    let before = earlier.map(files_of).into_iter().flatten();
    let before: Vec<(String, String)> = before.collect();
    let sizes = [copy.text.len() as u64, copy.module.len() as u64];
    let mut files: Vec<ReviewFile> = files_of(copy)
        .into_iter()
        .zip(sizes)
        .map(|((path, sha256), bytes)| {
            let change = match before.iter().find(|(earlier, _)| *earlier == path) {
                None => FileChange::Added,
                Some((_, earlier)) if *earlier != sha256 => FileChange::Changed,
                Some(_) => FileChange::Same,
            };
            ReviewFile {
                path,
                bytes,
                sha256,
                change,
            }
        })
        .collect();
    let lines: String = files
        .iter()
        .map(|file| line(&file.sha256, file.bytes, &file.path))
        .collect();
    assert_eq!(
        kernel_common::hash(lines.as_bytes()),
        copy.sha256,
        "an approval covers exactly the files a review lists"
    );
    let removed_files = before
        .into_iter()
        .map(|(path, _)| path)
        .filter(|path| files.iter().all(|file| file.path != *path))
        .collect();
    let held = earlier.map_or(&[][..], |copy| &copy.manifest.permissions);
    let mut permissions: Vec<ReviewPermission> = manifest
        .permissions
        .iter()
        .map(|asked| ReviewPermission {
            name: asked.clone(),
            tier: tier_of(asked),
            added: regrown || !held.contains(asked),
        })
        .collect();
    files.sort_by_key(|file| file.change);
    permissions.sort_by_key(|permission| !permission.added);
    Review {
        plugin: manifest.plugin.clone(),
        kind: manifest.kind.clone(),
        tier: manifest.tier.clone(),
        version: manifest.version,
        source,
        sha256: copy.sha256.clone(),
        replaces,
        approved_version: earlier.map(|copy| copy.manifest.version),
        files,
        removed_files,
        permissions,
    }
}

/// Takes a picked folder's plugin into the app's private store as the one copy waiting for the
/// owner's answer, and says what approving it would approve. Only its `plugin.toml` and the
/// module that lists are read, never through a link; nothing is written before both are read
/// and allowed, and an approved copy keeps running untouched. A copy that waited before is let
/// go once the new one is whole. Inputs: the store connection, the engine root and the folder.
/// Output: the review, or the refusal; what waited before still waits after a plugin is refused.
pub fn stage(db: &Connection, root: &Path, source: &Path) -> Result<Review, Problem> {
    let from = shown_folder(source)?;
    let copy = read_plugin(db, root, source)?;
    let plugin = copy.manifest.plugin.as_str();
    let approved = approval(db, plugin).map_err(restated)?;
    let regrown = outgrown(db, plugin).map_err(restated)?;
    let _held = hold();
    let store = open_store(root, true)?.ok_or_else(unavailable)?;
    let earlier = approved.as_deref().and_then(|sha256| {
        read_copy(&store, &copy_name(plugin, sha256))
            .ok()
            .filter(|kept| kept.sha256 == sha256)
    });
    let replaces = approved.is_some();
    let review = review(&copy, from, replaces, earlier.as_ref(), regrown);
    if let Err(refused) = write_staged(&store, &copy) {
        let _ = clear(&store, STAGING);
        return Err(refused);
    }
    clear(&store, WAITING)?;
    rename(&store, STAGING, WAITING)?;
    Ok(review)
}

/// Approves the waiting copy, and only as the review showed it: the copy is read and hashed
/// again and must be the named plugin at the named SHA-256. It then takes its own name in the
/// store and `AppPluginCodeApproved` is recorded; the picked folder is never read again, and an
/// older approved copy stays until [`sweep`], so a transaction that rolls back leaves that one
/// approved and whole. Inputs: the store connection inside the engine's capture, the engine
/// root, the plugin and the SHA-256 the review showed, and the approval time. Output: the
/// approval, `plugin_code_review_stale` when nothing waiting is what was named, or the refusal.
pub fn approve(
    db: &Connection,
    root: &Path,
    plugin: &str,
    sha256: &str,
    approved_ms: u64,
) -> Result<Approved, Problem> {
    in_capture(db).map_err(|_| unavailable())?;
    let stale = || problem("plugin_code_review_stale");
    let _held = hold();
    let store = open_store(root, false)?.ok_or_else(stale)?;
    let copy = read_copy(&store, WAITING).map_err(|_| stale())?;
    if copy.manifest.plugin != plugin || copy.sha256 != sha256 {
        return Err(stale());
    }
    admit(db, root, &copy.manifest)?;
    let name = copy_name(plugin, sha256);
    let kept = read_copy(&store, &name).is_ok_and(|kept| kept.sha256 == sha256);
    if !kept {
        clear(&store, &name)?;
        rename(&store, WAITING, &name)?;
    }
    let approval = Event::CodeApproved {
        plugin: plugin.to_owned(),
        sha256: sha256.to_owned(),
        revision: OUTSIDE_REVISION,
        approved_ms,
    };
    if record(db, approval).is_err() {
        if !kept {
            let _ = rename(&store, &name, WAITING);
        }
        return Err(unavailable());
    }
    if kept {
        let _ = clear(&store, WAITING);
    }
    Ok(Approved {
        plugin: plugin.to_owned(),
        sha256: sha256.to_owned(),
    })
}

/// Lets the copy waiting for an answer go, as when the owner declines it or the review that
/// showed it is lost; approved copies stay. Input: the engine root. Output: Ok, or
/// `plugin_code_store_unavailable`.
pub fn discard(root: &Path) -> Result<(), Problem> {
    let _held = hold();
    let Some(store) = open_store(root, false)? else {
        return Ok(());
    };
    clear(&store, STAGING)?;
    clear(&store, WAITING)?;
    os::sync(&store).map_err(|()| unavailable())
}

/// Deletes what no approval names: a half-written copy, an older version's copy and one whose
/// plugin was removed. The waiting copy stays. Run at start and after an approval committed,
/// never while one is still open. Inputs: the store connection and the engine root. Output: Ok,
/// or the refusal with the rest left for the next run.
pub fn sweep(db: &Connection, root: &Path) -> Result<(), Problem> {
    let _held = hold();
    let Some(store) = open_store(root, false)? else {
        return Ok(());
    };
    let approved = approvals(db).map_err(restated)?;
    clear(&store, STAGING)?;
    drop_copies(&store, |plugin, sha256| {
        !approved
            .iter()
            .any(|kept| kept.plugin == plugin && kept.sha256 == sha256)
    })
}

/// Removes a plugin added from a folder: its approval and its switch, then every copy the app
/// keeps of it, one still waiting for an answer included. Stopped between the two, or rolled
/// back, the approval is left with no copy, which never runs, and removing again finishes.
/// Inputs: the store connection inside the engine's capture, the engine root and the plugin.
/// Output: Ok, `app_plugin_not_found` without an approval, or the store's refusal.
pub(crate) fn remove(db: &Connection, root: &Path, plugin: &str) -> Result<(), Refused> {
    in_capture(db)?;
    if approval(db, plugin)?.is_none() {
        return Err(refused("app_plugin_not_found"));
    }
    record(
        db,
        Event::Forgotten {
            plugin: plugin.to_owned(),
        },
    )?;
    drop_kept(root, plugin)
}

/// Deletes every copy the app keeps of one plugin, one still waiting for an answer included.
/// Inputs: the engine root and the plugin. Output: Ok, or `plugin_code_store_unavailable` with
/// the rest left for [`sweep`].
pub(crate) fn drop_kept(root: &Path, plugin: &str) -> Result<(), Refused> {
    let gone = || -> Result<(), Problem> {
        let _held = hold();
        let Some(store) = open_store(root, false)? else {
            return Ok(());
        };
        if !read_copy(&store, WAITING).is_ok_and(|copy| copy.manifest.plugin != plugin) {
            clear(&store, WAITING)?;
        }
        drop_copies(&store, |kept, _| kept == plugin)
    };
    gone().map_err(|_| refused("plugin_code_store_unavailable"))
}

/// Reads a plugin's approved copy and only that copy, never the folder it came from: every
/// file without following a link, the whole copy hashed again and matched against the
/// approval, then held to what a plugin from outside may be today and to the revision of the
/// outside list it was approved under. Inputs: the store
/// connection, the engine root and the plugin. Output: the copy,
/// `plugin_code_needs_approval` with no approval or one under an older revision,
/// `plugin_code_changed` when the copy is gone,
/// linked, past its bounds or differs, the refusal of a plugin the app no longer takes, or
/// `plugin_code_store_unavailable`.
pub fn load(db: &Connection, root: &Path, plugin: &str) -> Result<Copy, Problem> {
    let approved = approval(db, plugin)
        .map_err(|_| unavailable())?
        .ok_or_else(|| problem("plugin_code_needs_approval"))?;
    let changed = || problem("plugin_code_changed");
    let store = open_store(root, false)?.ok_or_else(changed)?;
    let copy = read_copy(&store, &copy_name(plugin, &approved)).map_err(|_| changed())?;
    if copy.manifest.plugin != plugin || copy.sha256 != approved {
        return Err(changed());
    }
    allowed(&copy.manifest)?;
    if outgrown(db, plugin).map_err(restated)? {
        return Err(problem("plugin_code_needs_approval"));
    }
    Ok(copy)
}
