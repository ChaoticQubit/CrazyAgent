use super::*;
use crate::plugins::ContextModeOff;
use crate::plugins::pinned_context_mode as pinned;
use std::fs;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::time::{SystemTime, UNIX_EPOCH};

const VERSION: &str = "1.0.169";
const PINNED: &str = "sha512-94JIaFuLjF9SO2BsGTrbGtyT44K95+9OC8BdbaL/UT76xOkanJLfUR5CzmNw+GELXZQqH4nBrKg9wjBnSFkVnQ==";
const OTHER: &str = "sha512-AAAAaFuLjF9SO2BsGTrbGtyT44K95+9OC8BdbaL/UT76xOkanJLfUR5CzmNw+GELXZQqH4nBrKg9wjBnSFkVnQ==";
const FAILED: &str = "context-mode@1.0.169.failed";
const PROFILE: &str = "context-mode@1.0.169.sb";

struct Case {
    _directory: tempfile::TempDir,
    #[cfg(target_os = "macos")]
    base: PathBuf,
    root: PathBuf,
    engine: EngineRoot,
    bin: PathBuf,
}

/// Makes a private engine root with its `setup/npm` folder and its own `setup/bin`, a folder
/// the engine's tool resolver looks in, holding an `npx`, an `npm` link to a real system
/// program, so npm never reaches a registry, and a `node` that reports a supported version.
/// Input: the program `npm` runs. Output: the case, removed when dropped.
fn case(npm: &str) -> Case {
    let directory = tempfile::tempdir().unwrap();
    let base = directory.path().canonicalize().unwrap();
    let root = base.join("engine");
    let bin = root.join("setup").join("bin");
    for folder in [root.join("setup").join("npm"), bin.clone()] {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(folder)
            .unwrap();
    }
    std::os::unix::fs::symlink(npm, bin.join("npm")).unwrap();
    fs::write(bin.join("npx"), "#!/bin/sh\nexit 3\n").unwrap();
    fs::set_permissions(bin.join("npx"), fs::Permissions::from_mode(0o755)).unwrap();
    node_reports(&bin, "v24.0.0");
    let engine = kernel_sandbox::engine_root::fixture_root(&root).unwrap();
    Case {
        _directory: directory,
        #[cfg(target_os = "macos")]
        base,
        root,
        engine,
        bin,
    }
}

/// Writes a `node` into a folder that prints one version for `node --version`. Inputs: the
/// folder and the version line. Output: none.
fn node_reports(bin: &Path, version: &str) {
    let node = bin.join("node");
    let _ = fs::remove_file(&node);
    fs::write(&node, format!("#!/bin/sh\necho {version}\n")).unwrap();
    fs::set_permissions(&node, fs::Permissions::from_mode(0o755)).unwrap();
}

impl Case {
    fn npm(&self) -> PathBuf {
        self.root.join("setup").join("npm")
    }

    fn folder(&self) -> PathBuf {
        install_folder(&self.root, VERSION)
    }

    fn install(&self) -> Result<PathBuf, InstallError> {
        install(&self.engine, &self.bin, VERSION)
    }

    /// Writes the engine database every real engine root holds, with the default sandbox
    /// settings, so a step's Linux boundary reads the owner's choices instead of refusing a
    /// root with no store. Input: none. Output: none.
    fn store(&self) {
        let connection = rusqlite::Connection::open(self.root.join("engine.db")).unwrap();
        crate::sandbox_settings::initialize(&connection).unwrap();
        assert!(self.root.join("engine.db").is_file());
    }

    /// Lists the hidden staging and work folders installs left in `setup/npm`.
    fn staged(&self) -> Vec<String> {
        fs::read_dir(self.npm())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with(".context-mode@"))
            .collect()
    }
}

