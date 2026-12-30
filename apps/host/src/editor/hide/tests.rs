use super::*;

/// The parts of the pinned server that decide which extensions load, shortened.
const LOADER: &str = "async scanExtensions(t,e,n,o,i){let s=o?o.filter(l=>l.scheme===q.file).map(l=>l.fsPath):void 0;e=e??this._userDataProfilesService.defaultProfile.extensionsResource;return this._scanExtensions(e,t,n,s,i)}async _scanExtensions(t,e,n,o,i){let[s,a,l,c]=await Promise.all([this._scanBuiltinExtensions(e),this._scanInstalledExtensions(t,e),this._scanWorkspaceInstalledExtensions(e,n),this._scanDevelopedExtensions(e,o)]);return C7(s,a,l,c)}async readExtensionCache(e){try{return JSON.parse(await this.read(e))}catch{}return null}";

/// Writes a made-up file for each one that is edited, with every place an edit looks for.
/// Input: the folder of a build.
pub(crate) fn stand_ins(root: &Path) {
    for (name, edits) in FILES {
        let path = root.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, stand_in(edits)).unwrap();
    }
}

fn stand_in(edits: &[Edit]) -> String {
    edits
        .iter()
        .map(|(anchor, from, _)| format!("a({anchor};{from});\n{}\n", ";".repeat(64)))
        .collect()
}

/// A build of stand-ins with another text in one file.
fn build(name: &str, text: &str) -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    stand_ins(root.path());
    std::fs::write(root.path().join(name), text).unwrap();
    root
}

fn read(root: &tempfile::TempDir, name: &str) -> String {
    std::fs::read_to_string(root.path().join(name)).unwrap()
}

#[test]
fn every_edit_is_made_in_its_file_and_no_other_change() {
    let root = build(BUNDLE, &stand_in(&EDITS));
    assert_eq!(apply(root.path()), Ok(()));
    for (name, edits) in FILES {
        let text = read(&root, name);
        for (anchor, _, to) in edits {
            assert!(text.contains(&format!("a({anchor};{to}")), "{anchor}");
        }
        let expected = edits
            .iter()
            .fold(stand_in(edits), |text, (anchor, from, to)| {
                text.replace(
                    &format!("a({anchor};{from});"),
                    &format!("a({anchor};{to});"),
                )
            });
        assert_eq!(text, expected, "{name}");
    }
}

#[test]
fn the_server_loads_from_its_own_folder_and_from_no_place_named_to_it() {
    let text = edited(LOADER, &LOADS).unwrap();
    for named in [
        "_scanWorkspaceInstalledExtensions",
        "_scanDevelopedExtensions",
        "e??",
    ] {
        assert!(!text.contains(named), "{named}");
    }
    assert!(text.contains("e=this._userDataProfilesService.defaultProfile.extensionsResource;"));
    assert!(text.contains("this._scanInstalledExtensions(t,e),[],[]]);return C7(s,a,l,c)}"));
    assert!(text.contains("readExtensionCache(e){return null;"));
}

#[test]
fn a_bundle_missing_or_repeating_an_anchor_is_left_as_it_was() {
    for (name, edits) in FILES {
        let (whole, (anchor, ..)) = (stand_in(edits), edits[edits.len() - 1]);
        let missing = whole.replace(anchor, "other");
        let twice = whole.clone() + anchor;
        let far = whole.replace(
            &format!("{anchor};"),
            &format!("{anchor}{}", ";".repeat(33)),
        );
        for text in [missing, twice, far] {
            let root = build(name, &text);
            assert_eq!(apply(root.path()), Err("editor_build_patch_failed"));
            assert_eq!(read(&root, name), text);
            for (other, edits) in FILES.iter().filter(|(other, _)| *other != name) {
                assert_eq!(read(&root, other), stand_in(edits), "{other}");
            }
        }
    }
}

#[test]
fn a_link_at_the_staged_name_is_not_written_through() {
    let root = build(BUNDLE, &stand_in(&EDITS));
    let outside = root.path().join("outside");
    std::fs::write(&outside, "kept").unwrap();
    let staged = root.path().join(BUNDLE).with_file_name(".staged");
    std::os::unix::fs::symlink(&outside, staged).unwrap();
    assert_eq!(apply(root.path()), Ok(()));
    assert_eq!(std::fs::read_to_string(outside).unwrap(), "kept");
}

#[test]
fn a_bundle_that_is_a_link_is_refused() {
    let root = build(BUNDLE, &stand_in(&EDITS));
    let bundle = root.path().join(BUNDLE);
    let outside = root.path().join("outside");
    std::fs::rename(&bundle, &outside).unwrap();
    std::os::unix::fs::symlink(&outside, &bundle).unwrap();
    assert_eq!(apply(root.path()), Err("editor_build_patch_failed"));
    assert_eq!(std::fs::read_to_string(outside).unwrap(), stand_in(&EDITS));
}
