use super::*;
use crate::layout::HostLayout;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::PathBuf;
use std::process::Command;

struct Case {
    _dir: tempfile::TempDir,
    base: PathBuf,
    setup: SetupFolders,
}

impl Case {
    fn new() -> Case {
        let dir = tempfile::tempdir().expect("a temp folder");
        let base = kernel_sandbox::paths::canonical(dir.path()).expect("the temp folder");
        for name in ["home", "data"] {
            fs::create_dir_all(base.join(name)).expect("a fixture folder");
        }
        let env = {
            let base = base.clone();
            move |name: &str| match name {
                "HOME" => Some(base.join("home").into_os_string()),
                "LOCALAPPDATA" => Some(base.join("data").into_os_string()),
                _ => None,
            }
        };
        let layout = HostLayout::from_env(&env).expect("the fixture layout");
        layout.prepare().expect("the fixture folders");
        let setup = layout.setup();
        setup.prepare().expect("the setup folders");
        Case {
            _dir: dir,
            base,
            setup,
        }
    }

    /// A gzip archive of one folder tree holding a script at `file` that prints `says`.
    fn archive(&self, name: &str, file: &str, says: &str) -> (Source, String) {
        let tree = self.base.join(name);
        let program = tree.join(file);
        fs::create_dir_all(program.parent().expect("a parent")).expect("the tree");
        fs::write(&program, format!("#!/bin/sh\necho '{says}'\n")).expect("the program");
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).expect("executable");
        let packed = self.base.join(format!("{name}.tar.gz"));
        let top = file.split('/').next().expect("a top folder");
        let made = Command::new("/usr/bin/tar")
            .arg("-czf")
            .arg(&packed)
            .arg("-C")
            .arg(&tree)
            .arg(top)
            .status()
            .expect("tar runs");
        assert!(made.success());
        let sha256 = file_sha256(&packed).expect("the digest");
        let url = format!("file://{}", packed.display());
        (
            Source {
                url,
                inside: String::new(),
            },
            sha256,
        )
    }

    fn leftovers(&self) -> usize {
        fs::read_dir(&self.setup.setup)
            .expect("the setup folder")
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().contains("download"))
            .count()
    }
}

fn node(sha256: &str) -> Recipe {
    Recipe::NodeArchive {
        version: "26.13.1".to_owned(),
        target: "aarch64-apple-darwin".to_owned(),
        sha256: sha256.to_owned(),
    }
}

fn uv(sha256: &str) -> Recipe {
    Recipe::UvRelease {
        version: "0.13.5".to_owned(),
        target: "aarch64-apple-darwin".to_owned(),
        sha256: sha256.to_owned(),
    }
}

#[test]
fn a_node_archive_replaces_the_node_folder_and_a_second_run_converges() {
    let case = Case::new();
    let (mut from, sha256) = case.archive("n", "node-top/bin/node", "v26.13.1");
    from.inside = "node-top".to_owned();
    for _ in 0..2 {
        let ran = install(&case.setup, &node(&sha256), &from).expect("installed");
        assert_eq!(ran.code, 0);
        assert!(case.setup.node.join("bin/node").is_file());
        assert!(
            fs::symlink_metadata(&case.setup.node)
                .expect("node")
                .is_dir()
        );
        assert_eq!(case.leftovers(), 0);
    }
}

#[test]
fn a_uv_archive_puts_the_one_program_in_the_uv_folder() {
    let case = Case::new();
    let (mut from, sha256) = case.archive("u", "uv-top/uv", "uv 0.13.5 (abc)");
    from.inside = "uv-top/uv".to_owned();
    install(&case.setup, &uv(&sha256), &from).expect("installed");
    assert!(case.setup.uv.join("uv").is_file());
    assert_eq!(case.leftovers(), 0);
}

#[test]
fn a_wrong_digest_or_version_places_nothing_and_keeps_the_old_install() {
    let case = Case::new();
    fs::create_dir_all(case.setup.node.join("bin")).expect("an old node");
    fs::write(case.setup.node.join("bin/node"), b"old").expect("an old node");
    let (mut from, sha256) = case.archive("n", "node-top/bin/node", "v1.0.0");
    from.inside = "node-top".to_owned();
    for (recipe, code) in [
        (node(&"0".repeat(64)), CHECKSUM),
        (node(&sha256), VERSION_MISMATCH),
    ] {
        assert_eq!(install(&case.setup, &recipe, &from).map(|_| ()), Err(code));
        assert_eq!(
            fs::read(case.setup.node.join("bin/node")).expect("old"),
            b"old"
        );
        assert_eq!(case.leftovers(), 0);
    }
}

