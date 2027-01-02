use std::fs;
use std::io::{BufRead as _, BufReader, ErrorKind, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::time::Duration;

use crazyagent_win_sandbox::profile::BoundaryProfile;
use crazyagent_win_sandbox::{
    BoundaryError, container_sid, dacl, private, release, release_left, release_run,
};

use super::*;
use crate::folder::Below;
use crate::folder::windows_tests::{Disk, ran, text};

/// Every account of the computer, by the group they are all in.
const EVERY_ACCOUNT: &str = "*S-1-5-32-545";

/// A folder that hands every account of the computer the right to change what is made in it.
fn open_folder() -> tempfile::TempDir {
    let folder = tempfile::tempdir().expect("a folder");
    let change = format!("{EVERY_ACCOUNT}:(OI)(CI)M");
    ran("icacls", &[text(folder.path()), "/grant", &change]);
    folder
}

/// The access list of a file or folder, its inherited marks off, read without judging it.
fn list_of(path: &Path) -> Vec<u8> {
    let above = Below::open(path.parent().expect("a folder")).expect("opened");
    let name = path.file_name().expect("a name");
    let opened = above.unlinked(name.as_encoded_bytes(), 0);
    let opened = opened.expect("opened").expect("there");
    let facts = private::facts(&opened).expect("read");
    private::uninherited(&facts.list.expect("a list")).expect("whole")
}

fn owners(folder: bool) -> Vec<u8> {
    private::list(&private::user_sid().expect("the user"), folder)
}

fn put(file: &Path, words: &str) -> io::Result<()> {
    replace(file, &file.with_extension("next"), |next| {
        next.write_all(words.as_bytes())
    })
}

fn refused<T: std::fmt::Debug>(done: io::Result<T>) -> ErrorKind {
    done.expect_err("refused").kind()
}

/// A junction, or a link to a file, made by Windows' own command.
fn mklink(kind: &[&str], link: &Path, target: &Path) {
    let words = [&["/d", "/c", "mklink"], kind, &[text(link), text(target)]].concat();
    ran("cmd", &words);
}

#[test]
fn a_private_file_is_readable_by_its_owner_only() {
    let top = open_folder();
    let at = |name: &str| top.path().join(name);
    let usual = at("usual");
    fs::write(&usual, "usual").expect("written");
    assert_ne!(list_of(&usual), owners(false), "the folder hands rights on");

    drop(append(&at("added")).expect("made"));
    drop(emptied(&at("emptied")).expect("made"));
    fresh(&at("fresh"), b"words").expect("made");
    put(&at("replaced"), "words").expect("made");
    let names = ["added", "emptied", "fresh", "replaced"];
    for name in names {
        assert_eq!(list_of(&at(name)), owners(false), "{name}");
        read(&at(name)).expect("its owner reads it");
    }

    let more = format!("{EVERY_ACCOUNT}:(OI)(CI)F");
    ran("icacls", &[text(top.path()), "/grant", &more]);
    for name in names {
        assert_eq!(list_of(&at(name)), owners(false), "{name} takes nothing");
    }
}

#[test]
fn a_private_folder_is_its_owners_and_one_others_may_open_is_refused() {
    let top = open_folder();
    let above = top.path().join("above");
    let folder = above.join("records");
    make_folder(&folder).expect("made");
    make_folder(&folder).expect("it is there");
    for made in [&above, &folder] {
        assert_eq!(list_of(made), owners(true));
    }
    let inside = folder.join("made by another program");
    fs::write(&inside, "words").expect("written");
    read(&inside).expect("what is made in it is private too");

    let shared = top.path().join("shared");
    fs::create_dir(&shared).expect("made");
    assert_eq!(refused(make_folder(&shared)), ErrorKind::PermissionDenied);
    fs::write(top.path().join("file"), "words").expect("written");
    let taken = make_folder(&top.path().join("file"));
    assert_eq!(refused(taken), ErrorKind::NotADirectory);
}

#[test]
fn a_replacement_stays_private_and_a_stopped_one_loses_nothing() {
    let top = open_folder();
    let (file, next) = (top.path().join("a.json"), top.path().join("a.next"));
    put(&file, "first").expect("written");
    let reader = opened(&file).expect("opened");
    fs::write(&next, "left by a stop, and open to every account").expect("written");
    let stopped = replace(&file, &next, |next| {
        next.write_all(b"half")?;
        Err(ErrorKind::StorageFull.into())
    });
    assert_eq!(refused(stopped), ErrorKind::StorageFull);
    assert_eq!(read(&file).expect("read"), b"first");
    assert_eq!(list_of(&next), owners(false));

    put(&file, "second").expect("written while another reads the old one");
    drop(reader);
    assert_eq!(read(&file).expect("read"), b"second");
    assert_eq!(list_of(&file), owners(false));
    assert!(!next.exists());

    let read_only = format!("{EVERY_ACCOUNT}:R");
    ran("icacls", &[text(&file), "/grant", &read_only]);
    put(&file, "third").expect("written");
    assert_eq!(list_of(&file), owners(false));
}

#[test]
fn a_file_made_readable_for_another_account_is_found_out() {
    let top = open_folder();
    let file = top.path().join("record");
    fresh(&file, b"words").expect("written");
    ran(
        "icacls",
        &[text(&file), "/grant", &format!("{EVERY_ACCOUNT}:R")],
    );
    for refusal in [opened(&file), append(&file), emptied(&file)] {
        assert_eq!(refused(refusal), ErrorKind::PermissionDenied);
    }
    let seen = unlinked(&file).expect("opened, and not yet judged");
    assert_eq!(refused(check(&seen)), ErrorKind::PermissionDenied);
    assert_eq!(fs::read(&file).expect("read"), b"words", "nothing is lost");
}

/// Requires every call to refuse what stands at a path in a private folder, but for the one that
/// takes its place, and `kept` to stay as it was.
fn never_followed(link: &Path, kept: &Path) {
    let before = fs::read(kept).expect("read");
    for refusal in [opened(link), unlinked(link), append(link), emptied(link)] {
        assert_eq!(refused(refusal), ErrorKind::PermissionDenied);
    }
    assert_eq!(refused(put(link, "words")), ErrorKind::PermissionDenied);
    assert!(fs::symlink_metadata(link).expect("there").is_symlink());
    fresh(link, b"words").expect("written in its place");
    assert_eq!(read(link).expect("read"), b"words");
    assert_eq!(fs::read(kept).expect("read"), before);
}

#[test]
fn a_junction_in_a_private_files_or_folders_place_is_refused() {
    let top = tempfile::tempdir().expect("a folder");
    let (elsewhere, folder) = (top.path().join("elsewhere"), top.path().join("records"));
    make_folder(&elsewhere).expect("made");
    make_folder(&folder).expect("made");
    let kept = elsewhere.join("record");
    fresh(&kept, b"kept").expect("written");
    let link = folder.join("record");
    mklink(&["/J"], &link, &elsewhere);
    never_followed(&link, &kept);

    let around = top.path().join("around");
    mklink(&["/J"], &around, &elsewhere);
    assert_eq!(refused(make_folder(&around)), ErrorKind::NotADirectory);
    let through = around.join("record");
    for refusal in [opened(&through), append(&through), emptied(&through)] {
        assert_eq!(refused(refusal), ErrorKind::NotADirectory);
    }
    assert_eq!(refused(fresh(&through, b"no")), ErrorKind::NotADirectory);
    assert_eq!(refused(put(&through, "no")), ErrorKind::NotADirectory);
    assert_eq!(read(&kept).expect("read"), b"kept");
}

#[test]
fn a_link_in_a_private_files_place_is_refused() {
    let top = tempfile::tempdir().expect("a folder");
    let (kept, link) = (top.path().join("kept"), top.path().join("record"));
    fresh(&kept, b"kept").expect("written");
    mklink(&[], &link, &kept);
    never_followed(&link, &kept);
}

#[test]
fn a_disk_without_access_lists_holds_no_private_file() {
    let images = tempfile::tempdir().expect("a folder");
    let images = fs::canonicalize(images.path()).expect("there");
    let images = PathBuf::from(text(&images).trim_start_matches(r"\\?\"));
    let disk = Disk::new(&images, "exfat", 256);
    let file = disk.root().join("record");
    fs::write(&file, "words").expect("written");
    let folder = disk.root().join("above").join("records");
    let refusals = [
        make_folder(&folder),
        opened(&file).map(drop),
        append(&file).map(drop),
        emptied(&file).map(drop),
        fresh(&file, b"no"),
        put(&file, "no"),
    ];
    for refusal in refusals {
        let refusal = refusal.expect_err("refused");
        assert_eq!(refusal.kind(), ErrorKind::Unsupported);
        assert!(refusal.to_string().contains("local NTFS disk"), "{refusal}");
    }
    assert_eq!(fs::read(&file).expect("read"), b"words");
    assert!(!disk.root().join("above").exists());
    assert!(!disk.root().join("record.next").exists());
}

/// A second ordinary account of this computer, deleted when the row ends in any way.
struct Second(&'static str);

impl Second {
    /// Makes the account and has it run a batch file of a folder, until that says it is done. Rows
    /// run at once, so each has a name of its own, of at most 20 characters, and waits until the
    /// Windows service that starts programs as another account runs.
    fn runs(name: &'static str, folder: &Path, batch: &Path) -> Self {
        let second = Self(name);
        second.delete();
        let script = format!(
            "$ErrorActionPreference = 'Stop'; \
             Start-Service seclogon -ErrorAction SilentlyContinue; \
             (Get-Service seclogon).WaitForStatus('Running', '00:00:30'); \
             $word = ConvertTo-SecureString ([guid]::NewGuid().ToString('N') + 'aA1!') -AsPlainText -Force; \
             New-LocalUser -Name {name} -Password $word | Out-Null; \
             Add-LocalGroupMember -SID 'S-1-5-32-545' -Member {name}; \
             $who = New-Object System.Management.Automation.PSCredential(\"$env:COMPUTERNAME\\{name}\", $word); \
             Start-Process -FilePath \"$env:SystemRoot\\System32\\cmd.exe\" -ArgumentList '/d /c {batch}' \
             -WorkingDirectory '{folder}' -Credential $who; \
             foreach ($turn in 1..90) {{ if (Test-Path '{folder}\\done.txt') {{ break }}; Start-Sleep -Seconds 1 }}",
            batch = text(batch),
            folder = text(folder),
        );
        let done = Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", &script])
            .env_remove("PSModulePath")
            .output()
            .expect("powershell runs");
        assert!(done.status.success(), "{done:?}");
        second
    }

    fn delete(&self) {
        let mut net = Command::new("net");
        let _ = net.args(["user", self.0, "/delete"]).output();
    }
}

impl Drop for Second {
    fn drop(&mut self) {
        self.delete();
    }
}

#[test]
fn a_second_account_of_the_computer_cannot_read_a_private_file() {
    let drive = std::env::var("SystemDrive").expect("a drive");
    let mut named = tempfile::Builder::new();
    let top = named.prefix("crazyagent-row").tempdir_in(drive + "\\");
    let top = top.expect("a folder");
    let change = format!("{EVERY_ACCOUNT}:(OI)(CI)M");
    ran("icacls", &[text(top.path()), "/grant", &change]);
    let at = |name: &str| top.path().join(name);
    fs::write(at("shared.txt"), "words for everybody").expect("written");
    fresh(&at("private.txt"), b"words for the owner").expect("written");
    make_folder(&at("records")).expect("made");
    fs::write(at(r"records\inner.txt"), "words for the owner").expect("written");
    let batch = at("asks.cmd");
    let asks = [
        "@echo off",
        "whoami > said.txt 2>&1",
        "type shared.txt >> said.txt 2>&1",
        "type private.txt >> said.txt 2>&1",
        r"type records\inner.txt >> said.txt 2>&1",
        "echo more>> private.txt",
        "del /f /q private.txt >> said.txt 2>&1",
        "echo done > done.txt",
        "",
    ];
    fs::write(&batch, asks.join("\r\n")).expect("written");

    let name = "crazyagent-files";
    let second = Second::runs(name, top.path(), &batch);
    assert!(at("done.txt").exists(), "the account did not end");
    let said = String::from_utf8_lossy(&fs::read(at("said.txt")).expect("read")).into_owned();
    assert!(said.contains(name), "{said}");
    assert!(said.contains("words for everybody"), "{said}");
    assert!(!said.contains("words for the owner"), "{said}");
    let kept = read(&at("private.txt")).expect("its owner reads it");
    assert_eq!(kept, b"words for the owner");
    drop(second);
    let asked = Command::new("net").args(["user", name]).output();
    assert!(!asked.expect("net runs").status.success(), "it is deleted");
}

/// Another build of the helper, for rows run from a copy of the test program.
const OTHER_HELPER: &str = "CRAZYAGENT_TEST_HELPER";

/// A new folder with an agent's home in it.
fn home() -> (tempfile::TempDir, PathBuf) {
    let top = tempfile::tempdir().expect("a folder");
    let home = top.path().join("home");
    make_home(&home).expect("made");
    (top, home)
}

/// A container's SID as `icacls` takes one.
fn named(container: &str) -> String {
    let sid = container_sid(container).expect("a container");
    let (parts, _) = sid[8..].as_chunks::<4>();
    let parts = parts.iter().map(|part| u32::from_le_bytes(*part));
    let parts: Vec<String> = parts.map(|part| part.to_string()).collect();
    format!("*S-1-15-{}", parts.join("-"))
}

/// Hands a container the rights a run has on its home, as the helper does.
fn hand_to(home: &Path, container: &str) {
    let change = format!("{}:(OI)(CI)(M)", named(container));
    ran("icacls", &[text(home), "/grant", &change]);
}

/// Whether a file of a home passes the check for one, at this moment. Inputs: the home, the file's
/// way below it and the container that may be there.
fn checked(home: &Path, below: &str, container: &str) -> io::Result<()> {
    let home = Below::open(home).expect("opened");
    let file = home.unlinked(below.as_bytes(), 0).expect("opened");
    let agent = container_sid(container).expect("a container");
    home.check_in_home(below.as_bytes(), &file.expect("there"), Some(&agent))
}

/// Whether a list has an entry for a container.
fn names(file: &Path, container: &str) -> bool {
    let sid = container_sid(container).expect("a container");
    let list = list_of(file);
    let entries = dacl::entries(&list).expect("whole");
    entries.iter().any(|entry| entry.sid == sid)
}

const FILES: [&str; 2] = ["sign-in", "skills/one/SKILL.md"];

#[test]
fn a_file_of_a_home_follows_the_homes_list_through_a_run() {
    const AGENT: &str = "crazyagent.test.files.list";
    let (_top, home) = home();
    fs::create_dir_all(home.join("skills/one")).expect("made");
    let write = || {
        for file in FILES {
            fresh_in_home(&home, &home.join(file), b"words").expect(file);
        }
    };
    let all = |held: bool| {
        for file in FILES {
            checked(&home, file, AGENT).expect(file);
            assert_eq!(names(&home.join(file), AGENT), held, "{file}");
            assert_eq!(list_of(&home.join(file)) == owners(false), !held, "{file}");
        }
    };
    assert_eq!(list_of(&home), owners(true));
    write();
    all(false);
    hand_to(&home, AGENT);
    all(true);
    for file in FILES {
        fresh_in_running_home(&home, AGENT, &home.join(file), b"more").expect(file);
    }
    all(true);
    ran("icacls", &[text(&home), "/remove", &named(AGENT)]);
    all(false);
    assert_eq!(list_of(&home), owners(true));
}

#[test]
fn a_home_others_have_rights_to_takes_no_file() {
    let agents = ["crazyagent.test.files.a", "crazyagent.test.files.b"];
    let everybody = format!("{EVERY_ACCOUNT}:(OI)(CI)(RX)");
    let programs = "*S-1-15-2-1:(OI)(CI)(RX)".to_owned();
    let second = format!("{}:(OI)(CI)(RX)", named(agents[1]));
    for change in [everybody, programs, second] {
        let (_top, home) = home();
        hand_to(&home, agents[0]);
        let file = home.join("sign-in");
        fresh_in_running_home(&home, agents[0], &file, b"words").expect("one agent only");
        ran("icacls", &[text(&home), "/grant", &change]);
        let again = fresh_in_running_home(&home, agents[0], &file, b"more");
        assert_eq!(refused(again), ErrorKind::PermissionDenied, "{change}");
        assert_eq!(fs::read(&file).expect("read"), b"words", "{change}");
        let other = home.join("other");
        fresh_in_running_home(&home, agents[0], &other, b"no").expect_err("refused");
        assert!(!other.exists(), "{change}");
    }

    let (top, _) = home();
    let usual = top.path().join("usual");
    fs::create_dir(&usual).expect("made");
    let taken = fresh_in_home(&usual, &usual.join("sign-in"), b"no");
    assert_eq!(refused(taken), ErrorKind::PermissionDenied);
    assert!(!usual.join("sign-in").exists());

    let (_top, open) = home();
    ran("icacls", &[text(&open), "/inheritance:e"]);
    let taken = fresh_in_home(&open, &open.join("sign-in"), b"no");
    assert_eq!(refused(taken), ErrorKind::PermissionDenied);
}

/// A home that carries the container of another agent, and no other one, is as wrong as one with two:
/// before the start of its own agent and while that runs.
#[test]
fn a_home_another_agents_container_is_on_takes_no_file() {
    let [own, other] = ["crazyagent.test.files.own", "crazyagent.test.files.other"];
    let (_top, home) = home();
    let file = home.join("sign-in");
    fresh_in_home(&home, &file, b"words").expect("no agent is there");
    fresh_in_running_home(&home, own, &file, b"words").expect("its start has not reached it");
    hand_to(&home, other);
    let next = home.join("next");
    for refusal in [
        fresh_in_home(&home, &file, b"no"),
        fresh_in_running_home(&home, own, &file, b"no"),
        new_file_in_home(&home, &next).map(drop),
        make_folder_in_home(&home, &next),
    ] {
        assert_eq!(refused(refusal), ErrorKind::PermissionDenied);
    }
    assert_eq!(fs::read(&file).expect("read"), b"words");
    assert!(!next.exists());
    fresh_in_running_home(&home, other, &file, b"theirs").expect("the agent that is there");

    let unnamed = fresh_in_running_home(&home, "no container", &file, b"no");
    assert_eq!(refused(unnamed), ErrorKind::InvalidInput);
    assert_eq!(fs::read(&file).expect("read"), b"theirs");
}

/// A write while another program changes lists waits, and the file then has what that change gave
/// the home.
#[test]
fn a_write_in_a_running_home_waits_for_a_start_that_sets_its_list() {
    const AGENT: &str = "crazyagent.test.files.turn";
    let (_top, home) = home();
    let file = home.join("sign-in");
    std::thread::scope(|scope| {
        let (asks, asked) = std::sync::mpsc::channel();
        let written = private::between_changes(Duration::from_secs(60), || {
            let (home, file) = (&home, &file);
            let written = scope.spawn(move || {
                asks.send(()).expect("heard");
                fresh_in_running_home(home, AGENT, file, b"words")
            });
            asked.recv().expect("the write begins");
            hand_to(home, AGENT);
            assert!(!written.is_finished() && !file.exists());
            Ok(written)
        });
        let written = written.expect("the turn").join().expect("no panic");
        written.expect("written after the turn");
    });
    checked(&home, "sign-in", AGENT).expect("its list");
    assert!(names(&file, AGENT));
}

/// Files written into a full home one after another while its agent starts all have the agent's
/// entry, whichever part of the home the start had reached.
#[test]
fn a_file_written_while_its_agent_starts_is_the_agents_too() {
    let user = std::env::var_os("USERPROFILE").expect("a user");
    let top = tempfile::tempdir_in(user).expect("a folder");
    let agent = Boxed::new(top.path(), "starts");
    for number in 0..3000 {
        fs::write(agent.home.join(format!("kept-{number}")), "words").expect("written");
    }
    let mut helper = agent.says("echo in").spawn().expect("the helper runs");
    let mut written = Vec::new();
    loop {
        let name = format!("new-{}", written.len());
        let file = agent.home.join(&name);
        fresh_in_running_home(&agent.home, &agent.container, &file, b"words").expect(&name);
        written.push(name);
        if helper.try_wait().expect("asked").is_some() {
            break;
        }
    }
    assert!(helper.wait().expect("ended").success());
    for name in &written {
        checked(&agent.home, name, &agent.container).expect(name);
        assert!(names(&agent.home.join(name), &agent.container), "{name}");
    }
    release(&agent.profile, &agent.container).expect("released");
}

/// A file that fails the check after its list is set is deleted, also when a program of the agent
/// marked it read-only in between.
#[test]
fn a_refused_file_goes_when_it_was_marked_read_only() {
    use std::os::windows::fs::OpenOptionsExt as _;
    const CHANGE_LIST_AND_DELETE: u32 = 0x0004_0000 | 0x0002_0000 | 0x0001_0000 | 0x0080;
    let (_top, home) = home();
    fs::create_dir_all(home.join("skills/one")).expect("made");
    let own = format!("{EVERY_ACCOUNT}:(OI)(CI)(RX)");
    ran("icacls", &[text(&home.join("skills")), "/grant", &own]);
    let file = home.join(FILES[1]);
    fs::write(&file, "").expect("written");
    let mut marks = fs::metadata(&file).expect("there").permissions();
    marks.set_readonly(true);
    fs::set_permissions(&file, marks).expect("marked");

    let held = Below::open(&home).expect("opened");
    let passed = held.check_home(None).expect("a home");
    let mut asks = fs::OpenOptions::new();
    let opened = asks.access_mode(CHANGE_LIST_AND_DELETE).open(&file);
    let opened = opened.expect("opened");
    let taken = held.hand_down(&passed, FILES[1].as_bytes(), &opened, None);
    assert_eq!(refused(taken), ErrorKind::PermissionDenied);
    drop(opened);
    assert!(!file.exists());
}

#[test]
fn a_folder_of_a_home_with_rights_of_its_own_takes_no_file() {
    let everybody = format!("{EVERY_ACCOUNT}:(OI)(CI)(RX)");
    for change in [&["/grant", everybody.as_str()][..], &["/inheritance:d"]] {
        let (_top, home) = home();
        fs::create_dir_all(home.join("skills/one")).expect("made");
        let folder = home.join("skills");
        ran("icacls", &[&[text(&folder)], change].concat());
        let file = home.join(FILES[1]);
        let taken = fresh_in_home(&home, &file, b"no");
        assert_eq!(refused(taken), ErrorKind::PermissionDenied, "{change:?}");
        assert!(!file.exists(), "{change:?}");
        fresh_in_home(&home, &home.join("sign-in"), b"words").expect("beside it");
    }
}

#[test]
fn a_junction_in_a_home_is_not_followed() {
    let (top, home) = home();
    let elsewhere = top.path().join("elsewhere");
    make_home(&elsewhere).expect("made");
    ran(
        "cmd",
        &[
            "/d",
            "/c",
            "mklink",
            "/J",
            text(&home.join("skills")),
            text(&elsewhere),
        ],
    );
    let taken = fresh_in_home(&home, &home.join("skills/SKILL.md"), b"no");
    taken.expect_err("refused");
    assert_eq!(fs::read_dir(&elsewhere).expect("listed").count(), 0);
}

/// An agent's folders and its box, started by the helper as the host starts one.
struct Boxed {
    project: PathBuf,
    home: PathBuf,
    profile: PathBuf,
    container: String,
    grants: PathBuf,
}

impl Boxed {
    fn new(top: &Path, name: &str) -> Self {
        let root = top.join(name);
        let [project, tmp, grants] = ["project", "tmp", "grants"].map(|name| root.join(name));
        for folder in [&project, &tmp, &grants] {
            fs::create_dir_all(folder).expect("made");
        }
        let home = root.join("home");
        make_home(&home).expect("made");
        let container = format!("crazyagent.test.files.{name}");
        let words = BoundaryProfile {
            container: container.clone(),
            capabilities: Vec::new(),
            read_roots: Vec::new(),
            opened: Vec::new(),
            write_roots: [&project, &home, &tmp]
                .map(|path| text(path).to_owned())
                .to_vec(),
            guarded: Vec::new(),
            active_processes: 32,
            grants: text(&grants).to_owned(),
            project: None,
        };
        let profile = root.join("agent.profile");
        fs::write(&profile, words.encode().expect("a profile")).expect("written");
        Self {
            project,
            home,
            profile,
            container,
            grants,
        }
    }

    /// The files the helper keeps about its agents, by name.
    fn records(&self) -> Vec<String> {
        let kept = fs::read_dir(&self.grants).expect("listed");
        let names = kept.map(|item| item.expect("read").file_name().into_string());
        let mut names: Vec<String> = names.map(|name| name.expect("a name")).collect();
        names.retain(|name| name.starts_with("container-"));
        names.sort();
        names
    }

    /// The helper's command that has the box run a line of the Windows command shell.
    fn says(&self, line: &str) -> Command {
        let tests = std::env::current_exe().expect("this program");
        let beside = tests.parent().and_then(Path::parent).expect("a folder");
        let beside = beside.join("crazyagent-win-boundary.exe");
        let helper = std::env::var_os(OTHER_HELPER).map_or(beside, PathBuf::from);
        assert!(
            helper.is_file(),
            "build crazyagent-win-boundary first: {helper:?}"
        );
        let shell = std::env::var("SystemRoot").expect("Windows") + r"\System32\cmd.exe";
        let mut command = Command::new(helper);
        command
            .arg("--profile")
            .arg(&self.profile)
            .args(["--", &shell, "/d", "/q", "/c", line])
            .current_dir(&self.project)
            .stdin(Stdio::null());
        command
    }

    /// What this agent's box reads of a file, none when Windows refuses it.
    fn reads(&self, file: &Path) -> Option<String> {
        let done = self.says(&format!("type {}", text(file))).output();
        let done = done.expect("the helper runs");
        let said = String::from_utf8_lossy(&done.stdout).into_owned();
        if done.status.success() {
            return Some(said.trim().to_owned());
        }
        let why = String::from_utf8_lossy(&done.stderr);
        assert!(why.contains("Access is denied."), "{done:?}");
        assert_eq!(said.trim(), "");
        None
    }
}

/// A box that reads a file each time it is told to.
struct Reader {
    helper: Child,
    said: BufReader<ChildStdout>,
}

impl Reader {
    fn new(agent: &Boxed, file: &Path) -> Self {
        let file = text(file);
        let line = format!("echo in& set /p x=& type {file}& set /p x=& type {file}");
        let mut command = agent.says(&line);
        let started = command.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn();
        let mut helper = started.expect("the helper runs");
        let said = BufReader::new(helper.stdout.take().expect("its words"));
        let mut reader = Self { helper, said };
        assert_eq!(reader.line(), "in", "the agent runs");
        reader
    }

    fn line(&mut self) -> String {
        let mut line = String::new();
        self.said.read_line(&mut line).expect("read");
        line.trim().to_owned()
    }

    fn reads(&mut self) -> String {
        let input = self.helper.stdin.as_mut().expect("its input");
        input.write_all(b"go\r\n").expect("told");
        self.line()
    }
}

/// The whole life of a sign-in copy, through the helper itself: written before the start, read by
/// the agent, replaced in the middle of the run and read again, never read by another agent, and
/// its owner's alone after the release.
#[test]
fn only_the_agents_own_box_reads_a_file_of_its_home_and_only_during_the_run() {
    let user = std::env::var_os("USERPROFILE").expect("a user");
    let top = tempfile::tempdir_in(user).expect("a folder");
    let [mine, other] = ["mine", "other"].map(|name| Boxed::new(top.path(), name));
    fs::create_dir_all(mine.home.join("skills/one")).expect("made");
    let [sign_in, skill] = FILES.map(|file| mine.home.join(file));
    let skill = PathBuf::from(text(&skill).replace('/', r"\"));
    fresh_in_home(&mine.home, &sign_in, b"the first\r\n").expect("written");
    fresh_in_home(&mine.home, &skill, b"the skill\r\n").expect("written");
    let others = other.home.join("sign-in");
    fresh_in_home(&other.home, &others, b"the other\r\n").expect("written");
    let shut_out = || {
        assert_eq!(other.reads(&others).as_deref(), Some("the other"));
        for file in [&sign_in, &skill] {
            assert_eq!(other.reads(file), None, "{file:?}");
        }
    };
    shut_out();
    assert_eq!(list_of(&sign_in), owners(false));

    let mut reader = Reader::new(&mine, &sign_in);
    assert_eq!(reader.reads(), "the first");
    assert_eq!(mine.reads(&skill).as_deref(), Some("the skill"));
    shut_out();
    let second = b"the second\r\n";
    fresh_in_running_home(&mine.home, &mine.container, &sign_in, second).expect("replaced");
    assert_eq!(reader.reads(), "the second");
    shut_out();
    for file in FILES {
        checked(&mine.home, file, &mine.container).expect(file);
        assert!(names(&mine.home.join(file), &mine.container), "{file}");
        assert!(!names(&mine.home.join(file), &other.container), "{file}");
    }
    assert!(reader.helper.wait().expect("ended").success());

    release(&mine.profile, &mine.container).expect("released");
    for file in [&sign_in, &skill] {
        assert_eq!(list_of(file), owners(false), "{file:?}");
    }
    assert_eq!(list_of(&mine.home), owners(true));
    shut_out();
    release(&other.profile, &other.container).expect("released");
}

/// The agent tries to put a junction in place of its home, which stays the folder it is. Then the
/// owner's account puts one there, and a folder symlink where it may make one, to a folder the box
/// cannot write that has a sign-in of its own. Neither a new copy nor taking the copy away reaches
/// that one.
#[test]
fn a_sign_in_below_a_home_that_became_a_link_is_neither_written_nor_removed() {
    let user = std::env::var_os("USERPROFILE").expect("a user");
    let top = tempfile::tempdir_in(user).expect("a folder");
    let agent = Boxed::new(top.path(), "linked");
    let sign_in = agent.home.join("auth.json");
    fresh_in_home(&agent.home, &sign_in, b"the copy\r\n").expect("written");
    let elsewhere = top.path().join("elsewhere");
    make_home(&elsewhere).expect("made");
    let target = elsewhere.join("auth.json");
    fresh_in_home(&elsewhere, &target, b"the owner's\r\n").expect("written");
    let before = (list_of(&target), list_of(&elsewhere));

    let (home, to) = (text(&agent.home), text(&elsewhere));
    let line = format!("rd /s /q {home} & mklink /J {home} {to} & echo over");
    let tried = agent.says(&line).output().expect("the helper runs");
    let said = String::from_utf8_lossy(&tried.stdout);
    assert!(said.contains("over"), "{tried:?}");
    let still = fs::symlink_metadata(&agent.home).expect("there");
    assert!(still.is_dir() && !still.is_symlink(), "{tried:?}");

    let second = || {
        let bytes = b"the second\r\n";
        fresh_in_running_home(&agent.home, &agent.container, &sign_in, bytes)
    };
    second().expect("the home of the agent is written");
    remove_in_home(&agent.home, &sign_in).expect("the copy goes");
    assert!(!sign_in.exists());

    for kind in ["/J", "/D"] {
        fs::remove_dir(&agent.home).expect("it is empty");
        let words = ["/d", "/c", "mklink", kind, home, to];
        let made = Command::new("cmd").args(words).output().expect("it runs");
        if !made.status.success() {
            assert_eq!(kind, "/D", "{made:?}");
            let mut log = std::io::stderr();
            writeln!(log, "no folder symlink for this account: {made:?}").expect("said");
            continue;
        }
        assert!(sign_in.exists(), "the link leads to the owner's sign-in");
        assert_eq!(refused(second()), ErrorKind::NotADirectory, "{kind}");
        let removed = refused(remove_in_home(&agent.home, &sign_in));
        assert_eq!(removed, ErrorKind::NotADirectory, "{kind}");
        assert_eq!(fs::read(&target).expect("there"), b"the owner's\r\n");
        assert_eq!((list_of(&target), list_of(&elsewhere)), before, "{kind}");
    }
    release(&agent.profile, &agent.container).expect("released");
    assert_eq!((list_of(&target), list_of(&elsewhere)), before);
}

/// How long a row gives a release for the turns of the rows beside it.
const LONG: Duration = Duration::from_secs(60);

/// A release while the agent runs is refused and takes nothing off; after the end it takes all of it
/// and leaves no file of the agent; a start right after one grants the home again.
#[test]
fn a_release_waits_for_the_end_of_the_run_and_a_start_after_it_grants_again() {
    let user = std::env::var_os("USERPROFILE").expect("a user");
    let top = tempfile::tempdir_in(user).expect("a folder");
    let agent = Boxed::new(top.path(), "ends");
    let sign_in = agent.home.join("sign-in");
    fresh_in_home(&agent.home, &sign_in, b"words\r\n").expect("written");
    for _ in 0..2 {
        let mut reader = Reader::new(&agent, &sign_in);
        let refused = release_run(&agent.profile, LONG);
        assert!(
            matches!(refused, Err(BoundaryError::Running)),
            "{refused:?}"
        );
        assert_eq!(release_left(&agent.grants, LONG).expect("looked").len(), 0);
        assert!(names(&agent.home, &agent.container), "the agent runs on");
        assert_eq!(reader.reads(), "words");
        assert_eq!(reader.reads(), "words");
        assert!(reader.helper.wait().expect("ended").success());
        assert!(names(&agent.home, &agent.container));

        release_run(&agent.profile, LONG).expect("released");
        assert_eq!(list_of(&agent.home), owners(true));
        assert_eq!(list_of(&sign_in), owners(false));
        assert!(!names(&agent.project, &agent.container));
        assert_eq!(agent.records(), Vec::<String>::new());
    }
    release_run(&agent.profile, LONG).expect("nothing is left to take off");
}

/// A release that meets a start of the same agent leaves the agent its rights or is refused, and one
/// after the end still takes them off.
#[test]
fn a_release_beside_a_start_never_leaves_a_running_agent_without_its_home() {
    let user = std::env::var_os("USERPROFILE").expect("a user");
    let top = tempfile::tempdir_in(user).expect("a folder");
    let agent = Boxed::new(top.path(), "beside");
    let sign_in = agent.home.join("sign-in");
    fresh_in_home(&agent.home, &sign_in, b"words\r\n").expect("written");
    assert_eq!(agent.reads(&sign_in).as_deref(), Some("words"));
    for _ in 0..4 {
        std::thread::scope(|scope| {
            let started = scope.spawn(|| agent.reads(&sign_in));
            while !started.is_finished() {
                let released = release_run(&agent.profile, LONG);
                let refused = matches!(released, Err(BoundaryError::Running));
                assert!(released.is_ok() || refused, "{released:?}");
            }
            assert_eq!(started.join().expect("no panic").as_deref(), Some("words"));
        });
    }
    release_run(&agent.profile, LONG).expect("released");
    assert_eq!(list_of(&agent.home), owners(true));
}

/// What a run left that nobody released is found by the record alone, also when its profile is gone,
/// and a release that cannot be done keeps the record for the next one.
#[test]
fn a_run_nobody_released_is_released_from_its_record() {
    let user = std::env::var_os("USERPROFILE").expect("a user");
    let top = tempfile::tempdir_in(user).expect("a folder");
    let agent = Boxed::new(top.path(), "left");
    let sign_in = agent.home.join("sign-in");
    fresh_in_home(&agent.home, &sign_in, b"words\r\n").expect("written");
    assert_eq!(agent.reads(&sign_in).as_deref(), Some("words"));
    fs::remove_file(&agent.profile).expect("removed");

    let late = private::between_changes(LONG, || Ok(release_left(&agent.grants, Duration::ZERO)));
    assert_eq!(late.expect("the turn").expect("looked").len(), 1);
    assert!(names(&agent.home, &agent.container));
    assert!(!agent.records().is_empty());

    assert_eq!(release_left(&agent.grants, LONG).expect("looked").len(), 0);
    assert_eq!(list_of(&agent.home), owners(true));
    assert_eq!(agent.records(), Vec::<String>::new());
}

#[test]
fn a_second_account_of_the_computer_cannot_read_a_file_of_a_home_during_a_run() {
    const AGENT: &str = "crazyagent.test.files.account";
    let drive = std::env::var("SystemDrive").expect("a drive") + "\\";
    let mut named = tempfile::Builder::new();
    let top = named.prefix("crazyagent-row").tempdir_in(drive);
    let top = top.expect("a folder");
    let change = format!("{EVERY_ACCOUNT}:(OI)(CI)M");
    ran("icacls", &[text(top.path()), "/grant", &change]);
    let at = |name: &str| top.path().join(name);
    fs::write(at("shared.txt"), "words for everybody").expect("written");
    let home = at("home");
    make_home(&home).expect("made");
    fresh_in_home(&home, &home.join("before"), b"words for the agent").expect("written");
    hand_to(&home, AGENT);
    let after = home.join("after");
    fresh_in_running_home(&home, AGENT, &after, b"words for the agent").expect("written");
    let asks = [
        "@echo off",
        "whoami > said.txt 2>&1",
        "type shared.txt >> said.txt 2>&1",
        r"type home\before >> said.txt 2>&1",
        r"type home\after >> said.txt 2>&1",
        "echo done > done.txt",
        "",
    ];
    let batch = at("asks.cmd");
    fs::write(&batch, asks.join("\r\n")).expect("written");

    let name = "crazyagent-home";
    let _second = Second::runs(name, top.path(), &batch);
    assert!(at("done.txt").exists(), "the account did not end");
    let said = String::from_utf8_lossy(&fs::read(at("said.txt")).expect("read")).into_owned();
    assert!(said.contains(name), "{said}");
    assert!(said.contains("words for everybody"), "{said}");
    assert!(!said.contains("words for the agent"), "{said}");
    for file in ["before", "after"] {
        checked(&home, file, AGENT).expect(file);
        assert!(names(&home.join(file), AGENT), "{file}");
    }
}
