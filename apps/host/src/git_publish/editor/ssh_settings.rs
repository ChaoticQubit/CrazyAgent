//! The files ssh takes the owner's settings from: the first one and all that `Include` lines
//! lead to, found as ssh finds them. A line that may or may not count is followed too, so what
//! is judged is never less than what ssh reads.

use std::collections::{HashSet, VecDeque};
use std::fs::{self, File};
use std::io::ErrorKind::{NotADirectory, NotFound};
use std::io::Read as _;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::FileTypeExt as _;
use std::path::{Path, PathBuf};

use super::pattern::{fits, is_pattern};
use super::sign_in::{Trust, theirs};

/// The most files one after the other that ssh follows from the first one.
const DEEP_MAX: usize = 16;
/// The most files that are followed, and the most bytes one may have.
const FILES_MAX: usize = 1024;
const FILE_BYTES_MAX: u64 = 1 << 20;
/// What ssh takes for a space between the words of a line.
const SPACES: [char; 4] = [' ', '\t', '\r', '\n'];

/// One file of settings and the line that includes it, none for the first file.
struct Named {
    file: PathBuf,
    by: Option<Line>,
    deep: usize,
}

/// A line of a file of settings, for the owner to find.
#[derive(Clone)]
struct Line {
    file: String,
    number: usize,
}

impl Line {
    fn words(&self) -> String {
        format!("line {} of `{}`", self.number, self.file)
    }

    /// The sentence for a line whose files are not certain.
    fn unclear(&self) -> String {
        format!(
            "Line {} of `{}` includes files by a name the editor cannot follow. Write the whole \
             path of each file there, or use your own terminal.",
            self.number, self.file
        )
    }

    /// The sentence for a line past the depth ssh follows.
    fn too_deep(&self) -> String {
        format!(
            "Line {} of `{}` includes one more file than the {DEEP_MAX} in a row that ssh \
             follows. Include it from an earlier file, or use your own terminal.",
            self.number, self.file
        )
    }
}

/// A path as the owner knows it, with `~` for their home.
fn shown(path: &Path, home: &Path) -> String {
    match path.strip_prefix(home) {
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => path.display().to_string(),
    }
}

/// The first word of a line and what follows it, as ssh takes the two apart: a space, one `=` or
/// a quote ends the word. Output: none when a quote is left open.
fn first_word(line: &str) -> Option<(String, &str)> {
    let end = line.find(|mark| SPACES.contains(&mark) || mark == '"' || mark == '=');
    let (word, rest) = line.split_at(end.unwrap_or(line.len()));
    if let Some(quoted) = rest.strip_prefix('"') {
        let (more, rest) = quoted.split_once('"')?;
        return Some((format!("{word}{more}"), rest.trim_start_matches(SPACES)));
    }
    let after = rest.trim_start_matches(SPACES);
    let after = after.strip_prefix('=').unwrap_or(after);
    Some((word.to_owned(), after.trim_start_matches(SPACES)))
}

/// The words after a line's first, as ssh takes them apart, up to a comment. Output: none when a
/// quote is left open.
fn further_words(text: &str) -> Option<Vec<String>> {
    let mut words = Vec::new();
    let mut marks = text.chars().peekable();
    while let Some(&start) = marks.peek() {
        if start == ' ' || start == '\t' {
            marks.next();
            continue;
        }
        if start == '#' {
            break;
        }
        let (mut word, mut quote) = (String::new(), None);
        while let Some(mark) = marks.next() {
            let escaped =
                |next: &char| "'\"\\".contains(*next) || (quote.is_none() && *next == ' ');
            match quote {
                _ if mark == '\\' => word.push(marks.next_if(escaped).unwrap_or(mark)),
                Some(open) if mark == open => quote = None,
                None if mark == '"' || mark == '\'' => quote = Some(mark),
                None if mark == ' ' || mark == '\t' => break,
                _ => word.push(mark),
            }
        }
        if quote.is_some() {
            return None;
        }
        words.push(word);
    }
    Some(words)
}

/// The names a line includes. Output: nothing for any other line, or an error for an `Include`
/// whose names only ssh can work out.
fn included(line: &[u8]) -> Result<Vec<String>, ()> {
    let ends = |mark: &u8| *mark == 0;
    let read = line.split(ends).next().unwrap_or_default();
    let text = String::from_utf8_lossy(read);
    let text = text.trim_end_matches([' ', '\t', '\r', '\n', '\u{c}']);
    let first = first_word(text).and_then(|(word, rest)| match word.is_empty() {
        true => first_word(rest),
        false => Some((word, rest)),
    });
    let Some((_, rest)) = first.filter(|(word, _)| word.eq_ignore_ascii_case("include")) else {
        return Ok(Vec::new());
    };
    let names = further_words(rest).ok_or(())?;
    let of_another = |name: &str| name.starts_with('~') && name != "~" && !name.starts_with("~/");
    let unclear = |name: &String| {
        name.is_empty() || name.contains(['%', '$', '\\', '\u{fffd}']) || of_another(name)
    };
    let whole = read.len() == line.len();
    (whole && !names.iter().any(unclear))
        .then_some(names)
        .ok_or(())
}

