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
    let expected = EDITS.iter().fold(stand_in(), |text, (anchor, from, to)| {
        text.replace(
            &format!("a({anchor};{from});"),
            &format!("a({anchor};{to});"),
        )
    });
    assert_eq!(text, expected, "nothing else changed");
}

#[test]
fn a_bundle_missing_or_repeating_an_anchor_is_left_as_it_was() {
    let missing = stand_in().replace("\"Policy Diagnostics\")", "\"Other\")");
    let twice = stand_in() + "\"Policy Diagnostics\")";
    let far = stand_in().replace(
        "\"Policy Diagnostics\");",
        &format!("\"Policy Diagnostics\"){}", ";".repeat(33)),
    );
    for text in [missing, twice, far] {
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
    let staged = root.path().join(BUNDLE).with_file_name(".staged");
    std::os::unix::fs::symlink(&outside, staged).unwrap();
    assert_eq!(apply(root.path()), Ok(()));
    assert_eq!(std::fs::read_to_string(outside).unwrap(), "kept");
}

#[test]
fn a_bundle_that_is_a_link_is_refused() {
    let root = build(&stand_in());
    let bundle = root.path().join(BUNDLE);
    let outside = root.path().join("outside");
    std::fs::rename(&bundle, &outside).unwrap();
    std::os::unix::fs::symlink(&outside, &bundle).unwrap();
    assert_eq!(apply(root.path()), Err("editor_build_patch_failed"));
    assert_eq!(std::fs::read_to_string(outside).unwrap(), stand_in());
}
