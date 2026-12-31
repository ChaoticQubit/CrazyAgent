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

use super::command::Why;
use super::hosts::{Hosts, More};
use super::pattern::{fits, is_pattern};
use super::sign_in::{Trust, shown, theirs};
use super::ssh_names;

/// The most files one after the other that ssh follows from the first one.
const DEEP_MAX: usize = 16;
/// The most files that are followed, and the most bytes one may have.
const FILES_MAX: usize = 1024;
const FILE_BYTES_MAX: u64 = 1 << 20;
/// What decodes to no character.
pub(super) const UNREAD: char = '\u{fffd}';
/// What ssh takes for a space between the words of a line.
const SPACES: [char; 4] = [' ', '\t', '\r', '\n'];

/// One file of settings and the line that includes it, none for the first file.
struct Named {
    file: PathBuf,
    by: Option<Line>,
    deep: usize,
    /// The folder ssh looks in for a file it includes by a short name.
    beside: PathBuf,
    /// Whether the block it is included from may apply. When it does not, ssh runs the commands
    /// of the file's `Match` lines and uses nothing else of it.
    applies: bool,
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

    /// The sentence for a line that names something which is not used.
    fn refused(&self, why: Why) -> String {
        match why {
            Why::Theirs => theirs(&format!("What {} names", self.words())),
            why => why.said(&format!("Line {} of `{}`", self.number, self.file)),
        }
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

/// The keyword of a line and what follows it. Output: none when a quote is left open.
pub(super) fn keyword_of(line: &str) -> Option<(String, &str)> {
    let (word, rest) = first_word(line)?;
    match word.is_empty() {
        true => first_word(rest),
        false => Some((word, rest)),
    }
}

/// The words after a line's first, as ssh takes them apart, up to a comment. Output: none when a
/// quote is left open.
pub(super) fn further_words(text: &str) -> Option<Vec<String>> {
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

/// The part of a line that ssh reads: up to a zero byte and without the spaces at its end.
fn read_of(line: &[u8]) -> String {
    let read = line.split(|mark| *mark == 0).next().unwrap_or_default();
    let text = String::from_utf8_lossy(read);
    text.trim_end_matches([' ', '\t', '\r', '\n', '\u{c}'])
        .to_owned()
}

/// The names a line includes. Inputs: the part ssh reads and whether that is all of the line.
/// Output: nothing for any other line, or an error for an `Include` whose names only ssh can work
/// out.
fn included(text: &str, whole: bool) -> Result<Vec<String>, ()> {
    let first = keyword_of(text);
    let Some((_, rest)) = first.filter(|(word, _)| word.eq_ignore_ascii_case("include")) else {
        return Ok(Vec::new());
    };
    let names = further_words(rest).ok_or(())?;
    let of_another = |name: &str| name.starts_with('~') && name != "~" && !name.starts_with("~/");
    let unclear = |name: &String| {
        name.is_empty() || name.contains(['%', '$', '\\', UNREAD]) || of_another(name)
    };
    (whole && !names.iter().any(unclear))
        .then_some(names)
        .ok_or(())
}

/// The files a pattern fits, those that are not there among them when it is a plain name. Each
/// folder it is looked for in is judged, since who writes there can add a file that fits. Inputs:
/// the pattern, a whole path, and what decides. Output: the files, or the folder that stops it
/// with why it is not used, none when it cannot be read or too much fits there.
pub(super) fn matching(
    pattern: &str,
    trust: &Trust<'_>,
) -> Result<Vec<PathBuf>, (Option<Why>, Option<PathBuf>)> {
    let mut found = vec![PathBuf::from("/")];
    for part in pattern.split('/').filter(|part| !part.is_empty()) {
        if !is_pattern(part) {
            found.iter_mut().for_each(|path| path.push(part));
            continue;
        }
        let mut next = Vec::new();
        for folder in found {
            if trust.changeable(&folder) {
                return Err((Some(Why::Theirs), Some(folder)));
            }
            let entries = match fs::read_dir(&folder) {
                Err(error) if [NotFound, NotADirectory].contains(&error.kind()) => continue,
                entries => entries.and_then(Iterator::collect::<Result<Vec<_>, _>>),
            };
            let Ok(entries) = entries else {
                return Err((None, Some(folder)));
            };
            let names = entries.iter().map(fs::DirEntry::file_name);
            let names = names.chain([".", ".."].map(Into::into));
            let fitting = names.filter(|name| fits(part, name.as_bytes()));
            next.extend(fitting.map(|name| folder.join(name)));
            if next.len() > FILES_MAX {
                return Err((None, None));
            }
        }
        found = next;
    }
    Ok(found)
}

/// The files one included name leads to. Inputs: the name, the folder of a short one, its line and
/// what decides. Output: the files as [`matching`] finds them, or the sentence.
fn files_of(
    name: &str,
    beside: &Path,
    line: &Line,
    trust: &Trust<'_>,
) -> Result<Vec<PathBuf>, String> {
    let from = match name.strip_prefix('~') {
        Some(rest) => trust.home.join(rest.trim_start_matches('/')),
        None => beside.join(name),
    };
    let from = from.to_str().ok_or_else(|| line.unclear())?;
    matching(from, trust).map_err(|(why, folder)| {
        let Some(folder) = folder else {
            return too_many();
        };
        let folder = shown(&folder, &trust.home);
        let what = format!("The folder `{folder}`, which {} looks in,", line.words());
        why.map_or_else(|| unread(&what), |why| why.said(&what))
    })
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

/// The files of settings something leads ssh to, each with the folder in which ssh looks for what
/// it includes by a short name: its own for the settings of the whole computer, else the owner's.
/// Every ssh that is started reads the owner's file and those of the whole computer.
fn read_for(more: &More, trust: &Trust<'_>) -> Vec<(PathBuf, PathBuf)> {
    let folder = trust.home.join(".ssh");
    let starts = !more.programs.is_empty();
    let owners = starts.then(|| folder.join("config"));
    let owners = owners.into_iter().chain(more.settings.iter().cloned());
    let owners = owners.map(|file| (file, folder.clone()));
    let all = more.programs.iter().flat_map(|ssh| trust.all_ssh_of(ssh));
    let all = all.filter_map(|file| Some((file.clone(), file.parent()?.to_owned())));
    owners.chain(all).collect()
}

/// Judges the files of ssh settings something leads to and every file they include: the files
/// themselves and what is named in them by the blocks that may apply to a server. Inputs: what
/// leads there, the servers and what decides whether an agent can change something. Output:
/// nothing, or the sentence for the first that an agent can change or that is not certain.
pub(super) fn judged(first: &More, mut hosts: Hosts, trust: &Trust<'_>) -> Result<(), String> {
    loop {
        let before = hosts.clone();
        judged_once(first, &mut hosts, trust)?;
        if hosts == before {
            return Ok(());
        }
    }
}

/// As [`judged`], once through the files. The servers they lead to are counted among the given
/// ones, for whom a block that was passed over may apply after all.
fn judged_once(first: &More, hosts: &mut Hosts, trust: &Trust<'_>) -> Result<(), String> {
    let mut seen = HashSet::new();
    let mut programs: HashSet<_> = first.programs.iter().cloned().collect();
    let mut waiting = VecDeque::new();
    for (file, beside) in read_for(first, trust) {
        if seen.insert((file.clone(), true)) {
            waiting.push_back(Named {
                file,
                by: None,
                deep: 0,
                beside,
                applies: true,
            });
        }
    }
    while let Some(Named {
        file,
        by,
        deep,
        beside: folder,
        applies: included_for,
    }) = waiting.pop_front()
    {
        let name = shown(&file, &trust.home);
        let what = match &by {
            Some(line) => format!("Your file `{name}`, which {} includes,", line.words()),
            None => format!("Your file `{name}`"),
        };
        trust.settings_file(&file, &what)?;
        let text = text_of(&file).ok_or_else(|| unread(&what))?;
        if let Some(line) = by.filter(|_| deep > DEEP_MAX && file.exists()) {
            return Err(line.too_deep());
        }
        let mut applies = included_for;
        for (at, text) in text.split(|byte| *byte == b'\n').enumerate() {
            let line = Line {
                file: name.clone(),
                number: at + 1,
            };
            let read = read_of(text);
            let mut more = named_on(&read, &mut applies, included_for, hosts, trust)
                .map_err(|why| line.refused(why))?;
            hosts.add(&more);
            more.programs.retain(|ssh| programs.insert(ssh.clone()));
            let settings = read_for(&more, trust).into_iter();
            let mut next: Vec<_> = settings
                .map(|(file, folder)| (file, 0, folder, true))
                .collect();
            let whole = !text.contains(&0);
            for include in included(&read, whole).map_err(|()| line.unclear())? {
                let files = files_of(&include, &folder, &line, trust)?;
                next.extend(
                    files
                        .into_iter()
                        .map(|file| (file, deep + 1, folder.clone(), applies)),
                );
            }
            next.retain(|(file, _, _, applies)| seen.insert((file.clone(), *applies)));
            if seen.len() > FILES_MAX {
                return Err(too_many());
            }
            waiting.extend(next.into_iter().map(|(file, deep, beside, applies)| Named {
                file,
                by: Some(line.clone()),
                deep,
                beside,
                applies,
            }));
        }
    }
    Ok(())
}

/// Judges one line where it stands. Inputs: the line, whether its block may apply, which a line
/// that starts a block changes, whether any block of the file may, the servers and what decides.
/// Output: what the line leads ssh to, or why it is not used.
fn named_on(
    text: &str,
    applies: &mut bool,
    any_may: bool,
    hosts: &Hosts,
    trust: &Trust<'_>,
) -> Result<More, Why> {
    let Some((keyword, rest)) = keyword_of(text) else {
        return if *applies {
            Err(Why::Unclear)
        } else {
            Ok(More::default())
        };
    };
    if keyword.eq_ignore_ascii_case("host") {
        *applies = any_may && hosts.on_host_line(rest);
        return Ok(More::default());
    }
    if keyword.eq_ignore_ascii_case("match") {
        let words = further_words(rest).ok_or(Why::Unclear)?;
        let (commands, may) = hosts.on_match_line(&words);
        *applies = any_may && may;
        let mut more = More::default();
        for command in commands {
            more.add(ssh_names::asked(command, trust)?);
        }
        return Ok(more);
    }
    match *applies {
        true => ssh_names::line(text, trust),
        false => Ok(More::default()),
    }
}
