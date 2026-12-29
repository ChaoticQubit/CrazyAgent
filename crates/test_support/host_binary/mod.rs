use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// How long a copy of an earlier build is kept.
const KEPT: Duration = Duration::from_secs(24 * 60 * 60);

/// The real `crazyagent-host` under a name no later build rewrites. Cargo deletes and writes
/// its output again on every build, so the build and the link to its output run under one
/// lock that every test of the run shares. Inputs: cargo's target folder. Output: the path.
pub fn build_host(target_root: &Path) -> PathBuf {
    let folder = target_root.join("host-under-test");
    fs::create_dir_all(&folder).expect("the helper's folder is made");
    let lock = File::create(folder.join("helper.lock")).expect("the helper's lock opens");
    lock.lock().expect("the helper's lock is taken");
    let built = cargo_build(&folder);
    keep(&folder.join("kept"), &built).expect("the built host is kept")
}

fn cargo_build(folder: &Path) -> PathBuf {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let out = Command::new(cargo)
        .args(["build", "-p", "crazyagent-host", "--bin", "crazyagent-host"])
        .args(["--features", "test-support", "--locked", "--offline"])
        .arg("--message-format=json-render-diagnostics")
        .arg("--target-dir")
        .arg(folder)
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .stderr(Stdio::inherit())
        .output()
        .expect("cargo runs");
    assert!(out.status.success(), "the host binary builds");
    String::from_utf8(out.stdout)
        .expect("cargo writes text")
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter(|message| message["target"]["name"] == "crazyagent-host")
        .find_map(|message| message["executable"].as_str().map(PathBuf::from))
        .expect("cargo reports the host executable")
}

/// Links the built file into a folder named after its size and time, so one build has one
/// name, and drops the folders of builds older than a day.
fn keep(kept: &Path, built: &Path) -> io::Result<PathBuf> {
    let meta = fs::metadata(built)?;
    let written = meta
        .modified()?
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let name = format!("{}-{}", meta.len(), written.as_nanos());
    let folder = kept.join(&name);
    let found = folder.join(built.file_name().ok_or(io::ErrorKind::InvalidInput)?);
    if !found.is_file() {
        fs::create_dir_all(&folder)?;
        fs::hard_link(built, &found)?;
        drop_old(kept, &name);
    }
    Ok(found)
}

fn drop_old(kept: &Path, current: &str) {
    let Ok(entries) = fs::read_dir(kept) else {
        return;
    };
    let now = SystemTime::now();
    for entry in entries.flatten() {
        let age = entry
            .metadata()
            .and_then(|meta| meta.modified())
            .ok()
            .and_then(|made| now.duration_since(made).ok());
        if entry.file_name() != current && age.is_some_and(|age| age > KEPT) {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}
