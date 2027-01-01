use super::*;
use crate::layout::{HostLayout, LayoutScope};
use crate::sdk_install::archive::source;
use crate::sdk_install::programs::powershell;
use kernel_processes::run::file_sha256;
use zip_support::{LINK, PLAIN, zip};

#[path = "../../../../../crates/test_support/zip_support/mod.rs"]
mod zip_support;

const TARGET: &str = "x86_64-pc-windows-msvc";
const NODE_TOP: &str = "node-v1-win-x64";

pub(super) struct Case {
    base: PathBuf,
    pub(super) layout: HostLayout,
    pub(super) setup: PathBuf,
    _scope: LayoutScope,
    _dir: tempfile::TempDir,
}

impl Case {
    pub(super) fn new() -> Case {
        let dir = tempfile::tempdir().expect("a temp folder");
        let base = kernel_sandbox::paths::canonical(dir.path()).expect("the temp folder");
        for name in ["home", "data"] {
            fs::create_dir_all(base.join(name)).expect("a fixture folder");
        }
        let (home, data) = (base.join("home"), base.join("data"));
        let env = move |name: &str| match name {
            "HOME" | "USERPROFILE" => Some(home.clone().into_os_string()),
            "LOCALAPPDATA" => Some(data.clone().into_os_string()),
            _ => None,
        };
        let layout = HostLayout::from_env(&env).expect("the fixture layout");
        layout.prepare().expect("the fixture folders");
        layout.setup().prepare().expect("the setup folder");
        Case {
            setup: layout.setup().setup,
            _scope: LayoutScope::enter(&layout),
            base,
            layout,
            _dir: dir,
        }
    }

    /// Writes an archive and gives where it is and its hash.
    fn packed(&self, inside: &str, entries: &[(&str, u32, &[u8])]) -> (Source, String) {
        let at = self.base.join("made.zip");
        fs::write(&at, zip(entries)).expect("the archive");
        let sha256 = file_sha256(&at).expect("its hash");
        let url = url::Url::from_file_path(&at).expect("its address").into();
        let inside = inside.to_owned();
        (Source { url, inside }, sha256)
    }

    /// The names of the tools' folders and of what an install works in.
    pub(super) fn names(&self) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(&self.setup)
            .expect("the setup folder")
            .map(|entry| entry.expect("an entry").file_name().into_string().unwrap())
            .filter(|name| {
                let tools = [
                    "node",
                    "uv",
                    "powershell",
                    "claude-code",
                    "codex",
                    "npm",
                    STAGING,
                ];
                !name.starts_with("npmrc") && tools.iter().any(|at| name.starts_with(at))
            })
            .collect();
        names.sort();
        names
    }

    /// Lays a tool's folder that holds one file.
    fn lay(&self, name: &str, says: &[u8]) {
        fs::create_dir_all(self.setup.join(name)).expect("a folder");
        fs::write(self.setup.join(name).join("one"), says).expect("a file");
    }

    fn says(&self, name: &str) -> Option<Vec<u8>> {
        fs::read(self.setup.join(name).join("one")).ok()
    }
}

/// A real program that tells its version when it is asked for it: a script on macOS, and the
/// system's own curl on Windows. Output: its bytes and that version.
fn program() -> (Vec<u8>, String) {
    if cfg!(not(windows)) {
        return (
            b"#!/bin/sh\necho 'PowerShell 7.6.11'\n".to_vec(),
            "7.6.11".into(),
        );
    }
    let curl = kernel_processes::install::curl_path();
    let told = std::process::Command::new(&curl).arg("--version").output();
    let told = String::from_utf8(told.expect("curl runs").stdout).expect("text");
    let version = told.split_whitespace().nth(1).expect("a version");
    (fs::read(&curl).expect("curl"), version.to_owned())
}

type Make = fn(&str, &str, &str) -> Recipe;

fn pwsh(version: &str, target: &str, sha256: &str) -> Recipe {
    let (version, target, sha256) = (version.to_owned(), target.to_owned(), sha256.to_owned());
    Recipe::PowershellArchive {
        version,
        target,
        sha256,
    }
}