/// The files one name leads to. Each folder a pattern is looked for in is judged, since who
/// writes there can add a file that fits. Inputs: the name, its line and what decides. Output:
/// the files, those that are not there among them when no pattern names them, or the sentence.
fn files_of(name: &str, line: &Line, trust: &Trust<'_>) -> Result<Vec<PathBuf>, String> {
    let from = match name.strip_prefix('~') {
        Some(rest) => trust.home.join(rest.trim_start_matches('/')),
        None => trust.home.join(".ssh").join(name),
    };
    let from = from.to_str().ok_or_else(|| line.unclear())?;
    let mut found = vec![PathBuf::from("/")];
    for part in from.split('/').filter(|part| !part.is_empty()) {
        if !is_pattern(part) {
            found.iter_mut().for_each(|path| path.push(part));
            continue;
        }
        let mut next = Vec::new();
        for folder in found {
            let what = || {
                let folder = shown(&folder, &trust.home);
                format!("The folder `{folder}`, which {} looks in,", line.words())
            };
            if trust.changeable(&folder) {
                return Err(theirs(&what()));
            }
            let entries = match fs::read_dir(&folder) {
                Err(error) if [NotFound, NotADirectory].contains(&error.kind()) => continue,
                entries => entries.and_then(Iterator::collect::<Result<Vec<_>, _>>),
            };
            let entries = entries.map_err(|_| unread(&what()))?;
            let names = entries.iter().map(fs::DirEntry::file_name);
            let names = names.chain([".", ".."].map(Into::into));
            let fitting = names.filter(|name| fits(part, name.as_bytes()));
            next.extend(fitting.map(|name| folder.join(name)));
            if next.len() > FILES_MAX {
                return Err(too_many());
            }
        }
        found = next;
    }
    Ok(found)
}

/// The sentence for something of the owner's that cannot be read.
fn unread(what: &str) -> String {
    format!(
        "{what} cannot be read by the editor. Make it readable and smaller than 1 MB, or use your \
         own terminal."
    )
}

fn too_many() -> String {
    format!(
        "Your ssh settings include more than {FILES_MAX} files. Include fewer, or use your own \
         terminal."
    )
}

/// What a file holds, nothing for a folder and for one that is not there, as for ssh. Output:
/// none when it cannot be read.
fn text_of(file: &Path) -> Option<Vec<u8>> {
    let about = match fs::metadata(file) {
        Err(error) if [NotFound, NotADirectory].contains(&error.kind()) => return Some(Vec::new()),
        about => about.ok()?,
    };
    let nowhere = about.file_type().is_char_device()
        && fs::canonicalize(file).is_ok_and(|file| file == Path::new("/dev/null"));
    if about.is_dir() || nowhere {
        return Some(Vec::new());
    }
    let mut text = Vec::new();
    let file = about.is_file().then(|| File::open(file).ok()).flatten()?;
    file.take(FILE_BYTES_MAX + 1).read_to_end(&mut text).ok()?;
    (text.len() as u64 <= FILE_BYTES_MAX).then_some(text)
}

/// Judges a file of ssh settings and every file it includes, the nearest first, each once.
/// Inputs: the file and what decides whether an agent can change something. Output: nothing,
/// or the sentence for the first that an agent can change or that is not certain.
pub(super) fn judged(first: PathBuf, trust: &Trust<'_>) -> Result<(), String> {
    let mut seen = HashSet::from([first.clone()]);
    let mut waiting = VecDeque::from([Named {
        file: first,
        by: None,
        deep: 0,
    }]);
    while let Some(Named { file, by, deep }) = waiting.pop_front() {
        let name = shown(&file, &trust.home);
        let what = match &by {
            Some(line) => format!("Your file `{name}`, which {} includes,", line.words()),
            None => format!("Your file `{name}`"),
        };
        if trust.changeable(&file) {
            return Err(theirs(&what));
        }
        let text = text_of(&file).ok_or_else(|| unread(&what))?;
        if let Some(line) = by.filter(|_| deep > DEEP_MAX && file.exists()) {
            return Err(line.too_deep());
        }
        for (at, text) in text.split(|byte| *byte == b'\n').enumerate() {
            let line = Line {
                file: name.clone(),
                number: at + 1,
            };
            for include in included(text).map_err(|()| line.unclear())? {
                let mut files = files_of(&include, &line, trust)?;
                files.retain(|file| seen.insert(file.clone()));
                if seen.len() > FILES_MAX {
                    return Err(too_many());
                }
                waiting.extend(files.into_iter().map(|file| Named {
                    file,
                    by: Some(line.clone()),
                    deep: deep + 1,
                }));
            }
        }
    }
    Ok(())
}
