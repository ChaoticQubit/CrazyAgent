use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

/// The id names no harness in the catalog.
pub const UNKNOWN: &str = "harness_unknown";

/// The version line names no version among its first words.
pub const VERSION_UNREADABLE: &str = "harness_version_unreadable";

/// The version output is over `VERSION_LINE_BYTES_MAX` bytes.
pub const VERSION_TOO_LONG: &str = "harness_version_too_long";

/// The path is not absolute: no leading `/`, drive (`C:\`, `C:/`) or `\\`.
pub const PATH_NOT_ABSOLUTE: &str = "harness_path_not_absolute";

/// The path holds a `..` component.
pub const PATH_PARENT: &str = "harness_path_parent";

/// The path is over `PATH_BYTES_MAX` bytes.
pub const PATH_TOO_LONG: &str = "harness_path_too_long";

/// The path's file name is not one of the harness's programs.
pub const PATH_NOT_PROGRAM: &str = "harness_path_not_program";

/// The path is not one of the harness's kept candidates.
pub const PATH_NOT_FOUND: &str = "harness_path_not_found";

/// More refused folders were given than `REFUSED_FOLDERS_MAX`.
pub const FOLDERS_TOO_MANY: &str = "harness_folders_too_many";

/// The most found paths kept for one harness; later ones are dropped.
pub const CANDIDATES_MAX: usize = 16;

/// The most bytes of one path.
pub const PATH_BYTES_MAX: usize = 1024;

/// The most bytes of a CLI's whole version output.
pub const VERSION_LINE_BYTES_MAX: usize = 256;

/// The most bytes of one version word.
pub const VERSION_BYTES_MAX: usize = 64;

/// The most dotted numbers in one version.
pub const VERSION_PARTS_MAX: usize = 6;

/// The most words of the version line searched for the version.
pub const VERSION_WORDS_MAX: usize = 8;

/// The most folders whose paths the filter drops.
pub const REFUSED_FOLDERS_MAX: usize = 8;

const _: () = assert!(VERSION_PARTS_MAX * 2 <= VERSION_BYTES_MAX);
const _: () = assert!(VERSION_BYTES_MAX <= VERSION_LINE_BYTES_MAX);

/// One harness CLI: its catalog id, the name the owner reads, and the file names its
/// program has, the Windows ones included.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Harness {
    pub id: &'static str,
    pub name: &'static str,
    pub programs: &'static [&'static str],
}

/// Every harness, in the order the screen lists them.
const CATALOG: [Harness; 2] = [
    Harness {
        id: "claude-code",
        name: "Claude Code",
        programs: &["claude", "claude.exe", "claude.cmd"],
    },
    Harness {
        id: "codex",
        name: "Codex",
        programs: &["codex", "codex.exe", "codex.cmd"],
    },
];

/// Lists every harness the app knows, Claude Code first. Input: none. Output: the
/// catalog, in its fixed order.
pub fn catalog() -> &'static [Harness] {
    &CATALOG
}

/// Finds one harness by its exact catalog id. Input: the id. Output: the harness, or
/// `UNKNOWN` for any other text.
pub fn harness(id: &str) -> Result<&'static Harness, &'static str> {
    CATALOG
        .iter()
        .find(|harness| harness.id == id)
        .ok_or(UNKNOWN)
}

/// A version: two to `VERSION_PARTS_MAX` numbers, the parts past `count` held at zero so
/// two versions compare part by part with a missing part as zero.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Version {
    parts: [u64; VERSION_PARTS_MAX],
    count: usize,
}

impl Version {
    /// The version's numbers, in order. Input: none. Output: two to `VERSION_PARTS_MAX`
    /// numbers.
    pub fn parts(&self) -> &[u64] {
        &self.parts[..self.count]
    }
}

/// How an installed version stands against a given one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Order {
    Older,
    Same,
    Newer,
}

/// Reads the version a CLI prints: among the first `VERSION_WORDS_MAX` words of the first
/// line, the first that is a plain version after one optional leading `v`. Input: the
/// whole version output. Output: the version, `VERSION_TOO_LONG` past the bound, or
/// `VERSION_UNREADABLE`.
pub fn version(output: &str) -> Result<Version, &'static str> {
    if output.len() > VERSION_LINE_BYTES_MAX {
        return Err(VERSION_TOO_LONG);
    }
    output
        .lines()
        .next()
        .into_iter()
        .flat_map(str::split_whitespace)
        .take(VERSION_WORDS_MAX)
        .find_map(|word| plain(word.strip_prefix('v').unwrap_or(word)))
        .ok_or(VERSION_UNREADABLE)
}

