use crate::access::AccessHooks;
use crate::paths::names_one_of;
use crate::profile::consts::SBPL_STRING_MAX;
use crate::profile::seatbelt::app_root_pattern;
use serde::{Deserialize, Serialize};
use std::path::{Component, Path, PathBuf};

/// The names the engine keeps for itself in a project folder, never shared or picked.
pub const ENGINE_NAMES: [&str; 3] = [".git", ".crazyagent", "graphify-out"];

/// The most top-level folders one project may share by name under Chosen folders.
pub const CHOSEN_MAX: usize = 16;

/// The most secret files or folders the owner may share back with a project's agents.
pub const SECRETS_MAX: usize = 16;

const NAME_BYTES_MAX: usize = 255;

/// The longest shared-back secret path, in bytes.
pub const SECRET_PATH_BYTES_MAX: usize = 512;

/// The refusal code for a policy whose shared folders choice is out of shape.
pub const INVALID: &str = "agent_policy_invalid";

/// Which of the project folder's local folders a project's agents see, among what is there when
/// the agent starts: All, the default, shares
/// every one, gitignored ones included; Chosen folders shares only the top-level folders the owner
/// named; None shares none, so an agent works in its worktree.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SharedScope {
    #[default]
    All,
    Chosen,
    None,
}

impl SharedScope {
    /// Every choice, the default first.
    pub const ALL: [Self; 3] = [Self::All, Self::Chosen, Self::None];

    /// The choice's stable id, as stored and sent to clients.
    pub fn id(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Chosen => "chosen",
            Self::None => "none",
        }
    }

    /// The name shown to the owner, the same in the desktop app.
    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All local folders",
            Self::Chosen => "Chosen folders",
            Self::None => "None",
        }
    }

    /// What the choice gives agents, the same in the desktop app.
    pub fn help(self) -> &'static str {
        match self {
            Self::All => {
                "Agents see every folder in the project folder, the ones git ignores included, such as data and programs."
            }
            Self::Chosen => "Agents see only the top-level folders you pick.",
            Self::None => "Agents see only their own worktree.",
        }
    }
}

/// Whether a project's agents may change its shared local folders: Read-only, the default, or
/// Read-write for the shared top-level folders git does not track.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SharedAccess {
    #[default]
    ReadOnly,
    ReadWrite,
}

impl SharedAccess {
    /// Every choice, the default first.
    pub const ALL: [Self; 2] = [Self::ReadOnly, Self::ReadWrite];

    /// The choice's stable id, as stored and sent to clients.
    pub fn id(self) -> &'static str {
        match self {
            Self::ReadOnly => "read_only",
            Self::ReadWrite => "read_write",
        }
    }

    /// The name shown to the owner, the same in the desktop app.
    pub fn label(self) -> &'static str {
        match self {
            Self::ReadOnly => "Read-only",
            Self::ReadWrite => "Read-write",
        }
    }

    /// What the choice lets agents do, the same in the desktop app.
    pub fn help(self) -> &'static str {
        match self {
            Self::ReadOnly => "Agents read shared folders and never change them.",
            Self::ReadWrite => {
                "Agents may also change files in shared top-level folders git does not track. They cannot change what the hidden folders there at the start hold, such as .venv or .vscode, nor make one in place, but they can move in a folder they built elsewhere with hidden folders inside, which your own tools then load. Folders such as node_modules, target and venv stay writable, hidden folders inside them included, and your own tools run what is in them outside the sandbox. Folders inside stay in place: agents can't move or delete them. A folder that holds another git checkout or a bare repository, or too many files to search for one, stays read-only, as do folders past the first 128. Tracked files change only in their worktree."
            }
        }
    }
}

/// One project's shared local folders choice: which folders, how, the top-level folders picked for
/// Chosen folders and the secret files or folders the owner shared back. A policy saved before the
/// setting existed reads All and Read-only with nothing picked.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SharedFolders {
    #[serde(default)]
    pub scope: SharedScope,
    #[serde(default)]
    pub access: SharedAccess,
    #[serde(default)]
    pub chosen: Vec<String>,
    #[serde(default)]
    pub secrets: Vec<String>,
}

