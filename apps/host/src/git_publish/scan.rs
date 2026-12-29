//! The secret check over every byte a push would send: each file of each commit, each commit
//! as git stores it, each name and the branch, read from the private copy of the objects. A
//! finding names the path, the line and the kind, never the text.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead, Read as _, Seek};

use sdk::generated::git_publish::{Finding, Scan};

use super::FAILED;
use super::confined::{Call, STORE, Work};
use super::ignores;
use super::secrets::{self, FILE_FINDINGS_MAX, Hits, NAMED_VALUE, Pace};

const PATH_INVALID: &str = "github_publish_path_invalid";
pub(super) const TOO_LARGE: &str = "github_publish_too_large";

const WORKFLOWS: &str = ".github/workflows/";
const PRIVATE: &str = "github_publish_private_folder";
pub(super) const FILES_MAX: usize = 20_000;
pub(super) const BYTES_MAX: u64 = 200 << 20;
pub(super) const LISTING_BYTES_MAX: u64 = 16 << 20;
const PATH_BYTES_MAX: usize = 1024;
const FINDINGS_MAX: usize = 64;
/// The most paths one reply names.
pub(super) const PATHS_SHOWN_MAX: usize = 64;
const HEADER_BYTES_MAX: usize = 128;
/// The bytes of an object's id in a tree.
const TREE_ID_BYTES: usize = 20;

/// The findings so far, cut at the wire's bound.
#[derive(Default)]
struct Found {
    lines: BTreeSet<(String, u32, &'static str)>,
    more: bool,
}

impl Found {
    fn insert(&mut self, path: &str, line: u32, kind: &'static str) {
        let finding = (secrets::shown(path), line, kind);
        if self.lines.len() < FINDINGS_MAX {
            self.lines.insert(finding);
        } else if !self.lines.contains(&finding) {
            self.more = true;
        }
    }

    /// Keeps what a content held under one of its paths.
    fn keep(&mut self, path: &str, hits: &Hits) {
        assert!(hits.lines.len() <= FILE_FINDINGS_MAX);
        let settings = secrets::settings_file(path);
        self.more |= hits.more;
        for (line, kind) in &hits.lines {
            if settings || *kind != NAMED_VALUE {
                self.insert(path, *line, kind);
            }
        }
    }

    /// Looks at a name itself, which a finding gives as line 0.
    fn name(&mut self, name: &str) {
        if let Some(kind) = secrets::in_name(name) {
            self.insert(name, 0, kind);
        }
    }

    fn reply(self, head: Option<&str>, older: &[&String]) -> Scan {
        assert!(self.lines.len() <= FINDINGS_MAX);
        assert!(!self.more || !self.lines.is_empty());
        Scan {
            head: head.map(str::to_owned),
            older: older
                .iter()
                .take(PATHS_SHOWN_MAX)
                .map(|path| secrets::shown(path))
                .collect(),
            older_count: u32::try_from(older.len()).unwrap_or(u32::MAX),
            findings: self
                .lines
                .into_iter()
                .map(|(path, line, kind)| Finding {
                    path,
                    line,
                    kind: kind.to_owned(),
                })
                .collect(),
            more: self.more,
        }
    }
}

/// Every path any commit has had, and those of each blob.
#[derive(Default)]
struct Named {
    paths: BTreeSet<String>,
    blobs: BTreeMap<String, BTreeSet<String>>,
}

/// The paths of every commit, as `log --raw -z` lists them.
fn named(listed: &[u8]) -> Result<Named, &'static str> {
    let mut all = Named::default();
    let mut fields = listed.split(|byte| *byte == 0);
    while let Some(field) = fields.next() {
        let start = field.iter().position(|byte| *byte != b'\n');
        let field = &field[start.unwrap_or(field.len())..];
        if field.is_empty() {
            continue;
        }
        let meta = std::str::from_utf8(field)
            .ok()
            .and_then(|meta| meta.strip_prefix(':'))
            .ok_or(FAILED)?;
        let mut words = meta.split(' ');
        let (mode, id) = (words.nth(1), words.nth(1));
        let (mode, id) = mode.zip(id).ok_or(FAILED)?;
        let path = fields.next().ok_or(FAILED)?;
        let path = std::str::from_utf8(path)
            .ok()
            .filter(|path| path.len() <= PATH_BYTES_MAX)
            .ok_or(PATH_INVALID)?;
        all.paths.insert(path.to_owned());
        if mode == "160000" || id.bytes().all(|byte| byte == b'0') {
            continue;
        }
        all.blobs
            .entry(id.to_owned())
            .or_default()
            .insert(path.to_owned());
    }
    Ok(all)
}

/// The names of one tree object that hold a secret.
fn names(mut tree: &[u8], found: &mut BTreeSet<String>) -> Result<(), &'static str> {
    while !tree.is_empty() {
        let space = tree.iter().position(|byte| *byte == b' ').ok_or(FAILED)?;
        let end = tree.iter().position(|byte| *byte == 0).ok_or(FAILED)?;
        let name = tree.get(space + 1..end).ok_or(FAILED)?;
        let name = std::str::from_utf8(name).map_err(|_| PATH_INVALID)?;
        if secrets::in_name(name).is_some() {
            found.insert(name.to_owned());
        }
        tree = tree.get(end + 1 + TREE_ID_BYTES..).ok_or(FAILED)?;
    }
    Ok(())
}

