#![cfg(windows)]

use crazyagent_win_sandbox::dacl;
use crazyagent_win_sandbox::private::{
    self, Kind, create_at, create_folder_at, has_named_stream, names, open_at, set_basic, stat,
};
use std::ffi::OsString;
use std::fs::File;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_OFFLINE,
    FILE_ATTRIBUTE_READONLY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_GENERIC_READ, FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE,
    FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_TRAVERSE, FILE_WRITE_ATTRIBUTES, READ_CONTROL,
    SetFileAttributesW,
};
use windows_sys::Win32::System::SystemServices::IO_REPARSE_TAG_MOUNT_POINT;

/// A fresh temp folder and its canonical path. Output: the folder, kept alive by the
/// caller, and the path.
fn base() -> (tempfile::TempDir, PathBuf) {
    let temp = tempfile::tempdir().unwrap();
    let path = std::fs::canonicalize(temp.path()).unwrap();
    (temp, path)
}

/// Opens a folder by its path the way a caller holds one, listing and traversal allowed
/// and every share mode given. Input: the folder. Output: the handle.
fn held(folder: &Path) -> File {
    std::fs::OpenOptions::new()
        .access_mode(FILE_LIST_DIRECTORY | FILE_TRAVERSE | FILE_READ_ATTRIBUTES | READ_CONTROL)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(folder)
        .unwrap()
}

/// Unwraps a result after asserting it carries no error, so a failed call names its error
/// kind. Input: the result. Output: its value.
fn ok<T>(result: io::Result<T>) -> T {
    assert_eq!(result.as_ref().err().map(io::Error::kind), None);
    result.unwrap()
}

/// The error kind of a result, none for a success. Input: the result. Output: the kind.
fn kind<T>(result: io::Result<T>) -> Option<io::ErrorKind> {
    result.err().map(|error| error.kind())
}

#[test]
fn open_at_opens_a_junction_itself_never_its_target() {
    let (_temp, base) = base();
    std::fs::create_dir(base.join("target")).unwrap();
    let made = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(base.join("j"))
        .arg(base.join("target"))
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .unwrap();
    assert!(made.success());
    let root = held(&base);
    let junction = ok(open_at(
        &root,
        "j".as_ref(),
        FILE_READ_ATTRIBUTES,
        Kind::Any,
    ));
    let target = ok(open_at(
        &root,
        "target".as_ref(),
        FILE_READ_ATTRIBUTES,
        Kind::Folder,
    ));
    let (seen, real) = (ok(stat(&junction)), ok(stat(&target)));
    assert_eq!(seen.reparse_tag, IO_REPARSE_TAG_MOUNT_POINT);
    assert_ne!(seen.id, real.id);
}

#[test]
fn open_at_refuses_a_name_that_is_not_one_plain_segment() {
    let (_temp, base) = base();
    let root = held(&base);
    let long = "a".repeat(256);
    for name in ["", ".", "..", "a\\b", "a/b", "f:s", "a\0b", long.as_str()] {
        assert_eq!(
            kind(open_at(
                &root,
                OsString::from(name).as_os_str(),
                FILE_READ_ATTRIBUTES,
                Kind::Any
            )),
            Some(io::ErrorKind::InvalidInput),
            "{name:?}"
        );
    }
}

#[test]
fn stat_id_follows_the_object_not_the_name() {
    let (_temp, base) = base();
    std::fs::write(base.join("f.txt"), "first").unwrap();
    let root = held(&base);
    let first = ok(open_at(
        &root,
        "f.txt".as_ref(),
        FILE_READ_ATTRIBUTES,
        Kind::NotFolder,
    ));
    let seen = ok(stat(&first));
    let by_path = File::open(base.join("f.txt")).unwrap();
    let (volume, id) = private::identity(&by_path).unwrap();
    assert_eq!(seen.volume, volume);
    assert_eq!(seen.id[..8], id.to_le_bytes());
    assert!(seen.id[8..].iter().all(|byte| *byte == 0));
    drop((first, by_path));
    std::fs::rename(base.join("f.txt"), base.join("away.txt")).unwrap();
    std::fs::write(base.join("f.txt"), "other").unwrap();
    let again = ok(open_at(
        &root,
        "f.txt".as_ref(),
        FILE_READ_ATTRIBUTES,
        Kind::NotFolder,
    ));
    assert_ne!(ok(stat(&again)).id, seen.id);
}

#[test]
fn create_at_never_replaces_an_existing_name() {
    let (_temp, base) = base();
    std::fs::write(base.join("f.txt"), "old").unwrap();
    let root = held(&base);
    assert_eq!(
        kind(create_at(&root, "f.txt".as_ref(), Kind::NotFolder)),
        Some(io::ErrorKind::AlreadyExists)
    );
    assert_eq!(std::fs::read_to_string(base.join("f.txt")).unwrap(), "old");
}

