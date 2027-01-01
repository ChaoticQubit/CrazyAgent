use super::*;
use sha2::{Digest, Sha256};
use std::fs;
use std::process::Command;
use std::sync::Arc;

fn pin_of(archive: &Path) -> Pin {
    let bytes = fs::read(archive).unwrap();
    Pin {
        version: "1.0.0".into(),
        url: format!("file://{}", archive.display()),
        sha256: format!("{:x}", Sha256::digest(&bytes)),
        bytes: bytes.len() as u64,
    }
}

fn failed(code: &str) -> State {
    State::Failed { code: code.into() }
}

fn packed(folder: &Path, tree: &Path) -> PathBuf {
    let archive = folder.join("build.tar.gz");
    let packed = Command::new("/usr/bin/tar")
        .arg("-czf")
        .arg(&archive)
        .arg("-C")
        .arg(tree)
        .arg(".")
        .status()
        .unwrap();
    assert!(packed.success());
    archive
}

pub(super) fn made_up(folder: &Path) -> PathBuf {
    let tree = folder.join("tree");
    for (name, text) in [
        ("bin/codium-server", "#!/bin/sh\n".to_owned()),
        ("node", "#!/bin/sh\n".to_owned()),
    ] {
        let path = tree.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    crate::editor::hide::tests::stand_ins(&tree);
    packed(folder, &tree)
}

struct Place {
    _held: tempfile::TempDir,
    folder: PathBuf,
}

impl Place {
    fn new() -> Self {
        let held = tempfile::tempdir().unwrap();
        let folder = fs::canonicalize(held.path()).unwrap();
        fs::create_dir(folder.join("state")).unwrap();
        Self {
            _held: held,
            folder,
        }
    }

    fn builds(&self) -> Builds {
        Builds::new(&self.folder.join("state"))
    }
}

#[test]
fn a_download_with_one_changed_byte_leaves_no_build() {
    let place = Place::new();
    let archive = made_up(&place.folder);
    let pin = pin_of(&archive);
    let mut bytes = fs::read(&archive).unwrap();
    let last = bytes.len() - 1;
    bytes[last] ^= 1;
    fs::write(&archive, bytes).unwrap();
    let builds = place.builds();
    let mismatch = failed("editor_build_hash_mismatch");
    assert_eq!(builds.fetch(&pin), mismatch);
    assert_eq!(builds.state(&pin), mismatch);
    assert_eq!(builds.root(&pin), None);
    let left = walked(&place.folder.join("state"));
    assert_eq!(left, ["ide", "ide/build", "ide/build-state.json"]);
}

fn walked(root: &Path) -> Vec<String> {
    let mut found = Vec::new();
    let mut folders = vec![root.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            found.push(path.strip_prefix(root).unwrap().display().to_string());
            if path.is_dir() {
                folders.push(path);
            }
        }
    }
    found.sort();
    found
}

#[test]
fn a_checked_build_is_installed_hidden_and_replaces_an_older_one() {
    let place = Place::new();
    let pin = pin_of(&made_up(&place.folder));
    let builds = place.builds();
    let older = place.folder.join("state/ide/build/0.9.0-h4");
    fs::create_dir_all(&older).unwrap();
    assert_eq!(builds.state(&pin), State::Missing);
    let ready = State::Ready {
        version: "1.0.0".into(),
    };
    assert_eq!(builds.fetch(&pin), ready);
    let root = builds.root(&pin).unwrap();
    assert!(root.join("bin/codium-server").is_file());
    let bundle = fs::read_to_string(root.join(crate::editor::hide::BUNDLE)).unwrap();
    assert!(bundle.contains("hide:!0,children:["));
    assert!(!older.exists());
    assert!(!Arc::new(place.builds()).ensure(pin));
}

#[test]
fn a_whole_build_with_a_link_or_an_outside_name_in_it_installs_nothing() {
    for linked in [false, true] {
        let place = Place::new();
        made_up(&place.folder);
        let tree = place.folder.join("tree");
        let outside = place.folder.join("outside");
        fs::write(&outside, "x").unwrap();
        let archive = place.folder.join("build.tar.gz");
        let mut tar = Command::new("/usr/bin/tar");
        tar.arg("-czPf").arg(&archive).arg("-C").arg(&tree).arg(".");
        if linked {
            std::os::unix::fs::symlink(&outside, tree.join("link")).unwrap();
        } else {
            tar.arg(&outside);
        }
        assert!(tar.status().unwrap().success());
        let builds = place.builds();
        let pin = pin_of(&archive);
        assert_eq!(builds.fetch(&pin), failed("editor_build_archive_invalid"));
        assert_eq!(builds.root(&pin), None);
        let left = walked(&place.folder.join("state"));
        assert_eq!(left, ["ide", "ide/build", "ide/build-state.json"]);
    }
}

