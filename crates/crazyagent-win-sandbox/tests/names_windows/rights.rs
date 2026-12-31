use super::agent_windows::user_folder;
use super::{printed, show};
use std::process::Command;

/// Rights that read, write or take over any file or program whatever its access list says.
const PAST_EVERY_LIST: [&str; 5] = [
    "SeBackupPrivilege",
    "SeRestorePrivilege",
    "SeTakeOwnershipPrivilege",
    "SeDebugPrivilege",
    "SeImpersonatePrivilege",
];

/// A program in the box has no right that passes over access lists, also when the helper was started
/// by an administrator's program that had them.
#[test]
fn a_box_has_no_right_that_passes_over_access_lists() {
    let windows = std::env::var("SystemRoot").unwrap();
    let asks = format!(r"{windows}\System32\whoami.exe");
    let outside = Command::new(&asks).arg("/priv").output().unwrap();
    show(&format!("RIGHTS outside: {}", printed(&outside)));
    let top = user_folder();
    let agent = super::agent("rights", top.path());
    let done = agent.command(&asks, &["/priv"]).output().unwrap();
    let said = printed(&done);
    show(&format!("RIGHTS in the box: {:?} {said}", done.status));
    assert!(done.status.success());
    assert!(said.contains("SeChangeNotifyPrivilege"), "nothing was told");
    let held = PAST_EVERY_LIST.map(|right| said.contains(right));
    assert_eq!(held, [false; 5]);
}
