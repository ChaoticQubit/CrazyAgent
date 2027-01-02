use super::super::home_rows::to_junction;
use super::super::{Case, case, install, output, plain, ran, system};
use super::guarded::{lists, mate};
use super::started::{ENDS, say, starting, succeeds};
use super::told::names;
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
        told.contains("is a link") && names(&told, &plain(&runs)),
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

/// The owner's own link leads into a folder another agent writes in, and that agent puts a junction in the place
/// of a folder there. A start through the link is refused with the path of that junction, nothing changes where
/// it leads, and with the real folder back the agent starts.
#[test]
fn an_owners_link_leads_no_entry_through_another_agents_junction() {
    const CONTAINER: &str = "crazyagent.test.linked.behind";
    const MATE: &str = "crazyagent.test.linked.behind.mate";
    let case = case(CONTAINER);
    let [shop, aside] = ["shop", "aside"].map(|name| case.project.join(name));
    let [private, work] = ["private", "work"].map(|name| case.outside.join(name));
    for folder in [&shop, &private] {
        fs::create_dir_all(folder.join("sub")).unwrap();
        fs::write(folder.join("sub").join("file.txt"), "x").unwrap();
    }
    fs::create_dir(&work).unwrap();
    to_junction(&work, &plain(&shop)).unwrap();
    writes_in(&case, &plain(&work.join("sub")));
    let other = mate(&case, MATE, &[]);
    succeeds(starting(&other, &case.project, None));
    let theirs = [
        private.join("sub").join("file.txt"),
        private.join("sub"),
        private.clone(),
    ];
    let before = lists(&theirs);

    fs::rename(&shop, &aside).unwrap();
    fs::create_dir(&shop).unwrap();
    to_junction(&shop, &plain(&private)).unwrap();
    let refused = output(starting(&case.profile, &case.home, None), &ENDS);
    let told = ran(&refused);
    say(&format!(
        "an owner's link with another agent's behind it: {told}"
    ));
    assert_eq!(lists(&theirs), before);
    let code = Some(i32::from(REFUSED_EXIT));
    assert_eq!(refused.status.code(), code, "{told}");
    assert!(
        told.contains("is a link") && names(&told, &plain(&shop)),
        "{told}"
    );

    fs::remove_dir(&shop).unwrap();
    fs::rename(&aside, &shop).unwrap();
    succeeds(starting(&case.profile, &case.home, None));
    let (file, sid) = (shop.join("sub").join("file.txt"), sid_of(CONTAINER));
    assert_eq!(naming(&[&file], &sid), [&file]);
    release(&case.profile, CONTAINER).unwrap();
    assert!(naming(&[&file], &sid).is_empty());
    release(&other, MATE).unwrap();
}

/// The owner's links lead through each other: a junction through a second one, and where this account may make
/// them a link to a whole path and ones that go back from where they are, also through a junction. Each leads
/// the agent to the real folder, and two that lead to each other lead to a refusal.
#[test]
fn a_folder_behind_several_links_of_its_owner_is_the_agents() {
    const NOT_HELD: i32 = 1314;
    const CONTAINER: &str = "crazyagent.test.linked.several";
    let case = case(CONTAINER);
    let real = case.outside.join("kept");
    let own = real.join("deep").join("shop");
    fs::create_dir_all(&own).unwrap();
    fs::write(own.join("file.txt"), "x").unwrap();
    let at = |name: &str| case.outside.join(name);
    for (name, target) in [
        ("first", at("kept")),
        ("second", at("first").join("deep")),
        ("one", at("other")),
        ("other", at("one")),
    ] {
        fs::create_dir(at(name)).unwrap();
        to_junction(&at(name), &plain(&target)).unwrap();
    }
    let mut ways = vec![at("second")];
    for (link, target) in [
        (at("whole"), at("second")),
        (at("beside"), PathBuf::from(r"first\deep")),
        (real.join("back"), PathBuf::from(r"..\kept\deep")),
    ] {
        match std::os::windows::fs::symlink_dir(&target, &link) {
            Ok(()) => {
                let behind = link.strip_prefix(&real).ok();
                ways.extend(behind.map(|link| at("first").join(link)));
                ways.push(link);
            }
            Err(error) if error.raw_os_error() == Some(NOT_HELD) => {
                say(&format!("this account makes no links: {}", link.display()));
            }
            Err(error) => panic!("{error}"),
        }
    }
    let paths = [own.join("file.txt"), own];
    let before = lists(&paths);
    let sid = sid_of(CONTAINER);
    for around in &ways {
        writes_in(&case, &plain(&around.join("shop")));
        succeeds(starting(&case.profile, &case.home, None));
        let named = naming(&paths.each_ref().map(PathBuf::as_path), &sid);
        assert_eq!(named.len(), paths.len(), "{around:?}: {named:?}");
        release(&case.profile, CONTAINER).unwrap();
        assert_eq!(lists(&paths), before, "{around:?}");
    }
    say(&format!("followed links of the owner: {}", ways.len()));

    writes_in(&case, &plain(&at("one").join("shop")));
    let refused = output(starting(&case.profile, &case.home, None), &ENDS);
    assert!(!refused.status.success(), "{}", ran(&refused));
}

