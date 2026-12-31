use crate::check::{LISTING_INVALID, TOO_LARGE};
use crate::diff::FILES_MAX;
use crate::{LISTING_BYTES_MAX, PATH_BYTES_MAX, PATH_INVALID, object};
use kernel_common::fold::{ascii_fold, same_name};
use std::collections::{BTreeMap, BTreeSet};

/// The most bytes of a whole-tree listing, and of all the folder listings one layout walk
/// reads together.
pub const TREE_BYTES_MAX: usize = 64 * 1024 * 1024;
/// The most folders one layout walk checks, and the most spellings of one folder.
pub const LAYOUT_FOLDERS_MAX: usize = 64;
/// The most folder listings one layout walk reads.
pub const LAYOUT_LISTINGS_MAX: usize = 1024;
/// The most bytes of one `cat-file --batch` header line.
pub const LINK_HEADER_BYTES_MAX: usize = 128;

/// A change that completes a folder git would open as a bare repository.
pub const BARE_REPOSITORY: &str = "check_bare_repository";
/// A link an owner could follow out of the project, into the agents' folder or into a
/// `.git` folder.
pub const LINK_OUTSIDE: &str = "check_link_outside";

/// The names of a git folder's parts, as a case-insensitive volume folds them.
const LAYOUT_NAMES: [&str; 4] = ["head", "objects", "refs", "commondir"];
/// The mode of a folder entry.
const FOLDER_MODE: &str = "040000";
/// The mode of a link entry.
const LINK_MODE: &str = "120000";
/// What an entry that links to a commit of another repository starts with.
const REPOSITORY: &[u8] = b"160000 commit ";