/// The next object's id, type and size, or none at the end.
fn header(from: &mut impl BufRead) -> Result<Option<(String, String, u64)>, &'static str> {
    let mut line = Vec::new();
    let read = from
        .take(HEADER_BYTES_MAX as u64)
        .read_until(b'\n', &mut line)
        .map_err(|_| FAILED)?;
    if read == 0 {
        return Ok(None);
    }
    let line = line.strip_suffix(b"\n").ok_or(FAILED)?;
    let line = std::str::from_utf8(line).map_err(|_| FAILED)?;
    let mut words = line.split(' ');
    match (words.next(), words.next(), words.next(), words.next()) {
        (Some(id), Some(kind), Some(size), None) => {
            let size = size.parse().map_err(|_| FAILED)?;
            Ok(Some((id.to_owned(), kind.to_owned(), size)))
        }
        _ => Err(FAILED),
    }
}

/// Looks through every object of the private copy, each once, whatever number of paths has
/// it. Inputs: the objects as `cat-file --batch` gives them, the paths, the findings so far
/// and the clock. Output: done, or the refusal, with nothing passed over: a blob no path
/// names, or one that is missing, fails the whole scan.
fn objects(
    from: &mut (impl BufRead + Seek),
    named: &Named,
    found: &mut Found,
    pace: &Pace<'_>,
) -> Result<(), &'static str> {
    let mut read = 0;
    let mut in_trees = BTreeSet::new();
    while let Some((id, kind, size)) = header(from)? {
        match kind.as_str() {
            "blob" => {
                let paths = named.blobs.get(&id).ok_or(FAILED)?;
                let settings = paths.iter().any(|path| secrets::settings_file(path));
                let hits = secrets::hits(from, size, settings, pace)?;
                for path in paths {
                    found.keep(path, &hits);
                }
                read += 1;
            }
            "tree" => {
                let mut tree = Vec::new();
                from.take(size).read_to_end(&mut tree).map_err(|_| FAILED)?;
                pace.step(tree.len())?;
                names(&tree, &mut in_trees)?;
            }
            "commit" => {
                let hits = secrets::hits(from, size, false, pace)?;
                found.keep(&format!("commit {}", id.get(..12).ok_or(FAILED)?), &hits);
            }
            _ => return Err(FAILED),
        }
        let mut end = [0];
        from.read_exact(&mut end).map_err(|_| FAILED)?;
        if end != *b"\n" {
            return Err(FAILED);
        }
    }
    if read != named.blobs.len() {
        return Err(FAILED);
    }
    for name in in_trees {
        let listed = named
            .paths
            .iter()
            .any(|path| path.split('/').any(|part| part == name));
        if !listed {
            found.name(&name);
        }
    }
    Ok(())
}

/// What a commit is scanned as: its id, its tree, the commit it was built on, the branch it
/// is pushed to and whether the owner chose to publish the docs.
pub(super) struct Scanned<'c> {
    pub commit: &'c str,
    pub tree: &'c str,
    pub head: Option<&'c str>,
    pub branch: &'c str,
    pub docs: bool,
}

/// Scans everything a commit reaches. Inputs: the work, whose store holds exactly those
/// objects, and the commit. Output: the findings with the paths of the app's own that only
/// older commits hold, and whether any commit has a workflow; or the refusal, one of which is
/// a path of the app's own in the commit's tree.
pub(super) fn scan(work: &Work<'_>, of: &Scanned<'_>) -> Result<(Scan, bool), &'static str> {
    let Scanned { commit, tree, .. } = *of;
    let listing = ["ls-tree", "-r", "-z", "--full-tree", "--name-only", tree];
    let files = work.read(Call::new(STORE, &listing))?;
    if files.iter().filter(|byte| **byte == 0).count() > FILES_MAX {
        return Err(TOO_LARGE);
    }
    let mut now = files.split(|byte| *byte == 0);
    if now.any(|path| ignores::private(path, of.docs)) {
        return Err(PRIVATE);
    }
    let history = [
        "log",
        "--raw",
        "-z",
        "--no-renames",
        "--no-abbrev",
        "--root",
        "-m",
        "--format=",
        commit,
        "--",
    ];
    let named = named(&work.read(Call::new(STORE, &history))?)?;
    let own = |path: &&String| ignores::private(path.as_bytes(), of.docs);
    let older: Vec<&String> = named.paths.iter().filter(own).collect();
    let workflows = named.paths.iter().any(|path| path.starts_with(WORKFLOWS));
    let give_up = || work.give_up();
    let pace = Pace::new(&give_up);
    let mut found = Found::default();
    found.name(of.branch);
    for path in &named.paths {
        pace.step(path.len())?;
        found.name(path);
    }
    let every = ["cat-file", "--batch-all-objects", "--unordered", "--batch"];
    let mut held = work.open(&Call::new(STORE, &every))?;
    objects(&mut held, &named, &mut found, &pace)?;
    Ok((found.reply(of.head, &older), workflows))
}
