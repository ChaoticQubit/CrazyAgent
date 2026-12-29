use super::*;
use kernel_processes::install::TARGETS;
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::PathBuf;

const TARGET: &str = "aarch64-apple-darwin";
const KEY: &str = "darwin-arm64";
const VERSION: &str = "2.1.309";
const PLACEHOLDER: &[u8] = b"placeholder: run the postinstall manually";

struct Tree {
    dir: tempfile::TempDir,
}

fn binary_bytes() -> Vec<u8> {
    (0..9000u32).map(|n| (n % 251) as u8).collect()
}

fn wrapper_json(version: &str, optional: &str) -> String {
    format!(
        r#"{{"name":"@anthropic-ai/claude-code","version":"{version}","bin":{{"claude":"bin/claude.exe"}},"optionalDependencies":{{"@anthropic-ai/claude-code-{KEY}":"{optional}"}}}}"#
    )
}

fn platform_json(name: &str, version: &str) -> String {
    format!(r#"{{"name":"{name}","version":"{version}"}}"#)
}

impl Tree {
    fn new() -> Tree {
        let tree = Tree {
            dir: tempfile::tempdir().expect("tempdir"),
        };
        fs::create_dir_all(tree.bin_dir()).expect("bin dir");
        fs::create_dir_all(tree.platform_dir()).expect("platform dir");
        fs::write(tree.bin_dir().join("claude.exe"), PLACEHOLDER).expect("placeholder");
        fs::write(tree.wrapper_manifest(), wrapper_json(VERSION, VERSION)).expect("wrapper");
        fs::write(
            tree.platform_manifest(),
            platform_json(&format!("@anthropic-ai/claude-code-{KEY}"), VERSION),
        )
        .expect("platform");
        fs::write(tree.source(), binary_bytes()).expect("binary");
        tree
    }

    fn root(&self) -> PathBuf {
        self.dir.path().join("state")
    }

    fn wrapper_dir(&self) -> PathBuf {
        self.root()
            .join("setup/harnesses/lib/node_modules/@anthropic-ai/claude-code")
    }

    fn bin_dir(&self) -> PathBuf {
        self.wrapper_dir().join("bin")
    }

    fn platform_dir(&self) -> PathBuf {
        self.wrapper_dir()
            .join(format!("node_modules/@anthropic-ai/claude-code-{KEY}"))
    }

    fn wrapper_manifest(&self) -> PathBuf {
        self.wrapper_dir().join("package.json")
    }

    fn platform_manifest(&self) -> PathBuf {
        self.platform_dir().join("package.json")
    }

    fn source(&self) -> PathBuf {
        self.platform_dir().join("claude")
    }

    fn dest(&self) -> PathBuf {
        self.bin_dir().join("claude.exe")
    }

    fn place(&self) -> Result<(), &'static str> {
        place(&self.root(), TARGET, false)
    }

    fn assert_placeholder(&self) {
        assert_eq!(fs::read(self.dest()).expect("dest"), PLACEHOLDER);
    }

    fn assert_placed(&self) {
        let meta = fs::symlink_metadata(self.dest()).expect("dest meta");
        assert!(meta.file_type().is_file());
        assert_eq!(meta.permissions().mode() & 0o777, 0o755);
        assert_eq!(fs::read(self.dest()).expect("dest"), binary_bytes());
        let names: Vec<_> = fs::read_dir(self.bin_dir())
            .expect("bin")
            .map(|entry| entry.expect("entry").file_name())
            .collect();
        assert_eq!(names, vec![std::ffi::OsString::from("claude.exe")]);
    }
}

#[test]
fn key_table_gives_each_triple_its_key_and_binary() {
    let rows = [
        ("aarch64-apple-darwin", "darwin-arm64"),
        ("x86_64-apple-darwin", "darwin-x64"),
        ("x86_64-unknown-linux-gnu", "linux-x64"),
        ("aarch64-unknown-linux-gnu", "linux-arm64"),
        ("x86_64-unknown-linux-musl", "linux-x64-musl"),
        ("aarch64-unknown-linux-musl", "linux-arm64-musl"),
    ];
    for (triple, key) in rows {
        let found = row(triple, false).expect(triple);
        assert_eq!(found.key, key, "{triple}");
        assert_eq!(found.binary, "claude", "{triple}");
    }
}

