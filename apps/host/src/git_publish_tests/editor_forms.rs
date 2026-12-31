//! The ways an owner usually writes their ssh settings, and what ssh does with those that are
//! written in an unusual way.

use std::fs;
use std::process::Command;

use super::Case;

#[test]
fn a_repository_above_the_state_folder_adds_nothing_to_the_owners_settings() {
    let case = Case::following();
    let ran = case.home().join("ran");
    for above in [case.home().as_path(), case.layout.state_root()] {
        let made = Command::new("/usr/bin/git")
            .args(["init", "-q"])
            .arg(above)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .status()
            .unwrap();
        assert!(made.success());
        let text = format!("[core]\n\tsshCommand = touch {}\n", ran.display());
        fs::write(above.join(".git/config"), text).unwrap();
        assert_eq!(case.reaches("fetch").0.unwrap().code, 0);
        assert!(case.went_out() && !ran.exists());
        fs::remove_dir_all(above.join(".git")).unwrap();
    }
}