/// What a layout walk needs next: the listing of one tree folder, empty for the root, or
/// its answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Next<'a> {
    List(&'a str),
    Clear,
    Refused(&'static str),
}

/// Where a layout walk stands.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
enum State {
    Wants(String),
    #[default]
    Clear,
    Refused(&'static str),
}

/// A walk over the folders a change put a git folder name in, which tells whether the
/// tree holds a bare-repository layout there in any spelling the volume folds together.
/// It names each folder listing it needs; the caller lists it with `TreeFolder` and feeds
/// it back, so the rule stays free of git.
#[derive(Debug, Default)]
pub struct Layout {
    folders: Vec<Vec<String>>,
    listed: BTreeMap<String, Vec<(String, bool)>>,
    bytes: usize,
    at: usize,
    part: usize,
    spellings: Vec<String>,
    walked: usize,
    found: Vec<String>,
    entries: BTreeSet<(String, bool)>,
    state: State,
}

impl Layout {
    /// Starts a walk over the folders above each changed path part that folds onto a git
    /// folder name. Input: the paths the change adds or changes. Output: the walk, or
    /// [`LISTING_INVALID`] for a path that is not UTF-8, or [`TOO_LARGE`] past
    /// [`LAYOUT_FOLDERS_MAX`] folders.
    pub fn new(paths: &[&[u8]]) -> Result<Layout, &'static str> {
        let mut folders = BTreeSet::new();
        for path in paths {
            let path = std::str::from_utf8(path).map_err(|_| LISTING_INVALID)?;
            let starts = std::iter::once(0).chain(path.match_indices('/').map(|(at, _)| at + 1));
            for (start, name) in starts.zip(path.split('/')) {
                if ascii_fold(name).is_some_and(|folded| LAYOUT_NAMES.contains(&folded.as_str())) {
                    folders.insert(&path[..start.saturating_sub(1)]);
                }
            }
            if folders.len() > LAYOUT_FOLDERS_MAX {
                return Err(TOO_LARGE);
            }
        }
        let split = |folder: &str| {
            let parts = folder.split('/').filter(|part| !part.is_empty());
            parts.map(str::to_owned).collect()
        };
        let mut layout = Layout {
            folders: folders.into_iter().map(split).collect(),
            spellings: vec![String::new()],
            ..Layout::default()
        };
        layout.advance();
        Ok(layout)
    }

    /// What the walk needs next. Output: the folder to list, or the answer.
    pub fn next(&self) -> Next<'_> {
        match self.state {
            State::Wants(ref folder) => Next::List(folder),
            State::Clear => Next::Clear,
            State::Refused(code) => Next::Refused(code),
        }
    }

    /// Takes the `ls-tree -z` listing of the folder [`Layout::next`] names and walks on. A
    /// refusal ends the walk: every later call refuses with the same code. Inputs: the
    /// folder and its listing. Output: nothing, or [`LISTING_INVALID`] for a folder not
    /// asked or a malformed listing, [`TOO_LARGE`] past a bound, or [`BARE_REPOSITORY`].
    pub fn feed(&mut self, folder: &str, stdout: &[u8]) -> Result<(), &'static str> {
        if let State::Refused(code) = self.state {
            return Err(code);
        }
        let taken = self.take(folder, stdout);
        if let Err(code) = taken {
            self.state = State::Refused(code);
        }
        taken
    }

    /// [`Layout::feed`] before a refusal is kept. Inputs and output: as there.
    fn take(&mut self, folder: &str, stdout: &[u8]) -> Result<(), &'static str> {
        if !matches!(&self.state, State::Wants(wanted) if wanted == folder) {
            return Err(LISTING_INVALID);
        }
        if stdout.len() > LISTING_BYTES_MAX {
            return Err(TOO_LARGE);
        }
        self.bytes = self.bytes.saturating_add(stdout.len());
        if self.bytes > TREE_BYTES_MAX {
            return Err(TOO_LARGE);
        }
        let entries = folder_entries(stdout)?;
        self.listed.insert(folder.to_owned(), entries);
        self.advance();
        match self.state {
            State::Refused(code) => Err(code),
            _ => Ok(()),
        }
    }

    /// Walks on from the listings at hand until one is missing or the answer is known: each
    /// folder part keeps the folder entries that may name it in every spelling so far, then
    /// the entries of every spelling decide.
    fn advance(&mut self) {
        loop {
            let Some(parts) = self.folders.get(self.at) else {
                self.state = State::Clear;
                return;
            };
            let Some(spelled) = self.spellings.get(self.walked) else {
                if self.part < parts.len() {
                    if self.found.len() > LAYOUT_FOLDERS_MAX {
                        self.state = State::Refused(TOO_LARGE);
                        return;
                    }
                    self.spellings = std::mem::take(&mut self.found);
                    self.part += 1;
                } else {
                    if bare(&self.entries) {
                        self.state = State::Refused(BARE_REPOSITORY);
                        return;
                    }
                    self.entries.clear();
                    self.spellings = vec![String::new()];
                    self.at += 1;
                    self.part = 0;
                }
                self.walked = 0;
                assert!(self.spellings.len() <= LAYOUT_FOLDERS_MAX);
                continue;
            };
            let Some(listing) = self.listed.get(spelled) else {
                if self.listed.len() >= LAYOUT_LISTINGS_MAX {
                    self.state = State::Refused(TOO_LARGE);
                } else {
                    self.state = State::Wants(spelled.clone());
                }
                return;
            };
            if let Some(part) = parts.get(self.part) {
                for (name, file) in listing {
                    if !file && same_name(name, part) {
                        self.found.push(if spelled.is_empty() {
                            name.clone()
                        } else {
                            format!("{spelled}/{name}")
                        });
                    }
                }
            } else {
                for (name, file) in listing {
                    if let Some(folded) = ascii_fold(name) {
                        self.entries.insert((folded, *file));
                    }
                }
            }
            self.walked += 1;
        }
    }
}

/// Tells whether one folder's folded entries make a bare repository: a `head` that is no
/// folder beside a `commondir`, or beside both `objects` and `refs` of any type. Input:
/// the entries. Output: the answer.
fn bare(entries: &BTreeSet<(String, bool)>) -> bool {
    let names: BTreeSet<&str> = entries.iter().map(|(name, _)| name.as_str()).collect();
    let store = names.contains("objects") && names.contains("refs");
    entries.contains(&("head".to_owned(), true)) && (store || names.contains("commondir"))
}

/// The NUL-ended records of a listing: empty for empty input, else every record non-empty
/// and the last one ended. Input: the listing. Output: the records, or
/// [`LISTING_INVALID`].
fn records(stdout: &[u8]) -> Result<Vec<&[u8]>, &'static str> {
    if stdout.is_empty() {
        return Ok(Vec::new());
    }
    let body = stdout.strip_suffix(b"\0").ok_or(LISTING_INVALID)?;
    let all: Vec<&[u8]> = body.split(|byte| *byte == 0).collect();
    if all.iter().any(|record| record.is_empty()) {
        return Err(LISTING_INVALID);
    }
    Ok(all)
}