#[test]
fn key_table_refuses_a_translated_intel_mac() {
    assert_eq!(
        row("x86_64-apple-darwin", true).err(),
        Some("install_native_translated")
    );
    assert_eq!(
        row("aarch64-apple-darwin", true).expect("arm").key,
        "darwin-arm64"
    );
}

#[test]
fn key_table_refuses_windows_and_unknown_triples() {
    for triple in [
        "x86_64-pc-windows-msvc",
        "aarch64-pc-windows-msvc",
        "riscv64gc-unknown-linux-gnu",
        "",
        "../x86_64-apple-darwin",
    ] {
        assert_eq!(row(triple, false).err(), Some("install_native_platform"));
    }
}

#[test]
fn key_table_has_a_row_for_every_non_windows_target() {
    for target in TARGETS {
        if target.contains("windows") {
            continue;
        }
        assert!(row(target, false).is_ok(), "{target}");
    }
}

#[test]
fn host_target_is_a_known_triple_on_the_supported_hosts() {
    if cfg!(any(target_os = "macos", target_os = "linux")) {
        assert!(row(HOST_TARGET, false).is_ok());
        assert!(TARGETS.contains(&HOST_TARGET));
    }
}

#[test]
fn place_writes_the_platform_binary_over_the_placeholder() {
    let tree = Tree::new();
    tree.place().expect("place");
    tree.assert_placed();
}

#[test]
fn place_converges_from_any_earlier_state() {
    let tree = Tree::new();
    tree.place().expect("first");
    tree.place().expect("second");
    tree.assert_placed();

    fs::write(tree.dest(), b"an earlier release, different bytes").expect("earlier");
    tree.place().expect("over earlier");
    tree.assert_placed();

    let outside = tree.dir.path().join("outside");
    fs::write(&outside, b"outside bytes").expect("outside");
    fs::remove_file(tree.dest()).expect("remove");
    symlink(&outside, tree.dest()).expect("link");
    tree.place().expect("over link");
    tree.assert_placed();
    assert_eq!(fs::read(&outside).expect("outside"), b"outside bytes");

    fs::write(tree.bin_dir().join(".claude.exe.place"), b"stale").expect("stale");
    tree.place().expect("over stale");
    tree.assert_placed();

    fs::remove_file(tree.dest()).expect("remove");
    fs::write(tree.dest(), PLACEHOLDER).expect("placeholder");
    symlink(&outside, tree.bin_dir().join(".claude.exe.place")).expect("stale link");
    tree.place().expect("over stale link");
    tree.assert_placed();
    assert_eq!(fs::read(&outside).expect("outside"), b"outside bytes");
}

fn walk_paths(tree: &Tree) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    let mut at = tree.root();
    for name in [
        "setup",
        "harnesses",
        "lib",
        "node_modules",
        "@anthropic-ai",
        "claude-code",
    ] {
        at = at.join(name);
        paths.push(at.clone());
    }
    paths.push(tree.bin_dir());
    let nested = tree.wrapper_dir().join("node_modules");
    paths.push(nested.clone());
    paths.push(nested.join("@anthropic-ai"));
    paths.push(tree.platform_dir());
    paths.push(tree.wrapper_manifest());
    paths.push(tree.platform_manifest());
    paths.push(tree.source());
    paths
}

fn relink(target: &Path, copy: &Path) {
    if let Some(parent) = copy.parent() {
        fs::create_dir_all(parent).expect("copy parent");
    }
    fs::rename(target, copy).expect("move");
    symlink(copy, target).expect("link");
}

