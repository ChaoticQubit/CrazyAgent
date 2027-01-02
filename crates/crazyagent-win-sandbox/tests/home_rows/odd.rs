use super::super::{read_sddl, system, without, write_raw};
use super::probe::{LISTED, PASSES, acting, list_bytes, tagged, tells_case};
use super::*;
use crazyagent_win_sandbox::dacl::{DENY_TYPES, entries, without_any};
use crazyagent_win_sandbox::places::CAPABILITY;
use crazyagent_win_sandbox::{BoundaryError, ProcessTree, release_left};
use std::io::{BufRead, BufReader, ErrorKind};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::process::CommandExt;
use std::process::Command;
use std::slice;

const LONG: Duration = Duration::from_secs(60);
const TO_CHANGE: u32 = 0x0006_0080;
const TO_LIST: u32 = 0x1;
const BACKUP_SEMANTICS: u32 = 0x0200_0000;

/// The two sides of a container's name in a row: its SID as bytes and as text.
fn named(container: &str) -> (Vec<u8>, String) {
    let sid = container_sid(container).unwrap();
    let text = sid_text(&sid);
    (sid, text)
}

fn owner() -> String {
    sid_text(&private::user_sid().unwrap())
}

/// A list as it reads once a file has it, with the short names Windows has for some accounts.
fn as_saved(case: &Case, list: &str) -> String {
    let file = case.outside.join("as-saved.txt");
    fs::write(&file, "").unwrap();
    write_raw(&file, list);
    let saved = read_sddl(&file);
    fs::remove_file(&file).unwrap();
    assert!(!saved.contains("S:"), "{saved}");
    saved
}

/// The access list of a file or folder in SDDL, from `D:` up to the system part. That part holds the
/// low label Windows puts on what a sandboxed program creates itself, and is left out.
fn access_list(path: &Path) -> String {
    let text = read_sddl(path);
    assert!(text.starts_with("D:"), "{text}");
    text.split("S:").next().unwrap().to_owned()
}

/// Whether this account may change a file's access list, as Windows answers an open that asks for it
/// the way a release does, so that the rights a backup is given count.
fn may_change(file: &Path) -> bool {
    let mut asks = fs::OpenOptions::new();
    let asks = asks.access_mode(TO_CHANGE).custom_flags(BACKUP_SEMANTICS);
    match asks.open(file) {
        Ok(_) => true,
        Err(error) => {
            assert_eq!(error.kind(), ErrorKind::PermissionDenied, "{error}");
            false
        }
    }
}

/// The lines of the record a release left.
fn recorded(case: &Case, container: &str) -> Vec<String> {
    let record = case.grants.join(format!("container-{container}.grants"));
    let text = fs::read_to_string(record).unwrap_or_default();
    text.lines().skip(1).map(str::to_owned).collect()
}

/// What the record holds once a release could not finish one thing in the project: the project, and that all else
/// below it is done. A start in between that gives the agent to all but that one thing names the project twice.
fn half_done(case: &Case, container: &str) -> Vec<String> {
    let project = plain(&case.project);
    let mut record = recorded(case, container);
    assert!(record.len() <= 3, "{record:?}");
    record.dedup();
    assert_eq!(
        record,
        [
            format!("rootanchor {project}"),
            format!("clearswritten {project}")
        ]
    );
    recorded(case, container)
}

/// How many files a release left, the first of them and whether their drives are away.
fn stays(released: Result<(), BoundaryError>) -> (usize, String, bool) {
    match released {
        Err(BoundaryError::Stays {
            count, first, away, ..
        }) => (count, first, away),
        other => panic!("{other:?}"),
    }
}