#[test]
fn a_missing_download_and_a_linked_program_are_refused() {
    let case = Case::new();
    let gone = Source {
        url: format!("file://{}/none.tar.gz", case.base.display()),
        inside: "node-top".to_owned(),
    };
    assert_eq!(
        install(&case.setup, &node(&"0".repeat(64)), &gone).map(|_| ()),
        Err(DOWNLOAD_FAILED)
    );
    let tree = case.base.join("l/uv-top");
    fs::create_dir_all(&tree).expect("a tree");
    symlink("/bin/sh", tree.join("uv")).expect("a link");
    let packed = case.base.join("l.tar.gz");
    let made = Command::new("/usr/bin/tar")
        .args(["-czf"])
        .arg(&packed)
        .arg("-C")
        .arg(case.base.join("l"))
        .arg("uv-top")
        .status()
        .expect("tar runs");
    assert!(made.success());
    let from = Source {
        url: format!("file://{}", packed.display()),
        inside: "uv-top/uv".to_owned(),
    };
    let sha256 = file_sha256(&packed).expect("the digest");
    assert_eq!(
        install(&case.setup, &uv(&sha256), &from).map(|_| ()),
        Err(UNPACK_FAILED)
    );
    assert!(!case.setup.uv.exists());
}

#[test]
fn the_vendor_sources_name_the_pinned_version_and_platform() {
    let node = source(&node(&"0".repeat(64))).expect("a node source");
    assert_eq!(
        node.url,
        "https://nodejs.org/dist/v26.13.1/node-v26.13.1-darwin-arm64.tar.gz"
    );
    assert_eq!(node.inside, "node-v26.13.1-darwin-arm64");
    let uv = source(&uv(&"0".repeat(64))).expect("a uv source");
    assert_eq!(uv.inside, "uv-aarch64-apple-darwin/uv");
    assert!(
        uv.url
            .starts_with("https://github.com/astral-sh/uv/releases/download/0.13.5/")
    );
}

#[test]
fn the_hosts_own_pins_have_the_vendors_download() {
    for (tool, url, inside) in [
        (
            installers::Installer::Node,
            "https://nodejs.org/dist/v26.13.1/node-v26.13.1-darwin-arm64.tar.gz",
            "node-v26.13.1-darwin-arm64",
        ),
        (
            installers::Installer::Uv,
            "https://github.com/astral-sh/uv/releases/download/0.13.5/uv-aarch64-apple-darwin.tar.gz",
            "uv-aarch64-apple-darwin/uv",
        ),
    ] {
        let recipe = installers::recipe(
            tool,
            kernel_processes::install::Verb::Install,
            "aarch64-apple-darwin",
        )
        .expect("a pin");
        let from = source(&recipe).expect("a source");
        assert_eq!((from.url.as_str(), from.inside.as_str()), (url, inside));
    }
}

/// The vendor's Node tree ships `bin/npm` as a relative link into `lib/node_modules`; the
/// npm runner accepts that layout, and a link out of the tree is refused before placement.
#[test]
fn the_installed_node_tree_gives_the_npm_runner_its_npm() {
    let case = Case::new();
    let tree = case.base.join("n/node-top");
    let npm = tree.join("lib/node_modules/npm/bin/npm-cli.js");
    fs::create_dir_all(npm.parent().expect("a parent")).expect("the npm folder");
    fs::write(&npm, b"#!/usr/bin/env node\n").expect("npm");
    fs::create_dir_all(tree.join("bin")).expect("bin");
    symlink(
        "../lib/node_modules/npm/bin/npm-cli.js",
        tree.join("bin/npm"),
    )
    .expect("a link");
    let (mut from, sha256) = case.archive("n", "node-top/bin/node", "v26.13.1");
    from.inside = "node-top".to_owned();
    install(&case.setup, &node(&sha256), &from).expect("installed");
    let found = super::super::pinned::pinned_npm(&case.setup).expect("npm");
    assert_eq!(found.program, case.setup.node.join("bin/npm"));

    symlink("/bin/sh", tree.join("bin/out")).expect("a link out");
    let (mut from, sha256) = case.archive("n", "node-top/bin/node", "v26.13.1");
    from.inside = "node-top".to_owned();
    assert_eq!(
        install(&case.setup, &node(&sha256), &from).map(|_| ()),
        Err(UNPACK_FAILED)
    );
}

#[test]
fn a_uv_folder_that_is_a_link_or_a_file_is_refused() {
    let case = Case::new();
    let (mut from, sha256) = case.archive("u", "uv-top/uv", "uv 0.13.5 (abc)");
    from.inside = "uv-top/uv".to_owned();
    let elsewhere = case.base.join("elsewhere");
    fs::create_dir_all(&elsewhere).expect("a folder");
    fs::create_dir_all(case.setup.uv.parent().expect("a parent")).expect("the parent");
    symlink(&elsewhere, &case.setup.uv).expect("a linked uv folder");
    let linked = install(&case.setup, &uv(&sha256), &from);
    assert_eq!(linked.err(), Some("install_store_unavailable"));
    assert!(!elsewhere.join("uv").exists());
    fs::remove_file(&case.setup.uv).expect("unlink");
    fs::write(&case.setup.uv, b"plain").expect("a file");
    let plain = install(&case.setup, &uv(&sha256), &from);
    assert_eq!(plain.err(), Some("install_store_unavailable"));
    assert_eq!(fs::read(&case.setup.uv).expect("kept"), b"plain");
}