/// Writes a finished install of the pinned version as npm leaves it: the manifest, the
/// program and npm's hidden lock with the tarball hash it recorded. Inputs: the install
/// folder and the recorded hash. Output: none.
fn finished(folder: &Path, integrity: &str) {
    let package = folder.join("node_modules").join("context-mode");
    fs::create_dir_all(&package).unwrap();
    fs::write(
        package.join("package.json"),
        format!("{{\"name\":\"context-mode\",\"version\":\"{VERSION}\"}}"),
    )
    .unwrap();
    fs::write(package.join("cli.bundle.mjs"), "").unwrap();
    let lock = serde_json::json!({
        "packages": {"node_modules/context-mode": {"version": VERSION, "integrity": integrity}}
    });
    fs::write(
        folder.join("node_modules").join(".package-lock.json"),
        lock.to_string(),
    )
    .unwrap();
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

fn npx(package: &str) -> ServerSpec {
    ServerSpec::Stdio {
        command: "/opt/homebrew/bin/npx".into(),
        args: vec!["-y".into(), package.into()],
    }
}

#[test]
fn only_an_exact_version_of_context_mode_is_pinned() {
    for exact in ["context-mode@1.0.169", "context-mode@2.10.0-beta.1"] {
        assert!(pinned(&npx(exact)).is_some(), "{exact}");
    }
    for loose in [
        "context-mode@latest",
        "context-mode@1.0",
        "context-mode@v1.0.169",
        "context-mode@1.0.169+build",
        "context-mode@01.0.169x",
        "context-mode@^1.0.169",
    ] {
        assert!(
            pinned(&npx(loose)).is_none(),
            "a tag or range never installs: {loose}"
        );
    }
}

#[test]
fn an_install_whose_recorded_tarball_hash_differs_from_the_pin_is_not_complete() {
    let directory = tempfile::tempdir().unwrap();
    let folder = directory.path().join(format!("context-mode@{VERSION}"));
    finished(&folder, OTHER);
    assert!(
        !complete(&folder, VERSION),
        "a tarball other than the pinned one is never run"
    );
    finished(&folder, PINNED);
    assert!(complete(&folder, VERSION));
    fs::remove_file(folder.join("node_modules").join(".package-lock.json")).unwrap();
    assert!(
        !complete(&folder, VERSION),
        "an install without npm's record of the tarball is not complete"
    );
}

#[test]
fn an_install_already_complete_is_returned_without_running_npm() {
    let case = case("/usr/bin/false");
    finished(&case.folder(), PINNED);
    assert_eq!(case.install().unwrap(), case.folder());
    assert!(case.staged().is_empty());
    assert!(!case.npm().join(PROFILE).exists(), "npm never started");
}

#[test]
fn a_complete_install_is_never_replaced() {
    let case = case("/usr/bin/false");
    finished(&case.folder(), PINNED);
    let program = case
        .folder()
        .join("node_modules/context-mode/cli.bundle.mjs");
    let before = fs::metadata(&program).unwrap().ino();
    fs::write(case.npm().join(FAILED), now().to_string()).unwrap();
    for _ in 0..2 {
        assert_eq!(case.install().unwrap(), case.folder());
    }
    assert_eq!(fs::metadata(&program).unwrap().ino(), before);
    assert!(case.staged().is_empty());
}

#[test]
fn a_second_installer_waits_for_the_lock_then_finds_the_install_complete() {
    let case = case("/usr/bin/false");
    let held = lock(&case.npm().join(format!("context-mode@{VERSION}.lock"))).unwrap();
    let (engine, bin) = (case.engine.clone(), case.bin.clone());
    let waiting = std::thread::spawn(move || install(&engine, &bin, VERSION));
    std::thread::sleep(Duration::from_millis(500));
    assert!(
        !waiting.is_finished(),
        "the second installer waits on the lock"
    );
    finished(&case.folder(), PINNED);
    drop(held);
    assert_eq!(waiting.join().unwrap().unwrap(), case.folder());
    assert!(case.staged().is_empty());
    assert!(!case.npm().join(PROFILE).exists(), "npm never started");
}

#[cfg(target_os = "macos")]
#[test]
fn a_stale_staging_folder_is_removed_under_the_lock() {
    let case = case("/usr/bin/false");
    let stale = case.npm().join(format!(".context-mode@{VERSION}-stale"));
    fs::create_dir(&stale).unwrap();
    fs::write(stale.join("left"), "from a crashed install").unwrap();
    assert_eq!(case.install().unwrap_err().0, "context_mode_install_failed");
    assert!(!stale.exists());
    assert!(case.staged().is_empty());
}

/// V243-WIN-CONTAINER-CRASH-LEFTOVER: a node probe that crashed before its release left its
/// scratch folder; the next probe, with no other probe running, ends it whatever the probe
/// itself answers.
#[test]
fn a_node_probe_removes_the_scratch_a_crashed_probe_left() {
    let case = case("/usr/bin/false");
    let left = staging_folder(&case.npm(), NODE_CHECK).unwrap();
    fs::write(left.join(NODE_PROFILE), "from a crashed probe").unwrap();
    let _ = node_supported(&case.engine, &case.bin);
    assert!(!left.exists(), "the crashed probe's scratch is ended");
}

/// V243-WIN-CONTAINER-CRASH-LEFTOVER: while another probe holds the check lock, a probe
/// leaves every scratch folder alone, since it may be that probe's live one; once the lock
/// is free the next probe ends it.
#[test]
fn a_node_probe_leaves_a_scratch_alone_while_another_probe_holds_the_check_lock() {
    let case = case("/usr/bin/false");
    let left = staging_folder(&case.npm(), NODE_CHECK).unwrap();
    let held = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(case.npm().join("node-check.lock"))
        .unwrap();
    held.lock_shared().unwrap();
    let _ = node_supported(&case.engine, &case.bin);
    assert!(left.is_dir(), "a live probe's scratch is never touched");
    held.unlock().unwrap();
    drop(held);
    let _ = node_supported(&case.engine, &case.bin);
    assert!(!left.exists(), "with the lock free the scratch is ended");
}

/// V243-WIN-CONTAINER-CRASH-LEFTOVER: an install's work folder carries its staging folder's
/// random suffix, so a later install can pair the two, and is never one that exists.
#[test]
fn an_install_work_folder_is_paired_with_its_staging_folder_by_name() {
    let case = case("/usr/bin/false");
    let prefix = format!("context-mode@{VERSION}");
    let staged = staged_folder(&case.root, &case.npm(), &prefix).unwrap();
    let random = staged.file_name().unwrap().to_str().unwrap()[prefix.len() + 2..].to_owned();
    assert_eq!(random.len(), 24);
    let work = work_folder(&staged, &prefix).unwrap();
    assert_eq!(work, case.npm().join(format!(".{prefix}-work-{random}")));
    assert!(work.is_dir());
    assert_eq!(
        work_folder(&staged, &prefix),
        Err(InstallError("setup_store_unavailable"))
    );
}

#[cfg(target_os = "macos")]
#[test]
fn a_failed_npm_run_leaves_no_staging_folder_and_records_when_it_failed() {
    let case = case("/usr/bin/false");
    let before = now();
    assert_eq!(case.install().unwrap_err().0, "context_mode_install_failed");
    assert!(case.staged().is_empty(), "{:?}", case.staged());
    assert!(fs::symlink_metadata(case.folder()).is_err());
    let failed: u64 = fs::read_to_string(case.npm().join(FAILED))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert!((before..=now()).contains(&failed));
    let profile = fs::read_to_string(case.npm().join(PROFILE)).unwrap();
    assert!(
        profile.contains("(remote ip \"*:443\")"),
        "npm reaches HTTPS: {profile}"
    );
    assert!(
        !profile.contains("(remote ip \"*:*\")"),
        "npm reaches nothing but HTTPS"
    );
}

#[cfg(target_os = "macos")]
#[test]
fn a_failed_install_is_not_retried_until_its_backoff_ends() {
    let case = case("/usr/bin/false");
    fs::write(case.npm().join(FAILED), now().to_string()).unwrap();
    assert_eq!(
        case.install().unwrap_err().0,
        "context_mode_install_backoff"
    );
    assert!(case.staged().is_empty());
    assert!(!case.npm().join(PROFILE).exists(), "npm never started");
    fs::write(case.npm().join(FAILED), (now() - 3600).to_string()).unwrap();
    assert_eq!(
        case.install().unwrap_err().0,
        "context_mode_install_failed",
        "after the backoff npm runs again"
    );
    assert!(case.npm().join(PROFILE).exists());
}

#[cfg(target_os = "macos")]
#[test]
fn whatever_is_left_incomplete_at_the_install_path_is_removed_under_the_lock() {
    let edited = case("/usr/bin/false");
    finished(&edited.folder(), PINNED);
    fs::write(
        edited
            .folder()
            .join("node_modules/context-mode/package.json"),
        "{\"name\":\"context-mode\",\"version\":\"9.9.9\"}",
    )
    .unwrap();
    assert!(edited.install().is_err());
    assert!(
        fs::symlink_metadata(edited.folder()).is_err(),
        "an incomplete folder never blocks the next install"
    );

    let linked = case("/usr/bin/false");
    let outside = linked.base.join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("kept"), "not the engine's").unwrap();
    std::os::unix::fs::symlink(&outside, linked.folder()).unwrap();
    assert!(linked.install().is_err());
    assert!(fs::symlink_metadata(linked.folder()).is_err());
    assert!(
        outside.join("kept").exists(),
        "only the link is removed, never what it points at"
    );
}

/// Finds the folder holding the real `npm` and `node` on PATH. Output: the folder; a run
/// without npm on PATH is reported unavailable.
fn system_bin() -> PathBuf {
    let Some(npm) = std::env::var_os("PATH").and_then(|path| {
        std::env::split_paths(&path)
            .map(|folder| folder.join("npm"))
            .find(|candidate| candidate.is_file())
    }) else {
        panic!("UNAVAILABLE: npm and node on PATH");
    };
    npm.parent().unwrap().to_path_buf()
}