/// Files in the project whose lists give this account no right to change them. One that never named
/// the agent stops no release. One that does is the one thing a release leaves; its record still names the
/// project and that the rest of it is done, and the agent can start again beside that file. Once it is gone
/// the next release ends it. An account that Windows lets change such a
/// list all the same, as it may an administrator, takes the agent off and leaves nothing.
#[test]
fn a_file_whose_list_the_owner_may_not_change_counts_only_when_it_names_the_agent() {
    const CONTAINER: &str = "crazyagent.test.home.theirs";
    let case = case(CONTAINER);
    let (sid, agent) = named(CONTAINER);
    let modify = format!("D:P(A;;FA;;;SY)(A;;0x1301bf;;;{})(A;;RC;;;OW)", owner());
    let theirs = case.project.join("theirs.txt");
    fs::write(&theirs, "theirs\r\n").unwrap();
    write_raw(&theirs, &modify);
    let done = run(&case, &["/C", "exit", "0"]);
    assert!(done.status.success(), "{}", ran(&done));
    release(&case.profile, CONTAINER).unwrap();
    assert_eq!(read_sddl(&theirs), as_saved(&case, &modify));

    let done = run(&case, &["/C", "exit", "0"]);
    assert!(done.status.success(), "{}", ran(&done));
    let free = case.project.join("free.txt");
    fs::write(&free, "free\r\n").unwrap();
    let held = case.project.join("held.txt");
    fs::write(&held, "held\r\n").unwrap();
    write_raw(&held, &format!("{modify}(A;;FR;;;{agent})"));
    if may_change(&held) {
        say("this account may change that list: the agent is taken off and no file is left");
        release(&case.profile, CONTAINER).unwrap();
        assert!(recorded(&case, CONTAINER).is_empty());
        assert_eq!(read_sddl(&held), as_saved(&case, &modify));
        return;
    }
    say("this account may not change that list: the file is left and stays recorded");
    for again in [false, false, true] {
        if again {
            let done = run(&case, &["/C", "exit", "0"]);
            assert!(done.status.success(), "{}", ran(&done));
            assert_eq!(naming(slice::from_ref(&free), &sid).len(), 1);
        }
        let left = stays(release(&case.profile, CONTAINER));
        assert_eq!(left, (1, plain(&held), false));
        let record = half_done(&case, CONTAINER);
        assert!(again || record.len() == 2, "{record:?}");
        assert_eq!(naming(&[case.home.clone(), free.clone()], &sid).len(), 0);
    }
    fs::remove_file(&held).unwrap();
    release(&case.profile, CONTAINER).unwrap();
    assert!(recorded(&case, CONTAINER).is_empty());
}

/// A folder another program holds without sharing can be listed by no account. It is counted and
/// stays recorded, and what is in it keeps the agent, which can start again meanwhile. Once it is let go the
/// next release ends it, also after such a start.
#[test]
fn a_folder_another_program_holds_stays_recorded_until_it_is_let_go() {
    const CONTAINER: &str = "crazyagent.test.home.held";
    let case = case(CONTAINER);
    let (sid, _) = named(CONTAINER);
    let done = run(&case, &["/C", "exit", "0"]);
    assert!(done.status.success(), "{}", ran(&done));
    let folder = case.project.join("held");
    fs::create_dir(&folder).unwrap();
    let file = folder.join("held.txt");
    fs::write(&file, "held\r\n").unwrap();
    let both = [folder.clone(), file.clone()];
    assert_eq!(naming(&both, &sid), both);

    let mut asks = fs::OpenOptions::new();
    let asks = asks.access_mode(TO_LIST).share_mode(0);
    let holds = asks.custom_flags(BACKUP_SEMANTICS).open(&folder).unwrap();
    for again in [false, false, true] {
        if again {
            let done = run(&case, &["/C", "exit", "0"]);
            assert!(done.status.success(), "{}", ran(&done));
            assert_eq!(naming(&both, &sid), both);
        }
        let left = stays(release(&case.profile, CONTAINER));
        assert_eq!(left, (1, plain(&folder), false));
        let record = half_done(&case, CONTAINER);
        assert!(again || record.len() == 2, "{record:?}");
        assert_eq!(naming(&both, &sid), slice::from_ref(&file));
    }
    drop(holds);
    release(&case.profile, CONTAINER).unwrap();
    assert!(recorded(&case, CONTAINER).is_empty());
    assert_eq!(naming(&both, &sid), Vec::<PathBuf>::new());
}

