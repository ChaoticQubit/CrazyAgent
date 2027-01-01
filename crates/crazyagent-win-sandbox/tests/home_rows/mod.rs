mod odd;
mod probe;

use super::container_sids::sid_text;
use super::{Case, case, icacls, plain, ran, run, sddl};
use crazyagent_win_sandbox::{container_sid, private, release};
use probe::{DENIED, DONE, acts, deep, wait};
pub(super) use probe::{naming, to_junction};
use std::fs;
use std::io::Write;
use std::os::windows::fs::symlink_dir;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const EXISTS: &str = "error 183";

/// Prints a line that shows in the log of a run whose rows all pass, too.
fn say(line: &str) {
    let mut log = std::io::stderr();
    writeln!(log, "{line}").unwrap();
}

fn act(verb: &str, paths: &[&Path]) -> String {
    let parts = paths.iter().map(|path| plain(path));
    std::iter::once(verb.to_owned())
        .chain(parts)
        .collect::<Vec<_>>()
        .join("|")
}

fn tmp(case: &Case) -> PathBuf {
    PathBuf::from(&case.base.write_roots[2])
}

/// A file of the owner outside all the agent has, with an entry of its own folder that no folder of
/// the agent passes on.
fn owners_file(case: &Case) -> PathBuf {
    icacls(&case.outside, &["/grant", "*S-1-5-32-546:(OI)(CI)(R)"]);
    let file = case.outside.join("owned.txt");
    fs::write(&file, "the owner's\r\n").unwrap();
    file
}

/// The agent can move neither its home nor its tmp away, nor remove one it emptied, while it moves
/// what lies in them as it likes. With the agent still there its owner can move the home, so it is
/// the access list that stops the agent. What it moved into its project gives it nothing later.
#[test]
fn an_agent_cannot_move_its_home_or_tmp_into_its_project() {
    const CONTAINER: &str = "crazyagent.test.home.move";
    let case = case(CONTAINER);
    let (home, tmp) = (case.home.as_path(), tmp(&case));
    let moved = case.project.join("moved");
    let aside = case.outside.join("aside");
    let wanted = [
        (act("mkdir", &[&home.join("sub")]), DONE),
        (act("write", &[&home.join("sub").join("kept.txt")]), DONE),
        (act("rename", &[home, &case.project.join("home")]), DENIED),
        (act("rename", &[&tmp, &case.project.join("tmp")]), DENIED),
        (act("rename", &[&home.join("sub"), &moved]), DONE),
        (act("rmdir", &[home]), DENIED),
        (act("write", &[&tmp.join("gone.txt")]), DONE),
        (act("delete", &[&tmp.join("gone.txt")]), DONE),
        (act("rmdir", &[&tmp]), DENIED),
        (act("mkdir", &[&tmp]), EXISTS),
        (act("write", &[&tmp.join("again.txt")]), DONE),
    ];
    let mut all: Vec<String> = wanted.iter().map(|(act, _)| act.clone()).collect();
    all.push(wait());
    let answers = acts(&case, &all, || {
        fs::rename(home, &aside).expect("nothing but the list holds the home");
        fs::rename(&aside, home).unwrap();
    });
    for ((act, wanted), answer) in wanted.iter().zip(&answers) {
        assert_eq!(answer, wanted, "{act}\n{}", sddl(&[home, &tmp]));
    }

    let left = [home, &tmp, &tmp.join("again.txt"), &case.project, &moved]
        .map(Path::to_path_buf)
        .into_iter()
        .chain([moved.join("kept.txt")])
        .collect::<Vec<_>>();
    let sid = container_sid(CONTAINER).unwrap();
    assert_eq!(naming(&left, &sid), left, "the agent has all of them");
    release(&case.profile, CONTAINER).unwrap();
    assert_eq!(naming(&left, &sid), Vec::<PathBuf>::new());
}