fn node(version: &str, target: &str, sha256: &str) -> Recipe {
    let (version, target, sha256) = (version.to_owned(), target.to_owned(), sha256.to_owned());
    Recipe::NodeArchive {
        version,
        target,
        sha256,
    }
}

fn uv(version: &str, target: &str, sha256: &str) -> Recipe {
    let (version, target, sha256) = (version.to_owned(), target.to_owned(), sha256.to_owned());
    Recipe::UvRelease {
        version,
        target,
        sha256,
    }
}

/// uv, Node and PowerShell each arrive whole in their own folder with their version beside
/// them, over an older one too, and nothing else is left.
#[test]
fn each_tool_takes_the_place_of_the_one_before_as_a_whole_folder() {
    let (bytes, version) = program();
    for (name, make, inside, file) in [
        ("uv", uv as Make, "uv.exe", "uv.exe"),
        ("node", node, NODE_TOP, "node.exe"),
        ("powershell", pwsh, "", "pwsh.exe"),
    ] {
        let case = Case::new();
        let top = if name == "node" {
            format!("{NODE_TOP}/")
        } else {
            String::new()
        };
        let (main, more) = (format!("{top}{file}"), format!("{top}lib/a b.txt"));
        let entries = [
            (main.as_str(), PLAIN, bytes.as_slice()),
            (&more, PLAIN, b"more"),
        ];
        let (from, sha256) = case.packed(inside, &entries);
        let recipe = make(&version, TARGET, &sha256);
        for older in [false, true] {
            if older {
                case.lay(name, b"old");
            }
            let ran = install(&case.setup, &recipe, &from).expect(name);
            assert_eq!(ran.code, 0);
            let place = case.setup.join(name);
            assert_eq!(fs::read(place.join(file)).expect(file), bytes);
            assert_eq!(place.join("lib/a b.txt").is_file(), name != "uv");
            assert_eq!(written_version(&place.join(file)), Some(version.clone()));
            assert_eq!(case.says(name), None);
            assert_eq!(case.names(), [name]);
        }
    }
}

/// A download that is missing, has another hash, is no archive, holds no program or one of
/// another version leaves the tool that was there, and nothing else.
#[test]
fn a_download_that_does_not_pass_leaves_the_old_tool() {
    let (bytes, version) = program();
    let case = Case::new();
    case.lay("powershell", b"old");
    let good: [(&str, u32, &[u8]); 1] = [("pwsh.exe", PLAIN, &bytes)];
    let fails = |recipe: &Recipe, from: &Source, code: &str| {
        let ended = install(&case.setup, recipe, from).map(|_| ());
        assert_eq!(ended, Err(code));
        assert_eq!(case.says("powershell").as_deref(), Some(&b"old"[..]));
        assert_eq!(case.names(), ["powershell"]);
    };
    let (mut from, sha256) = case.packed("", &good);
    fails(
        &pwsh(&version, TARGET, &"0".repeat(64)),
        &from,
        "install_checksum_mismatch",
    );
    fails(
        &pwsh("0.0.1", TARGET, &sha256),
        &from,
        "install_version_mismatch",
    );
    from.url = from.url.replace("made.zip", "none.zip");
    fails(
        &pwsh(&version, TARGET, &sha256),
        &from,
        "install_download_failed",
    );
    let (from, sha256) = case.packed("", &[("other.exe", PLAIN, &bytes)]);
    fails(
        &pwsh(&version, TARGET, &sha256),
        &from,
        "install_unpack_failed",
    );
    let linked: [(&str, u32, &[u8]); 2] = [
        ("other.exe", PLAIN, &bytes),
        ("pwsh.exe", LINK, b"other.exe"),
    ];
    let (from, sha256) = case.packed("", &linked);
    fails(
        &pwsh(&version, TARGET, &sha256),
        &from,
        "install_unpack_failed",
    );
    fs::write(case.base.join("made.zip"), b"no archive").expect("a file");
    let sha256 = file_sha256(&case.base.join("made.zip")).expect("its hash");
    fails(
        &pwsh(&version, TARGET, &sha256),
        &from,
        "install_unpack_failed",
    );
}