/// An entry for OWNER RIGHTS that leaves the owner his rights stays and stops nothing. One that
/// takes them away is told where this account may then not change the list, and loses the agent where
/// it may. A file that has no list at all in the project is told to every account.
#[test]
fn an_agents_file_that_shuts_its_owner_out_or_lets_everyone_in_is_told() {
    const CONTAINER: &str = "crazyagent.test.home.rights";
    let case = case(CONTAINER);
    let (sid, agent) = named(CONTAINER);
    let owner = owner();
    let [open, shut, bare] =
        ["open.txt", "shut.txt", "bare.txt"].map(|name| case.project.join(name));
    let both = |rights: &str| format!("D:P(A;;FA;;;{agent})(A;;{rights};;;OW)");
    let closed = format!("{}(A;;FR;;;{owner})", both("FR"));
    let acts = acts(
        &case,
        &[
            format!("file|{}|{}(A;;FA;;;{owner})", plain(&open), both("FA")),
            format!("file|{}|{closed}", plain(&shut)),
            format!("file|{}|D:NO_ACCESS_CONTROL", plain(&bare)),
        ],
        || {},
    );
    assert_eq!(acts, [DONE; 3]);
    let changes = may_change(&shut);
    let (count, first, away) = stays(release(&case.profile, CONTAINER));
    assert_eq!(naming(std::slice::from_ref(&open), &sid).len(), 0);
    let owners = format!("D:P(A;;FA;;;OW)(A;;FA;;;{owner})");
    assert_eq!(access_list(&open), as_saved(&case, &owners));
    if changes {
        say("this account may change the shut file's list: only the file with no list is told");
        assert_eq!((count, first, away), (1, plain(&bare), false));
        let left = without(&closed, &agent);
        assert_eq!(access_list(&shut), as_saved(&case, &left));
    } else {
        say("this account may not change the shut file's list: it is told too");
        assert_eq!((count, away), (2, false));
        assert!([plain(&shut), plain(&bare)].contains(&first), "{first}");
    }
    fs::remove_file(&shut).unwrap();
    fs::remove_file(&bare).unwrap();
    release(&case.profile, CONTAINER).unwrap();
}

/// What the agent wrote for agents that come later. The capability all of them carry goes from its
/// project and its home; the entry for every packaged program goes from the home, which was made
/// for it alone, as does a missing list, and stays in the project, where the owner may have put it.
#[test]
fn what_an_agent_wrote_for_later_agents_is_taken_back() {
    const CONTAINER: &str = "crazyagent.test.home.later";
    const EVERY_PROGRAM: &str = ";;;AC)";
    let case = case(CONTAINER);
    let (sid, agent) = named(CONTAINER);
    let (owner, shared) = (owner(), sid_text(&CAPABILITY));
    fs::remove_dir(&case.home).unwrap();
    let above = fs::OpenOptions::new()
        .read(true)
        .custom_flags(BACKUP_SEMANTICS)
        .open(case.home.parent().unwrap())
        .unwrap();
    drop(private::make_home_at(&above, case.home.file_name().unwrap()).unwrap());
    let list =
        format!("D:P(A;;FA;;;{agent})(A;;FA;;;{owner})(A;;FA;;;{shared})(A;;FA{EVERY_PROGRAM}");
    let [at_home, in_project] = [&case.home, &case.project].map(|top| top.join("later.txt"));
    let bare = case.home.join("bare.txt");
    let acts = acts(
        &case,
        &[
            format!("file|{}|{list}", plain(&at_home)),
            format!("file|{}|{list}", plain(&in_project)),
            format!("file|{}|D:NO_ACCESS_CONTROL", plain(&bare)),
        ],
        || {},
    );
    assert_eq!(acts, [DONE; 3]);
    release(&case.profile, CONTAINER).unwrap();
    let files = [at_home.clone(), in_project.clone(), bare.clone()];
    assert_eq!(naming(&files, &sid), Vec::<PathBuf>::new());
    assert_eq!(naming(&files, &CAPABILITY), Vec::<PathBuf>::new());
    let own = as_saved(&case, &format!("D:P(A;;FA;;;{owner})"));
    assert_eq!(access_list(&at_home), own);
    let kept = format!("D:P(A;;FA;;;{owner})(A;;FA{EVERY_PROGRAM}");
    assert_eq!(access_list(&in_project), as_saved(&case, &kept));
    let owner = private::user_sid().unwrap();
    assert_eq!(naming(std::slice::from_ref(&bare), &owner), [bare]);
}