/// Splits one tree record at its tab into the header's space-separated fields and the
/// path. Inputs: the record and the field count. Output: the fields and the path bytes,
/// or [`LISTING_INVALID`].
fn tree_record(record: &[u8], count: usize) -> Result<(Vec<&str>, &[u8]), &'static str> {
    let tab = record
        .iter()
        .position(|byte| *byte == b'\t')
        .ok_or(LISTING_INVALID)?;
    let head = std::str::from_utf8(&record[..tab]).map_err(|_| LISTING_INVALID)?;
    let fields: Vec<&str> = head.split(' ').filter(|field| !field.is_empty()).collect();
    let path = &record[tab + 1..];
    let mode_ok =
        |mode: &str| mode.len() == 6 && mode.bytes().all(|byte| matches!(byte, b'0'..=b'7'));
    let kind_ok = |mode: &str, kind: &str| match kind {
        "tree" => mode == FOLDER_MODE,
        "blob" | "commit" => mode != FOLDER_MODE,
        _ => false,
    };
    let ok = fields.len() == count
        && mode_ok(fields[0])
        && kind_ok(fields[0], fields[1])
        && object(fields[2]).is_ok()
        && !path.is_empty();
    ok.then_some((fields, path)).ok_or(LISTING_INVALID)
}

/// Reads one `ls-tree -z <tree>:<folder>` listing: each entry's name and whether it is no
/// folder. Input: the listing. Output: the entries, or [`LISTING_INVALID`] for a malformed
/// record or a name that is not one UTF-8 path part.
fn folder_entries(stdout: &[u8]) -> Result<Vec<(String, bool)>, &'static str> {
    let mut entries = Vec::new();
    for record in records(stdout)? {
        let (fields, name) = tree_record(record, 3)?;
        let name = std::str::from_utf8(name).map_err(|_| LISTING_INVALID)?;
        if name.contains('/') {
            return Err(LISTING_INVALID);
        }
        entries.push((name.to_owned(), fields[0] != FOLDER_MODE));
    }
    Ok(entries)
}

/// One link of a tree: its path, its blob id and its target's size in bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TreeLink<'a> {
    pub path: &'a str,
    pub oid: &'a str,
    pub size: usize,
}

/// Reads a `ls-tree -r -z -l` output for the tree's links. Other records are checked for
/// shape and skipped, their paths unread. Input: the output. Output: the links, or
/// [`LISTING_INVALID`], or [`TOO_LARGE`] past [`TREE_BYTES_MAX`] bytes or [`FILES_MAX`]
/// links.
pub fn tree_links(stdout: &[u8]) -> Result<Vec<TreeLink<'_>>, &'static str> {
    if stdout.len() > TREE_BYTES_MAX {
        return Err(TOO_LARGE);
    }
    let mut links = Vec::new();
    for record in records(stdout)? {
        let (fields, path) = tree_record(record, 4)?;
        let size = match fields[3] {
            "-" if fields[1] != "blob" => None,
            digits if digits.bytes().all(|byte| byte.is_ascii_digit()) => {
                Some(digits.parse::<usize>().map_err(|_| LISTING_INVALID)?)
            }
            _ => return Err(LISTING_INVALID),
        };
        if fields[0] != LINK_MODE {
            continue;
        }
        let (Some(size), "blob") = (size, fields[1]) else {
            return Err(LISTING_INVALID);
        };
        let path = std::str::from_utf8(path).map_err(|_| LISTING_INVALID)?;
        if links.len() == FILES_MAX {
            return Err(TOO_LARGE);
        }
        links.push(TreeLink {
            path,
            oid: fields[2],
            size,
        });
    }
    assert!(links.len() <= FILES_MAX);
    Ok(links)
}