/// An archive that holds a link, or a name that leads out of its folder or that Windows cannot
/// hold, is refused with the old tool kept and nothing written outside.
#[cfg(windows)]
#[test]
fn an_archive_with_a_link_or_a_bad_name_is_refused() {
    let (bytes, version) = program();
    let case = Case::new();
    case.lay("powershell", b"old");
    for (name, mode) in [
        ("to", LINK),
        ("../out.txt", PLAIN),
        ("../../out.txt", PLAIN),
        ("C:/out.txt", PLAIN),
        ("nul", PLAIN),
        ("a:stream", PLAIN),
        ("a./b", PLAIN),
    ] {
        let entries = [
            ("pwsh.exe", PLAIN, bytes.as_slice()),
            (name, mode, b"pwsh.exe"),
        ];
        let (from, sha256) = case.packed("", &entries);
        let ended = install(&case.setup, &pwsh(&version, TARGET, &sha256), &from);
        assert_eq!(ended.map(|_| ()), Err("install_unpack_failed"), "{name}");
        assert_eq!(case.says("powershell").as_deref(), Some(&b"old"[..]));
        assert_eq!(case.names(), ["powershell"], "{name}");
        assert!(!case.setup.join("out.txt").exists());
    }
}

/// An install that ended between its renames left the old tool beside its place: it is the one
/// found, and the next install or removal starts from it. One that ended later left two, and
/// the new one is found.
#[test]
fn an_install_that_ended_at_any_moment_leaves_one_whole_tool() {
    let case = Case::new();
    let found = || {
        let folder = standing(&case.setup, "node");
        fs::read(folder.join("one")).ok()
    };
    assert_eq!(standing(&case.setup, "node"), case.setup.join("node"));
    case.lay("node.old", b"old");
    case.lay("download/out", b"half");
    assert_eq!(found().as_deref(), Some(&b"old"[..]));
    settled(&case.setup, "node").expect("settled");
    assert_eq!(case.says("node").as_deref(), Some(&b"old"[..]));
    assert_eq!(case.names(), [STAGING, "node"]);
    case.lay("node.old", b"older");
    assert_eq!(found().as_deref(), Some(&b"old"[..]));
    settled(&case.setup, "node").expect("settled");
    assert_eq!(case.says("node").as_deref(), Some(&b"old"[..]));
    assert_eq!(case.names(), [STAGING, "node"]);
}

/// What an ended install left is cleared however deep its folders are in each other.
#[cfg(windows)]
#[test]
fn a_leftover_of_any_depth_is_cleared() {
    let case = Case::new();
    case.lay("download/out", b"half");
    let out = case.setup.join(STAGING).join("out");
    let mut at = Below::open(&out).expect("the leftover");
    for _ in 0..1100 {
        at = at.make_new(b"d").expect("one more folder");
    }
    drop(at);
    settled(&case.setup, "node").expect("settled");
    assert_eq!(case.names(), [STAGING]);
    assert_eq!(fs::read_dir(case.setup.join(STAGING)).unwrap().count(), 0);
}

/// A new folder that cannot take the place leaves the old tool where it was.
#[test]
fn a_rename_that_fails_puts_the_old_tool_back() {
    let case = Case::new();
    case.lay("node", b"old");
    settled(&case.setup, "node").expect("settled");
    assert!(swapped(&case.setup, "download/none", "node").is_err());
    assert_eq!(case.says("node").as_deref(), Some(&b"old"[..]));
    assert_eq!(case.names(), [STAGING, "node"]);
}

