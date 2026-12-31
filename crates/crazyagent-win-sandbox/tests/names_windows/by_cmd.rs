use super::agent_windows::{Agent, user_folder};
use super::starts::line_for_cmd;
use super::{FIRST, first, inside, printed, show};
use crazyagent_win_sandbox::profile::Capability;
use crazyagent_win_sandbox::{Place, elevated, fixed_drives};

/// Says that an administrator opened the two folders before this row.
const OPENED: &str = "CRAZYAGENT_TEST_FOLDERS_OPEN";
/// Has the row leave the two folders open for another user's row.
const LEAVE: &str = "CRAZYAGENT_TEST_FOLDERS_LEAVE";

/// In the box: has `cmd` start the first program in several ways and says what each gave.
pub fn play() {
    line_for_cmd(&std::env::var(FIRST).unwrap());
}

/// Whether `cmd /c` in the box starts a program there by its whole path.
fn by_its_whole_path(agent: &Agent) -> bool {
    let done = inside(agent, "by-cmd").output().unwrap();
    let said = printed(&done);
    assert!(done.status.success());
    let lines: Vec<&str> = said
        .lines()
        .filter(|line| line.starts_with("CMD "))
        .collect();
    for line in &lines {
        show(line);
    }
    let whole = format!("CMD {}: ", first(agent).display());
    let answer = lines
        .iter()
        .find_map(|line| line.strip_prefix(whole.as_str()));
    answer
        .expect("cmd was asked by the whole path")
        .contains("ran it: true")
}

/// Places the administrator step opens, closed again when the row ends.
struct Opened(Vec<Place>);

impl Drop for Opened {
    fn drop(&mut self) {
        for place in &self.0 {
            let _ = place.close();
        }
    }
}

/// The two folders above every user's own one, as the administrator step opens them.
fn folders() -> Vec<Place> {
    let system = std::env::var("SystemDrive").unwrap().chars().next();
    let drive = fixed_drives()
        .into_iter()
        .find(|drive| drive.letter() == system)
        .expect("the drive Windows runs from is a fixed one");
    vec![drive, Place::users_folder().unwrap()]
}

/// `cmd /c` starts a program by its whole path once the administrator step opened the top of the
/// drive and the folder of all users to agents, and neither before it nor for a box without the
/// agents' capability.
#[test]
#[ignore = "changes access lists of this computer and takes them back; needs an administrator"]
fn cmd_starts_a_program_by_its_whole_path_once_the_two_folders_are_open() {
    let top = user_folder();
    let agent = super::agent("cmd", &top.path().join("with"));
    let mut opened = Opened(Vec::new());
    if std::env::var_os(OPENED).is_none() {
        assert!(elevated().unwrap(), "this row needs an administrator");
        show("FOLDERS closed");
        assert!(!by_its_whole_path(&agent), "cmd needs neither folder");
        for place in folders() {
            assert!(place.open().unwrap(), "{place:?} was open before the row");
            show(&format!("FOLDERS opened {}", place.shown()));
            opened.0.push(place);
        }
    }
    let with = by_its_whole_path(&agent);
    if !with && elevated().unwrap() {
        for place in [Place::null_device(), Place::mount_manager()] {
            if place.open().unwrap() {
                show(&format!("FOLDERS also opened {}", place.shown()));
                opened.0.push(place);
            }
            by_its_whole_path(&agent);
        }
    }
    let internet = vec![Capability::InternetClient];
    let bare = super::agent_with("cmd.bare", internet, &top.path().join("without"));
    show("FOLDERS open, for a box without the agents' capability");
    let without = by_its_whole_path(&bare);
    if std::env::var_os(LEAVE).is_some() {
        std::mem::forget(opened);
    }
    assert_eq!((with, without), (true, false));
}