/// Reads one word as a plain version: two to `VERSION_PARTS_MAX` ASCII-digit numbers that
/// fit a `u64`, joined by single dots, at most `VERSION_BYTES_MAX` bytes. Input: the word.
/// Output: the version, or none.
fn plain(word: &str) -> Option<Version> {
    if word.len() > VERSION_BYTES_MAX {
        return None;
    }
    let mut parts = [0u64; VERSION_PARTS_MAX];
    let mut count = 0;
    for part in word.split('.') {
        if count == VERSION_PARTS_MAX
            || part.is_empty()
            || !part.bytes().all(|byte| byte.is_ascii_digit())
        {
            return None;
        }
        parts[count] = part.parse().ok()?;
        count += 1;
    }
    if count < 2 {
        return None;
    }
    assert!(count <= VERSION_PARTS_MAX);
    assert!(parts[count..].iter().all(|part| *part == 0));
    Some(Version { parts, count })
}

/// Compares an installed version with a given one, part by part as numbers, a missing part
/// counting as zero. Inputs: the installed and the given version. Output: older, same or
/// newer.
pub fn compare(installed: &Version, given: &Version) -> Order {
    match installed.parts.cmp(&given.parts) {
        core::cmp::Ordering::Less => Order::Older,
        core::cmp::Ordering::Equal => Order::Same,
        core::cmp::Ordering::Greater => Order::Newer,
    }
}

/// How an absolute path is spelled: Unix, with a leading `/`, or Windows, with a drive or
/// `\\`, whose components and names compare without ASCII case.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Shape {
    Unix,
    Windows,
}

/// The shape of an absolute path. Input: the path. Output: its shape, or none for a path
/// that is not absolute.
fn shape(path: &str) -> Option<Shape> {
    let bytes = path.as_bytes();
    if bytes.first() == Some(&b'/') {
        return Some(Shape::Unix);
    }
    let drive = bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/');
    (drive || path.starts_with("\\\\")).then_some(Shape::Windows)
}

/// The non-empty components of a path under its shape: split on `/` for Unix, where `\` is
/// part of a name, and on `/` and `\` for Windows. Inputs: the shape and the path. Output:
/// the components, in order.
pub(crate) fn components(shape: Shape, path: &str) -> impl Iterator<Item = &str> {
    let windows = shape == Shape::Windows;
    path.split(move |c: char| c == '/' || (windows && c == '\\'))
        .filter(|part| !part.is_empty())
}

/// Whether two names are the same under a path shape: exact on Unix, ASCII case-blind on
/// Windows. Inputs: the shape and the names. Output: the answer.
fn same_name(shape: Shape, one: &str, other: &str) -> bool {
    match shape {
        Shape::Unix => one == other,
        Shape::Windows => one.eq_ignore_ascii_case(other),
    }
}

/// Checks a path's bound, that it is absolute and that it has no `..` component. Input:
/// the path. Output: its shape, or `PATH_TOO_LONG`, `PATH_NOT_ABSOLUTE` or `PATH_PARENT`.
pub(crate) fn checked(path: &str) -> Result<Shape, &'static str> {
    if path.len() > PATH_BYTES_MAX {
        return Err(PATH_TOO_LONG);
    }
    let shape = shape(path).ok_or(PATH_NOT_ABSOLUTE)?;
    if components(shape, path).any(|part| part == "..") {
        return Err(PATH_PARENT);
    }
    Ok(shape)
}

/// Whether a path's file name is one of the harness's programs. Inputs: the harness, the
/// path's shape and the path. Output: the answer.
fn is_program(harness: &Harness, shape: Shape, path: &str) -> bool {
    components(shape, path).last().is_some_and(|name| {
        harness
            .programs
            .iter()
            .any(|program| same_name(shape, name, program))
    })
}

/// Whether a path lies in a folder: the folder has the path's shape and its components
/// begin the path's, name by name. Inputs: the path's shape, the path and the folder.
/// Output: the answer.
pub(crate) fn under(shape: Shape, path: &str, folder: &str) -> bool {
    if self::shape(folder) != Some(shape) {
        return false;
    }
    let mut parts = components(shape, path);
    components(shape, folder).all(|want| {
        parts
            .next()
            .is_some_and(|part| same_name(shape, part, want))
    })
}

