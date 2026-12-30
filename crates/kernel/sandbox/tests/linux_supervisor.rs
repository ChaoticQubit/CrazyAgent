#![cfg(unix)]

use kernel_processes::spawn_gate;
use std::os::unix::fs::DirBuilderExt;
use std::process::Command;

/// Runs the built helper's own probe of the call supervisor, as a launch does: the supervisor
/// starts a harness under every guard, which must reach the guarded port and write a new file,
/// and be refused another address, a new `.git`, and a signal to the supervisor, its memory and
/// its descriptors. Where the supervisor cannot start or does not hold, the row fails with what
/// the helper said.
#[cfg_attr(not(target_os = "linux"), ignore = "the call supervisor is Linux only")]
#[test]
fn the_linux_call_supervisor_starts_here_and_allows_and_refuses() {
    assert!(
        !rustix::process::geteuid().is_root(),
        "no launch is supervised as root"
    );
    let data = tempfile::tempdir().unwrap();
    let folder = data.path().canonicalize().unwrap().join("probe");
    let mut private = std::fs::DirBuilder::new();
    private.mode(0o700).create(&folder).unwrap();
    let mut probe = Command::new(env!("CARGO_BIN_EXE_crazyagent-landlock"));
    probe.arg("--probe-supervisor").arg(&folder).env_clear();
    let ran = spawn_gate::collected(&mut probe).expect("the helper starts");
    assert!(
        ran.status.success(),
        "the call supervisor does not work here: {}: {}",
        ran.status,
        String::from_utf8_lossy(&ran.stderr)
    );
}