/// The `cat-file --batch` input that reads the targets of the links short enough to
/// check: each id on its own line. Input: the links. Output: the input.
pub fn batch_input(links: &[TreeLink<'_>]) -> Vec<u8> {
    let mut input = Vec::new();
    for link in links.iter().filter(|link| link.size <= PATH_BYTES_MAX) {
        input.extend_from_slice(link.oid.as_bytes());
        input.push(b'\n');
    }
    input
}

/// Reads the `cat-file --batch` output for [`batch_input`]'s ids: for each, the header
/// `<id> blob <size>`, the target and a newline, and nothing after the last. Inputs: the
/// output and the links. Output: each link's target in order, none for a link longer than
/// [`PATH_BYTES_MAX`], or [`LISTING_INVALID`].
pub fn targets<'a>(
    stdout: &'a [u8],
    links: &[TreeLink<'_>],
) -> Result<Vec<Option<&'a [u8]>>, &'static str> {
    let mut rest = stdout;
    let mut read = Vec::with_capacity(links.len());
    for link in links {
        if link.size > PATH_BYTES_MAX {
            read.push(None);
            continue;
        }
        let end = rest
            .iter()
            .take(LINK_HEADER_BYTES_MAX + 1)
            .position(|byte| *byte == b'\n')
            .ok_or(LISTING_INVALID)?;
        if rest[..end] != *format!("{} blob {}", link.oid, link.size).as_bytes() {
            return Err(LISTING_INVALID);
        }
        let body = rest
            .get(end + 1..end + 1 + link.size)
            .ok_or(LISTING_INVALID)?;
        if rest.get(end + 1 + link.size) != Some(&b'\n') {
            return Err(LISTING_INVALID);
        }
        rest = &rest[end + 2 + link.size..];
        read.push(Some(body));
    }
    if !rest.is_empty() {
        return Err(LISTING_INVALID);
    }
    assert_eq!(read.len(), links.len());
    Ok(read)
}

/// Refuses a tree whose links an owner could follow out of the project, into the agents'
/// folder or into a `.git` folder, as 2.4.4's `check_links`: each changed link needs an
/// ASCII path and a relative UTF-8 target without NUL, with ASCII names and `..` only
/// before its first name, that stays in the tree, passes through no other link and enters
/// neither; no other link may pass through or end at a changed one, and one whose target
/// cannot be resolved by name counts as passing through. A part that is not ASCII matches
/// any name the volume could fold it onto. Inputs: the changed link paths, the tree's links,
/// their targets and the agents' folder parts, empty when it is outside the checkout.
/// Output: Ok, or [`LINK_OUTSIDE`], [`LISTING_INVALID`] or [`PATH_INVALID`].
pub fn links_inside(
    changed: &[&[u8]],
    links: &[TreeLink<'_>],
    targets: &[Option<&[u8]>],
    agents: &[&str],
) -> Result<(), &'static str> {
    let plain = |part: &&str| {
        !part.is_empty()
            && part.is_ascii()
            && !part.contains(['/', '\\'])
            && *part != "."
            && *part != ".."
    };
    if !agents.iter().all(plain) {
        return Err(PATH_INVALID);
    }
    if targets.len() != links.len() {
        return Err(LISTING_INVALID);
    }
    if changed.is_empty() {
        return Ok(());
    }
    let mut fresh = BTreeSet::new();
    for path in changed {
        if !path.is_ascii() {
            return Err(LINK_OUTSIDE);
        }
        fresh.insert(String::from_utf8_lossy(path).to_ascii_lowercase());
    }
    let every: BTreeSet<String> = links
        .iter()
        .map(|link| link.path.to_ascii_lowercase())
        .collect();
    if !fresh.is_subset(&every) {
        return Err(LISTING_INVALID);
    }
    let folded: Vec<&str> = every
        .iter()
        .filter(|path| !path.is_ascii())
        .map(String::as_str)
        .collect();
    for (link, target) in links.iter().zip(targets) {
        let outside = if fresh.contains(&link.path.to_ascii_lowercase()) {
            !fresh_inside(link.path, *target, agents, &every, &folded)
        } else {
            target.is_some_and(|target| passes_through(link.path, target, &fresh))
        };
        if outside {
            return Err(LINK_OUTSIDE);
        }
    }
    Ok(())
}

/// Resolves a link's target by name from the link's folder. Inputs: the link path, its
/// target and a check asked about the walk each time a name is added to it. Output: the
/// parts the target ends at, or none when it is absolute, holds a NUL, climbs above the
/// tree or the check refuses a step.
fn follow<'a>(
    path: &'a str,
    target: &'a str,
    refused: impl Fn(&[&str]) -> bool,
) -> Option<Vec<&'a str>> {
    if target.starts_with('/') || target.contains('\0') {
        return None;
    }
    let mut walk: Vec<&str> = path.split('/').collect();
    walk.pop();
    for part in target.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                walk.pop()?;
            }
            name => {
                walk.push(name);
                if refused(&walk) {
                    return None;
                }
            }
        }
    }
    Some(walk)
}

