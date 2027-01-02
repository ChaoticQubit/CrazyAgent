/// Whether what a helper said names a path, as the helper wrote it or as it is printed in quotes, where each
/// backslash is two. Inputs: the text and the path.
pub(super) fn names(told: &str, path: &str) -> bool {
    told.contains(path) || told.contains(&path.replace('\\', r"\\"))
}

#[test]
fn a_path_is_found_in_what_was_said_and_in_its_printed_form() {
    let path = r"C:\Users\RUNNER~1\project\way";
    let said = format!("the protected path {path} is a link");
    assert!(names(&said, path));
    assert!(names(&format!("exit Some(125) stderr {said:?}"), path));
    for other in [
        r"C:\Users\RUNNER~1\project\other",
        r"C:\Users\runneradmin\project\way",
    ] {
        assert!(!names(&said, other) && !names(&format!("{said:?}"), other));
    }
}