/// An entry of a type Windows does not know that is nothing but its four byte header stays where it
/// is, and the agent's entry beside it goes.
#[test]
fn an_entry_of_an_unknown_type_stays_and_the_agents_beside_it_goes() {
    const CONTAINER: &str = "crazyagent.test.home.unknown";
    const UNKNOWN: [u8; 4] = [0x2a, 0, 4, 0];
    assert!(!DENY_TYPES.contains(&UNKNOWN[0]));
    let case = case(CONTAINER);
    let (sid, agent) = named(CONTAINER);
    let done = run(&case, &["/C", "exit", "0"]);
    assert!(done.status.success(), "{}", ran(&done));
    let file = case.project.join("unknown.txt");
    fs::write(&file, "x").unwrap();
    write_raw(&file, &format!("D:P(A;;FA;;;{agent})(A;;FA;;;{})", owner()));
    let held = |file: &Path| {
        let mut asks = fs::OpenOptions::new();
        let held = asks.access_mode(0x0002_0080).open(file).unwrap();
        private::facts(&held).unwrap().list.unwrap()
    };
    let mut list = held(&file);
    list.extend(UNKNOWN);
    let size = u16::try_from(list.len()).unwrap().to_le_bytes();
    list[2..4].copy_from_slice(&size);
    list[4..6].copy_from_slice(&3_u16.to_le_bytes());
    if let Err(error) = list_bytes(&file, &list) {
        say(&format!("no entry of an unknown type is taken: {error}"));
        release(&case.profile, CONTAINER).unwrap();
        return;
    }
    assert!(held(&file).windows(4).any(|bytes| bytes == UNKNOWN));
    release(&case.profile, CONTAINER).unwrap();
    let after = held(&file);
    assert_eq!(without_any(&after, &sid), Ok(None));
    assert!(after.windows(4).any(|bytes| bytes == UNKNOWN));
    assert_eq!(entries(&after).unwrap().len(), 1);
}

/// A folder with files in it that carries the tag of another program's folder is gone into.
#[test]
fn a_folder_with_the_tag_of_another_program_is_gone_into() {
    const CONTAINER: &str = "crazyagent.test.home.tagged";
    let case = case(CONTAINER);
    let (sid, agent) = named(CONTAINER);
    let folder = case.project.join("tagged");
    let file = folder.join("inner.txt");
    let list = format!("D:P(A;;FA;;;{agent})(A;;FA;;;{})", owner());
    let answers = acts(
        &case,
        &[
            act("mkdir", &[&folder]),
            format!("file|{}|{list}", plain(&file)),
        ],
        || {},
    );
    assert_eq!(answers, [DONE; 2]);
    tagged(&folder, true).expect("the folder takes the tag");
    let released = release(&case.profile, CONTAINER);
    tagged(&folder, false).expect("the tag goes");
    released.unwrap();
    assert_eq!(naming(&[folder, file], &sid), Vec::<PathBuf>::new());
}

/// Two files whose names differ only in letter case, each with a list of its own, lose the agent
/// both. Where Windows has no folder that tells such names apart, the row says so.
#[test]
fn names_that_differ_only_in_case_are_each_looked_at() {
    const CONTAINER: &str = "crazyagent.test.home.letters";
    let case = case(CONTAINER);
    let (_, agent) = named(CONTAINER);
    let folder = case.project.join("letters");
    fs::create_dir(&folder).unwrap();
    if let Err(error) = tells_case(&folder) {
        say(&format!("no folder tells letter case apart here: {error}"));
        return;
    }
    let list = format!("D:P(A;;FA;;;{agent})(A;;FA;;;{})", owner());
    let files = [folder.join("same.txt"), folder.join("SAME.txt")];
    let wanted = files
        .each_ref()
        .map(|file| format!("file|{}|{list}", plain(file)));
    assert_eq!(acts(&case, &wanted, || {}), [DONE; 2]);
    assert_eq!(fs::read_dir(&folder).unwrap().count(), 2);
    release(&case.profile, CONTAINER).unwrap();
    let left = as_saved(&case, &without(&list, &agent));
    assert_eq!(
        files.each_ref().map(|file| access_list(file)),
        [left.clone(), left]
    );
}