/// An agent leaves a junction in the project, on the way to a worktree, and is released, so that nothing there
/// names an agent any more. The next agent's start is refused with the path of the junction and nothing changes
/// where it leads; with the real folder back it starts.
#[test]
fn a_link_an_agent_that_ended_left_in_the_project_is_followed_to_no_root() {
    const CONTAINER: &str = "crazyagent.test.linked.next";
    const ENDED: &str = "crazyagent.test.linked.ended";
    let case = case(CONTAINER);
    let worktrees = case.project.join("worktrees");
    let (own, elsewhere) = (worktrees.join("one"), case.outside.join("elsewhere"));
    fs::create_dir_all(elsewhere.join("one")).unwrap();
    fs::write(elsewhere.join("one").join("file.txt"), "x").unwrap();
    writes_in(&case, &plain(&own));
    let ended = mate(&case, ENDED, &[]);
    succeeds(starting(&ended, &case.project, None));
    fs::create_dir(&worktrees).unwrap();
    to_junction(&worktrees, &plain(&elsewhere)).unwrap();
    release(&ended, ENDED).unwrap();
    let theirs = [
        elsewhere.join("one").join("file.txt"),
        elsewhere.join("one"),
        elsewhere.clone(),
    ];
    let before = lists(&theirs);

    let refused = output(starting(&case.profile, &case.home, None), &ENDS);
    let told = ran(&refused);
    say(&format!("behind a junction an ended agent left: {told}"));
    assert_eq!(lists(&theirs), before);
    let code = Some(i32::from(REFUSED_EXIT));
    assert_eq!(refused.status.code(), code, "{told}");
    assert!(
        told.contains("is a link") && names(&told, &plain(&worktrees)),
        "{told}"
    );

    fs::remove_dir(&worktrees).unwrap();
    fs::create_dir_all(&own).unwrap();
    fs::write(own.join("file.txt"), "x").unwrap();
    succeeds(starting(&case.profile, &own, None));
    let (file, sid) = (own.join("file.txt"), sid_of(CONTAINER));
    assert_eq!(naming(&[&file], &sid), [&file]);
    release(&case.profile, CONTAINER).unwrap();
}

/// A project as a package manager leaves it, full of junctions to packages in its own store, which is reached by
/// its owner's junction itself: an agent that works in it starts, has its entry on the real files and is
/// released from them, and so is one that works in a folder of it.
#[test]
fn a_project_full_of_junctions_starts_as_before() {
    const CONTAINER: &str = "crazyagent.test.linked.packages";
    const PACKAGES: usize = 40;
    let case = case(CONTAINER);
    let real = case.outside.join("real");
    let app = real.join("app");
    let store = app.join("node_modules").join(".store");
    let mut files = vec![app.join("src").join("main.js")];
    fs::create_dir_all(app.join("src")).unwrap();
    for package in 0..PACKAGES {
        let folder = store.join(format!("p{package}@1")).join("node_modules");
        fs::create_dir_all(folder.join(format!("p{package}"))).unwrap();
        files.push(folder.join(format!("p{package}")).join("index.js"));
    }
    for file in &files {
        fs::write(file, "x").unwrap();
    }
    for package in 0..PACKAGES {
        let next = (package + 1) % PACKAGES;
        let links = [
            (app.join("node_modules"), package),
            (
                store.join(format!("p{package}@1")).join("node_modules"),
                next,
            ),
        ];
        for (folder, to) in links {
            let link = folder.join(format!("p{to}"));
            let target = store.join(format!("p{to}@1")).join("node_modules");
            fs::create_dir(&link).unwrap();
            to_junction(&link, &plain(&target.join(format!("p{to}")))).unwrap();
        }
    }
    let way = case.outside.join("way");
    fs::create_dir(&way).unwrap();
    to_junction(&way, &plain(&real)).unwrap();
    let before = lists(&files);
    let sid = sid_of(CONTAINER);
    for project in [app.clone(), way.join("app")] {
        for (root, named) in [(project.clone(), files.len()), (project.join("src"), 1)] {
            let mut profile = case.base.clone();
            profile.guarded.clear();
            profile.project = Some(plain(&project));
            profile.write_roots[0] = plain(&root);
            install(&case, &profile);
            succeeds(starting(&case.profile, &case.home, None));
            let paths: Vec<&Path> = files.iter().map(PathBuf::as_path).collect();
            assert_eq!(naming(&paths, &sid).len(), named, "{root:?}");
            release(&case.profile, CONTAINER).unwrap();
            assert_eq!(lists(&files), before, "{root:?}");
        }
    }
}