/// A removal takes the tool and what an ended install left of it, leaves the others, and is
/// done again without harm. A file in the tool's place is left alone.
#[test]
fn a_removal_takes_the_whole_tool() {
    let case = Case::new();
    for name in ["node", "powershell", "powershell.old"] {
        case.lay(name, b"one");
    }
    for _ in 0..2 {
        assert_eq!(remove(&case.setup, "powershell"), Ok(()));
        assert_eq!(case.names(), ["node"]);
    }
    fs::write(case.setup.join("powershell"), b"mine").expect("a file");
    let refused = remove(&case.setup, "powershell");
    assert_eq!(refused, Err("install_store_unavailable"));
    assert_eq!(fs::read(case.setup.join("powershell")).unwrap(), b"mine");
}

/// A tool whose folder left its place is removed, also when a file of it cannot be deleted yet:
/// it is found no more, and the next step that works there clears the rest.
#[cfg(unix)]
#[test]
fn a_tool_out_of_its_place_is_removed_though_a_file_of_it_stays() {
    use std::os::unix::fs::PermissionsExt;
    let case = Case::new();
    case.lay("powershell/closed", b"one");
    let closed = |at: &str, mode| {
        let at = case.setup.join(at).join("closed");
        fs::set_permissions(at, fs::Permissions::from_mode(mode)).expect("its mode");
    };
    closed("powershell", 0o500);
    assert_eq!(remove(&case.setup, "powershell"), Ok(()));
    assert_eq!(case.names(), [STAGING]);
    closed("download/gone", 0o700);
    assert_eq!(remove(&case.setup, "powershell"), Ok(()));
    assert!(case.names().is_empty());
}

/// A version file that is missing, too long, no text or more than one plain version tells none.
#[test]
fn only_a_plain_version_file_tells_a_version() {
    let case = Case::new();
    case.lay("codex", b"one");
    let program = case.setup.join("codex/codex.exe");
    assert_eq!(written_version(&program), None);
    let long = format!("1.0.{}", "1".repeat(100));
    for (text, told) in [
        (&b"1.0.1"[..], Some("1.0.1")),
        (b"", None),
        (b"1.0.1\n", None),
        (b"1.0.1 and more", None),
        (b"1.0.\xff", None),
        (long.as_bytes(), None),
    ] {
        fs::write(case.setup.join("codex").join(VERSION_FILE), text).expect("written");
        assert_eq!(written_version(&program).as_deref(), told, "{text:?}");
    }
}

/// PowerShell 7 is the app's own, then the one in the computer's folder for programs, which
/// counts from 7.4 on; with no version or no such folder only the app's own is left.
#[test]
fn powershell_of_the_computer_counts_from_7_4_on() {
    let setup = Path::new("/setup");
    let programs = || Some(PathBuf::from("/programs"));
    let own = setup.join("powershell");
    let theirs = Path::new("/programs/PowerShell/7").to_path_buf();
    for (version, counts) in [
        (Some([7, 4, 0, 500]), true),
        (Some([7, 6, 11, 0]), true),
        (Some([8, 0, 0, 0]), true),
        (Some([7, 3, 9, 500]), false),
        (Some([6, 9, 0, 0]), false),
        (None, false),
    ] {
        let read = |program: &Path| {
            assert_eq!(program, theirs.join("pwsh.exe"));
            version
        };
        let mut wanted = vec![own.clone()];
        wanted.extend(counts.then(|| theirs.clone()));
        assert_eq!(
            powershell_folders(setup, programs(), read),
            wanted,
            "{version:?}"
        );
    }
    let alone = powershell_folders(setup, None, |_| Some([7, 6, 0, 0]));
    assert_eq!(alone, [own]);
}

/// The vendors' own downloads for both kinds of Windows computer, and what is inside each.
#[test]
fn the_vendors_downloads_for_windows_are_named() {
    let hash = "0".repeat(64);
    let uv_at = "https://github.com/astral-sh/uv/releases/download/0.13.5/uv-";
    let node_at = "https://nodejs.org/dist/v26.13.1/node-v26.13.1-win-";
    let pwsh_at =
        "https://github.com/PowerShell/PowerShell/releases/download/v7.6.11/PowerShell-7.6.11-win-";
    for (target, short) in [(TARGET, "x64"), ("aarch64-pc-windows-msvc", "arm64")] {
        for (recipe, url, inside) in [
            (
                uv("0.13.5", target, &hash),
                format!("{uv_at}{target}.zip"),
                "uv.exe".to_owned(),
            ),
            (
                node("26.13.1", target, &hash),
                format!("{node_at}{short}.zip"),
                format!("node-v26.13.1-win-{short}"),
            ),
            (
                pwsh("7.6.11", target, &hash),
                format!("{pwsh_at}{short}.zip"),
                String::new(),
            ),
        ] {
            assert_eq!(source(&recipe), Some(Source { url, inside }));
        }
    }
    assert_eq!(source(&pwsh("7.6.11", "aarch64-apple-darwin", &hash)), None);
}