/// The helper and its agent are killed while the agent writes one list after another. Once no
/// process of theirs is left a release takes the agent off every file, whichever list it has.
#[test]
fn an_agent_killed_while_it_writes_lists_is_off_all_of_them() {
    const CONTAINER: &str = "crazyagent.test.home.writing";
    const CREATE_SUSPENDED: u32 = 0x4;
    let case = case(CONTAINER);
    let (sid, agent) = named(CONTAINER);
    let owner = owner();
    let lists =
        ["FA", "0x1f01bf"].map(|rights| format!("D:P(A;;FA;;;{agent})(A;;{rights};;;{owner})"));
    for round in 0..PASSES {
        let folder = case.project.join(format!("round-{round}"));
        fs::create_dir(&folder).unwrap();
        let what = format!("lists|{}|{}|{}", plain(&folder), lists[0], lists[1]);
        let mut command = acting(&case, &[what]);
        let mut helper = command.creation_flags(CREATE_SUSPENDED).spawn().unwrap();
        let tree = ProcessTree::hold(&helper).unwrap();
        let said = BufReader::new(helper.stdout.take().unwrap()).lines();
        let mut passes = said.filter(|line| line.as_ref().unwrap().contains("ACT again"));
        assert!(passes.nth(round).is_some(), "the agent writes lists");
        helper.kill().unwrap();
        let began = Instant::now();
        while !tree.ended().unwrap() {
            assert!(began.elapsed() < LONG, "the agent ends");
            std::thread::yield_now();
        }
        helper.wait().unwrap();
        let files: Vec<PathBuf> = (0..LISTED)
            .map(|file| folder.join(file.to_string()))
            .collect();
        assert_eq!(naming(&files, &sid).len(), LISTED, "round {round}");
        release(&case.profile, CONTAINER).unwrap();
        assert_eq!(naming(&files, &sid).len(), 0, "round {round}");
    }
}

/// A record about a folder on a drive that is not there is kept and told as that, and the rest of it
/// is done. Once the drive is back and the folder is gone from it, the record goes too.
#[test]
fn what_is_on_a_drive_that_is_away_stays_recorded() {
    const CONTAINER: &str = "crazyagent.test.home.away";
    let case = case(CONTAINER);
    let drive = ('D'..='Z')
        .rev()
        .map(|letter| format!("{letter}:"))
        .find(|drive| fs::symlink_metadata(format!("{drive}\\")).is_err())
        .expect("a letter no drive has");
    let done = run(&case, &["/C", "exit", "0"]);
    assert!(done.status.success(), "{}", ran(&done));
    let record = case.grants.join(format!("container-{CONTAINER}.grants"));
    let text = fs::read_to_string(&record).unwrap();
    let away = [
        format!("modify {drive}\\gone\\work"),
        format!("readonly {drive}\\gone\\work\\kept"),
    ];
    fs::write(&record, format!("{text}{}\n{}\n", away[0], away[1])).unwrap();

    let left = release_left(&case.grants, LONG).unwrap();
    let [
        (
            name,
            BoundaryError::Stays {
                count: 2,
                away: true,
                ..
            },
        ),
    ] = left.as_slice()
    else {
        panic!("{left:?}");
    };
    assert_eq!(name, CONTAINER);
    let mut kept = recorded(&case, CONTAINER);
    kept.sort();
    assert_eq!(kept, away);
    let (sid, _) = named(CONTAINER);
    assert_eq!(
        naming(&[case.project.clone(), case.home.clone()], &sid).len(),
        0
    );

    let back = Command::new(system("subst.exe"))
        .args([&drive, &plain(&case.outside)])
        .status()
        .unwrap();
    assert!(back.success());
    let released = release_left(&case.grants, LONG);
    let ended = Command::new(system("subst.exe"))
        .args([&drive, "/d"])
        .status();
    assert!(ended.unwrap().success());
    assert!(released.unwrap().is_empty());
    assert!(!record.exists());
}
