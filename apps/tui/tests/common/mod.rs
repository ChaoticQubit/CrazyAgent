//! A real host over a temporary state root, shared by the rows that need one.

#![allow(dead_code)]

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Once, mpsc};
use std::time::Duration;

use kernel_processes::{host_root, spawn_gate};

/// How long a row waits for the host's serving line, far above any limit a start sets.
const WAIT: Duration = Duration::from_secs(30);

/// The leaf of the 2.4.4 root the rows point `CRAZYAGENT_HOME` at, beside the fixture base.
const LEGACY_LEAF: &str = "legacy";

/// A fresh temp folder spelled as the OS names it. No input. Output: the folder, which
/// removes itself on drop, and the base inside it.
pub fn fixture_base() -> (tempfile::TempDir, PathBuf) {
    let folder = tempfile::tempdir().unwrap();
    let full = std::fs::canonicalize(folder.path()).unwrap();
    let base = match full.to_str().and_then(|text| text.strip_prefix(r"\\?\")) {
        Some(plain) => PathBuf::from(plain),
        None => full,
    };
    (folder, base)
}

/// Every variable a host and a client read their layout from, overridden, so this machine's
/// own state root never reaches a child. Input: the base. Output: the variables.
pub fn fixture_env(base: &Path) -> BTreeMap<&'static str, PathBuf> {
    BTreeMap::from([
        ("HOME", base.to_path_buf()),
        ("XDG_DATA_HOME", base.to_path_buf()),
        ("LOCALAPPDATA", base.to_path_buf()),
        ("CRAZYAGENT_HOME", base.join(LEGACY_LEAF)),
    ])
}

/// Where the fixture base keeps the host's state, by the kernel rule both programs read.
/// Input: the base. Output: the state root.
pub fn state_root(base: &Path) -> PathBuf {
    let vars = fixture_env(base);
    host_root::host_data_root_from(|name| {
        vars.get(name).map(|path| path.as_os_str().to_os_string())
    })
    .expect("the fixture base names a state root")
}

/// The real `crazyagent-host` binary, built once per process so it is never stale, into a
/// target folder of its own so the build never replaces a binary another test of the same run
/// is starting. No input. Output: its path.
pub fn host_binary() -> PathBuf {
    static BUILD: Once = Once::new();
    let target = Path::new(env!("CARGO_BIN_EXE_crazyagent-tui"))
        .parent()
        .and_then(Path::parent)
        .expect("a target folder")
        .join("host-under-test");
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    BUILD.call_once(|| {
        let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
        let mut build = Command::new(cargo);
        build
            .args(["build", "-p", "crazyagent-host", "--bin", "crazyagent-host"])
            .args(["--features", "test-support"])
            .args(["--locked", "--offline", "--target-dir"])
            .arg(&target)
            .current_dir(manifest)
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        let out = spawn_gate::output(&mut build).unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    });
    let name = format!("crazyagent-host{}", std::env::consts::EXE_SUFFIX);
    let found = target.join("debug").join(name);
    assert!(found.is_file(), "no host binary at {}", found.display());
    found
}

/// A started host: the child and the lines of its stderr.
pub struct Host {
    child: Child,
    lines: mpsc::Receiver<String>,
}

impl Host {
    /// Starts the real host over a fixture base. Input: the base. Output: the started host.
    pub fn start(base: &Path) -> Host {
        let mut command = Command::new(host_binary());
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        for (name, value) in fixture_env(base) {
            command.env(name, value);
        }
        let mut child = spawn_gate::spawn(&mut command).unwrap();
        let errors = child.stderr.take().expect("the child's stderr is piped");
        let (sender, lines) = mpsc::channel();
        std::thread::spawn(move || {
            for line in io::BufRead::lines(io::BufReader::new(errors)) {
                let Ok(line) = line else { return };
                if sender.send(line).is_err() {
                    return;
                }
            }
        });
        Host { child, lines }
    }

    /// Waits for the host's serving line within [`WAIT`]. Output: the whole line.
    pub fn serving(&mut self) -> String {
        loop {
            match self.lines.recv_timeout(WAIT) {
                Ok(line) if line.starts_with("host_serving ") => return line,
                Ok(_) => {}
                Err(reason) => panic!("the host printed no serving line: {reason}"),
            }
        }
    }
}

impl Drop for Host {
    /// Ends the host and reaps it, so no child of a row outlives it.
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