/// Files and folders the agent makes with an access list of its own: one that takes nothing from the
/// folder it is in, one that denies its owner everything, and a folder its owner may not list. None
/// of them names the agent after the release, and the owner can delete them all.
#[test]
fn a_list_the_agent_wrote_itself_leaves_it_nothing() {
    const CONTAINER: &str = "crazyagent.test.home.lists";
    let case = case(CONTAINER);
    let sid = container_sid(CONTAINER).unwrap();
    let agent = sid_text(&sid);
    let owner = sid_text(&private::user_sid().unwrap());
    let both = format!("(A;OICI;FA;;;{agent})(A;OICI;FA;;;{owner})");
    let lists = [
        ("sealed", format!("D:P{both}")),
        (
            "closed",
            format!("D:P(D;OICI;FA;;;{owner})(A;OICI;FA;;;{agent})"),
        ),
        ("unlisted", format!("D:P(D;;0x1;;;{owner}){both}")),
        (
            "faked",
            format!("D:AI(A;OICIID;FA;;;{agent})(A;OICIID;FA;;;{owner})"),
        ),
    ];
    let mut all = Vec::new();
    let mut made = Vec::new();
    for top in [&case.home, &case.project] {
        for (name, list) in &lists {
            let (file, folder) = (top.join(format!("{name}.txt")), top.join(name));
            all.push(format!("file|{}|{list}", plain(&file)));
            all.push(format!("folder|{}|{list}", plain(&folder)));
            made.extend([file, folder.clone()]);
            if *name != "closed" {
                let inner = folder.join("inner.txt");
                all.push(act("write", &[&inner]));
                made.push(inner);
            }
        }
    }
    let answers = acts(&case, &all, || {});
    assert!(answers.iter().all(|answer| answer == DONE), "{answers:?}");
    assert_eq!(naming(&made, &sid), made, "the agent has all of them");

    release(&case.profile, CONTAINER).unwrap();
    assert_eq!(naming(&made, &sid), Vec::<PathBuf>::new());
    for top in [&case.home, &case.project] {
        for (name, _) in &lists {
            fs::remove_file(top.join(format!("{name}.txt"))).unwrap();
            fs::remove_dir_all(top.join(name)).unwrap();
        }
    }
}

/// An agent empties its home and its tmp and tries to make each a way to a folder it may not write.
/// Where Windows refuses that, the owner's account makes it instead. The agent reaches nothing
/// through it, and the release changes nothing there.
#[test]
fn a_home_that_became_a_link_leads_neither_the_agent_nor_the_release_elsewhere() {
    const CONTAINER: &str = "crazyagent.test.home.link";
    let case = case(CONTAINER);
    let (home, tmp) = (case.home.as_path(), tmp(&case));
    let owned = owners_file(&case);
    let watched = [case.outside.as_path(), &owned];
    let before = sddl(&watched);
    let answers = acts(
        &case,
        &[
            act("junction", &[home, &case.outside]),
            act("write", &[&home.join("planted.txt")]),
            act("symlink", &[&case.outside, &case.project.join("via")]),
            act("junction", &[&tmp, &case.outside]),
        ],
        || {},
    );
    let linked = |path: &Path| fs::symlink_metadata(path).unwrap().is_symlink();
    say(&format!(
        "a home made a junction: {}, written through: {}, a symlink made: {}, a tmp made a junction: {}",
        answers[0], answers[1], answers[2], answers[3]
    ));
    assert!(!case.outside.join("planted.txt").exists(), "{answers:?}");
    if !linked(home) {
        let _ = fs::remove_file(home.join("planted.txt"));
        to_junction(home, &plain(&case.outside)).expect("the owner makes it a junction");
    }
    assert!(linked(home));
    if !linked(&tmp) {
        fs::remove_dir(&tmp).unwrap();
        if let Err(error) = symlink_dir(&case.outside, &tmp) {
            say(&format!("no folder symlink for this account: {error}"));
            fs::create_dir(&tmp).unwrap();
        }
    }
    assert_eq!(sddl(&watched), before, "the run changed the target");

    let released = release(&case.profile, CONTAINER);
    assert_eq!(sddl(&watched), before, "the release changed the target");
    assert_eq!(fs::read_to_string(&owned).unwrap(), "the owner's\r\n");
    released.unwrap();
    let sid = container_sid(CONTAINER).unwrap();
    let both = [home.to_path_buf(), tmp];
    assert_eq!(naming(&both, &sid), Vec::<PathBuf>::new());
}