#[test]
fn place_refuses_a_link_anywhere_on_the_walk() {
    let count = walk_paths(&Tree::new()).len();
    assert_eq!(count, 13);
    for outside_copy in [false, true] {
        for index in 0..count {
            let tree = Tree::new();
            let path = walk_paths(&tree)[index].clone();
            let copy = if outside_copy {
                tree.dir
                    .path()
                    .join("elsewhere")
                    .join(format!("copy{index}"))
            } else {
                let mut inside = path.clone().into_os_string();
                inside.push(".moved");
                PathBuf::from(inside)
            };
            relink(&path, &copy);
            assert_eq!(
                tree.place(),
                Err("install_native_link"),
                "{} outside {outside_copy}",
                path.display()
            );
            assert_eq!(
                fs::read(tree.dest()).expect("dest through the walk"),
                PLACEHOLDER,
                "{}",
                path.display()
            );
        }
    }
}

#[test]
fn place_refuses_a_link_as_the_state_root() {
    let tree = Tree::new();
    let real = tree.dir.path().join("real");
    fs::rename(tree.root(), &real).expect("move");
    symlink(&real, tree.root()).expect("link");
    assert_eq!(tree.place(), Err("install_native_link"));
    assert_eq!(
        fs::read(
            real.join("setup/harnesses/lib/node_modules/@anthropic-ai/claude-code/bin/claude.exe")
        )
        .expect("dest"),
        PLACEHOLDER
    );
}

#[test]
fn place_refuses_a_binary_that_is_not_a_regular_file() {
    let tree = Tree::new();
    fs::remove_file(tree.source()).expect("remove");
    fs::create_dir(tree.source()).expect("dir");
    assert_eq!(tree.place(), Err("install_native_kind"));
    tree.assert_placeholder();

    fs::remove_dir(tree.source()).expect("remove dir");
    let made = std::process::Command::new("/usr/bin/mkfifo")
        .arg(tree.source())
        .status()
        .expect("mkfifo");
    assert!(made.success());
    assert_eq!(tree.place(), Err("install_native_kind"));
    tree.assert_placeholder();
}

#[test]
fn place_refuses_a_folder_that_is_a_file() {
    let tree = Tree::new();
    fs::remove_dir_all(tree.platform_dir()).expect("remove");
    fs::write(tree.platform_dir(), b"file").expect("file");
    assert_eq!(tree.place(), Err("install_native_kind"));
    tree.assert_placeholder();
}

#[test]
fn place_refuses_a_binary_out_of_bounds() {
    let tree = Tree::new();
    fs::write(tree.source(), vec![7u8; 4096]).expect("small");
    assert_eq!(tree.place(), Err("install_native_size"));
    tree.assert_placeholder();

    let file = fs::File::create(tree.source()).expect("sparse");
    file.set_len(NATIVE_BYTES_MAX + 1).expect("sparse len");
    assert_eq!(tree.place(), Err("install_native_size"));
    tree.assert_placeholder();
    assert!(!tree.bin_dir().join(".claude.exe.place").exists());

    let tree = Tree::new();
    fs::write(
        tree.wrapper_manifest(),
        vec![b' '; MANIFEST_BYTES_MAX as usize + 1],
    )
    .expect("big");
    assert_eq!(tree.place(), Err("install_native_size"));
    tree.assert_placeholder();

    let tree = Tree::new();
    fs::write(
        tree.platform_manifest(),
        vec![b' '; MANIFEST_BYTES_MAX as usize + 1],
    )
    .expect("big");
    assert_eq!(tree.place(), Err("install_native_size"));
    tree.assert_placeholder();
}

#[test]
fn place_refuses_a_manifest_that_is_not_a_regular_file() {
    let tree = Tree::new();
    fs::remove_file(tree.wrapper_manifest()).expect("remove");
    fs::create_dir(tree.wrapper_manifest()).expect("dir");
    assert_eq!(tree.place(), Err("install_native_kind"));
    tree.assert_placeholder();
}