#[test]
fn create_at_takes_the_folder_acl_not_a_source_acl() {
    const USERS: [u8; 16] = [1, 2, 0, 0, 0, 0, 0, 5, 32, 0, 0, 0, 33, 2, 0, 0];
    let (_temp, base) = base();
    std::fs::write(base.join("source.txt"), "source").unwrap();
    let granted = std::process::Command::new("icacls")
        .arg(base.join("source.txt"))
        .args(["/grant", "*S-1-5-32-545:(R)"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .unwrap();
    assert!(granted.success());
    std::fs::write(base.join("sibling.txt"), "").unwrap();
    let root = held(&base);
    drop(ok(create_at(&root, "new.txt".as_ref(), Kind::NotFolder)));
    let list = |name: &str| {
        let opened = ok(open_at(
            &root,
            name.as_ref(),
            READ_CONTROL | FILE_READ_ATTRIBUTES,
            Kind::NotFolder,
        ));
        let facts = private::facts(&opened).unwrap();
        assert!(dacl::trusted_owner(
            &facts.owner,
            &private::user_sid().unwrap()
        ));
        facts.list.expect("a file has an access list")
    };
    let (made, sibling, source) = (list("new.txt"), list("sibling.txt"), list("source.txt"));
    assert_eq!(
        dacl::entries(&made).unwrap(),
        dacl::entries(&sibling).unwrap()
    );
    let grants_users = |acl: &[u8]| {
        dacl::entries(acl)
            .unwrap()
            .iter()
            .any(|entry| entry.allows && entry.sid == USERS)
    };
    assert!(grants_users(&source));
    assert!(!grants_users(&made));
}

#[test]
fn create_folder_at_makes_a_folder_with_only_the_list_it_is_given() {
    const AUTHENTICATED_USERS: [u8; 12] = [1, 1, 0, 0, 0, 0, 0, 5, 11, 0, 0, 0];
    const USERS: [u8; 16] = [1, 2, 0, 0, 0, 0, 0, 5, 32, 0, 0, 0, 33, 2, 0, 0];
    const FULL: u32 = 0x001f_01ff;
    const INHERITABLE: u8 = 0x03;
    const INHERITED: u8 = 0x10;
    let (_temp, base) = base();
    let icacls = |folder: &Path, args: [&str; 2]| {
        let ran = std::process::Command::new("icacls")
            .arg(folder)
            .args(args)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(ran.success());
    };
    icacls(&base, ["/grant", "*S-1-5-11:(OI)(CI)M"]);
    let root = held(&base);
    let list = |opened: &File| {
        let facts = private::facts(opened).unwrap();
        facts.list.expect("the entry has an access list")
    };
    let grants_others = |acl: &[u8]| {
        dacl::entries(acl)
            .unwrap()
            .iter()
            .any(|entry| entry.sid == AUTHENTICATED_USERS)
    };
    let plain = ok(create_at(&root, "plain".as_ref(), Kind::Folder));
    assert!(
        grants_others(&list(&plain)),
        "the parent hands others access to what is made in it"
    );
    let user = private::user_sid().unwrap();
    let sids = [&user[..], &dacl::SYSTEM[..], &USERS[..]];
    let given = dacl::allowing(&sids, INHERITABLE | INHERITED, FULL);
    let own = dacl::allowing(&sids, INHERITABLE, FULL);
    let made = ok(create_folder_at(&root, "made".as_ref(), &given));
    assert_eq!(
        dacl::entries(&list(&made)).unwrap(),
        dacl::entries(&own).unwrap(),
        "the folder has the given entries as its own and no other"
    );
    let holders = |opened: &File| {
        dacl::entries(&list(opened))
            .unwrap()
            .iter()
            .map(|entry| entry.sid.to_vec())
            .collect::<Vec<_>>()
    };
    let sub = ok(create_at(&made, "sub".as_ref(), Kind::Folder));
    for folder in [&made, &sub] {
        let file = ok(create_at(folder, "f.txt".as_ref(), Kind::NotFolder));
        assert!(!grants_others(&list(&file)));
        assert_eq!(holders(&file), sids);
    }
    drop((made, sub));
    icacls(&base.join("made"), ["/remove:g", "*S-1-5-32-545"]);
    let seen = READ_CONTROL | FILE_READ_ATTRIBUTES;
    let entered = seen | FILE_LIST_DIRECTORY | FILE_TRAVERSE;
    let made = ok(open_at(&root, "made".as_ref(), entered, Kind::Folder));
    let sub = ok(open_at(&made, "sub".as_ref(), entered, Kind::Folder));
    for folder in [&made, &sub] {
        let file = ok(open_at(folder, "f.txt".as_ref(), seen, Kind::NotFolder));
        assert_eq!(
            holders(&file),
            sids[..2],
            "an account taken off the folder is off the files already in it"
        );
    }
    assert_eq!(
        kind(create_folder_at(&root, "made".as_ref(), &given)),
        Some(io::ErrorKind::AlreadyExists)
    );
}

#[test]
fn names_lists_every_entry_past_one_buffer() {
    let (_temp, base) = base();
    let mut wanted: Vec<OsString> = (0..600)
        .map(|index| OsString::from(format!("entry-{index:04}-{}", "x".repeat(100))))
        .collect();
    for name in &wanted {
        std::fs::write(base.join(name), "").unwrap();
    }
    std::fs::create_dir(base.join("sub")).unwrap();
    wanted.push(OsString::from("sub"));
    wanted.sort();
    let root = held(&base);
    let mut listed = ok(names(&root));
    listed.sort();
    let got: Vec<&OsString> = listed.iter().map(|(name, _)| name).collect();
    assert_eq!(got, wanted.iter().collect::<Vec<_>>());
    for (name, attributes) in &listed {
        let folder = attributes & FILE_ATTRIBUTE_DIRECTORY != 0;
        assert_eq!(folder, name == "sub", "{name:?}");
    }
}

#[test]
fn has_named_stream_sees_an_extra_stream() {
    let (_temp, base) = base();
    std::fs::write(base.join("f.txt"), "main").unwrap();
    let root = held(&base);
    let plain = ok(open_at(
        &root,
        "f.txt".as_ref(),
        FILE_GENERIC_READ,
        Kind::NotFolder,
    ));
    assert!(!ok(has_named_stream(&plain)));
    drop(plain);
    std::fs::write(base.join("f.txt:extra"), "extra").unwrap();
    let streamed = ok(open_at(
        &root,
        "f.txt".as_ref(),
        FILE_GENERIC_READ,
        Kind::NotFolder,
    ));
    assert!(ok(has_named_stream(&streamed)));
}

#[test]
fn set_basic_keeps_only_the_allowed_attributes() {
    let (_temp, base) = base();
    std::fs::write(base.join("f.txt"), "main").unwrap();
    let root = held(&base);
    let file = ok(open_at(
        &root,
        "f.txt".as_ref(),
        FILE_READ_ATTRIBUTES | FILE_WRITE_ATTRIBUTES,
        Kind::NotFolder,
    ));
    let before = ok(stat(&file));
    let wanted = FILE_ATTRIBUTE_READONLY | FILE_ATTRIBUTE_HIDDEN;
    ok(set_basic(&file, wanted, before.created, before.written));
    let after = ok(stat(&file));
    assert_eq!(after.attributes & wanted, wanted);
    assert_eq!(after.written, before.written);
    assert_eq!(
        kind(set_basic(
            &file,
            FILE_ATTRIBUTE_REPARSE_POINT,
            before.created,
            before.written
        )),
        Some(io::ErrorKind::InvalidInput)
    );
}

#[test]
fn set_basic_with_no_attributes_keeps_a_folder_a_folder() {
    let (_temp, base) = base();
    let root = held(&base);
    let folder = ok(create_at(&root, "d".as_ref(), Kind::Folder));
    let made = ok(stat(&folder));
    ok(set_basic(
        &folder,
        FILE_ATTRIBUTE_READONLY,
        made.created,
        made.written,
    ));
    assert_ne!(ok(stat(&folder)).attributes & FILE_ATTRIBUTE_READONLY, 0);
    ok(set_basic(&folder, 0, made.created, made.written));
    let after = ok(stat(&folder));
    assert_ne!(
        after.attributes & FILE_ATTRIBUTE_DIRECTORY,
        0,
        "a folder stays a folder"
    );
    assert_eq!(
        after.attributes & FILE_ATTRIBUTE_READONLY,
        0,
        "no attributes clears readonly"
    );
}

#[test]
fn a_handle_from_open_at_deletes_its_own_entry() {
    let (_temp, base) = base();
    std::fs::write(base.join("a.txt"), "a").unwrap();
    std::fs::write(base.join("b.txt"), "b").unwrap();
    let root = held(&base);
    let entry = ok(open_at(&root, "a.txt".as_ref(), DELETE, Kind::NotFolder));
    private::delete(&entry).unwrap();
    drop(entry);
    assert!(!base.join("a.txt").exists());
    assert_eq!(std::fs::read_to_string(base.join("b.txt")).unwrap(), "b");
}

#[test]
fn open_at_refuses_a_folder_still_in_the_cloud() {
    let (_temp, base) = base();
    std::fs::create_dir(base.join("d")).unwrap();
    let wide: Vec<u16> = base
        .join("d")
        .as_os_str()
        .encode_wide()
        .chain([0])
        .collect();
    let set = unsafe { SetFileAttributesW(wide.as_ptr(), FILE_ATTRIBUTE_OFFLINE) };
    assert_ne!(set, 0);
    let root = held(&base);
    assert_eq!(
        kind(open_at(
            &root,
            "d".as_ref(),
            FILE_READ_ATTRIBUTES,
            Kind::Folder
        )),
        Some(io::ErrorKind::PermissionDenied)
    );
}