/// Whether two paths of one shape name the same file, component by component. Inputs:
/// the shape and the paths. Output: the answer.
pub(crate) fn same_path(shape: Shape, one: &str, other: &str) -> bool {
    if self::shape(other) != Some(shape) {
        return false;
    }
    let mut others = components(shape, other);
    components(shape, one).all(|part| {
        others
            .next()
            .is_some_and(|theirs| same_name(shape, part, theirs))
    }) && others.next().is_none()
}

/// Keeps, in order, the found paths a harness may use: absolute, within the bound, with no
/// `..`, named as one of its programs and outside every refused folder; at most
/// `CANDIDATES_MAX`, the rest dropped. Inputs: the harness, the found paths and the
/// refused folders. Output: the kept paths, or `FOLDERS_TOO_MANY`.
pub fn kept<'a>(
    harness: &Harness,
    candidates: &[&'a str],
    refused: &[&str],
) -> Result<Vec<&'a str>, &'static str> {
    if refused.len() > REFUSED_FOLDERS_MAX {
        return Err(FOLDERS_TOO_MANY);
    }
    let mut out = Vec::new();
    for candidate in candidates {
        if out.len() == CANDIDATES_MAX {
            break;
        }
        let Ok(shape) = checked(candidate) else {
            continue;
        };
        if is_program(harness, shape, candidate)
            && !refused.iter().any(|folder| under(shape, candidate, folder))
        {
            out.push(*candidate);
        }
    }
    assert!(out.len() <= CANDIDATES_MAX);
    Ok(out)
}

/// Checks the one path an owner chooses for a harness: within the bound, absolute, with no
/// `..`, named as one of its programs and one of its kept candidates. Inputs: the harness,
/// the chosen path and the kept candidates. Output: Ok, or the code of the first check it
/// fails.
pub fn chosen(harness: &Harness, path: &str, kept: &[&str]) -> Result<(), &'static str> {
    let shape = checked(path)?;
    if !is_program(harness, shape, path) {
        return Err(PATH_NOT_PROGRAM);
    }
    if kept
        .iter()
        .any(|candidate| same_path(shape, path, candidate))
    {
        Ok(())
    } else {
        Err(PATH_NOT_FOUND)
    }
}

/// The id the harnesses plugin keeps its storage under.
pub const PLUGIN: &str = "harnesses";

/// The storage key of the file the owner chose for a harness. Input: the harness. Output:
/// the key.
pub fn path_key(harness: &Harness) -> String {
    format!("path/{}", harness.id)
}

/// Which file of a harness runs, out of what a search of this computer found.
#[derive(Debug, PartialEq, Eq)]
pub struct Running<'a> {
    /// The found paths the harness may use, as [`kept`] keeps them.
    pub candidates: Vec<&'a str>,
    /// The file that runs, none when the search found no usable one.
    pub path: Option<&'a str>,
    /// Whether the owner chose a file the search no longer finds, so another runs.
    pub gone: bool,
}

/// Decides which file of a harness runs: the owner's chosen one while the search finds it,
/// else the first found. Inputs: the harness, the paths the search finds now and the stored
/// choice. Output: the decision, or the code of [`kept`].
pub fn running<'a>(
    harness: &Harness,
    found: &[&'a str],
    saved: Option<&[u8]>,
) -> Result<Running<'a>, &'static str> {
    let candidates = kept(harness, found, &[])?;
    let chosen = saved
        .and_then(|saved| core::str::from_utf8(saved).ok())
        .and_then(|saved| Some((checked(saved).ok()?, saved)))
        .and_then(|(shape, saved)| {
            candidates
                .iter()
                .copied()
                .find(|one| same_path(shape, saved, one))
        });
    Ok(Running {
        path: chosen.or_else(|| candidates.first().copied()),
        gone: saved.is_some() && chosen.is_none(),
        candidates,
    })
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod bounds_tests {
    use super::{VERSION_UNREADABLE, VERSION_WORDS_MAX, version};

    #[test]
    fn the_version_is_read_from_the_first_words_of_the_first_line_only() {
        let read = |text: &str| version(text).map(drop);
        assert_eq!(read("tool v1.2.3 (x)"), Ok(()));
        assert_eq!(read("vv1.2.3"), Err(VERSION_UNREADABLE));
        assert_eq!(read(""), Err(VERSION_UNREADABLE));
        assert_eq!(read("tool\n1.2.3"), Err(VERSION_UNREADABLE));
        assert_eq!(
            read(&["w "; VERSION_WORDS_MAX].concat()),
            Err(VERSION_UNREADABLE)
        );
        assert_eq!(
            read(&(["w "; VERSION_WORDS_MAX].concat() + "1.2.3")),
            Err(VERSION_UNREADABLE)
        );
    }
}