impl SharedFolders {
    /// Checks a choice a client sent: at most [`CHOSEN_MAX`] picked folders, each one plain
    /// top-level name, and at most [`SECRETS_MAX`] shared-back secrets, each a plain path
    /// inside the project, none twice, never `.git` or `.crazyagent`. Takes the choice.
    /// Returns [`INVALID`] for any other.
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.chosen.len() > CHOSEN_MAX || self.secrets.len() > SECRETS_MAX {
            return Err(INVALID);
        }
        let names_ok = self.chosen.iter().all(|name| plain_name(name));
        let paths_ok = self.secrets.iter().all(|path| plain_path(path));
        if !names_ok || !paths_ok || repeats(&self.chosen) || repeats(&self.secrets) {
            return Err(INVALID);
        }
        Ok(())
    }

    /// Whether this choice reaches no further than All with Read-only, the only one the Linux
    /// and Windows boundaries can start. Takes the choice. Returns the answer.
    pub fn plain_reach(&self) -> bool {
        self.scope == SharedScope::All && self.access == SharedAccess::ReadOnly
    }

    /// The shared-back secrets this choice cannot reach: under None each one, and under Chosen
    /// folders each one whose top-level folder is not picked, since the folder kept out around it
    /// wins over the share. Takes the choice. Returns the paths, in the owner's order.
    pub fn unreachable_secrets(&self) -> Vec<&str> {
        self.secrets
            .iter()
            .map(String::as_str)
            .filter(|path| !self.shares(path.split('/').next().unwrap_or_default()))
            .collect()
    }

    /// Whether the owner's top-level folder `top` is shared under this choice. Takes the
    /// folder's name. Returns the answer.
    pub fn shares(&self, top: &str) -> bool {
        match self.scope {
            SharedScope::All => true,
            SharedScope::Chosen => self.chosen.iter().any(|name| name == top),
            SharedScope::None => false,
        }
    }
}

/// Tells whether a name is one plain top-level folder name an owner may pick: not empty, at
/// most 255 bytes, not `.` or `..`, no engine name, no control character, slash, quote or
/// colon, and one plain part of a path on this system, never a drive or a root. Input: the
/// name. Output: true when plain.
pub fn plain_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= NAME_BYTES_MAX
        && name != "."
        && name != ".."
        && !names_one_of(name, &ENGINE_NAMES)
        && !name
            .chars()
            .any(|c| c.is_control() || matches!(c, '/' | '"' | '\\' | '\'' | ':'))
        && matches!(
            Path::new(name).components().collect::<Vec<_>>()[..],
            [Component::Normal(_)]
        )
}

fn plain_path(path: &str) -> bool {
    path.len() <= SECRET_PATH_BYTES_MAX && path.split('/').all(plain_name)
}

fn repeats(items: &[String]) -> bool {
    items
        .iter()
        .enumerate()
        .any(|(index, item)| items[..index].contains(item))
}

/// The most top-level names a Chosen folders or None launch keeps open in the project
/// folder: the engine's names and each present one that is picked or holds what git tracks.
pub const OPEN_TOPS_MAX: usize = 2048;

/// The most entries directly in a project folder a Chosen folders or None launch reads.
pub const TOP_ENTRIES_MAX: usize = 16384;

/// The most paths below the open top-level folders that one launch keeps out under Chosen
/// folders or None; a project with more refuses the launch with [`TOO_MANY`] instead of
/// sharing them.
pub const LOCAL_PATHS_MAX: usize = 1024;

/// The most bytes of names one launch puts in its rules, each name counted with
/// [`NAME_OVERHEAD`] more. Seatbelt loads no profile whose compiled names pass 65535 bytes,
/// and names that share nothing reach that near 57000. Past it the names to keep out or open
/// refuse with [`TOO_MANY`] and further folders stay read-only.
pub const NAME_BYTES_BUDGET: usize = 48 * 1024;

