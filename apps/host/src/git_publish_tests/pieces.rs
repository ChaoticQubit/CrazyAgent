use std::fs;
use std::os::fd::AsFd as _;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};

use crate::git_publish::{files, held, ignores, secrets};

fn scratch(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "crazyagent-publish-pieces-{name}-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    root
}

fn pipe_at(path: &Path) {
    let mut made = std::process::Command::new("/usr/bin/mkfifo");
    assert!(made.arg(path).status().unwrap().success());
}

#[test]
fn a_name_is_opened_only_as_itself() {
    let root = scratch("open");
    fs::write(root.join("plain"), "x").unwrap();
    fs::create_dir(root.join("folder")).unwrap();
    symlink(root.join("plain"), root.join("link")).unwrap();
    symlink(root.join("folder"), root.join("to-folder")).unwrap();
    pipe_at(&root.join("pipe"));
    let top = files::folder(&root).unwrap();
    let at = top.as_fd();
    for (name, there) in [
        ("plain", true),
        ("folder", true),
        ("pipe", true),
        ("none", false),
    ] {
        assert_eq!(
            files::open_plain(at, name).unwrap().is_some(),
            there,
            "{name}"
        );
    }
    let refused = files::open_plain(at, "link").unwrap_err();
    assert_eq!(files::open_plain(at, "plain/below").unwrap_err(), refused);
    assert!(files::plain_file(&root.join("plain")).is_some());
    for none in ["folder", "link", "pipe", "none"] {
        assert!(files::plain_file(&root.join(none)).is_none(), "{none}");
    }
    assert!(files::made(at, "new").is_ok());
    let mode = fs::metadata(root.join("new")).unwrap().permissions().mode();
    assert_eq!(mode & 0o700, 0o700);
    assert_eq!(mode & 0o022, 0);
    assert!(files::made(at, "folder").is_ok());
    for name in ["plain", "to-folder", "pipe"] {
        assert_eq!(files::made(at, name).unwrap_err(), refused, "{name}");
    }
    let first = files::random().unwrap();
    assert_eq!(first.len(), 16);
    assert!(
        first
            .bytes()
            .all(|byte| b"0123456789abcdef".contains(&byte))
    );
    assert_ne!(first, files::random().unwrap());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn an_object_id_is_forty_hex_digits() {
    let id = "0123456789abcdefABCD0123456789abcdefABCD";
    assert_eq!(files::object_id(id), Ok(id.to_owned()));
    let unsupported = files::object_id(&"a".repeat(64)).unwrap_err();
    let not_plain = files::object_id("").unwrap_err();
    assert_ne!(unsupported, not_plain);
    for bad in [
        &id[1..],
        &format!("{id}0"),
        &"g".repeat(40),
        &"é".repeat(20),
    ] {
        assert_eq!(files::object_id(bad), Err(not_plain), "{bad}");
    }
}

#[test]
fn an_owners_ignore_file_is_read_whole_or_refused() {
    let root = scratch("own");
    let file = root.join("ignore");
    fs::write(&file, "a\n").unwrap();
    assert_eq!(ignores::own(&file), Ok(Some(b"a\n".to_vec())));
    assert_eq!(ignores::own(&root.join("none")), Ok(None));
    assert_eq!(ignores::own(&file.join("below")), Ok(None));
    let refused = ignores::own(&root).unwrap_err();
    pipe_at(&root.join("pipe"));
    assert_eq!(ignores::own(&root.join("pipe")), Err(refused));
    fs::write(&file, vec![b'a'; 1 << 20]).unwrap();
    assert_eq!(ignores::own(&file).unwrap().unwrap().len(), 1 << 20);
    fs::write(&file, vec![b'a'; (1 << 20) + 1]).unwrap();
    assert_eq!(ignores::own(&file), Err(refused));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_token_is_a_known_prefix_going_on_as_a_generated_one() {
    let pace = secrets::Pace::new(&|| None);
    let found = |line: &str| secrets::token(line, &pace).unwrap();
    let body = "Ab1Ab1Ab1Ab1Ab1A";
    assert_eq!(found(&format!("key=sk-{body} rest")), Some(4..7));
    assert_eq!(found(&format!("é sk-{body}")), Some(3..6));
    for none in [
        format!("sk-{}", &body[1..]),
        format!("sk-{}", "a1".repeat(8)),
        format!("sk-{}", "Ab".repeat(8)),
        format!("xsk-{body}"),
        format!("_sk-{body}"),
        format!("eyJ{body}"),
        format!("eyJ{body}.abc"),
    ] {
        assert_eq!(found(&none), None, "{none}");
    }
    assert_eq!(found(&format!("eyJ{body}.eyJx")), Some(0..3));
    assert_eq!(found(&format!("a.sk-{body}")), Some(2..5));
    let stopped = secrets::Pace::new(&|| Some("stopped"));
    assert_eq!(
        secrets::token(&"a".repeat(1 << 20), &stopped),
        Err("stopped")
    );
}

#[test]
fn a_settings_file_is_known_by_its_name() {
    for yes in [
        ".env",
        "a/.ENV",
        ".env.local",
        "x.env",
        "a.b/app.INI",
        ".npmrc",
        "c.properties",
    ] {
        assert!(secrets::settings_file(yes), "{yes}");
    }
    for no in ["env", ".envrc", "a.env/readme", "main.rs", "", "ini"] {
        assert!(!secrets::settings_file(no), "{no}");
    }
}

#[test]
fn a_start_keeps_only_the_records_it_could_not_settle() {
    let root = scratch("settle").canonicalize().unwrap();
    let record = |project: &str| {
        format!(
            "{{\"project\":\"{project}\",\"branch\":\"b\",\"locked\":\"Index\",\
             \"lock\":{{\"device\":0,\"number\":0,\"made\":null}},\"commit\":null}}"
        )
    };
    let gone = record(root.join("gone").to_str().unwrap());
    fs::create_dir_all(root.join("job/deep")).unwrap();
    let there = scratch("settle-project").canonicalize().unwrap();
    for (name, text) in [
        ("loose", "x"),
        ("other.tmp", &gone),
        ("broken.held", "not a record"),
        ("kept.held", &gone),
        ("here.held", &record(there.to_str().unwrap())),
    ] {
        fs::write(root.join(name), text).unwrap();
    }
    fs::write(
        root.join("large.held"),
        format!("{gone}{}", " ".repeat(64 << 10)),
    )
    .unwrap();
    held::settle(&root);
    let mut left: Vec<_> = fs::read_dir(&root)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    left.sort();
    assert_eq!(left, ["kept.held"]);
    held::settle(&root.join("none"));
    fs::remove_dir_all(root).unwrap();
    fs::remove_dir_all(there).unwrap();
}
