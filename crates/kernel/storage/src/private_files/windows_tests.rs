use std::fs;
use std::io::{ErrorKind, Write as _};
use std::path::{Path, PathBuf};
use std::process::Command;

use crazyagent_win_sandbox::private;

use super::*;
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
    let above = crate::folder::Below::open(path.parent().expect("a folder")).expect("opened");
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
struct Second;

impl Second {
    const NAME: &str = "crazyagent-files";

    /// Makes the account and has it run a batch file of a folder, until that says it is done.
    fn runs(folder: &Path, batch: &Path) -> Self {
        Self::delete();
        let second = Self;
        let script = format!(
            "$ErrorActionPreference = 'Stop'; \
             $word = ConvertTo-SecureString ([guid]::NewGuid().ToString('N') + 'aA1!') -AsPlainText -Force; \
             New-LocalUser -Name {name} -Password $word | Out-Null; \
             Add-LocalGroupMember -SID 'S-1-5-32-545' -Member {name}; \
             $who = New-Object System.Management.Automation.PSCredential(\"$env:COMPUTERNAME\\{name}\", $word); \
             Start-Process -FilePath \"$env:SystemRoot\\System32\\cmd.exe\" -ArgumentList '/d /c {batch}' \
             -WorkingDirectory '{folder}' -Credential $who; \
             foreach ($turn in 1..90) {{ if (Test-Path '{folder}\\done.txt') {{ break }}; Start-Sleep -Seconds 1 }}",
            name = Self::NAME,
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

    fn delete() {
        let mut net = Command::new("net");
        let _ = net.args(["user", Self::NAME, "/delete"]).output();
    }
}

impl Drop for Second {
    fn drop(&mut self) {
        Self::delete();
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

    let second = Second::runs(top.path(), &batch);
    assert!(at("done.txt").exists(), "the account did not end");
    let said = String::from_utf8_lossy(&fs::read(at("said.txt")).expect("read")).into_owned();
    assert!(said.contains(Second::NAME), "{said}");
    assert!(said.contains("words for everybody"), "{said}");
    assert!(!said.contains("words for the owner"), "{said}");
    let kept = read(&at("private.txt")).expect("its owner reads it");
    assert_eq!(kept, b"words for the owner");
    drop(second);
    let asked = Command::new("net").args(["user", Second::NAME]).output();
    assert!(!asked.expect("net runs").status.success(), "it is deleted");
}
