use super::*;

pub(crate) fn stand_in() -> String {
    EDITS
        .iter()
        .map(|(anchor, from, _)| format!("a({anchor};{from});\n{}\n", ";".repeat(64)))
        .collect()
}

fn build(text: &str) -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join(BUNDLE);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
    root
}

fn bundle(root: &tempfile::TempDir) -> String {
    std::fs::read_to_string(root.path().join(BUNDLE)).unwrap()
}

#[test]
fn every_part_is_hidden() {
    let root = build(&stand_in());
    assert_eq!(apply(root.path()), Ok(()));
    let text = bundle(&root);
    for (anchor, _, to) in EDITS {
        assert!(text.contains(&format!("a({anchor};{to}")), "{anchor}");
    }
}

#[test]
fn a_bundle_missing_or_repeating_an_anchor_is_left_as_it_was() {
    let missing = stand_in().replace("\"Policy Diagnostics\")", "\"Other\")");
    let twice = stand_in() + "\"Policy Diagnostics\")";
    for text in [missing, twice] {
        let root = build(&text);
        assert_eq!(apply(root.path()), Err("editor_build_patch_failed"));
        assert_eq!(bundle(&root), text);
    }
}

#[test]
fn a_link_at_the_staged_name_is_not_written_through() {
    let root = build(&stand_in());
    let outside = root.path().join("outside");
    std::fs::write(&outside, "kept").unwrap();
    let staged = root.path().join(BUNDLE).with_extension("js.hiding");
    std::os::unix::fs::symlink(&outside, staged).unwrap();
    assert_eq!(apply(root.path()), Ok(()));
    assert_eq!(std::fs::read_to_string(outside).unwrap(), "kept");
}