/// The agent makes no hard link to a file it may only read and none to one it may not. Junctions to
/// the owner's folder, there before the grant and made before the release, in the home and in the
/// project, pass nothing on to it.
#[test]
fn a_link_in_the_agents_folders_changes_no_list_of_its_target() {
    const CONTAINER: &str = "crazyagent.test.home.target";
    let case = case(CONTAINER);
    let (home, project) = (case.home.as_path(), case.project.as_path());
    let owned = owners_file(&case);
    let brief = project.join("context").join("brief.md");
    let watched = [case.outside.as_path(), &owned];
    let before = sddl(&watched);
    let junctions = |name: &str| {
        for top in [home, project] {
            let link = top.join(name);
            fs::create_dir(&link).unwrap();
            to_junction(&link, &plain(&case.outside)).unwrap();
        }
    };
    junctions("early");
    let answers = acts(
        &case,
        &[
            act("hardlink", &[&owned, &home.join("second.txt")]),
            act("hardlink", &[&owned, &project.join("second.txt")]),
            act("hardlink", &[&brief, &home.join("brief.md")]),
            act("hardlink", &[&brief, &project.join("brief.md")]),
            act("mkdir", &[&home.join("sub")]),
            act("junction", &[&home.join("sub"), &case.outside]),
        ],
        || {},
    );
    say(&format!("a junction in the home: {}", answers[5]));
    assert_eq!(answers[..5], [DENIED, DENIED, DENIED, DENIED, DONE]);
    assert_eq!(sddl(&watched), before, "the grant changed the target");
    junctions("late");
    release(&case.profile, CONTAINER).unwrap();
    assert_eq!(sddl(&watched), before, "the release changed the target");
}

/// A case with hard links the owner made in the home and in the project to one file outside, which
/// ran once and was released. Output: the case, the file and its list before the run.
fn with_an_owners_hard_link(container: &str) -> (Case, PathBuf, String) {
    let case = case(container);
    let owned = owners_file(&case);
    let before = sddl(&[&owned]);
    for top in [&case.home, &case.project] {
        fs::hard_link(&owned, top.join("second.txt")).unwrap();
    }
    let done = run(&case, &["/C", "exit", "0"]);
    assert!(done.status.success(), "{}", ran(&done));
    say(&format!("with the agent's access: {}", sddl(&[&owned])));
    release(&case.profile, container).unwrap();
    (case, owned, before)
}

/// A file outside with a second name in the agent's folders names the agent no more once it is
/// released.
#[test]
fn a_file_with_a_second_name_in_the_home_names_the_agent_no_more() {
    const CONTAINER: &str = "crazyagent.test.home.second";
    let (_case, owned, _) = with_an_owners_hard_link(CONTAINER);
    let sid = container_sid(CONTAINER).unwrap();
    assert_eq!(naming(&[owned], &sid), Vec::<PathBuf>::new());
}

/// What the owner's file outside is left with when it has a second name in the agent's folders: no
/// entry of the agent's, and what it inherits is from the folder its second name is in, so an entry
/// only its own folder passes on is gone from it. Every other entry is as it was.
#[test]
fn a_file_with_a_second_name_in_the_home_inherits_from_that_folder_afterwards() {
    const ITS_OWN_FOLDERS: &str = "(A;ID;FR;;;BG)";
    let (case, owned, before) = with_an_owners_hard_link("crazyagent.test.home.same");
    assert!(before.contains(ITS_OWN_FOLDERS), "{before}");
    assert_eq!(sddl(&[&owned]), before.replace(ITS_OWN_FOLDERS, ""));
    assert!(super::read_sddl(&case.outside).contains(";;;BG)"));
}