const NAME_OVERHEAD: usize = 16;

/// The most untracked top-level folders one launch makes writable under Read-write; those
/// past it stay read-only.
pub const SHARED_WRITES_MAX: usize = 128;

/// The most entries one launch reads to find git checkouts in the folders Read-write opens.
pub const SEARCH_ENTRIES_MAX: usize = 400_000;

/// The most of [`SEARCH_ENTRIES_MAX`] one folder takes, so a large one leaves entries for
/// the folders after it.
pub const FOLDER_ENTRIES_MAX: usize = 100_000;

const SEARCH_DEPTH_MAX: usize = 64;

const BARE_NAMES: [&str; 3] = ["head", "objects", "refs"];

/// The most top-level folders a project's view offers for Chosen folders.
pub const LOCAL_FOLDERS_MAX: usize = 64;

/// What the engine keeps directly in a project folder made before the projects home, whose
/// state folder is the project folder itself ([`AccessHooks::state_folder`]).
const LEGACY_STATE_NAMES: [&str; 4] = ["context", "worktrees", "research", "brief.md"];

/// The engine folder name a shared folder is never written under (the engine's shared write grant).
const CONTEXT_NAME: &str = "context";

/// The refusal code for a launch whose untracked paths git could not list.
pub const UNLISTED: &str = "shared_folders_unlisted";

/// The refusal code for a launch past [`LOCAL_PATHS_MAX`], [`OPEN_TOPS_MAX`],
/// [`TOP_ENTRIES_MAX`] or [`NAME_BYTES_BUDGET`].
pub const TOO_MANY: &str = "shared_folders_too_many";

/// The refusal code for a shared folder the sandbox would not grant.
pub const REFUSED: &str = "shared_folders_refused";

/// The refusal code for a choice other than All and Read-only off macOS, where only Seatbelt
/// can keep folders out or open them for writing.
pub const NEEDS_MACOS: &str = "shared_folders_need_macos";

/// The line before the shared-back secrets a choice cannot reach, the same in the desktop app.
pub const UNREACHABLE_SECRETS_LINE: &str =
    "Still closed unless git tracks them, since this choice does not share their folder:";

/// What the owner sees about the Linux and Windows gap, the same in the desktop app.
pub const OFF_MACOS_LINE: &str = "On Linux and Windows agents read the whole project folder, secret files included, and only All with Read-only can start them.";

/// Secret file and folder names a project's agents never read in the project folder unless the
/// owner shares them back, as Seatbelt regex fragments in lower case, matched in any letter case on
/// any path part: `.env*`, credential stores, key and certificate files, key stores, cloud and
/// cluster credentials, Terraform state and variables, age keys and `secrets.*`.
pub const SECRET_NAMES: &[&str] = &[
    r"\.env.*",
    r"\.git-credentials",
    r"\.netrc",
    r"\.npmrc",
    r"\.pypirc",
    r"\.pgpass",
    r"\.htpasswd",
    r"\.dockercfg",
    r"\.s3cfg",
    r"\.yarnrc\.yml",
    r"pip\.conf",
    r"kubeconfig",
    r"\.ssh",
    r"\.aws",
    r"\.gnupg",
    r"\.kube",
    r"\.docker/config\.json",
    r"\.config/gcloud",
    r"id_(rsa|dsa|ecdsa|ed25519).*",
    r"credentials(\..*)?",
    r"secrets?(\..*)?",
    r".*service(-|_)?account.*\.json",
    r".*\.(pem|key|p12|pfx|jks|keystore|ppk|kdbx|keychain|keychain-db|tfstate|age|crt|cer)",
    r".*\.tfstate\..*",
    r".*\.tfvars(\..*)?",
];