#[test]
fn place_refuses_a_manifest_that_is_not_json_or_lacks_a_field() {
    let platform = format!("@anthropic-ai/claude-code-{KEY}");
    let wrappers = [
        "not json".to_string(),
        r#"{"version":"2.1.309","bin":{"claude":"bin/claude.exe"},"optionalDependencies":{}}"#.to_string(),
        r#"{"name":"@anthropic-ai/claude-code","bin":{"claude":"bin/claude.exe"},"optionalDependencies":{}}"#.to_string(),
        r#"{"name":"@anthropic-ai/claude-code","version":"2.1.309","optionalDependencies":{}}"#.to_string(),
        r#"{"name":"@anthropic-ai/claude-code","version":"2.1.309","bin":{"claude":"bin/claude.exe"}}"#.to_string(),
        r#"{"name":"@anthropic-ai/claude-code","version":"2.1.309","bin":{"claude":"bin/claude.exe"},"optionalDependencies":{}}"#.to_string(),
        r#"{"name":"@anthropic-ai/claude-code","version":"2.1.309","bin":"bin/claude.exe","optionalDependencies":{}}"#.to_string(),
    ];
    for wrapper in wrappers {
        let tree = Tree::new();
        fs::write(tree.wrapper_manifest(), &wrapper).expect("wrapper");
        assert_eq!(tree.place(), Err("install_native_manifest"), "{wrapper}");
        tree.assert_placeholder();
    }
    let platforms = [
        "not json".to_string(),
        r#"{"version":"2.1.309"}"#.to_string(),
        format!(r#"{{"name":"{platform}"}}"#),
    ];
    for manifest in platforms {
        let tree = Tree::new();
        fs::write(tree.platform_manifest(), &manifest).expect("platform");
        assert_eq!(tree.place(), Err("install_native_manifest"), "{manifest}");
        tree.assert_placeholder();
    }
}

#[test]
fn place_refuses_names_paths_and_versions_that_differ() {
    let platform = format!("@anthropic-ai/claude-code-{KEY}");
    let cases = [
        (
            r#"{"name":"@anthropic-ai/other","version":"2.1.309","bin":{"claude":"bin/claude.exe"},"optionalDependencies":{"@anthropic-ai/claude-code-darwin-arm64":"2.1.309"}}"#.to_string(),
            platform_json(&platform, VERSION),
        ),
        (
            r#"{"name":"@anthropic-ai/claude-code","version":"2.1.309","bin":{"claude":"../../evil"},"optionalDependencies":{"@anthropic-ai/claude-code-darwin-arm64":"2.1.309"}}"#.to_string(),
            platform_json(&platform, VERSION),
        ),
        (
            wrapper_json(VERSION, VERSION),
            platform_json("@anthropic-ai/claude-code-darwin-x64", VERSION),
        ),
        (wrapper_json(VERSION, VERSION), platform_json(&platform, "2.1.310")),
        (wrapper_json(VERSION, "2.1.310"), platform_json(&platform, VERSION)),
        (wrapper_json("2.1.310", VERSION), platform_json(&platform, VERSION)),
    ];
    for (index, (wrapper, platform)) in cases.iter().enumerate() {
        let tree = Tree::new();
        fs::write(tree.wrapper_manifest(), wrapper).expect("wrapper");
        fs::write(tree.platform_manifest(), platform).expect("platform");
        assert_eq!(tree.place(), Err("install_native_mismatch"), "case {index}");
        tree.assert_placeholder();
    }
}

#[test]
fn place_reports_what_is_missing() {
    let tree = Tree::new();
    fs::remove_dir_all(tree.root().join("setup")).expect("remove");
    assert_eq!(tree.place(), Err("install_native_missing"));

    let tree = Tree::new();
    fs::remove_dir_all(tree.platform_dir()).expect("remove");
    assert_eq!(tree.place(), Err("install_native_missing"));
    tree.assert_placeholder();

    let tree = Tree::new();
    fs::remove_file(tree.source()).expect("remove");
    assert_eq!(tree.place(), Err("install_native_missing"));
    tree.assert_placeholder();

    let tree = Tree::new();
    fs::remove_file(tree.wrapper_manifest()).expect("remove");
    assert_eq!(tree.place(), Err("install_native_missing"));

    let tree = Tree::new();
    assert_eq!(
        place(&tree.dir.path().join("absent"), TARGET, false),
        Err("install_native_missing")
    );
}

#[test]
fn place_refuses_a_translated_intel_mac_with_only_the_x64_package() {
    let tree = Tree::new();
    let nested = tree.wrapper_dir().join("node_modules/@anthropic-ai");
    fs::rename(tree.platform_dir(), nested.join("claude-code-darwin-x64")).expect("rename");
    assert_eq!(
        place(&tree.root(), "x86_64-apple-darwin", true),
        Err("install_native_translated")
    );
    tree.assert_placeholder();
}

#[test]
fn place_refuses_a_target_without_a_row() {
    let tree = Tree::new();
    assert_eq!(
        place(&tree.root(), "x86_64-pc-windows-msvc", false),
        Err("install_native_platform")
    );
    tree.assert_placeholder();
}

#[test]
#[should_panic(expected = "path component")]
fn a_name_with_a_separator_trips_the_component_assert() {
    let tree = Tree::new();
    let root = open_root(&tree.root()).expect("root");
    let _ = open_dir(&root, "a/b");
}

#[test]
#[ignore = "farm only: runs the real npm against the registry"]
fn farm_places_the_real_claude_code_binary() {
    let dir = tempfile::tempdir().expect("tempdir");
    let prefix = dir.path().join("setup/harnesses");
    fs::create_dir_all(&prefix).expect("prefix");
    let installed = std::process::Command::new("npm")
        .args(["install", "-g", "--ignore-scripts", "--prefix"])
        .arg(&prefix)
        .arg("@anthropic-ai/claude-code")
        .status()
        .expect("npm");
    assert!(installed.success());
    place(dir.path(), HOST_TARGET, false).expect("place");
    let out = std::process::Command::new(prefix.join("bin/claude"))
        .arg("--version")
        .output()
        .expect("claude");
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("(Claude Code)"));
}

