//! The ignore lines a publish proposes: what must never be sent from any project, and what
//! each kind of project makes for itself.

use alloc::string::String;
use alloc::vec::Vec;

use crate::{LINES_BYTES_MAX, LINES_MAX};

/// Lines proposed for every project.
const BASELINE: [&str; 4] = [".env*", "*.pem", "*.key", ".DS_Store"];

/// Lines proposed for a kind of project, by its name for Dependabot.
const KINDS: [(&str, &[&str]); 4] = [
    ("cargo", &["target/"]),
    (
        "npm",
        &[
            "node_modules/",
            "dist/",
            "build/",
            "coverage/",
            ".next/",
            ".turbo/",
            "*.tsbuildinfo",
            "npm-debug.log*",
        ],
    ),
    (
        "pip",
        &[
            "__pycache__/",
            "*.pyc",
            ".venv/",
            "venv/",
            ".pytest_cache/",
            ".mypy_cache/",
            "*.egg-info/",
        ],
    ),
    ("gomod", &["*.test", "*.out"]),
];

/// The characters git reads as a pattern in an ignore line.
const SPECIAL: &[char] = &['*', '?', '[', '\\'];

/// The lines to propose. Inputs: the kinds of project found and the project's own ignore
/// file. Output: the lines it does not hold yet, one to a line.
pub(crate) fn proposed(kinds: &[String], existing: &[u8]) -> String {
    let existing = String::from_utf8_lossy(existing);
    let present: Vec<&str> = existing.lines().map(str::trim).collect();
    let of_kinds = KINDS
        .iter()
        .filter(|(kind, _)| kinds.iter().any(|found| found == kind))
        .flat_map(|(_, lines)| *lines);
    let mut lines = String::new();
    for line in BASELINE.iter().chain(of_kinds) {
        if !present.contains(line) {
            lines.push_str(line);
            lines.push('\n');
        }
    }
    lines
}

/// Whether ignore lines are ones a publish takes. Input: the lines. Output: false for a
/// control character other than the line ends.
pub(crate) fn plain(lines: &str) -> bool {
    lines
        .split('\n')
        .all(|line| !line.chars().any(char::is_control))
}

/// The lines with one more that leaves a file out. Inputs: the lines and the file's path in
/// the project. Output: none for a path git would read as a pattern, or with no room left.
pub(crate) fn leaving_out(lines: &str, path: &str) -> Option<String> {
    let takes = !path.is_empty()
        && path.trim_end() == path
        && !path.contains(SPECIAL)
        && !path.chars().any(char::is_control);
    if !takes {
        return None;
    }
    let line = alloc::format!("/{path}");
    if lines.lines().any(|held| held == line) {
        return Some(lines.into());
    }
    let mut all = String::from(lines);
    if !all.is_empty() && !all.ends_with('\n') {
        all.push('\n');
    }
    all.push_str(&line);
    all.push('\n');
    (all.len() <= LINES_BYTES_MAX && all.lines().count() <= LINES_MAX).then_some(all)
}

#[cfg(test)]
mod tests {
    use alloc::format;
    use alloc::string::ToString;

    use super::*;

    #[test]
    fn the_lines_follow_the_kind_of_project_and_skip_what_it_has() {
        assert_eq!(proposed(&[], b""), ".env*\n*.pem\n*.key\n.DS_Store\n");
        let kinds = ["cargo".to_string(), "pip".to_string()];
        let lines = proposed(&kinds, b"  target/ \r\n*.pem\n");
        assert!(lines.contains(".venv/\n") && lines.contains("*.key\n"));
        assert!(!lines.contains("target/") && !lines.contains("*.pem"));
        assert!(!lines.contains("node_modules"));
    }

    #[test]
    fn one_file_is_left_out_by_its_own_path_and_no_pattern() {
        assert_eq!(leaving_out("a", "b/c d"), Some("a\n/b/c d\n".into()));
        assert_eq!(leaving_out("/b\n", "b"), Some("/b\n".into()));
        for path in ["", "a*", "a?", "a[b", "a\\b", "a ", "a\nb"] {
            assert_eq!(leaving_out("", path), None, "{path:?}");
        }
        assert_eq!(leaving_out(&"a\n".repeat(LINES_MAX), "b"), None);
        assert_eq!(leaving_out("", &"a".repeat(LINES_BYTES_MAX)), None);
        assert!(plain("a\n!b\n") && !plain("a\r\n") && !plain(&format!("a{}", '\0')));
    }
}
