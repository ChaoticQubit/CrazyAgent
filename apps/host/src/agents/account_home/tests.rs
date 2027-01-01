use super::*;
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};

fn scratch() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("tempdir");
    let base = fs::canonicalize(dir.path()).expect("canonical");
    (dir, base)
}

#[test]
fn a_copy_takes_the_place_of_a_link_without_following_it() {
    let (_dir, base) = scratch();
    let other = base.join("other");
    fs::write(&other, b"theirs").expect("another file");
    let copy = base.join("copy");
    symlink(&other, &copy).expect("a link");
    assert_eq!(place(&copy, b"mine"), Ok(()));
    let made = fs::symlink_metadata(&copy).expect("made");
    assert!(made.is_file());
    assert_eq!(made.permissions().mode() & 0o777, 0o600);
    assert_eq!(fs::read(&copy).expect("read"), b"mine");
    assert_eq!(fs::read(&other).expect("kept"), b"theirs");
}

#[test]
fn a_dropped_sign_in_takes_its_copy_away_and_not_what_a_link_in_its_place_leads_to() {
    let (_top, base) = scratch();
    let home = base.join("home");
    private_files::make_home(&home).expect("a home");
    let theirs = base.join("theirs");
    fs::write(&theirs, b"theirs").expect("another file");
    let file = home.join(record_name(true));
    for linked in [false, true] {
        place(&file, b"the copy").expect("written");
        let credential = Credential {
            file: file.clone(),
            expires: Duration::ZERO,
            #[cfg(target_os = "macos")]
            keychain: None,
        };
        if linked {
            fs::remove_file(&file).expect("the agent removes it");
            symlink(&theirs, &file).expect("linked");
        }
        drop(credential);
        assert!(fs::symlink_metadata(&file).is_err(), "nothing is left");
        assert_eq!(fs::read(&theirs).expect("read"), b"theirs");
    }
}

#[test]
fn a_copy_over_a_folder_is_not_written() {
    let (_dir, base) = scratch();
    let folder = base.join("folder");
    fs::create_dir(&folder).expect("a folder");
    assert_eq!(place(&folder, b"mine"), Err("agents_sign_in_unwritten"));
    let nowhere = base.join("none/copy");
    assert_eq!(place(&nowhere, b"mine"), Err("agents_sign_in_unwritten"));
}

#[cfg(target_os = "macos")]
mod keychain {
    use super::*;
    use sha2::{Digest, Sha256};
    use std::process::Command;

    fn filed(home: &Path, value: &str) {
        let keychain = kernel_security::keychain::prepare_profile_keychain(home, true)
            .expect("the home's own keychain");
        let digest = Sha256::digest(home.to_str().expect("text").as_bytes());
        let name: String = digest[..4].iter().map(|b| format!("{b:02x}")).collect();
        let added = Command::new("/usr/bin/security")
            .args(["add-generic-password", "-a", "row", "-s"])
            .arg(format!("Claude Code-credentials-{name}"))
            .args(["-w", value])
            .arg(&keychain)
            .env_clear()
            .env("HOME", home)
            .env("PATH", "/usr/bin:/bin")
            .status()
            .expect("security runs");
        assert!(added.success());
    }

    fn home(base: &Path, name: &str) -> PathBuf {
        let home = base.join(name);
        fs::create_dir(&home).expect("a home");
        home
    }

    fn read(home: &Path) -> Result<Vec<u8>, &'static str> {
        macos::keychain_record(home).map(|bytes| bytes.to_vec())
    }

    #[test]
    fn the_record_filed_under_the_homes_name_is_read_without_the_last_newline() {
        let (_dir, base) = scratch();
        let home = home(&base, "signed");
        filed(&home, "made-up-record");
        assert_eq!(read(&home), Ok(b"made-up-record".to_vec()));
    }

    #[test]
    fn a_record_is_read_whole_up_to_the_bound_and_not_past_it() {
        let (_dir, base) = scratch();
        for (at, long) in [40_000, RECORD_BYTES_MAX].into_iter().enumerate() {
            let home = home(&base, &format!("long-{at}"));
            let value = "a".repeat(long);
            filed(&home, &value);
            assert!(read(&home) == Ok(value.into_bytes()), "{long}");
        }
        let home = home(&base, "longer");
        filed(&home, &"a".repeat(RECORD_BYTES_MAX + 1));
        assert_eq!(
            read(&home).map(|record| record.len()),
            Err("agents_sign_in_unreadable")
        );
    }

    #[test]
    fn a_home_with_no_keychain_or_no_record_is_missing() {
        let (_dir, base) = scratch();
        let bare = home(&base, "bare");
        assert_eq!(read(&bare), Err("agents_sign_in_missing"));
        kernel_security::keychain::prepare_profile_keychain(&bare, true).expect("a keychain");
        assert_eq!(read(&bare), Err("agents_sign_in_missing"));
    }

    #[test]
    fn a_home_whose_name_is_not_ascii_is_unreadable() {
        let (_dir, base) = scratch();
        let odd = home(&base, "h\u{e9}");
        kernel_security::keychain::prepare_profile_keychain(&odd, true).expect("a keychain");
        assert_eq!(read(&odd), Err("agents_sign_in_unreadable"));
        let made = macos::AgentKeychain::new(&base, &odd);
        assert_eq!(made.err(), Some("agents_sign_in_unreadable"));
    }

    #[test]
    fn an_agent_keychain_outside_the_agents_folder_is_not_written() {
        let (_dir, base) = scratch();
        let agents = home(&base, "agents");
        let outside = home(&base, "outside");
        let made = macos::AgentKeychain::new(&agents, &outside);
        assert_eq!(made.err(), Some("agents_sign_in_unwritten"));
        assert!(!outside.join("Library").exists());
    }
}