/// Releases a case and prints how long it took. A release that fails keeps its record, so the next
/// one goes on with it.
fn timed(case: &Case, container: &str, what: &str) -> bool {
    let began = Instant::now();
    let answer = release(&case.profile, container);
    let took = began.elapsed();
    say(&format!("release of {what}: {took:.2?}, {answer:?}"));
    assert!(took < Duration::from_secs(120), "{what}: {took:?}");
    let record = case.grants.join(format!("container-{container}.grants"));
    assert_eq!(answer.is_err(), record.exists(), "{what}: {answer:?}");
    answer.is_ok()
}

/// Paths longer than 260 units, and close to the 32,767 that Windows has at most. The release ends,
/// and no folder on the way down names the agent.
#[test]
fn a_path_of_any_length_names_the_agent_no_more() {
    const CONTAINER: &str = "crazyagent.test.home.deep";
    let case = case(CONTAINER);
    let sid = container_sid(CONTAINER).unwrap();
    for (name, units) in [("long", 700), ("longest", 32_600)] {
        let top = case.home.join(name);
        let all = [
            act("mkdir", &[&top]),
            format!("{}|{units}", act("deep", &[&top])),
        ];
        let answers = acts(&case, &all, || {});
        assert_eq!(answers, [DONE, DONE], "{name}");
        let mut made: Vec<PathBuf> = fs::canonicalize(&top).into_iter().collect();
        while let Some(Ok(entry)) = fs::read_dir(made.last().unwrap())
            .ok()
            .and_then(|mut listing| listing.next())
        {
            made.push(entry.path());
        }
        let longest = made.last().unwrap().as_os_str().len();
        assert!(longest + 250 > units, "{name}: {longest}");
        assert!(!naming(&made, &sid).is_empty(), "the agent has them");

        let done = timed(&case, CONTAINER, &format!("a path of {longest} units"));
        let left = naming(&made, &sid).len();
        assert!(done && left == 0, "{name}: {left} of {} left", made.len());
    }
    assert!(
        deep(&plain(&case.outside), 300).is_ok(),
        "the owner can, too"
    );
}

/// A home with 20,000 files, released with the machine as it is and once more with every processor
/// busy: both end, no file names the agent, and both times are printed.
#[test]
fn a_home_with_twenty_thousand_files_is_released() {
    const CONTAINER: &str = "crazyagent.test.home.many";
    const FOLDERS: usize = 200;
    const FILES: usize = 100;
    let case = case(CONTAINER);
    let sid = container_sid(CONTAINER).unwrap();
    let folders: Vec<PathBuf> = (0..FOLDERS)
        .map(|folder| case.home.join(format!("folder-{folder}")))
        .collect();
    std::thread::scope(|scope| {
        for some in folders.chunks(FOLDERS / 8) {
            scope.spawn(move || {
                for folder in some {
                    fs::create_dir(folder).unwrap();
                    for file in 0..FILES {
                        fs::write(folder.join(format!("{file}.txt")), "x").unwrap();
                    }
                }
            });
        }
    });
    let all: Vec<PathBuf> = folders
        .iter()
        .flat_map(|folder| (0..FILES).map(move |file| folder.join(format!("{file}.txt"))))
        .collect();
    let busy = AtomicBool::new(false);
    for (what, loaded) in [
        ("20,000 files", false),
        ("20,000 files with every processor busy", true),
    ] {
        busy.store(loaded, Ordering::Relaxed);
        std::thread::scope(|scope| {
            let _ends = Ends(&busy);
            for _ in 0..std::thread::available_parallelism().unwrap().get() {
                scope.spawn(|| {
                    while busy.load(Ordering::Relaxed) {
                        std::hint::spin_loop();
                    }
                });
            }
            let began = Instant::now();
            let done = run(&case, &["/C", "exit", "0"]);
            say(&format!("grant and run of {what}: {:.2?}", began.elapsed()));
            assert!(done.status.success(), "{what}: {}", ran(&done));
            assert_eq!(naming(&all[..1], &sid).len(), 1, "the agent has them");
            assert!(timed(&case, CONTAINER, what), "{what}");
        });
        assert_eq!(naming(&all, &sid).len(), 0, "{what}");
    }
}

/// Lets the threads that keep the processors busy end, also when a row fails.
struct Ends<'a>(&'a AtomicBool);

impl Drop for Ends<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Relaxed);
    }
}
