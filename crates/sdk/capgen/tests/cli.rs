use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// Names a folder of the sdk tree. Input: its path below `crates/sdk`. Output: the folder.
fn sdk(path: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join(path)
}

/// Copies the files of one flat folder into a fresh folder under the system temp folder.
/// Inputs: the source folder and a name unique to the row. Output: the copy's folder.
fn copied(source: &Path, name: &str) -> PathBuf {
    let copy = std::env::temp_dir().join(format!("capgen-cli-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&copy);
    fs::create_dir_all(&copy).expect("the copy folder is made");
    for entry in fs::read_dir(source).expect("the source folder reads") {
        let path = entry.expect("the entry reads").path();
        assert!(path.is_file(), "{} is flat", source.display());
        fs::copy(&path, copy.join(path.file_name().expect("a file name")))
            .expect("the file copies");
    }
    copy
}

/// Runs the capgen binary over `crates/sdk/caps`. Inputs: the mode and the output folder.
/// Output: the process output.
fn capgen(mode: &str, out: &Path) -> Output {
    capgen_at(mode, &sdk("caps"), out)
}

/// Runs the capgen binary over one caps folder. Inputs: the mode, the caps folder and the
/// output folder. Output: the process output.
fn capgen_at(mode: &str, caps: &Path, out: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_capgen"))
        .arg(mode)
        .arg(caps)
        .arg(out)
        .output()
        .expect("capgen runs")
}

/// The line a passing drift check prints, which the ci.yml capgen step reads as coverage of
/// every generated path. Input: the path it compared. Output: the whole line.
fn checked(compared: &Path) -> String {
    format!("capgen-checked {}\n", compared.display())
}

/// Makes a fresh empty folder, where every check mode finds every file missing.
/// Input: a name unique to the row. Output: the folder.
fn emptied(name: &str) -> PathBuf {
    let folder = std::env::temp_dir().join(format!("capgen-cli-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&folder);
    fs::create_dir_all(&folder).expect("the folder is made");
    folder
}

/// Changes the first byte of one file. Input: the file. Output: nothing.
fn corrupt(path: &Path) {
    let mut bytes = fs::read(path).expect("the file reads");
    assert!(!bytes.is_empty());
    bytes[0] = if bytes[0] == b'x' { b'y' } else { b'x' };
    fs::write(path, bytes).expect("the file writes");
}

/// Checks that `--check-<target>` reports one corrupted file and `--write-<target>`
/// clears it. Inputs: the target, its checked-in folder below `crates/sdk` and the file
/// to corrupt. Output: nothing; panics on any other exit or output.
fn drift_then_write(target: &str, folder: &str, file: &str) {
    let copy = copied(&sdk(folder), target);
    corrupt(&copy.join(file));
    let check = capgen(&format!("--check-{target}"), &copy);
    assert_eq!(check.status.code(), Some(1), "{check:?}");
    assert_eq!(String::from_utf8_lossy(&check.stdout), format!("{file}\n"));
    let write = capgen(&format!("--write-{target}"), &copy);
    assert_eq!(write.status.code(), Some(0), "{write:?}");
    let again = capgen(&format!("--check-{target}"), &copy);
    assert_eq!(again.status.code(), Some(0), "{again:?}");
    assert_eq!(String::from_utf8_lossy(&again.stdout), checked(&copy));
    fs::remove_dir_all(&copy).expect("the copy is removed");
}

#[test]
fn check_ts_reports_drift_and_write_ts_clears_it() {
    drift_then_write("ts", "ts/src/generated", "settings.ts");
}

#[test]
fn write_ts_refuses_an_extra_file() {
    let copy = copied(&sdk("ts/src/generated"), "ts-extra");
    fs::write(copy.join("extra.ts"), "export {};\n").expect("the extra file writes");
    let write = capgen("--write-ts", &copy);
    assert_eq!(write.status.code(), Some(2), "{write:?}");
    assert!(
        String::from_utf8_lossy(&write.stderr).contains("capgen_extra_file extra.ts"),
        "{write:?}"
    );
    fs::remove_dir_all(&copy).expect("the copy is removed");
}

#[test]
fn check_wit_reports_drift_and_write_wit_clears_it() {
    drift_then_write("wit", "wit", "sdk.wit");
}

/// Runs the capgen binary's permission modes over `crates/sdk/caps` and the repository's
/// `plugins` folder. Inputs: the mode and the output folder. Output: the process output.
fn capgen_permissions(mode: &str, out: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_capgen"))
        .arg(mode)
        .arg(sdk("caps"))
        .arg(sdk("../../plugins"))
        .arg(out)
        .output()
        .expect("capgen runs")
}

#[test]
fn check_permissions_reports_drift_and_write_permissions_clears_it() {
    let copy = copied(&sdk("../kernel/plugin_host/src/generated"), "permissions");
    corrupt(&copy.join("permissions.rs"));
    let check = capgen_permissions("--check-permissions", &copy);
    assert_eq!(check.status.code(), Some(1), "{check:?}");
    assert_eq!(String::from_utf8_lossy(&check.stdout), "permissions.rs\n");
    let write = capgen_permissions("--write-permissions", &copy);
    assert_eq!(write.status.code(), Some(0), "{write:?}");
    let again = capgen_permissions("--check-permissions", &copy);
    assert_eq!(again.status.code(), Some(0), "{again:?}");
    assert_eq!(String::from_utf8_lossy(&again.stdout), checked(&copy));
    let short = capgen("--check-permissions", &copy);
    assert_eq!(short.status.code(), Some(2), "{short:?}");
    fs::remove_dir_all(&copy).expect("the copy is removed");
}

#[test]
fn check_host_reports_drift_and_write_host_clears_it() {
    drift_then_write("host", "host/src/generated", "mod.rs");
}

/// Every check mode that takes a caps folder and a generated folder, with the folder it
/// reads below `crates/sdk` and the checked-in folder it compares.
const CHECK_MODES: [(&str, &str, &str); 5] = [
    ("--check", "caps", "rust/src/generated"),
    ("--check-ts", "caps", "ts/src/generated"),
    ("--check-wit", "caps", "wit"),
    ("--check-host", "caps", "host/src/generated"),
    (
        "--check-test-host",
        "capgen/fixture_served",
        "host/src/fixture_served",
    ),
];

/// Every check mode that also takes the plugins folder, with the folder it compares below
/// `crates/sdk`.
const PERMISSION_MODES: [(&str, &str); 2] = [
    ("--check-permissions", "../kernel/plugin_host/src/generated"),
    ("--check-served", "../../apps/host/src/generated_served"),
];

#[test]
fn every_check_mode_prints_the_checked_line_of_the_folder_it_compared() {
    for (mode, caps, folder) in CHECK_MODES {
        let compared = sdk(folder);
        let pass = capgen_at(mode, &sdk(caps), &compared);
        assert_eq!(pass.status.code(), Some(0), "{mode} {folder} {pass:?}");
        assert_eq!(
            String::from_utf8_lossy(&pass.stdout),
            checked(&compared),
            "{mode} {folder}"
        );
    }
    for (mode, folder) in PERMISSION_MODES {
        let compared = sdk(folder);
        let pass = capgen_permissions(mode, &compared);
        assert_eq!(pass.status.code(), Some(0), "{mode} {folder} {pass:?}");
        assert_eq!(
            String::from_utf8_lossy(&pass.stdout),
            checked(&compared),
            "{mode} {folder}"
        );
    }
}

#[test]
fn a_check_mode_that_finds_drift_prints_no_checked_line() {
    for (mode, caps, folder) in CHECK_MODES {
        let folder = emptied(&format!("{mode}-{}", folder.replace('/', "-")));
        let drift = capgen_at(mode, &sdk(caps), &folder);
        let printed = String::from_utf8_lossy(&drift.stdout).into_owned();
        assert_eq!(drift.status.code(), Some(1), "{mode} {drift:?}");
        assert!(!printed.contains("capgen-checked"), "{mode} {printed}");
        assert!(!printed.is_empty(), "{mode} names every missing file");
        fs::remove_dir_all(&folder).expect("the folder is removed");
    }
    for (mode, folder) in PERMISSION_MODES {
        let folder = emptied(&format!("{mode}-{}", folder.replace('/', "-")));
        let drift = capgen_permissions(mode, &folder);
        let printed = String::from_utf8_lossy(&drift.stdout).into_owned();
        assert_eq!(drift.status.code(), Some(1), "{mode} {drift:?}");
        assert!(!printed.contains("capgen-checked"), "{mode} {printed}");
        assert!(!printed.is_empty(), "{mode} names every missing file");
        fs::remove_dir_all(&folder).expect("the folder is removed");
    }
}

#[test]
fn check_module_prints_the_checked_line_of_the_file_it_compared() {
    let cap = sdk("capgen/fixture/fixture.cap");
    let checked_in = sdk("rust/src/fixture_generated.rs");
    let pass = capgen_at("--check-module", &cap, &checked_in);
    assert_eq!(pass.status.code(), Some(0), "{pass:?}");
    assert_eq!(String::from_utf8_lossy(&pass.stdout), checked(&checked_in));
    let copy = emptied("check-module").join("fixture_generated.rs");
    fs::copy(&checked_in, &copy).expect("the copy is made");
    corrupt(&copy);
    let drift = capgen_at("--check-module", &cap, &copy);
    assert_eq!(drift.status.code(), Some(1), "{drift:?}");
    assert_eq!(
        String::from_utf8_lossy(&drift.stdout),
        format!("{}\n", copy.display())
    );
    let written = capgen_at("--test-module", &cap, &copy);
    assert_eq!(written.status.code(), Some(0), "{written:?}");
    let again = capgen_at("--check-module", &cap, &copy);
    assert_eq!(again.status.code(), Some(0), "{again:?}");
    assert_eq!(String::from_utf8_lossy(&again.stdout), checked(&copy));
    fs::remove_dir_all(copy.parent().expect("the copy has a folder")).expect("the copy is removed");
}

#[test]
fn check_module_refuses_a_missing_cap_file_without_printing_a_checked_line() {
    let absent = sdk("capgen/fixture/absent.cap");
    let checked_in = sdk("rust/src/fixture_generated.rs");
    let refused = capgen_at("--check-module", &absent, &checked_in);
    assert_eq!(refused.status.code(), Some(2), "{refused:?}");
    assert!(refused.stdout.is_empty(), "{refused:?}");
    assert!(
        String::from_utf8_lossy(&refused.stderr).contains("capgen_read"),
        "{refused:?}"
    );
}
