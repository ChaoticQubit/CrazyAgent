use super::super::home_rows::to_junction;
use super::super::{Case, case, install, output, plain, ran, system};
use super::guarded::{lists, mate};
use super::started::{ENDS, say, starting, succeeds};
use super::{naming, sid_of};
use crazyagent_win_sandbox::request::REFUSED_EXIT;
use crazyagent_win_sandbox::{BoundaryError, release};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// An agent that writes in one folder and its home, by the path that is told, and guards nothing.
fn writes_in(case: &Case, folder: &str) {
    let mut profile = case.base.clone();
    profile.guarded.clear();
    profile.read_roots.clear();
    profile.write_roots[0] = folder.to_owned();
    install(case, &profile);
}

/// Another agent that writes in the project puts a junction in the place of a folder above the one this agent
/// works in. A start is refused and a release tells what it left, each with a path, nothing changes where the
/// junction leads, and with the real folder back both are done.
#[test]
fn a_junction_another_agent_made_above_a_folder_leads_no_entry_elsewhere() {
    const CONTAINER: &str = "crazyagent.test.linked.swapped";
    const MATE: &str = "crazyagent.test.linked.mate";
    let case = case(CONTAINER);
    let [runs, aside] = ["runs", "aside"].map(|name| case.project.join(name));
    let (own, elsewhere) = (runs.join("one"), case.outside.join("elsewhere"));
    for folder in [&own, &elsewhere.join("one")] {
        fs::create_dir_all(folder).unwrap();
        fs::write(folder.join("file.txt"), "x").unwrap();
    }
    writes_in(&case, &plain(&own));
    let other = mate(&case, MATE, &[]);
    succeeds(starting(&other, &case.project, None));
    let theirs = [
        elsewhere.join("one").join("file.txt"),
        elsewhere.join("one"),
        elsewhere.clone(),
    ];
    let before = lists(&theirs);
    let swap = || {
        fs::rename(&runs, &aside).unwrap();
        fs::create_dir(&runs).unwrap();
        to_junction(&runs, &plain(&elsewhere)).unwrap();
    };
    let back = || {
        fs::remove_dir(&runs).unwrap();
        fs::rename(&aside, &runs).unwrap();
    };

    swap();
    let refused = output(starting(&case.profile, &case.home, None), &ENDS);
    let told = ran(&refused);
    say(&format!("a folder behind another agent's junction: {told}"));
    assert_eq!(lists(&theirs), before);
    assert_eq!(
        refused.status.code(),
        Some(i32::from(REFUSED_EXIT)),
        "{told}"
    );
    assert!(
        told.contains("is a link") && told.contains(&plain(&runs)),
        "{told}"
    );
    back();
    succeeds(starting(&case.profile, &own, None));
    let (file, sid) = (own.join("file.txt"), sid_of(CONTAINER));
    assert_eq!(naming(&[&file], &sid), [&file]);

    swap();
    let left = release(&case.profile, CONTAINER);
    assert_eq!(lists(&theirs), before);
    assert!(
        matches!(&left, Err(BoundaryError::Stays { first, .. }) if *first == plain(&own)),
        "{left:?}"
    );
    back();
    release(&case.profile, CONTAINER).unwrap();
    assert!(naming(&[&file, &own], &sid).is_empty());
    release(&other, MATE).unwrap();
}

/// A drive letter of its own for a folder, which goes when this is dropped.
struct Substituted(String);

impl Substituted {
    fn of(folder: &Path) -> Self {
        let free = ('G'..='Y').rev().map(|letter| format!("{letter}:"));
        for drive in free.filter(|drive| !Path::new(&format!("{drive}\\")).exists()) {
            let asked = Command::new(system("subst.exe"))
                .args([&drive, &plain(folder)])
                .status()
                .unwrap();
            if asked.success() {
                return Self(drive);
            }
        }
        panic!("no drive letter is free");
    }
}

impl Drop for Substituted {
    fn drop(&mut self) {
        let _ = Command::new(system("subst.exe"))
            .args([&self.0, "/D"])
            .status();
    }
}

/// The owner keeps the folder an agent works in elsewhere, behind a junction or a drive letter of their own,
/// where no agent writes. The agent starts, has its entries in the real folder and is released from it.
#[test]
fn a_folder_behind_its_owners_own_junction_or_drive_is_the_agents() {
    const CONTAINER: &str = "crazyagent.test.linked.owners";
    let case = case(CONTAINER);
    let real = case.outside.join("kept");
    let own = real.join("shop");
    fs::create_dir_all(&own).unwrap();
    fs::write(own.join("file.txt"), "x").unwrap();
    let link = case.outside.join("link");
    fs::create_dir(&link).unwrap();
    to_junction(&link, &plain(&real)).unwrap();
    let drive = Substituted::of(&real);
    let paths: [PathBuf; 2] = [own.join("file.txt"), own.clone()];
    let before = lists(&paths);
    let sid = sid_of(CONTAINER);
    for around in [plain(&link), drive.0.clone(), plain(&real)] {
        writes_in(&case, &format!("{around}\\shop"));
        succeeds(starting(&case.profile, &own, None));
        let named = naming(&paths.each_ref().map(PathBuf::as_path), &sid);
        assert_eq!(named.len(), paths.len(), "{around}: {named:?}");
        release(&case.profile, CONTAINER).unwrap();
        assert_eq!(lists(&paths), before, "{around}");
    }
}
