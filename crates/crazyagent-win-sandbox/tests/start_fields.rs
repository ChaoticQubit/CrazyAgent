use std::fs;
use std::path::Path;

/// Every line of the Windows part that names `word`, and how often.
fn lines(word: &str) -> Vec<String> {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/win");
    let mut found = Vec::new();
    for entry in fs::read_dir(folder).unwrap() {
        let text = fs::read_to_string(entry.unwrap().path()).unwrap();
        let named = text.lines().filter(|line| line.contains(word));
        found.extend(named.map(|line| line.trim().to_owned()));
    }
    found
}

/// A console's host reads a shortcut as the user when the console's first program is started
/// with a title that is said to be one. The helper starts that program, so its one start names
/// no title and sets no such flag.
#[test]
fn a_contained_program_is_started_with_no_title_and_no_shortcut() {
    assert_eq!(lines("STARTUPINFOW {"), ["StartupInfo: STARTUPINFOW {"]);
    assert_eq!(lines("lpTitle"), ["lpTitle: null.cast(),"]);
    assert_eq!(lines("dwFlags"), ["dwFlags: STARTF_USESTDHANDLES,"]);
    assert_eq!(lines("TITLEISLINKNAME"), [""; 0]);
    assert_eq!(lines("CreateProcessW(").len(), 1);
}