/// macOS and Linux have no PowerShell 7 to find, and none is offered there.
#[cfg(not(windows))]
#[test]
fn there_is_no_powershell_but_on_windows() {
    use crate::sdk_install::programs::HostPrograms;
    use sdk::generated::programs::Provide;
    let case = Case::new();
    case.lay("powershell", b"one");
    fs::write(case.setup.join("powershell/pwsh"), b"#!/bin/sh\n").expect("a program");
    assert_eq!(powershell(&case.layout), None);
    let host = HostPrograms::new(case.layout.clone());
    assert!(host.find("test", "powershell".into()).unwrap().is_empty());
    assert!(host.pin("test", "powershell".into()).unwrap().is_none());
}

/// On Windows the app's own tools are found at their place with the version their install
/// wrote, PowerShell 7 by its full path, and it is offered, until it is removed.
#[cfg(windows)]
#[test]
fn the_apps_own_tools_are_found_with_their_version() {
    use crate::sdk_install::programs::HostPrograms;
    use sdk::generated::programs::Provide;
    let (bytes, version) = program();
    let case = Case::new();
    let host = HostPrograms::new(case.layout.clone());
    for (id, folder, file) in [
        ("uv", "uv", "uv.exe"),
        ("node", "node", "node.exe"),
        ("powershell", "powershell.old", "pwsh.exe"),
    ] {
        case.lay(folder, b"one");
        let at = case.setup.join(folder);
        fs::write(at.join(file), &bytes).expect("a program");
        fs::write(at.join(VERSION_FILE), &version).expect("its version");
        let found = host.find("test", id.into()).unwrap();
        let first = found.first().expect(id);
        assert_eq!(Path::new(&first.path), at.join(file));
        assert_eq!(first.version, Some(version.clone()));
        let pin = host.pin("test", id.into()).unwrap().expect(id);
        assert_eq!(pin.target, HOST_TARGET);
    }
    let own = case.setup.join("powershell.old").join("pwsh.exe");
    assert_eq!(powershell(&case.layout), Some(own.clone()));
    assert_eq!(remove(&case.setup, POWERSHELL_FOLDER), Ok(()));
    assert_ne!(powershell(&case.layout), Some(own));
}

/// The real PowerShell 7 of the pin downloads, passes every check, starts and is found. It
/// needs the internet and takes 110 MB.
#[cfg(windows)]
#[test]
#[ignore = "downloads 110 MB from the vendor; run it by name with --run-ignored only"]
fn the_real_powershell_downloads_and_starts() {
    use crate::sdk_install::pinned::pinned;
    use kernel_processes::install::Verb;
    let case = Case::new();
    for tool in [
        installers::Installer::PowerShell,
        installers::Installer::Node,
        installers::Installer::Uv,
    ] {
        let recipe = installers::recipe(tool, Verb::Install, HOST_TARGET).expect("a pin");
        assert_eq!(pinned(&recipe).map(|ran| ran.code), Ok(0), "{tool:?}");
    }
    let own = case.setup.join(POWERSHELL_FOLDER).join("pwsh.exe");
    assert_eq!(powershell(&case.layout), Some(own.clone()));
    let asked = ["-NoProfile", "-NonInteractive", "-Command", "1 + 1"];
    let said = std::process::Command::new(own).args(asked).output();
    assert_eq!(said.expect("it starts").stdout.trim_ascii(), b"2");
}