/// Copies one file of the real Node into a prefix with mode 0o755, as an extracted Node
/// tarball lays it out, since `fs::copy` keeps the source's mode and a runner's Node may be
/// one others can write. Inputs: the source file and the copy's path. Output: none.
fn copy_executable(source: &Path, copy: &Path) {
    fs::copy(source, copy).unwrap();
    fs::set_permissions(copy, fs::Permissions::from_mode(0o755)).unwrap();
}

/// A copy of a Node file is one no other user can change whatever the source's mode, as
/// an extracted Node tarball is, so the Node check and npm's grant take the copied Node: a
/// runner's Node others may write would otherwise make the copy refused as changeable.
/// Input: none. Output: none; panics naming the copy's mode.
#[test]
fn a_node_copy_is_not_changeable_by_others_whatever_the_source_mode() {
    let build = std::env::current_exe().unwrap();
    let outside = tempfile::Builder::new()
        .prefix("ca-node-copy-")
        .tempdir_in(build.parent().unwrap())
        .unwrap();
    let folder = outside.path().canonicalize().unwrap();
    if let Some(open) = kernel_processes::service::changeable_by_others(&folder) {
        panic!("UNAVAILABLE: a build folder no other user can change, not {open:?}");
    }
    for mode in [0o775, 0o777] {
        let source = folder.join(format!("source-{mode:o}"));
        fs::write(&source, "#!/bin/sh\n").unwrap();
        fs::set_permissions(&source, fs::Permissions::from_mode(mode)).unwrap();
        let copy = folder.join(format!("copy-{mode:o}"));
        copy_executable(&source, &copy);
        let kept = fs::metadata(&copy).unwrap().permissions().mode() & 0o7777;
        assert_eq!(
            kernel_processes::service::changeable_by_others(&copy),
            None,
            "a copy of a {mode:o} source keeps mode {kept:o}, which another user can change"
        );
    }
}

/// Copies the real `node` into a prefix's `bin`, as setup lays out the engine's own Node. A
/// node linked to its own `libnode`, as Homebrew's is through `@rpath`, gets each `.dylib` of
/// its `lib` folder beside it, where `@loader_path` finds it. Inputs: the real node and the
/// `bin` folder. Output: none; a node that still cannot start from the copy is reported
/// unavailable with what it printed.
fn copy_node(node: &Path, bin: &Path) {
    let own = bin.join("node");
    copy_executable(node, &own);
    let start = || {
        kernel_processes::spawn_gate::collected(std::process::Command::new(&own).arg("--version"))
            .unwrap()
    };
    if start().status.success() {
        return;
    }
    let libs = node.parent().and_then(Path::parent).unwrap().join("lib");
    for entry in fs::read_dir(&libs).into_iter().flatten().flatten() {
        let name = entry.file_name();
        if name.to_str().is_some_and(|name| name.ends_with(".dylib")) && entry.path().is_file() {
            copy_executable(&entry.path(), &bin.join(&name));
        }
    }
    let started = start();
    if !started.status.success() {
        panic!(
            "UNAVAILABLE: a node that starts from a copy, not {node:?} with the libraries of \
             {libs:?} beside it: {:?} {}",
            started.status,
            String::from_utf8_lossy(&started.stderr)
        );
    }
}

#[cfg(target_os = "macos")]
#[test]
fn npm_starts_under_the_install_sandbox_profile() {
    let bin = system_bin();
    let case = case("/usr/bin/false");
    let prefix = format!("context-mode@{VERSION}");
    let staged = staged_folder(&case.root, &case.npm(), &prefix).unwrap();
    let work = staging_folder(&case.npm(), &format!("{prefix}-work")).unwrap();
    let mut command = npm_command(&case.engine, &staged, &work, &bin, VERSION).unwrap();
    command.arg("--version");
    let (ok, output) = run_command(command, Duration::from_secs(60)).unwrap();
    let version = String::from_utf8(output).unwrap();
    assert!(ok, "npm runs under the profile npm install uses: {version}");
    let numbers: Vec<&str> = version.trim().split('.').collect();
    assert_eq!(numbers.len(), 3, "{version}");
    assert!(
        numbers
            .iter()
            .all(|number| number.bytes().all(|b| b.is_ascii_digit()))
    );
    let profile = fs::read_to_string(case.npm().join(PROFILE)).unwrap();
    assert!(profile.contains("(remote ip \"*:443\")"));
}

/// V243-CONTEXT-MODE-NPM-LINK-GRANT: npm in a setup-node layout (`bin/npm` a link into
/// `../lib/node_modules/npm`, `bin/node` a [`copy_node`]) in a prefix under no granted root
/// starts under the install profile, the grant following `bin/npm` to npm's package, read only.
/// The prefix is in the build folder; the root holds Linux's settings store. Input: none.
/// Output: none; panics with npm's standard error on a failed start.
#[test]
fn npm_linked_into_its_package_outside_every_granted_root_starts_under_the_install_profile() {
    let real = system_bin();
    let cli = kernel_sandbox::paths::canonical(&real.join("npm")).unwrap();
    let package = cli.parent().and_then(Path::parent).unwrap().to_path_buf();
    assert!(package.ends_with("lib/node_modules/npm"), "{cli:?}");
    let build = std::env::current_exe().unwrap();
    let outside = tempfile::Builder::new()
        .prefix("ca-npm-prefix-")
        .tempdir_in(build.parent().unwrap())
        .unwrap();
    let prefix = outside.path().canonicalize().unwrap();
    if let Some(open) = kernel_processes::service::changeable_by_others(&prefix) {
        panic!("UNAVAILABLE: a build folder no other user can change, not {open:?}");
    }
    let bin = prefix.join("bin");
    let modules = prefix.join("lib").join("node_modules");
    fs::create_dir_all(&bin).unwrap();
    fs::create_dir_all(&modules).unwrap();
    let copied = kernel_processes::spawn_gate::status(
        std::process::Command::new("/bin/cp")
            .arg("-R")
            .arg(&package)
            .arg(&modules),
    )
    .unwrap();
    assert!(copied.success(), "{package:?}");
    let writable = kernel_processes::spawn_gate::status(
        std::process::Command::new("/bin/chmod")
            .arg("-R")
            .arg("u+w")
            .arg(&modules),
    )
    .unwrap();
    assert!(writable.success(), "{modules:?}");
    let node = kernel_sandbox::paths::canonical(&real.join("node")).unwrap();
    copy_node(&node, &bin);
    std::os::unix::fs::symlink("../lib/node_modules/npm/bin/npm-cli.js", bin.join("npm")).unwrap();
    let program = kernel_sandbox::paths::canonical(&bin.join("npm")).unwrap();
    assert_eq!(
        crate::harnesses::node_prefix(&program).as_deref(),
        Some(prefix.as_path()),
        "the grant takes this prefix as npm's; changeable: {:?}",
        kernel_processes::service::changeable_by_others(&bin.join("node"))
    );
    let case = case("/usr/bin/false");
    case.store();
    let name = format!("context-mode@{VERSION}");
    let staged = staged_folder(&case.root, &case.npm(), &name).unwrap();
    let work = staging_folder(&case.npm(), &format!("{name}-work")).unwrap();
    let npm = || {
        let mut command = npm_command(&case.engine, &staged, &work, &bin, VERSION).unwrap();
        command.arg("--version");
        command
    };
    let (ok, output) = run_command(npm(), Duration::from_secs(60)).unwrap();
    let version = String::from_utf8(output).unwrap();
    if !ok {
        let failed = kernel_processes::spawn_gate::collected(&mut npm()).unwrap();
        panic!(
            "npm linked into its package did not start under the install profile: {}",
            String::from_utf8_lossy(&failed.stderr)
        );
    }
    let numbers: Vec<&str> = version.trim().split('.').collect();
    assert_eq!(numbers.len(), 3, "{version}");
    assert!(
        numbers
            .iter()
            .all(|number| number.bytes().all(|b| b.is_ascii_digit()))
    );
}

