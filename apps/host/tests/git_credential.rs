//! Real git asking the host program for a stored token, against a keychain made for the
//! test.
#![cfg(target_os = "macos")]

use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::sync::Mutex;

use kernel_security::secret::SecretString;
use kernel_security::secrets::{Handles, Scopes, Secrets};
use kernel_security::store::macos::Keychain;

const NAMESPACE: &str = "dev.crazyagent.githelpertest";
const TOKEN: &str = "gho_token-0123456789";
const HOST: &str = env!("CARGO_BIN_EXE_crazyagent-host");

/// Runs one program with a cleared environment under a throwaway home, git's system and
/// global config off and no prompt. Inputs: the home, the program, its arguments and its
/// stdin. Output: what it ended with.
fn run(home: &Path, program: &str, args: &[&str], input: &str) -> Output {
    let mut command = Command::new(program);
    command
        .args(args)
        .env_clear()
        .env("HOME", home)
        .env("PATH", "/usr/bin:/bin")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_TERMINAL_PROMPT", "0")
        .current_dir(home)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = kernel_processes::spawn_gate::spawn(&mut command).unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

#[test]
fn git_gets_the_token_from_the_host_program_for_its_stored_host_only() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().canonicalize().unwrap();
    for folder in ["Library", "Library/Keychains", "Library/Preferences"] {
        let folder = home.join(folder);
        std::fs::create_dir(&folder).unwrap();
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let path = home.join("Library/Keychains/helper.keychain-db");
    let shown = path.to_str().unwrap().to_owned();
    for args in [
        vec!["create-keychain", "-p", "", &shown],
        vec!["list-keychains", "-d", "user", "-s", &shown],
    ] {
        let ran = run(&home, "/usr/bin/security", &args, "");
        assert!(ran.status.success(), "security {args:?}");
    }

    let keychain = Keychain::at(NAMESPACE, &path)
        .unwrap()
        .helper_program(Path::new(HOST));
    let scopes = Scopes::new(&[("github", "github")]).unwrap();
    let handles = Mutex::new(Handles::new());
    let secrets = Secrets::for_request(&keychain, NAMESPACE, &scopes, &handles, None);
    let token = SecretString::new(TOKEN.as_bytes().to_vec()).unwrap();
    let (id, _) = secrets
        .keep("github", "token", &token, &["github.com".to_owned()])
        .unwrap();
    let helper = secrets.git_helper("github", id, "github.com").unwrap();
    assert!(!helper.contains(TOKEN), "{helper}");

    assert!(
        run(&home, "/usr/bin/git", &["init", "-q", "project"], "")
            .status
            .success()
    );
    let config = home.join("project/.git/config");
    let before = std::fs::read(&config).unwrap();
    let set = format!("credential.helper={helper}");
    let git = |operation: &str, request: &str| {
        let args = [
            "-C",
            "project",
            "-c",
            "credential.helper=",
            "-c",
            &set,
            "credential",
            operation,
        ];
        run(&home, "/usr/bin/git", &args, request)
    };

    let filled = git("fill", "protocol=https\nhost=github.com\n\n");
    let answer = String::from_utf8(filled.stdout).unwrap();
    let logged = String::from_utf8_lossy(&filled.stderr);
    assert!(
        answer.contains(&format!("username=x-access-token\npassword={TOKEN}\n")),
        "{logged}"
    );
    assert!(!logged.contains(TOKEN));

    for request in [
        "protocol=https\nhost=evil.example\n\n",
        "protocol=http\nhost=github.com\n\n",
    ] {
        let refused = git("fill", request);
        assert!(!refused.status.success(), "{request:?}");
        for said in [refused.stdout, refused.stderr] {
            assert!(!String::from_utf8_lossy(&said).contains(TOKEN));
        }
    }

    let stored = "protocol=https\nhost=github.com\nusername=a\npassword=other\n\n";
    for operation in ["approve", "reject"] {
        assert!(git(operation, stored).status.success(), "{operation}");
    }
    let kept = git("fill", "protocol=https\nhost=github.com\n\n");
    assert!(String::from_utf8(kept.stdout).unwrap().contains(TOKEN));
    assert_eq!(std::fs::read(&config).unwrap(), before);
    assert!(
        run(&home, "/usr/bin/security", &["delete-keychain", &shown], "")
            .status
            .success()
    );
}
