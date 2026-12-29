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
        ("out/server-main.js", "//\n".to_owned()),
        (
            crate::editor::hide::BUNDLE,
            crate::editor::hide::tests::stand_in(),
        ),
    ] {
        let path = tree.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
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
    let failed = State::Failed {
        code: "editor_build_hash_mismatch".into(),
    };
    assert_eq!(builds.fetch(&pin), failed);
    assert_eq!(builds.state(&pin), failed);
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
fn an_archive_with_a_link_or_a_climbing_name_installs_nothing() {
    for climbing in [false, true] {
        let place = Place::new();
        let tree = place.folder.join("tree");
        fs::create_dir_all(&tree).unwrap();
        let archive = place.folder.join("build.tar.gz");
        let mut tar = Command::new("/usr/bin/tar");
        tar.arg("-czPf").arg(&archive).arg("-C").arg(&tree);
        if climbing {
            fs::write(place.folder.join("escaped"), "x").unwrap();
            tar.arg("../escaped");
        } else {
            std::os::unix::fs::symlink("/etc", tree.join("link")).unwrap();
            tar.arg(".");
        }
        assert!(tar.status().unwrap().success());
        let builds = place.builds();
        let pin = pin_of(&archive);
        let failed = State::Failed {
            code: "editor_build_archive_invalid".into(),
        };
        assert_eq!(builds.fetch(&pin), failed);
        assert_eq!(builds.root(&pin), None);
        assert!(!place.folder.join("state/ide/escaped").exists());
    }
}

#[test]
fn a_download_over_the_pinned_size_fails_and_backs_off() {
    let place = Place::new();
    let mut pin = pin_of(&made_up(&place.folder));
    pin.bytes -= 1;
    let builds = place.builds();
    assert!(!builds.backing_off());
    let failed = State::Failed {
        code: "editor_build_too_large".into(),
    };
    assert_eq!(builds.fetch(&pin), failed);
    assert!(builds.backing_off());
}

#[test]
fn stopping_ends_a_download_that_never_finishes() {
    let place = Place::new();
    let pipe = place.folder.join("never");
    let made = Command::new("/usr/bin/mkfifo").arg(&pipe).status().unwrap();
    assert!(made.success());
    let pin = Pin {
        version: "1.0.0".into(),
        url: format!("file://{}", pipe.display()),
        sha256: "0".repeat(64),
        bytes: 1,
    };
    let builds = Arc::new(place.builds());
    assert!(builds.ensure(pin.clone()));
    assert!(matches!(builds.state(&pin), State::Downloading { .. }));
    assert!(!builds.ensure(pin.clone()));
    builds.stop();
    assert!(!matches!(builds.state(&pin), State::Downloading { .. }));
    assert!(!builds.ensure(pin));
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