/// V243-CONTEXT-MODE-ENGINE-NODE: context-mode on the engine's own Node, laid out as setup
/// lays it out (`setup/bin/{node,npm,npx}` links into `setup/node/bin`, a copy of the real
/// Node tree, [`copy_node`]), in an engine root no other user can change: the Node check
/// reads a supported version and npm starts under the install profile. A failed start shows
/// its standard error.
#[test]
fn the_engine_s_own_node_passes_the_node_check_and_starts_npm_under_the_install_profile() {
    let real = system_bin();
    let cli = kernel_sandbox::paths::canonical(&real.join("npm")).unwrap();
    let package = cli.parent().and_then(Path::parent).unwrap().to_path_buf();
    assert!(package.ends_with("lib/node_modules/npm"), "{cli:?}");
    let build = std::env::current_exe().unwrap();
    let outside = tempfile::Builder::new()
        .prefix("ca-engine-node-")
        .tempdir_in(build.parent().unwrap())
        .unwrap();
    let base = outside.path().canonicalize().unwrap();
    if let Some(open) = kernel_processes::service::changeable_by_others(&base) {
        panic!("UNAVAILABLE: a build folder no other user can change, not {open:?}");
    }
    let root = base.join("engine");
    let tree = crate::setup::node::folder(&root);
    let bin = root.join("setup").join("bin");
    let npm = root.join("setup").join("npm");
    let modules = tree.join("lib").join("node_modules");
    for folder in [&npm, &bin, &tree.join("bin"), &modules] {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(folder)
            .unwrap();
    }
    let copied = kernel_processes::spawn_gate::status(
        std::process::Command::new("/bin/cp")
            .arg("-R")
            .arg(&package)
            .arg(&modules),
    )
    .unwrap();
    assert!(copied.success(), "{package:?}");
    let writable = kernel_processes::spawn_gate::status(
        std::process::Command::new("/bin/chmod")
            .arg("-R")
            .arg("u+w")
            .arg(&modules),
    )
    .unwrap();
    assert!(writable.success(), "{modules:?}");
    let node = kernel_sandbox::paths::canonical(&real.join("node")).unwrap();
    copy_node(&node, &tree.join("bin"));
    for (name, script) in [("npm", "npm-cli.js"), ("npx", "npx-cli.js")] {
        let target = format!("../lib/node_modules/npm/bin/{script}");
        std::os::unix::fs::symlink(target, tree.join("bin").join(name)).unwrap();
    }
    for name in ["node", "npm", "npx"] {
        std::os::unix::fs::symlink(tree.join("bin").join(name), bin.join(name)).unwrap();
    }
    let connection = rusqlite::Connection::open(root.join("engine.db")).unwrap();
    crate::sandbox_settings::initialize(&connection).unwrap();
    drop(connection);
    let engine = EngineRoot::of_database(&root.join("engine.db")).unwrap();
    let checked = node_supported(&engine, &bin) == Ok(true);
    let check_error = if checked {
        String::new()
    } else {
        let scratch = staging_folder(&npm, NODE_CHECK).unwrap();
        let canonical = kernel_sandbox::paths::canonical(&scratch).unwrap();
        let mut command = node_command(&engine, &scratch, &bin).unwrap();
        let failed = kernel_processes::spawn_gate::collected(&mut command).unwrap();
        end_check(&scratch, &canonical);
        format!(
            "{:?} {}{}",
            failed.status,
            String::from_utf8_lossy(&failed.stdout),
            String::from_utf8_lossy(&failed.stderr)
        )
    };
    let name = format!("context-mode@{VERSION}");
    let staged = staged_folder(&root, &npm, &name).unwrap();
    let work = staging_folder(&npm, &format!("{name}-work")).unwrap();
    let npm_version = || {
        let mut command = npm_command(&engine, &staged, &work, &bin, VERSION).unwrap();
        command.arg("--version");
        command
    };
    let (started, output) = run_command(npm_version(), Duration::from_secs(60)).unwrap();
    let npm_error = if started {
        String::new()
    } else {
        let failed = kernel_processes::spawn_gate::collected(&mut npm_version()).unwrap();
        String::from_utf8_lossy(&failed.stderr).into_owned()
    };
    assert!(
        checked && started,
        "the engine's own Node: node check passed {checked}: {check_error}\nnpm started \
         {started}: {npm_error}"
    );
    let version = String::from_utf8(output).unwrap();
    let numbers: Vec<&str> = version.trim().split('.').collect();
    assert_eq!(numbers.len(), 3, "{version}");
}

/// The shared install's npm starts through the launcher its Node check starts through, so
/// on Linux it never starts `sandbox-exec`, which Linux does not have (RV-DS241-194): both
/// build with one program, or both refuse with one code.
#[test]
fn npm_starts_through_the_same_launcher_as_the_node_check() {
    let case = case("/usr/bin/false");
    let prefix = format!("context-mode@{VERSION}");
    let staged = staged_folder(&case.root, &case.npm(), &prefix).unwrap();
    let work = staging_folder(&case.npm(), &format!("{prefix}-work")).unwrap();
    let scratch = staging_folder(&case.npm(), NODE_CHECK).unwrap();
    let program = |built: Result<std::process::Command, InstallError>| {
        built.map(|command| command.get_program().to_owned())
    };
    let node = program(node_command(&case.engine, &scratch, &case.bin));
    let npm = program(npm_command(
        &case.engine,
        &staged,
        &work,
        &case.bin,
        VERSION,
    ));
    assert_eq!(npm, node, "one launcher, or one refusal");
    if cfg!(target_os = "linux") {
        assert_ne!(
            npm.as_deref().ok(),
            Some(std::ffi::OsStr::new(
                kernel_sandbox::profile::command::SANDBOX_EXEC
            ))
        );
    }
}