/// Env templates the secret deny gives back for reading, in any letter case, since they name
/// variables and hold no values: `.env.example`, `.env.sample`, `.env.template`, `.env.dist`.
/// A link with such a name to a real secret stays closed: the sandbox checks its target.
pub const SECRET_TEMPLATES: &str = r"\.env\.(example|sample|template|dist)";

/// What one launch's sandbox gets from a shared folders choice: the untracked project paths
/// it keeps out, the untracked top-level folders it may write, the shared-back secrets it
/// may read and, for Chosen folders or None, the only top-level names it keeps open.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Plan {
    pub kept_out: Vec<PathBuf>,
    pub writes: Vec<PathBuf>,
    pub revealed: Vec<PathBuf>,
    pub open_tops: Option<Vec<String>>,
    pub held_read_only: bool,
}

/// Works out what a launch's sandbox gets from `shared` in the project folder `root`, for
/// what is there now; a file made later inside a folder git tracks is not covered. It gets the
/// shared-back secrets always, and, unless the choice is All with Read-only, every untracked
/// path git lists (outside `.git` and `.crazyagent`) whose top-level folder is not shared to
/// keep out, and under Read-write every shared top-level folder git does not track at all to
/// write, but one [`holds_checkout`] cannot clear. Chosen folders and None also keep open only [`open_tops`], so a top-level entry made after
/// launch stays closed, and keep out by path only what lies below an open one; an empty folder needs no git. Takes the hooks, the project folder, canonical,
/// and the choice. Under Read-write a folder a repository's linked parts or hooks path lead
/// into is not written either, and when that search cannot finish nothing is written and the
/// plan says it held the folders read-only. Returns the plan, or [`UNLISTED`] when git cannot
/// list the paths or what it tracks, and [`TOO_MANY`] past the bounds.
pub fn plan(
    hooks: &AccessHooks,
    root: &Path,
    shared: &SharedFolders,
) -> Result<Plan, &'static str> {
    assert!(shared.validate().is_ok());
    let revealed: Vec<PathBuf> = shared
        .secrets
        .iter()
        .map(|path| {
            path.split('/').fold(root.to_path_buf(), |at, part| {
                assert!(matches!(
                    Path::new(part).components().collect::<Vec<_>>()[..],
                    [Component::Normal(_)]
                ));
                at.join(part)
            })
        })
        .collect();
    assert!(revealed.iter().all(|path| path.starts_with(root)));
    if shared.plain_reach() {
        return Ok(Plan {
            revealed,
            ..Plan::default()
        });
    }
    let present = match shared.scope {
        SharedScope::All => None,
        SharedScope::Chosen | SharedScope::None => Some(top_names(root)?),
    };
    let listed = if present.as_ref().is_some_and(Vec::is_empty) {
        Vec::new()
    } else {
        (hooks.untracked)(root).ok_or(UNLISTED)?
    };
    let engine = engine_names(hooks, root);
    let tracked = match present.as_ref().is_some_and(|present| !present.is_empty()) {
        true => (hooks.tracked)(root).ok_or(UNLISTED)?,
        false => Vec::new(),
    };
    let open_tops =
        present.map(|present| open_tops(hooks, root, shared, &present, &tracked, &listed));
    if open_tops
        .as_ref()
        .is_some_and(|open| open.len() > OPEN_TOPS_MAX)
    {
        return Err(TOO_MANY);
    }
    let mut kept_out = Vec::new();
    let mut writes = Vec::new();
    let mut unsearched = SEARCH_ENTRIES_MAX;
    let mut budget = NAME_BYTES_BUDGET;
    for name in open_tops.iter().flatten() {
        budget = budget.checked_sub(cost(name)).ok_or(TOO_MANY)?;
    }
    for path in &listed {
        let top = path.split('/').next().unwrap_or_default();
        if top.is_empty() || engine.contains(&top) {
            continue;
        }
        if !shared.shares(top) {
            let closed = open_tops
                .as_ref()
                .is_some_and(|open| !open.iter().any(|name| name == top));
            if !closed {
                budget = budget.checked_sub(cost(path)).ok_or(TOO_MANY)?;
                kept_out.push(root.join(path.trim_end_matches('/')));
            }
            continue;
        }
        let whole_folder = path.strip_suffix('/') == Some(top);
        let folder = root.join(top);
        let plain_folder = std::fs::symlink_metadata(&folder)
            .is_ok_and(|metadata| metadata.is_dir() && !metadata.file_type().is_symlink());
        if shared.access == SharedAccess::ReadWrite
            && whole_folder
            && plain_folder
            && !never_written(hooks, root, top)
            && writes.len() < SHARED_WRITES_MAX
            && cost(top) <= budget
            && writable_name(&folder)
            && !holds_checkout(&folder, &mut unsearched)
        {
            budget -= cost(top);
            writes.push(folder);
        }
    }
    let mut held_read_only = false;
    if !writes.is_empty() {
        match (hooks.led_to)(root) {
            Some(led) => clear_of(&mut writes, &led),
            None => {
                writes.clear();
                held_read_only = true;
            }
        }
    }
    if kept_out.len() > LOCAL_PATHS_MAX {
        return Err(TOO_MANY);
    }
    assert!(writes.iter().all(|folder| folder.parent() == Some(root)));
    Ok(Plan {
        kept_out,
        writes,
        revealed,
        open_tops,
        held_read_only,
    })
}