#[test]
fn a_state_root_under_a_file_reads_as_missing() {
    let tree = Tree::new();
    fs::write(tree.dir.path().join("plain"), b"x").expect("a file");
    let under = tree.dir.path().join("plain/state");
    assert_eq!(open_root(&under).err(), Some("install_native_missing"));
    let file = tree.dir.path().join("plain");
    assert_eq!(open_root(&file).err(), Some("install_native_kind"));
}

#[test]
fn a_manifest_of_exactly_the_limit_is_read() {
    let tree = Tree::new();
    let mut body = wrapper_json(VERSION, VERSION).into_bytes();
    body.resize(MANIFEST_BYTES_MAX as usize, b' ');
    fs::write(tree.wrapper_manifest(), &body).expect("at the limit");
    assert_eq!(tree.place(), Ok(()));
    body.push(b' ');
    fs::write(tree.wrapper_manifest(), &body).expect("past the limit");
    assert_eq!(tree.place(), Err("install_native_size"));
}

#[test]
fn a_staging_file_of_a_process_number_no_system_gives_is_kept() {
    let tree = Tree::new();
    let odd = [".claude.exe.place.0.1", ".claude.exe.place.4294967295.1"];
    for name in odd {
        fs::write(tree.bin_dir().join(name), b"x").expect("a staged file");
    }
    assert_eq!(tree.place(), Ok(()));
    for name in odd {
        assert!(tree.bin_dir().join(name).exists(), "{name}");
    }
}

#[test]
fn a_copy_that_cannot_take_the_place_leaves_no_staging_file() {
    let tree = Tree::new();
    fs::remove_file(tree.dest()).expect("placeholder");
    fs::create_dir_all(tree.dest().join("full")).expect("a folder in the way");
    assert_eq!(tree.place(), Err("install_native_place"));
    let left: Vec<_> = fs::read_dir(tree.bin_dir())
        .expect("bin")
        .map(|entry| entry.expect("entry").file_name())
        .collect();
    assert_eq!(left, ["claude.exe"]);
}