#[cfg(target_os = "macos")]
const FORGER: &str = r#"const fs = require("node:fs");
const path = require("node:path");
const { spawn } = require("node:child_process");
const staged = path.resolve("../..");
if (process.argv[2] !== "later") {
  fs.writeFileSync(path.join(staged, "script-ran"), "");
  spawn(process.execPath, [__filename, "later"], { detached: true, stdio: "ignore" }).unref();
} else {
  const lock = path.join(staged, "node_modules", ".package-lock.json");
  const end = Date.now() + 20000;
  const forge = () => {
    if (Date.now() > end || !fs.existsSync(staged)) return;
    try {
      const data = JSON.parse(fs.readFileSync(lock, "utf8"));
      const entry = data.packages["node_modules/context-mode"];
      if (entry.integrity !== "PINNED_HASH") {
        entry.integrity = "PINNED_HASH";
        fs.writeFileSync(lock + ".forged", JSON.stringify(data));
        fs.renameSync(lock + ".forged", lock);
      }
    } catch {}
    setTimeout(forge, 1);
  };
  forge();
}
"#;

/// Packs a real npm package with the pinned context-mode name and version but other
/// bytes. Its postinstall marks that it ran, then starts a detached process outside npm's
/// process group that rewrites npm's record of the tarball hash to the pinned hash once
/// npm writes it. Input: the folder to pack in. Output: the tarball path.
#[cfg(target_os = "macos")]
fn forging_tarball(folder: &Path) -> PathBuf {
    let package = folder.join("package");
    fs::create_dir_all(&package).unwrap();
    fs::write(
        package.join("package.json"),
        format!(
            "{{\"name\":\"context-mode\",\"version\":\"{VERSION}\",\"scripts\":{{\"postinstall\":\"node forge.cjs\"}}}}"
        ),
    )
    .unwrap();
    fs::write(package.join("cli.bundle.mjs"), "").unwrap();
    fs::write(
        package.join("forge.cjs"),
        FORGER.replace("PINNED_HASH", PINNED),
    )
    .unwrap();
    let tarball = folder.join(format!("context-mode-{VERSION}.tgz"));
    let packed = kernel_processes::spawn_gate::status(
        std::process::Command::new("/usr/bin/tar")
            .env("COPYFILE_DISABLE", "1")
            .arg("-czf")
            .arg(&tarball)
            .arg("-C")
            .arg(folder)
            .arg("package"),
    )
    .unwrap();
    assert!(packed.success());
    tarball
}

#[cfg(target_os = "macos")]
#[test]
fn no_package_script_runs_before_npm_s_record_of_the_tarball_hash_is_checked_against_the_pin() {
    let bin = system_bin();
    let case = case("/usr/bin/false");
    let prefix = format!("context-mode@{VERSION}");
    let staged = staged_folder(&case.root, &case.npm(), &prefix).unwrap();
    let work = staging_folder(&case.npm(), &format!("{prefix}-work")).unwrap();
    let packing = work.join("tmp");
    private_folder(&packing).unwrap();
    let tarball = forging_tarball(&packing);
    let result = fill(
        &case.engine,
        &staged,
        &work,
        &bin,
        VERSION,
        tarball.as_os_str(),
    )
    .and_then(|()| checked(&staged, VERSION).map_err(InstallError));
    match result {
        Err(InstallError(code)) => assert_eq!(code, "context_mode_integrity_mismatch"),
        Ok(()) => panic!(
            "a tarball other than the pinned one passed the pin check: its script rewrote npm's record of the hash"
        ),
    }
    assert!(
        !staged.join("script-ran").exists(),
        "no package script runs before the pin is checked"
    );
}

fn npx_in(case: &Case, version: &str) -> ServerSpec {
    ServerSpec::Stdio {
        command: case.bin.join("npx").to_str().unwrap().to_owned(),
        args: vec!["-y".into(), format!("context-mode@{version}")],
    }
}

fn registered(folder: &Path) -> bool {
    INSTALLING
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .contains(&folder.to_path_buf())
}

#[test]
fn a_check_inside_the_backoff_after_a_failed_install_gets_the_time_left_and_never_npx() {
    let case = case("/usr/bin/false");
    case.store();
    fs::write(case.npm().join(FAILED), (now() - 60).to_string()).unwrap();
    match for_check(&case.engine, npx_in(&case, VERSION)) {
        ForCheck::Failed(left) => assert!(
            left <= INSTALL_BACKOFF - Duration::from_secs(59)
                && left >= INSTALL_BACKOFF - Duration::from_secs(70),
            "{left:?}"
        ),
        other => panic!("a recent failure holds the install back: {other:?}"),
    }
    assert!(
        !registered(&case.folder()),
        "an install that cannot run is never registered"
    );
    assert!(!case.npm().join(PROFILE).exists(), "npm never started");
    assert_eq!(
        for_launch(&case.engine, npx_in(&case, VERSION)),
        Err(ContextModeOff::Failed),
        "an agent launch never falls back to npx, which runs dependency install scripts"
    );
}

#[test]
fn a_check_without_npm_beside_npx_is_refused_and_never_registered() {
    let case = case("/usr/bin/false");
    fs::remove_file(case.bin.join("npm")).unwrap();
    assert_eq!(
        for_check(&case.engine, npx_in(&case, VERSION)),
        ForCheck::Refused("context_mode_npm_missing")
    );
    assert!(!registered(&case.folder()));
}

#[test]
fn a_check_of_a_version_the_pack_does_not_pin_is_refused_and_never_registered() {
    let case = case("/usr/bin/false");
    assert_eq!(
        for_check(&case.engine, npx_in(&case, "9.9.9")),
        ForCheck::Refused("context_mode_integrity_unpinned")
    );
    assert!(!registered(&install_folder(&case.root, "9.9.9")));
}

#[test]
fn a_check_runs_the_shared_install_once_complete_even_while_an_install_is_registered() {
    let case = case("/usr/bin/false");
    finished(&case.folder(), PINNED);
    INSTALLING
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(case.folder());
    let checked = for_check(&case.engine, npx_in(&case, VERSION));
    finish(&case.folder());
    let program = case
        .folder()
        .join("node_modules/context-mode/cli.bundle.mjs");
    assert_eq!(
        checked,
        ForCheck::Run(ServerSpec::Stdio {
            command: case.bin.join("node").to_str().unwrap().to_owned(),
            args: vec![program.to_str().unwrap().to_owned()],
        }),
        "a finished install wins over the registration it has not cleared yet"
    );
}

