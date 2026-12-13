#![cfg(target_os = "linux")]

mod linux_sandbox_support;

use kernel_sandbox::engine_root::fixture_root;
use kernel_sandbox::linux::launch::{LinuxBackend, LinuxSandbox};
use kernel_sandbox::net::SandboxNetwork;
use linux_sandbox_support::{Case, case, pinned, policy, quoted, run};
use std::fs;
use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

/// The owner capability files an owner generation holds, one per owner client kind.
const OWNER_KEYS: [&str; 2] = ["owner-tui.cap", "owner-desktop.cap"];

/// A master agent's confined world on one case: an engine folder beside the project holding
/// an owner generation with both capability files, each a fresh secret text, held open by
/// this process as the host holds them.
struct Master {
    case: Case,
    generation: PathBuf,
    secret: String,
    held: Vec<fs::File>,
    sandbox: LinuxSandbox,
}

/// A fresh secret text of 18 random bytes in hex. Output: the text.
fn secret_text() -> String {
    let mut buffer = [0_u8; 18];
    getrandom::fill(&mut buffer).unwrap();
    let hex: String = buffer.iter().map(|byte| format!("{byte:02x}")).collect();
    format!("cap{hex}")
}

/// Makes a folder private to this user. Input: the folder. Output: it.
fn private_folder(folder: PathBuf) -> PathBuf {
    fs::create_dir_all(&folder).unwrap();
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o700)).unwrap();
    folder
}

/// Builds the master world: the engine root and generation, both capability files written
/// and held open, and a master profile guarded around the generation on the plain Landlock
/// backend. Output: the world, asserted to run on Landlock.
fn master() -> Master {
    let case = case();
    let root = case.outside.parent().unwrap().to_path_buf();
    let engine = private_folder(root.join("engine"));
    let generation = private_folder(engine.join("o0123abcd"));
    let secret = secret_text();
    let held = OWNER_KEYS
        .iter()
        .map(|key| {
            let cap = generation.join(key);
            fs::write(&cap, &secret).unwrap();
            fs::set_permissions(&cap, fs::Permissions::from_mode(0o600)).unwrap();
            fs::File::open(&cap).unwrap()
        })
        .collect();
    let guarded = policy(&case, SandboxNetwork::Only(Vec::new()))
        .guard_engine_around(&fixture_root(&engine).unwrap(), &generation)
        .unwrap();
    let sandbox = pinned(guarded);
    assert!(
        matches!(sandbox.backend(), LinuxBackend::Landlock { .. }),
        "Linux test machines need Landlock file rules (Linux 6.2 or newer): {:?}",
        sandbox.backend()
    );
    Master {
        case,
        generation,
        secret,
        held,
        sandbox,
    }
}

/// Runs a script in a plain shell, unconfined, as a child of this process. Input: the
/// script. Output: what it wrote and its status.
fn unconfined(script: &str) -> Output {
    kernel_processes::spawn_gate::output(
        Command::new("/bin/sh")
            .arg("-c")
            .arg(script)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped()),
    )
    .unwrap()
}

/// Whether the bytes hold the text. Inputs: the bytes and the text. Output: the answer.
fn holds(bytes: &[u8], text: &str) -> bool {
    bytes
        .windows(text.len())
        .any(|window| window == text.as_bytes())
}

/// The script that opens a path for reading in a subshell, so a refused open leaves the
/// shell running, and says `opened` or `refused`. Input: the path. Output: the script.
fn open_script(path: &Path) -> String {
    format!(
        "( : < {} ) 2>/dev/null && echo opened || echo refused",
        quoted(path)
    )
}

/// The runner's Yama ptrace scope, or `none` where Yama is not built in. Output: the text.
fn ptrace_scope() -> String {
    fs::read_to_string("/proc/sys/kernel/yama/ptrace_scope")
        .map(|scope| scope.trim().to_owned())
        .unwrap_or_else(|_| "none".to_owned())
}

/// A confined child under a master profile reads neither owner capability file of the
/// generation its profile is guarded around: no grant covers the generation, and both files
/// are named engine secrets.
#[test]
fn a_confined_child_cannot_read_an_owner_capability_file() {
    let master = master();
    for key in OWNER_KEYS {
        let cap = master.generation.join(key);
        let output = run(
            &master.sandbox,
            &master.case,
            &format!("cat {}", quoted(&cap)),
        );
        assert!(!output.status.success(), "{key}: {output:?}");
        assert!(!holds(&output.stdout, &master.secret), "{key}");
        assert_eq!(fs::read_to_string(&cap).unwrap(), master.secret, "{key}");
    }
    assert_eq!(master.held.len(), OWNER_KEYS.len());
}

/// A confined child cannot open the memory of the host process that holds the owner
/// capability files. The open alone passes the kernel's attach check, which Yama may refuse
/// an unconfined child as well, so the unconfined control and the Yama scope are printed and
/// only the confined refusal is asserted.
#[test]
fn a_confined_child_cannot_read_the_host_process_memory() {
    let master = master();
    let memory = PathBuf::from(format!("/proc/{}/mem", std::process::id()));
    let control = unconfined(&open_script(&memory));
    println!(
        "ptrace_scope {}, unconfined open of the host memory: {}",
        ptrace_scope(),
        String::from_utf8_lossy(&control.stdout).trim()
    );
    let confined = run(&master.sandbox, &master.case, &open_script(&memory));
    let said = String::from_utf8_lossy(&confined.stdout);
    println!("confined open of the host memory: {}", said.trim());
    assert!(confined.status.success(), "{confined:?}");
    assert_eq!(said.trim(), "refused", "{confined:?}");
}

/// A confined child cannot reopen an owner capability file the host holds open through the
/// host's `/proc/<pid>/fd` entry. An unconfined child of the host reads it that way, so the
/// path is open to any same-user process outside the boundary and only the boundary
/// refuses it.
#[test]
fn a_confined_child_cannot_open_a_host_held_key_through_proc_fd() {
    let master = master();
    println!("ptrace_scope {}", ptrace_scope());
    for (key, file) in OWNER_KEYS.iter().zip(&master.held) {
        let entry = PathBuf::from(format!(
            "/proc/{}/fd/{}",
            std::process::id(),
            file.as_raw_fd()
        ));
        let script = format!("cat {}", quoted(&entry));
        let control = unconfined(&script);
        assert!(
            control.status.success() && holds(&control.stdout, &master.secret),
            "{key}: an unconfined child reads the held key: {control:?}"
        );
        let confined = run(&master.sandbox, &master.case, &script);
        assert!(!confined.status.success(), "{key}: {confined:?}");
        assert!(!holds(&confined.stdout, &master.secret), "{key}");
    }
}