/// Drops each of `folders` that is one of the paths `led`, compared as the same file, so any
/// spelling of its name counts.
#[cfg(unix)]
fn clear_of(folders: &mut Vec<PathBuf>, led: &[PathBuf]) {
    use std::os::unix::fs::MetadataExt;

    let file = |path: &PathBuf| {
        std::fs::symlink_metadata(path)
            .ok()
            .map(|found| (found.dev(), found.ino()))
    };
    let held: std::collections::HashSet<_> = led.iter().filter_map(file).collect();
    folders.retain(|folder| file(folder).is_some_and(|folder| !held.contains(&folder)));
}

/// Off unix no launch writes a shared folder, so any path led to clears every folder.
#[cfg(not(unix))]
fn clear_of(folders: &mut Vec<PathBuf>, led: &[PathBuf]) {
    if !led.is_empty() {
        folders.clear();
    }
}

/// Tells whether `folder` is, or holds below it, a git checkout as it is when this looks:
/// any entry named `.git`, or a folder holding `HEAD`, `objects` and `refs`, as a bare
/// repository does. A name counts as a file, folder or link, in any spelling a
/// case-insensitive volume opens as it. Follows no link; one made later is not found.
/// Inputs: the folder and the entries the launch may still read, which this takes from.
/// Output: true for a checkout, and on any doubt: a folder that cannot be read, more than
/// [`SEARCH_DEPTH_MAX`] folders deep or no entries left.
fn holds_checkout(folder: &Path, unsearched: &mut usize) -> bool {
    let share = (*unsearched).min(FOLDER_ENTRIES_MAX);
    let mut left = share;
    let found = searched_checkout(folder, &mut left);
    *unsearched -= share - left;
    found
}

fn searched_checkout(folder: &Path, unsearched: &mut usize) -> bool {
    let mut folders = vec![(folder.to_path_buf(), 0)];
    while let Some((at, depth)) = folders.pop() {
        let Ok(entries) = std::fs::read_dir(&at) else {
            return true;
        };
        let mut bare = [false; BARE_NAMES.len()];
        for entry in entries {
            let Ok(entry) = entry else {
                return true;
            };
            let Some(left) = unsearched.checked_sub(1) else {
                return true;
            };
            *unsearched = left;
            if let Some(name) = entry.file_name().to_str().map(crate::paths::folded) {
                for (seen, part) in bare.iter_mut().zip(BARE_NAMES) {
                    *seen |= name == part;
                }
                if name == ".git" || bare == [true; BARE_NAMES.len()] {
                    return true;
                }
            }
            match entry.file_type() {
                Ok(kind) if !kind.is_dir() => {}
                Ok(_) if depth < SEARCH_DEPTH_MAX => folders.push((entry.path(), depth + 1)),
                _ => return true,
            }
        }
    }
    false
}