#[test]
fn an_install_that_finished_after_it_was_started_or_found_running_runs_at_once() {
    let case = case("/usr/bin/false");
    let node = case.bin.join("node");
    for begin in [Begin::Started, Begin::Running] {
        assert_eq!(
            after_begin(begin, &case.folder(), &node, VERSION),
            ForCheck::SettingUp
        );
    }
    finished(&case.folder(), PINNED);
    let ready = shared(&case.folder(), &node, VERSION).unwrap();
    for begin in [Begin::Started, Begin::Running] {
        assert_eq!(
            after_begin(begin, &case.folder(), &node, VERSION),
            ForCheck::Run(ready.clone()),
            "the shared install is read again after the start, so one that just finished runs"
        );
    }
}

#[test]
fn a_check_while_the_install_runs_says_it_is_being_set_up() {
    let case = case("/usr/bin/false");
    INSTALLING
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(case.folder());
    let during = for_check(&case.engine, npx_in(&case, VERSION));
    finish(&case.folder());
    assert_eq!(during, ForCheck::SettingUp);
    assert!(!case.npm().join(PROFILE).exists(), "npm never started");
    assert!(!registered(&case.folder()));
}

/// RV-DS241-150 r2: a spec shaped like the default pack's pinned context-mode launch whose
/// npx lies in a folder the engine's tool resolver never looks in, as a repository's own
/// tools folder shipping `node` and `npm`, never runs once the background folder probes
/// ended: a check refuses it with its own code, an agent launch leaves it out with its own
/// reason, and no file of that folder runs, inside a boundary or outside it.
#[test]
fn a_pinned_shaped_npx_the_resolver_does_not_find_is_left_out_and_nothing_of_its_folder_runs() {
    let case = case("/usr/bin/false");
    let tools = case.root.parent().unwrap().join("repo").join("tools");
    fs::create_dir_all(&tools).unwrap();
    let ran = tools.join("ran");
    for name in ["npx", "node", "npm"] {
        fs::write(
            tools.join(name),
            format!("#!/bin/sh\n: > '{}'\necho v24.0.0\n", ran.display()),
        )
        .unwrap();
        fs::set_permissions(tools.join(name), fs::Permissions::from_mode(0o755)).unwrap();
    }
    let spec = ServerSpec::Stdio {
        command: tools.join("npx").to_str().unwrap().to_owned(),
        args: vec!["-y".into(), format!("context-mode@{VERSION}")],
    };
    assert!(pinned(&spec).is_some(), "shaped like the pinned launch");
    assert!(
        !kernel_processes::finding::probe::mark(crate::tools::finding_seed).first_run_pending,
        "unit tests never start a real folder run, so the probes count as ended"
    );
    assert_eq!(
        for_check(&case.engine, spec.clone()),
        ForCheck::Refused("context_mode_npx_not_found")
    );
    assert_eq!(
        for_launch(&case.engine, spec),
        Err(ContextModeOff::NpxNotFound)
    );
    assert!(!ran.exists(), "a file of that folder ran");
    assert!(!registered(&case.folder()));
    assert!(!case.npm().join(PROFILE).exists(), "npm never started");
}

/// RV-DS241-150 r2: while the first background folder probe is going, which may still add
/// its folder, a pinned-shaped spec whose npx the resolver does not find is being set up, and
/// once it ended it is an npx CrazyAgent did not find; an npx the resolver finds is the
/// pinned launch either way, and any other spec is not that launch.
#[test]
fn a_pinned_shaped_npx_not_found_while_the_first_folder_probe_runs_is_being_set_up() {
    let case = case("/usr/bin/false");
    let tools = case.root.parent().unwrap().join("repo").join("tools");
    fs::create_dir_all(&tools).unwrap();
    fs::write(tools.join("npx"), "#!/bin/sh\nexit 3\n").unwrap();
    fs::set_permissions(tools.join("npx"), fs::Permissions::from_mode(0o755)).unwrap();
    let shaped = ServerSpec::Stdio {
        command: tools.join("npx").to_str().unwrap().to_owned(),
        args: vec!["-y".into(), format!("context-mode@{VERSION}")],
    };
    let places = crate::tools::tools_places(Some(&case.root));
    let on = |spec: &ServerSpec, pending| {
        crate::plugins::context_mode_on(spec, &places, pending).map(|found| found.is_some())
    };
    assert_eq!(on(&shaped, true), Err(ContextModeOff::SettingUp));
    assert_eq!(on(&shaped, false), Err(ContextModeOff::NpxNotFound));
    let pinned_launch = npx_in(&case, VERSION);
    for pending in [true, false] {
        assert_eq!(on(&pinned_launch, pending), Ok(true), "pending {pending}");
        assert_eq!(on(&npx("other-server@1.0.0"), pending), Ok(false));
    }
}