/// Tells whether one changed link stays inside under [`links_inside`]'s rule; a target
/// holding a NUL never does, since the installed link would stop at it. Inputs: its path,
/// its target, the agents' folder parts, every link path in ASCII lower case and those of
/// them that are not ASCII. Output: true when it stays inside.
fn fresh_inside(
    path: &str,
    target: Option<&[u8]>,
    agents: &[&str],
    links: &BTreeSet<String>,
    folded: &[&str],
) -> bool {
    let Some(Ok(target)) = target.map(std::str::from_utf8) else {
        return false;
    };
    let is_link = |walk: &[&str]| {
        links.contains(&walk.join("/").to_ascii_lowercase())
            || folded.iter().any(|name| folds_onto(name, walk))
    };
    let mut downward = target
        .split('/')
        .skip_while(|part| matches!(*part, "" | "." | ".."));
    if target.is_empty() || !downward.all(|part| part != ".." && part.is_ascii()) {
        return false;
    }
    let behind_a_link = path
        .match_indices('/')
        .any(|(at, _)| is_link(&path[..at].split('/').collect::<Vec<_>>()));
    !behind_a_link
        && follow(path, target, is_link).is_some_and(|end| {
            !entered(&end, agents) && !end.iter().any(|part| part.eq_ignore_ascii_case(".git"))
        })
}

/// Tells whether a walk may name a link path on a volume that folds names: every part of
/// the one may name the same entry as the matching part of the other. Inputs: the link
/// path and the walk's parts. Output: true when it may.
fn folds_onto(link: &str, walk: &[&str]) -> bool {
    let mut parts = link.split('/');
    let every = walk
        .iter()
        .all(|step| parts.next().is_some_and(|part| same_name(part, step)));
    every && parts.next().is_none()
}

/// Tells whether a walk starts with the agents' folder; never for an empty one. A
/// compared part that is not ASCII counts as entering it, since the volume may fold it to
/// an ASCII name. Inputs: the walk's parts and the agents' folder parts. Output: true
/// when it enters.
fn entered(walk: &[&str], agents: &[&str]) -> bool {
    let apart = walk
        .iter()
        .zip(agents)
        .find(|(part, agent)| !part.eq_ignore_ascii_case(agent));
    match apart {
        Some((part, _)) => !part.is_ascii(),
        None => !agents.is_empty() && walk.len() >= agents.len(),
    }
}

/// Tells whether another link of the tree, resolved by name from its folder, passes
/// through or ends at a changed link. A step that is not ASCII matches any changed link
/// the volume could fold it onto. A target it cannot resolve by name, one not UTF-8,
/// absolute, holding a NUL or walking above the tree, counts as passing through. Inputs:
/// its path, its target and the changed link paths in ASCII lower case. Output: true
/// when it does.
fn passes_through(path: &str, target: &[u8], fresh: &BTreeSet<String>) -> bool {
    let changed = |walk: &[&str]| {
        let unsure = walk.iter().any(|step| !step.is_ascii());
        let exact = walk.join("/").to_ascii_lowercase();
        fresh.contains(&exact) || (unsure && fresh.iter().any(|link| folds_onto(link, walk)))
    };
    std::str::from_utf8(target).map_or(true, |target| follow(path, target, changed).is_none())
}

/// The links to commits of other repositories in what [`crate::Verb::Links`] printed. Output: the
/// path of each with its commit.
///
/// # Errors
///
/// [`LISTING_INVALID`] for a listing that is cut or not well formed.
pub fn links(out: &[u8]) -> Result<Vec<(&[u8], &str)>, &'static str> {
    if out.is_empty() {
        return Ok(Vec::new());
    }
    let entries = out.strip_suffix(b"\0").ok_or(LISTING_INVALID)?;
    let mut links = Vec::new();
    for entry in entries.split(|byte| *byte == 0) {
        let tab = entry.iter().position(|byte| *byte == b'\t');
        let (head, path) = entry.split_at(tab.ok_or(LISTING_INVALID)?);
        let Some(commit) = head.strip_prefix(REPOSITORY) else {
            continue;
        };
        let commit = std::str::from_utf8(commit).map_err(|_| LISTING_INVALID)?;
        links.push((&path[1..], object(commit).map_err(|_| LISTING_INVALID)?));
    }
    Ok(links)
}

#[cfg(test)]
mod tests;