fn cost(name: &str) -> usize {
    name.len() + NAME_OVERHEAD
}

/// Whether the rules of a writable folder can name `folder`: a plain path short enough for
/// Seatbelt to read in every spelling.
fn writable_name(folder: &Path) -> bool {
    crate::paths::clean_absolute(folder) && app_root_pattern(folder).len() <= SBPL_STRING_MAX
}

/// The names of the entries directly in the project folder `root` now, read before git
/// lists its untracked paths, so an entry made in between stays closed. Takes the folder.
/// Returns the names, a name that is not UTF-8 left out and so closed, or [`UNLISTED`] when
/// the folder cannot be read and [`TOO_MANY`] past [`TOP_ENTRIES_MAX`] entries.
fn top_names(root: &Path) -> Result<Vec<String>, &'static str> {
    let mut names = Vec::new();
    for (seen, entry) in std::fs::read_dir(root).map_err(|_| UNLISTED)?.enumerate() {
        if seen == TOP_ENTRIES_MAX {
            return Err(TOO_MANY);
        }
        let entry = entry.map_err(|_| UNLISTED)?;
        if let Ok(name) = entry.file_name().into_string() {
            names.push(name);
        }
    }
    assert!(names.len() <= TOP_ENTRIES_MAX);
    Ok(names)
}

/// The top-level names a Chosen folders or None launch keeps open in `root`: the engine's, the
/// present picked ones and each present one git tracks something in and does not list whole as
/// untracked, so any other entry stays closed, one made later included. Takes the hooks, the
/// folder, the choice, the present names, the tracked names and git's untracked paths. Returns the names, sorted, each [`crate::paths::plain_top`].
fn open_tops(
    hooks: &AccessHooks,
    root: &Path,
    shared: &SharedFolders,
    present: &[String],
    tracked: &[String],
    listed: &[String],
) -> Vec<String> {
    let whole: Vec<&str> = listed
        .iter()
        .map(|path| path.trim_end_matches('/'))
        .filter(|path| !path.contains('/'))
        .collect();
    let mut open: Vec<String> = engine_names(hooks, root)
        .into_iter()
        .map(str::to_owned)
        .chain(
            present
                .iter()
                .filter(|name| {
                    shared.shares(name)
                        || (tracked.contains(name) && !whole.contains(&name.as_str()))
                })
                .cloned(),
        )
        .filter(|name| crate::paths::plain_top(name))
        .collect();
    open.sort();
    open.dedup();
    open
}

/// The top-level folders of the project folder the owner may pick for Chosen folders: real
/// folders, not links, with plain names, never the engine's own ([`engine_names`]), sorted,
/// at most [`LOCAL_FOLDERS_MAX`]. Takes the hooks and the project folder. Returns the names, none when it
/// cannot be read.
pub fn local_folders(hooks: &AccessHooks, root: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    let engine = engine_names(hooks, root);
    let mut names: Vec<String> = entries
        .flatten()
        .take(4 * LOCAL_FOLDERS_MAX)
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| plain_name(name) && !engine.contains(&name.as_str()))
        .collect();
    names.sort();
    names.truncate(LOCAL_FOLDERS_MAX);
    assert!(names.len() <= LOCAL_FOLDERS_MAX);
    names
}