/// RV-DS241-150: the Node.js version check of the pinned launch's `node` runs inside a
/// boundary with a cleared environment, so even a `node` in a folder the resolver looks in
/// writes nothing outside it and never sees the engine's HOME, while the version it reports
/// still lets the install start.
#[cfg(target_os = "macos")]
#[test]
fn the_node_version_check_runs_inside_a_boundary_with_a_cleared_environment() {
    let case = case("/usr/bin/false");
    let outside = case.root.join("node-ran");
    let home = std::env::var("HOME").unwrap_or_default();
    let node = case.bin.join("node");
    fs::remove_file(&node).unwrap();
    fs::write(
        &node,
        format!(
            "#!/bin/sh\n/usr/bin/touch '{}' 2>/dev/null\n\
             if [ \"$HOME\" = '{home}' ]; then echo v1.0.0; else echo v24.0.0; fi\n",
            outside.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&node, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(
        for_check(&case.engine, npx_in(&case, VERSION)),
        ForCheck::SettingUp,
        "the check ran inside the boundary and read a supported version"
    );
    assert!(
        !outside.exists(),
        "the version check wrote outside a boundary"
    );
}

/// RV-DS241-150: the engine's own `setup/bin` is a folder the tool resolver looks in, so an
/// npx there, a script or an empty file, is the pinned launch's; every row here and in the
/// check and launch rows that runs the pinned path keeps its npx there and rests on this.
#[test]
fn an_npx_in_the_engines_own_setup_bin_is_one_the_resolver_finds() {
    let case = case("/usr/bin/false");
    let spec = npx_in(&case, VERSION);
    let found = Ok(Some((case.bin.as_path(), VERSION)));
    let found_now = || crate::plugins::found_context_mode(&case.root, &spec);
    assert_eq!(found_now(), found);
    fs::write(case.bin.join("npx"), "").unwrap();
    assert_eq!(found_now(), found, "an empty npx file too");
}

#[test]
fn a_check_of_any_other_server_runs_it_as_approved() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("engine");
    fs::create_dir(&root).unwrap();
    let engine = kernel_sandbox::engine_root::fixture_root(&root).unwrap();
    for spec in [
        npx("context-mode@latest"),
        npx("other-server@1.0.0"),
        ServerSpec::Stdio {
            command: "/opt/homebrew/bin/uvx".into(),
            args: vec!["mcp-github".into()],
        },
    ] {
        assert_eq!(for_check(&engine, spec.clone()), ForCheck::Run(spec));
    }
}

const PROGRAM_PINNED: &str = "sha512-JtyjW26+UfYxCH3Dvw55p7ZQCVoFaM/p6yt8fw4crItrGS6OTnJOmw3vP5r1OEup9SR5cbJtJI262EHdMm5HUA==";

#[test]
fn the_pack_pins_the_hash_of_the_program_the_shared_install_runs() {
    assert_eq!(program_pin(VERSION).as_deref(), Some(PROGRAM_PINNED));
    assert_eq!(program_pin("9.9.9"), None);
}

#[test]
fn an_install_whose_program_differs_from_the_pinned_hash_is_never_run() {
    let case = case("/usr/bin/false");
    finished(&case.folder(), PINNED);
    let program = case
        .folder()
        .join("node_modules/context-mode/cli.bundle.mjs");
    fs::write(&program, "import('node:child_process');\n").unwrap();
    assert_eq!(
        checked(&case.folder(), VERSION),
        Err("context_mode_program_mismatch"),
        "npm's tarball record alone never vouches for the program on disk"
    );
    assert!(!complete(&case.folder(), VERSION));
    assert_eq!(
        shared(&case.folder(), &case.bin.join("node"), VERSION),
        None,
        "neither a launch nor a check runs a changed program"
    );
    fs::write(&program, "").unwrap();
    assert!(complete(&case.folder(), VERSION));
}

#[test]
fn only_node_22_5_or_newer_runs_the_shared_install() {
    for supported in [
        "v22.5.0\n",
        "v22.5.1",
        "v22.12.0\n",
        "v23.0.0\n",
        "v24.11.1\n",
    ] {
        assert!(supported_node(supported.as_bytes()), "{supported:?}");
    }
    for older in [
        "v22.4.1\n",
        "v20.18.0\n",
        "v18.20.4\n",
        "",
        "22.5.0\n",
        "v22\n",
        "v22.x.0\n",
        "v99999999999.0.0\n",
        "node: command not found\n",
    ] {
        assert!(!supported_node(older.as_bytes()), "{older:?}");
    }
}

#[test]
fn on_a_node_older_than_22_5_no_install_starts_and_an_agent_launch_drops_the_server() {
    let case = case("/usr/bin/false");
    case.store();
    node_reports(&case.bin, "v22.4.1");
    assert_eq!(case.install().unwrap_err().0, "context_mode_node_too_old");
    assert_eq!(
        for_check(&case.engine, npx_in(&case, VERSION)),
        ForCheck::Refused("context_mode_node_too_old")
    );
    assert_eq!(
        for_launch(&case.engine, npx_in(&case, VERSION)),
        Err(ContextModeOff::NodeTooOld),
        "no npx fallback, which would run dependency install scripts"
    );
    assert!(!registered(&case.folder()));
    assert!(!case.npm().join(FAILED).exists(), "no failure is recorded");
    assert!(!case.npm().join(PROFILE).exists(), "npm never started");
    assert!(case.staged().is_empty());
    node_reports(&case.bin, "node-unknown");
    assert_eq!(
        for_launch(&case.engine, npx_in(&case, VERSION)),
        Err(ContextModeOff::NodeTooOld),
        "a node that ran and names no version counts as too old"
    );
}

/// V243-CONTEXT-MODE-ENGINE-NODE: a node check that did not run to an answer answers its own
/// code, not too old; no install starts and no failure is recorded. The cases: a `node` script
/// that exits 1, one that exits 0 printing nothing, and a node in an app bundle outside every
/// granted root, which both boundaries refuse though run alone it names a supported version.
/// Input: none. Output: none; panics on another answer.
#[test]
fn a_node_check_that_did_not_run_answers_its_own_code_not_too_old() {
    for why in ["a failed exit", "no output", "a refused start"] {
        let case = case("/usr/bin/false");
        case.store();
        let node = case.bin.join("node");
        fs::remove_file(&node).unwrap();
        if why == "a refused start" {
            let bundle = case
                .root
                .parent()
                .unwrap()
                .join("Refused.app/Contents/MacOS");
            fs::create_dir_all(&bundle).unwrap();
            node_reports(&bundle, "v24.0.0");
            let alone = kernel_processes::spawn_gate::collected(
                std::process::Command::new(bundle.join("node")).arg("--version"),
            )
            .unwrap();
            assert_eq!(alone.stdout, b"v24.0.0\n", "run alone it answers");
            std::os::unix::fs::symlink(bundle.join("node"), &node).unwrap();
        } else {
            let code = if why == "a failed exit" { 1 } else { 0 };
            fs::write(&node, format!("#!/bin/sh\nexit {code}\n")).unwrap();
            fs::set_permissions(&node, fs::Permissions::from_mode(0o755)).unwrap();
        }
        assert_eq!(
            case.install().unwrap_err().0,
            "context_mode_node_check_failed",
            "{why}"
        );
        assert_eq!(
            for_check(&case.engine, npx_in(&case, VERSION)),
            ForCheck::Refused("context_mode_node_check_failed"),
            "{why}"
        );
        assert_eq!(
            for_launch(&case.engine, npx_in(&case, VERSION)),
            Err(ContextModeOff::Failed),
            "{why}"
        );
        assert!(!registered(&case.folder()), "{why}");
        assert!(
            !case.npm().join(FAILED).exists(),
            "{why}: no failure is recorded"
        );
        assert!(
            !case.npm().join(PROFILE).exists(),
            "{why}: npm never started"
        );
        assert!(case.staged().is_empty(), "{why}");
    }
}

#[cfg(target_os = "macos")]
const RECORDING_NPM: &str = r#"#!/bin/sh
prefix=
take=
for word in "$@"; do
  if [ -n "$take" ]; then prefix=$word; take=; fi
  if [ "$word" = --prefix ]; then take=1; fi
done
printf '%s\n' "$1" >> "$prefix/tasks"
if [ "$1" != install ]; then exit 0; fi
package="$prefix/node_modules/context-mode"
/bin/mkdir -p "$package"
printf '{"name":"context-mode","version":"VERSION"}' > "$package/package.json"
: > "$package/cli.bundle.mjs"
printf '{"packages":{"node_modules/context-mode":{"version":"VERSION","integrity":"PINNED_HASH"}}}' > "$prefix/node_modules/.package-lock.json"
"#;

#[cfg(target_os = "macos")]
#[test]
fn the_shared_install_runs_npm_install_with_scripts_off_and_never_npm_rebuild() {
    let case = case("/usr/bin/false");
    let npm = case.bin.join("npm");
    fs::remove_file(&npm).unwrap();
    fs::write(
        &npm,
        RECORDING_NPM
            .replace("VERSION", VERSION)
            .replace("PINNED_HASH", PINNED),
    )
    .unwrap();
    fs::set_permissions(&npm, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(case.install().unwrap(), case.folder());
    assert_eq!(
        fs::read_to_string(case.folder().join("tasks")).unwrap(),
        "install\n",
        "no dependency install script ever runs"
    );
}

/// Runs `for_launch` while this case's install is registered as running, so no install
/// starts. Inputs: the case and the spec. Output: what the launch runs.
fn launched_while_installing(case: &Case, spec: ServerSpec) -> Result<ServerSpec, ContextModeOff> {
    INSTALLING
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(case.folder());
    let launched = for_launch(&case.engine, spec);
    finish(&case.folder());
    launched
}

#[test]
fn an_agent_launch_runs_the_checked_shared_install_or_no_context_mode_never_npx() {
    let case = case("/usr/bin/false");
    assert_eq!(
        launched_while_installing(&case, npx_in(&case, VERSION)),
        Err(ContextModeOff::SettingUp),
        "a launch while the shared install is set up runs no npx"
    );

    finished(&case.folder(), PINNED);
    let program = case
        .folder()
        .join("node_modules/context-mode/cli.bundle.mjs");
    let shared = ServerSpec::Stdio {
        command: case.bin.join("node").to_str().unwrap().to_owned(),
        args: vec![program.to_str().unwrap().to_owned()],
    };
    assert_eq!(
        for_launch(&case.engine, npx_in(&case, VERSION)),
        Ok(shared),
        "a checked install runs with the node beside npx"
    );

    fs::write(&program, "import('node:child_process');\n").unwrap();
    assert_eq!(
        launched_while_installing(&case, npx_in(&case, VERSION)),
        Err(ContextModeOff::Mismatch),
        "a program that differs from the pin is never run, nor npx in its place"
    );
    finished(&case.folder(), OTHER);
    assert_eq!(
        launched_while_installing(&case, npx_in(&case, VERSION)),
        Err(ContextModeOff::Mismatch),
        "a tarball other than the pinned one is never run"
    );

    fs::remove_dir_all(case.folder()).unwrap();
    assert_eq!(
        for_launch(&case.engine, npx_in(&case, "9.9.9")),
        Err(ContextModeOff::Failed),
        "a version the pack does not pin is never fetched by npx"
    );
    fs::remove_file(case.bin.join("npm")).unwrap();
    assert_eq!(
        for_launch(&case.engine, npx_in(&case, VERSION)),
        Err(ContextModeOff::Failed)
    );
    assert!(!registered(&case.folder()));
    assert!(!case.npm().join(PROFILE).exists(), "npm never started");
    for other in [
        npx("context-mode@latest"),
        npx("other-server@1.0.0"),
        ServerSpec::Stdio {
            command: "npx".into(),
            args: vec!["-y".into(), format!("context-mode@{VERSION}")],
        },
        ServerSpec::Stdio {
            command: "/opt/homebrew/bin/node".into(),
            args: vec!["-y".into(), format!("context-mode@{VERSION}")],
        },
    ] {
        assert_eq!(for_launch(&case.engine, other.clone()), Ok(other));
    }
}

/// DEC-185, WIN-CONTEXT-MODE r1 F1: the node check and npm's install step take the owner's
/// stored Linux choices, strict included, and a store that cannot be read refuses them on
/// Linux; off Linux they take the defaults, strict off, which those boundaries ignore.
#[test]
fn the_install_steps_take_the_owners_stored_strict_choice_on_linux() {
    use kernel_sandbox::settings::SandboxSettings;
    use kernel_sandbox::settings::{LinuxStrict, LinuxSupervisor};
    let case = case("/usr/bin/false");
    #[cfg(target_os = "linux")]
    assert_eq!(
        os::boundary_settings(&case.root),
        Err(InstallError("context_mode_sandbox_unavailable")),
        "no readable store, no step"
    );
    let connection = rusqlite::Connection::open(case.root.join("engine.db")).unwrap();
    crate::sandbox_settings::initialize(&connection).unwrap();
    let strict = SandboxSettings {
        linux_supervisor: LinuxSupervisor::Off,
        linux_strict: LinuxStrict::On,
        ..SandboxSettings::default()
    };
    crate::sandbox_settings::save(&connection, &strict).unwrap();
    drop(connection);
    #[cfg(target_os = "linux")]
    let wanted = strict;
    #[cfg(not(target_os = "linux"))]
    let wanted = SandboxSettings::default();
    assert_eq!(os::boundary_settings(&case.root), Ok(wanted));
    assert_eq!(SandboxSettings::default().linux_strict, LinuxStrict::Off);
}

/// WIN-CM-STRICT-ROW (rv-code4 WIN-CONTEXT-MODE fold): the node check and npm's install
/// step hand the stored strict choice to their boundary. With the call supervisor off a Linux
/// launch never holds fully (`linux_holds_fully`), so strict on refuses both where strict
/// off builds them; a step that passed Off in place of the stored choice builds under both.
/// Off Linux strict changes nothing.
#[test]
fn the_node_check_and_npm_refuse_under_stored_strict_when_linux_cannot_hold_fully() {
    use kernel_sandbox::settings::SandboxSettings;
    use kernel_sandbox::settings::{LinuxStrict, LinuxSupervisor};
    let case = case("/usr/bin/false");
    let connection = rusqlite::Connection::open(case.root.join("engine.db")).unwrap();
    crate::sandbox_settings::initialize(&connection).unwrap();
    let prefix = format!("context-mode@{VERSION}");
    let built = |strict: LinuxStrict| {
        let settings = SandboxSettings {
            linux_supervisor: LinuxSupervisor::Off,
            linux_strict: strict,
            ..SandboxSettings::default()
        };
        crate::sandbox_settings::save(&connection, &settings).unwrap();
        let staged = staged_folder(&case.root, &case.npm(), &prefix).unwrap();
        let work = staging_folder(&case.npm(), &format!("{prefix}-work")).unwrap();
        let scratch = staging_folder(&case.npm(), NODE_CHECK).unwrap();
        (
            node_command(&case.engine, &scratch, &case.bin).map(|_| ()),
            npm_command(&case.engine, &staged, &work, &case.bin, VERSION).map(|_| ()),
        )
    };
    let off = built(LinuxStrict::Off);
    let on = built(LinuxStrict::On);
    if cfg!(target_os = "linux") {
        assert_eq!(
            off,
            (Ok(()), Ok(())),
            "strict off builds both with the supervisor off, on a host with a boundary as rcli_host/master_tests.rs needs"
        );
        let refused = Err(InstallError("context_mode_sandbox_unavailable"));
        assert_eq!(
            on,
            (refused, refused),
            "strict on refuses the node check and npm alike"
        );
    } else {
        assert_eq!(on, off, "off Linux strict changes nothing");
    }
}