#[test]
fn a_listing_with_a_name_outside_the_folder_is_refused() {
    let place = Place::new();
    let listing = place.folder.join("listing");
    let judged = |names: &str| {
        fs::write(&listing, names).unwrap();
        check_names(&listing)
    };
    assert_eq!(judged("./\n./bin/node\n./a..b\n"), Ok(()));
    for name in [
        "",
        "../x\n",
        "./a/../../x\n",
        "/etc/x\n",
        "a\\..\\x\n",
        "a\tb\n",
    ] {
        assert_eq!(judged(name), Err(ARCHIVE_INVALID), "{name:?}");
    }
}

#[test]
fn a_file_that_shares_its_data_with_one_outside_the_tree_is_refused() {
    let place = Place::new();
    let tree = place.folder.join("tree");
    fs::create_dir_all(tree.join("deep")).unwrap();
    fs::write(tree.join("one"), "x").unwrap();
    fs::hard_link(tree.join("one"), tree.join("deep/two")).unwrap();
    assert_eq!(check_tree(&tree), Ok(()));
    fs::hard_link(tree.join("one"), place.folder.join("three")).unwrap();
    assert_eq!(check_tree(&tree), Err(ARCHIVE_INVALID));
}

#[test]
fn a_download_over_the_pinned_size_fails_and_backs_off() {
    let place = Place::new();
    let mut pin = pin_of(&made_up(&place.folder));
    pin.bytes -= 1;
    let builds = place.builds();
    assert!(!builds.backing_off());
    assert_eq!(builds.fetch(&pin), failed("editor_build_too_large"));
    assert!(builds.backing_off());
}

/// A pin whose download opens and never brings a byte.
fn endless(place: &Place) -> Pin {
    let pipe = place.folder.join("never");
    let made = Command::new("/usr/bin/mkfifo").arg(&pipe).status().unwrap();
    assert!(made.success());
    Pin {
        version: "1.0.0".into(),
        url: format!("file://{}", pipe.display()),
        sha256: "0".repeat(64),
        bytes: 1,
    }
}

#[test]
fn a_stop_ends_a_download_and_is_no_failure() {
    let place = Place::new();
    let pin = endless(&place);
    let builds = Arc::new(place.builds());
    assert!(builds.ensure(pin.clone()));
    assert!(matches!(builds.state(&pin), State::Downloading { .. }));
    assert!(!builds.ensure(pin.clone()));
    builds.stop();
    assert_eq!(builds.state(&pin), State::Missing);
    assert!(!builds.ensure(pin.clone()));
    let next = place.builds();
    assert!(!next.backing_off(), "the next host fetches again");
    assert_eq!(next.state(&pin), State::Missing);
}

#[test]
fn a_download_that_brings_nothing_is_given_up() {
    let place = Place::new();
    let mut builds = place.builds();
    builds.patience.stall = Duration::from_millis(200);
    let began = Instant::now();
    let pin = endless(&place);
    assert_eq!(builds.fetch(&pin), failed("editor_build_download_failed"));
    assert!(began.elapsed() < Duration::from_secs(20));
}

#[test]
fn a_step_that_fails_on_a_full_disk_says_so() {
    let place = Place::new();
    let tree = place.folder.join("tree");
    fs::create_dir(&tree).unwrap();
    let pin = pin_of(&packed(&place.folder, &tree));
    let mut builds = place.builds();
    assert_eq!(builds.fetch(&pin), failed("editor_build_patch_failed"));
    builds.patience.room = u64::MAX;
    assert_eq!(builds.fetch(&pin), failed("editor_build_storage"));
    let mut other = pin;
    other.sha256 = "0".repeat(64);
    assert_eq!(builds.fetch(&other), failed("editor_build_hash_mismatch"));
}

#[test]
fn only_an_official_address_of_the_named_platform_is_a_pin() {
    for (target, _) in PLATFORMS {
        let pin = parse(BUILDS, target).unwrap();
        assert_eq!(pin.version, "1.143.17183");
        assert!(pin.url.starts_with(RELEASES));
    }
    let other = BUILDS.replace("github.com/VSCodium", "example.invalid/VSCodium");
    assert_eq!(
        parse(&other, "aarch64-apple-darwin"),
        Err("editor_build_url_refused")
    );
    assert_eq!(
        parse(BUILDS, "riscv64"),
        Err("editor_build_unsupported_platform")
    );
}

#[test]
fn a_build_tool_that_is_not_there_is_named() {
    let place = Place::new();
    let builds = place.builds();
    fs::create_dir_all(&builds.folder).unwrap();
    for (name, code) in [("curl", "curl_missing"), ("tar", "tar_missing")] {
        let tool = Command::new(place.folder.join(name));
        let ran = builds.run(tool, None, DOWNLOAD_LIMIT, None);
        assert_eq!(ran, Err(code));
    }
}