/// The "Shared project folders" section every harness's agents get in their project context: where
/// the project folder is, which of its local folders they may read or change, that secret files
/// stay closed, and that toolchains are the owner's, read-only and never installed. Takes the
/// project folder, none when unknown, the access level and the choice. Returns at most
/// [`SECTION_BYTES_MAX`] bytes of markdown.
pub fn context_section(
    folder: Option<&Path>,
    level: crate::policy::AgentAccess,
    shared: &SharedFolders,
) -> String {
    let mut text = String::from("\n## Shared project folders\n\n");
    let place = folder
        .map(|folder| folder.display().to_string())
        .filter(|place| place.len() <= SECRET_PATH_BYTES_MAX * 2)
        .unwrap_or_else(|| "the project folder".to_owned());
    if level == crate::policy::AgentAccess::Full {
        text.push_str(&format!(
            "You run with the owner's permissions: {place} and all of its folders are open to you. Never read or copy secret files there (.env files, keys, certificates, credential files) unless the task asks for one.\n"
        ));
    } else {
        match shared.scope {
            SharedScope::All => text.push_str(&format!(
                "{place} holds folders your worktree does not have, such as data, programs and the folders git ignores. Read them there.\n"
            )),
            SharedScope::Chosen => {
                let mut names = String::new();
                for name in &shared.chosen {
                    if names.len() + name.len() + 4 > CHOSEN_LIST_BYTES_MAX {
                        names.push_str(", ...");
                        break;
                    }
                    if !names.is_empty() {
                        names.push_str(", ");
                    }
                    names.push_str(&format!("`{name}`"));
                }
                if names.is_empty() {
                    names.push_str("none yet");
                }
                text.push_str(&format!(
                    "Of the folders in {place} that your worktree does not have, only these are shared with you: {names}. Read them there.\n"
                ));
            }
            SharedScope::None => text.push_str(&format!(
                "The folders in {place} that your worktree does not have are not shared with you. Work in your worktree.\n"
            )),
        }
        text.push_str("This choice covers what is in the project folder when you start; a file made later inside a folder git tracks is not covered by it.\n");
        if shared.scope != SharedScope::None {
            text.push_str(match shared.access {
                SharedAccess::ReadOnly => "They are read-only to you.\n",
                SharedAccess::ReadWrite => "You may change files in the shared top-level folders git does not track, but not in graphify-out or in the hidden folders there when you start (.venv, .vscode), nested ones included outside node_modules, target and venv, and you can't move or delete folders there; a folder that holds another git checkout or a bare repository, or too many files to search for one, stays read-only; tracked files change only in your worktree.\n",
            });
        }
        text.push_str("Secret files there (.env files, keys, certificates, credential files) stay closed unless the owner shared them.\n");
    }
    text.push_str("Toolchains: you use the owner's Rust, Node.js and Python read-only. Never install or download a toolchain or a language version (such as rustup toolchain install, uv python install or nvm install); when one is missing, say so in your reply.\n");
    assert!(text.len() <= SECTION_BYTES_MAX);
    text
}

/// The most bytes of [`context_section`].
pub const SECTION_BYTES_MAX: usize = 3072;

const CHOSEN_LIST_BYTES_MAX: usize = 512;

/// Whether the top-level folder `name` of the project folder `root` stays read-only under
/// Read-write: a hidden folder, which the owner's own tools load and run unconfined (`.venv`,
/// `.vscode`, `.claude`, `.codex`), the engine's `context` and every engine name, each in any
/// spelling a case-insensitive volume opens as it. Takes the hooks, the project folder and the
/// name. Returns true when agents never write it.
pub fn never_written(hooks: &AccessHooks, root: &Path, name: &str) -> bool {
    name.starts_with('.')
        || crate::paths::names_one_of(name, &[CONTEXT_NAME])
        || crate::paths::names_one_of(name, &engine_names(hooks, root))
}

/// The top-level names in the project folder `root` that belong to the engine: `.git`,
/// `.crazyagent` and `graphify-out`, and in a project made before the projects home, the
/// state it keeps there.
/// Takes the hooks and the project folder. Returns the names.
pub fn engine_names(hooks: &AccessHooks, root: &Path) -> Vec<&'static str> {
    let mut names = ENGINE_NAMES.to_vec();
    if (hooks.state_folder)(root) == root {
        names.extend(LEGACY_STATE_NAMES);
    }
    names
}

#[cfg(test)]
mod tests;
