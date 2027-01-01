use std::fs;
use std::io;
use std::path::Path;
use std::sync::{Mutex, PoisonError};

/// The file in the host's state root that names the containers the owner was told of.
const TOLD: &str = "releases-told";
/// The most characters of a path the owner is told, so that a notification of Windows, which shows
/// 255 in all, shows the words whole.
const PATH_CHARS_MAX: usize = 60;
static FILE: Mutex<()> = Mutex::new(());

/// What a release could not take back: how many files and folders, the first of them, and whether
/// all of it is on drives that are not there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Kept {
    pub(crate) count: usize,
    pub(crate) first: String,
    pub(crate) away: bool,
}

/// What the owner is told of access that stays. Input: what is left, none when that is not known.
/// Output: one line, the path last and cut to its end.
fn words(kept: Option<&Kept>) -> String {
    const COULD_NOT: &str = "CrazyAgent could not remove the access of an agent that has ended";
    const AGAIN: &str = "It tries again when it next starts.";
    let Some(Kept { count, first, away }) = kept else {
        return format!("{COULD_NOT}. {AGAIN}");
    };
    assert!(*count > 0);
    let shown: Vec<char> = first
        .chars()
        .map(|mark| if mark.is_control() { '?' } else { mark })
        .collect();
    let cut = shown.len().saturating_sub(PATH_CHARS_MAX);
    let dots = if cut > 0 { "..." } else { "" };
    let path: String = shown[cut..].iter().collect();
    let why = if *away {
        ", because its drive is not connected"
    } else {
        ""
    };
    let (many, which) = match count {
        1 => ("1 file or folder".to_owned(), "It is"),
        count => (format!("{count} files and folders"), "The first is"),
    };
    format!("{COULD_NOT} from {many}{why}. {AGAIN} {which} {dots}{path}")
}

/// Tells the owner of a container whose access stays, unless he was told of it before. Inputs: the
/// state root, the container, what is left and who takes the words.
pub(super) fn tell(root: &Path, container: &str, kept: Option<&Kept>, say: impl FnOnce(&str)) {
    assert!(!container.is_empty() && !container.contains(['\n', '\r']));
    let held = FILE.lock().unwrap_or_else(PoisonError::into_inner);
    let mut told = read(root);
    if told.iter().any(|name| name == container) {
        return;
    }
    told.push(container.to_owned());
    write(root, &told);
    drop(held);
    say(&words(kept));
}

/// Forgets every container the owner was told of but these, so that only what still stays is
/// remembered. Inputs: the state root and the containers whose access stays.
pub(super) fn keep_only(root: &Path, staying: &[String]) {
    let _held = FILE.lock().unwrap_or_else(PoisonError::into_inner);
    let told = read(root);
    let left: Vec<String> = told
        .iter()
        .filter(|name| staying.contains(name))
        .cloned()
        .collect();
    if left != told {
        write(root, &left);
    }
}

fn read(root: &Path) -> Vec<String> {
    let text = fs::read_to_string(root.join(TOLD)).unwrap_or_default();
    text.lines().map(str::to_owned).collect()
}

fn write(root: &Path, told: &[String]) {
    let file = root.join(TOLD);
    let written = if told.is_empty() {
        fs::remove_file(file)
    } else {
        fs::write(file, told.join("\n"))
    };
    if let Err(error) = written
        && error.kind() != io::ErrorKind::NotFound
    {
        eprintln!("exec_told_not_written kind={:?}", error.kind());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kept(count: usize, first: &str, away: bool) -> Kept {
        Kept {
            count,
            first: first.to_owned(),
            away,
        }
    }

    #[test]
    fn the_words_name_how_many_files_and_the_first_on_one_line() {
        let begin = "CrazyAgent could not remove the access of an agent that has ended";
        let again = "It tries again when it next starts.";
        assert_eq!(words(None), format!("{begin}. {again}"));
        assert_eq!(
            words(Some(&kept(1, r"C:\work\a.txt", false))),
            format!("{begin} from 1 file or folder. {again} It is C:\\work\\a.txt")
        );
        assert_eq!(
            words(Some(&kept(3, "E:\\work\\a\nb", true))),
            format!(
                "{begin} from 3 files and folders, because its drive is not connected. {again} The \
                 first is E:\\work\\a?b"
            )
        );
        let long = format!("C:\\{}end.txt", "\u{e9}".repeat(500));
        let told = words(Some(&kept(10_000_000, &long, true)));
        assert!(
            told.ends_with("end.txt") && told.contains(" is ..."),
            "{told}"
        );
        assert!(told.chars().count() < 256, "a notification shows it whole");
    }

    /// The owner hears of one container once, also after a restart, and again only when its access
    /// was gone in between.
    #[test]
    fn the_owner_is_told_once_of_what_stays() {
        let root = tempfile::tempdir().expect("a folder");
        let mut heard = Vec::new();
        let mut told = |container: &str| {
            let before = heard.len();
            tell(root.path(), container, None, |words| {
                heard.push(words.to_owned());
            });
            heard.len() > before
        };
        assert!(told("one") && told("two"));
        assert!(!told("one") && !told("two"));
        keep_only(root.path(), &["two".to_owned(), "three".to_owned()]);
        assert!(told("one"), "it was gone");
        assert!(!told("two"), "it stayed");
        keep_only(root.path(), &[]);
        assert!(!root.path().join(TOLD).exists());
        assert!(told("two"));
    }
}
