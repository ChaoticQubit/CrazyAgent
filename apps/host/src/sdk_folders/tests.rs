use std::fs;
use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use sdk::generated::folders::Provide as _;

use super::{BYTES_MAX, FILES_MAX, FolderCaps, STORE, Step, Tree, keep, keep_watched, stored};

/// A picked folder holding a skill and a program, and an empty state folder.
struct Case {
    root: tempfile::TempDir,
}

impl Case {
    fn new() -> Self {
        let root = tempfile::tempdir().expect("a folder");
        let case = Self { root };
        fs::create_dir(case.state()).expect("state");
        case.put("SKILL.md", "---\nname: s\n---\nbody\n");
        case.put("scripts/run.sh", "#!/bin/sh\n");
        set_mode(&case.picked().join("scripts/run.sh"), 0o755);
        case
    }

    fn base(&self) -> PathBuf {
        self.root.path().canonicalize().expect("real")
    }

    fn state(&self) -> PathBuf {
        self.base().join("state")
    }

    fn picked(&self) -> PathBuf {
        self.base().join("picked")
    }

    fn put(&self, name: &str, text: &str) {
        let file = self.picked().join(name);
        fs::create_dir_all(file.parent().expect("a parent")).expect("folders");
        fs::write(file, text).expect("written");
    }

    fn keep(&self) -> Result<String, &'static str> {
        keep(&self.state(), &self.picked()).map(|kept| kept.id)
    }

    fn store(&self) -> Vec<String> {
        let Ok(read) = fs::read_dir(self.state().join(STORE)) else {
            return Vec::new();
        };
        let mut names: Vec<String> = read
            .map(|entry| {
                entry
                    .expect("read")
                    .file_name()
                    .into_string()
                    .expect("text")
            })
            .collect();
        names.sort();
        names
    }
}

fn set_mode(file: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(file, fs::Permissions::from_mode(mode)).expect("mode");
}

fn mode(file: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(file).expect("there").permissions().mode() & 0o777
}

#[test]
fn a_kept_folder_is_copied_whole_read_only_under_its_digest() {
    let case = Case::new();
    let id = case.keep().expect("kept");
    assert_eq!(id.len(), 64);
    assert_eq!(case.store(), std::slice::from_ref(&id));
    let copy = case.state().join(STORE).join(&id);
    assert_eq!(mode(&copy.join("SKILL.md")), 0o400);
    assert_eq!(mode(&copy.join("scripts/run.sh")), 0o500);
    assert_eq!(stored(&case.state(), &id).expect("sound").id(), id);
    assert_eq!(case.keep().expect("again"), id);
    assert_eq!(case.store(), [id]);
}

#[test]
fn hidden_and_key_like_files_of_a_picked_folder_are_not_kept() {
    let case = Case::new();
    for left_out in [
        ".env",
        ".git/config",
        "notes/.DS_Store",
        "scripts/.claude-plugin/plugin.json",
        "id_rsa",
        "id_ed25519.pub",
        "server.pem",
        "tls.KEY",
        "prod.env",
        "token",
        "api_key.txt",
        "secrets/values.yaml",
        "notes/Credentials.json",
        "AuthKey_AB12.p8",
        "login.ppk",
        "vault.kdbx",
        "signing.asc",
        "kubeconfig",
        "service-account.json",
        "serviceAccountProd.json",
        "client_secret_1.json",
        "clientSecret.json",
        "apiKey.json",
        "APIKey.txt",
        "myToken.txt",
        "auth.json",
        "work_rsa",
        "server.pem.bak",
        "prod.env.local",
    ] {
        case.put(left_out, "private");
    }
    for kept in [
        "keyboard.md",
        "tokenizer.py",
        "authentication.md",
        "keys.md",
        "notes/monkey.md",
        "notes/accountService.md",
        ".claude-plugin/plugin.json",
        ".codex-plugin/plugin.json",
    ] {
        case.put(kept, "shared");
    }
    let id = case.keep().expect("kept");
    let tree = stored(&case.state(), &id).expect("sound");
    let files: Vec<&str> = tree
        .entries()
        .iter()
        .filter(|entry| entry.file.is_some())
        .map(|entry| entry.path.as_str())
        .collect();
    assert_eq!(
        files,
        [
            ".claude-plugin/plugin.json",
            ".codex-plugin/plugin.json",
            "SKILL.md",
            "authentication.md",
            "keyboard.md",
            "keys.md",
            "notes/accountService.md",
            "notes/monkey.md",
            "scripts/run.sh",
            "tokenizer.py",
        ]
    );
    let kept = keep(&case.state(), &case.picked()).expect("kept");
    assert_eq!(kept.id, id);
    for named in [
        ".git",
        "secrets",
        "serviceAccountProd.json",
        "notes/Credentials.json",
        "scripts/.claude-plugin",
    ] {
        assert!(kept.left_out.iter().any(|path| path == named), "{named}");
    }
    assert!(
        kept.left_out
            .iter()
            .all(|path| !files.contains(&path.as_str()))
    );
}

#[test]
fn the_id_changes_with_any_byte_name_folder_or_run_permission() {
    let case = Case::new();
    let mut seen = vec![case.keep().expect("kept")];
    let mut changed = |case: &Case, what: &str| {
        let id = case.keep().expect(what);
        assert!(!seen.contains(&id), "{what}");
        seen.push(id);
    };
    case.put("SKILL.md", "---\nname: s\n---\nbodY\n");
    changed(&case, "a byte");
    fs::rename(
        case.picked().join("SKILL.md"),
        case.picked().join("SKILL.mD"),
    )
    .expect("renamed");
    changed(&case, "a name");
    set_mode(&case.picked().join("SKILL.mD"), 0o744);
    changed(&case, "the run permission");
    case.put("ab", "c");
    changed(&case, "a file");
    fs::remove_file(case.picked().join("ab")).expect("removed");
    case.put("a", "bc");
    changed(&case, "a byte moved from the name to the content");
}

#[test]
fn an_empty_folder_is_not_kept() {
    let case = Case::new();
    let id = case.keep().expect("kept");
    fs::create_dir_all(case.picked().join("empty/inner")).expect("made");
    case.put("private/.env", "left out");
    assert_eq!(case.keep().expect("kept"), id);
    let copy = case.state().join(STORE).join(&id);
    assert!(!copy.join("empty").exists() && !copy.join("private").exists());
}

#[test]
fn a_link_a_second_name_and_a_pipe_are_refused() {
    let outside = |case: &Case| {
        let secret = case.base().join("secret");
        fs::write(&secret, "key").expect("written");
        secret
    };
    let case = Case::new();
    std::os::unix::fs::symlink(outside(&case), case.picked().join("key")).expect("linked");
    assert_eq!(case.keep(), Err("folders_link"));
    assert!(case.store().is_empty());

    let case = Case::new();
    std::os::unix::fs::symlink(case.base(), case.picked().join("out")).expect("linked");
    assert_eq!(case.keep(), Err("folders_link"));

    let case = Case::new();
    fs::hard_link(outside(&case), case.picked().join("again")).expect("linked");
    assert_eq!(case.keep(), Err("folders_link"));

    let case = Case::new();
    let made = std::process::Command::new("mkfifo")
        .arg(case.picked().join("pipe"))
        .status()
        .expect("mkfifo runs");
    assert!(made.success());
    assert_eq!(case.keep(), Err("folders_special"));
    assert!(case.store().is_empty());
}

#[test]
fn a_picked_path_that_passes_through_a_link_is_refused() {
    let case = Case::new();
    let linked = case.base().join("linked");
    std::os::unix::fs::symlink(case.base(), &linked).expect("linked");
    assert_eq!(
        keep(&case.state(), &linked.join("picked")),
        Err("folders_link")
    );
}

#[test]
fn an_entry_swapped_between_the_listing_and_the_open_is_refused() {
    for (name, swap, code) in [
        ("SKILL.md", "link", "folders_link"),
        ("SKILL.md", "file", "folders_changed"),
        ("scripts", "link", "folders_link"),
    ] {
        let case = Case::new();
        let secret = case.base().join("secret");
        fs::write(&secret, "key").expect("written");
        let kept = keep_watched(&case.state(), &case.picked(), &|step| {
            if step != Step::Listed(name) {
                return Ok(());
            }
            let at = case.picked().join(name);
            fs::rename(&at, case.base().join("moved")).expect("moved");
            match swap {
                "link" => std::os::unix::fs::symlink(&secret, &at).expect("linked"),
                _ => fs::write(&at, "other").expect("written"),
            }
            Ok(())
        });
        assert_eq!(kept, Err(code), "{name} {swap}");
        assert!(case.store().is_empty());
    }
}

#[test]
fn a_file_that_grows_or_changes_while_it_is_read_is_refused() {
    for text in [
        "---\nname: s\n---\nbody\nand more\n",
        "---\nname: s\n---\nbodY\n",
    ] {
        let case = Case::new();
        let earlier = SystemTime::now() - Duration::from_secs(3600);
        fs::File::options()
            .write(true)
            .open(case.picked().join("SKILL.md"))
            .and_then(|file| file.set_modified(earlier))
            .expect("an older file");
        let kept = keep_watched(&case.state(), &case.picked(), &|step| {
            if step == Step::Opened("SKILL.md") {
                case.put("SKILL.md", text);
            }
            Ok(())
        });
        assert_eq!(kept, Err("folders_changed"));
        assert!(case.store().is_empty());
    }
}

#[test]
fn a_folder_over_the_bounds_or_with_nothing_in_it_is_refused() {
    let case = Case::new();
    for at in 2..FILES_MAX {
        case.put(&format!("n{at}"), "");
    }
    case.keep().expect("at the file bound");
    case.put("one_more", "");
    assert_eq!(case.keep(), Err("folders_too_large"));

    let case = Case::new();
    let used = fs::read(case.picked().join("SKILL.md"))
        .expect("read")
        .len()
        + "#!/bin/sh\n".len();
    case.put("big", &"x".repeat(BYTES_MAX - used));
    case.keep().expect("at the byte bound");
    case.put("one_more", "x");
    assert_eq!(case.keep(), Err("folders_too_large"));

    let case = Case::new();
    case.put("a/b/c/d/e/f/g/h/deep", "");
    case.keep().expect("at the depth bound");
    case.put("a/b/c/d/e/f/g/h/i/deeper", "");
    assert_eq!(case.keep(), Err("folders_too_large"));

    let case = Case::new();
    fs::remove_dir_all(case.picked()).expect("removed");
    fs::create_dir_all(case.picked().join("only/folders")).expect("made");
    assert_eq!(case.keep(), Err("folders_empty"));
}

#[test]
fn a_name_that_hides_characters_is_refused() {
    let names = [
        "a\u{202e}b",
        "a\nb",
        "a\tb",
        "a\u{200b}",
        "a\u{2800}",
        "a\u{3164}",
        "a\u{115f}",
        "a\u{34f}",
        "a\u{fe01}",
    ];
    for name in names {
        let case = Case::new();
        case.put(name, "");
        assert_eq!(case.keep(), Err("folders_name"), "{name:?}");
    }
}

#[test]
fn a_full_disk_leaves_no_part_of_a_copy() {
    let case = Case::new();
    let kept = keep_watched(&case.state(), &case.picked(), &|step| match step
        == Step::Writing("scripts/run.sh")
    {
        true => Err(io::ErrorKind::StorageFull.into()),
        false => Ok(()),
    });
    assert_eq!(kept, Err("folders_failed"));
    assert!(case.store().is_empty());
}

#[test]
fn a_crash_between_the_copy_and_the_record_leaves_no_copy_and_the_next_keep_clears_it() {
    let case = Case::new();
    let crashed = catch_unwind(AssertUnwindSafe(|| {
        keep_watched(&case.state(), &case.picked(), &|step| {
            assert!(step != Step::Recording, "the host dies here");
            Ok(())
        })
    }));
    assert!(crashed.is_err());
    let left = case.store();
    assert_eq!(left.len(), 1);
    assert!(left[0].starts_with(".partial-"), "{left:?}");
    let id = case.keep().expect("kept");
    assert_eq!(case.store(), [id]);
}

#[test]
fn a_changed_or_emptied_copy_is_not_read_and_a_new_pick_repairs_it() {
    let case = Case::new();
    let id = case.keep().expect("kept");
    let copy = case.state().join(STORE).join(&id);
    set_mode(&copy.join("SKILL.md"), 0o600);
    fs::write(copy.join("SKILL.md"), "changed").expect("written");
    assert_eq!(stored(&case.state(), &id).map(drop), Err("folders_changed"));
    fs::remove_dir_all(&copy).expect("removed");
    fs::create_dir(&copy).expect("emptied");
    assert!(stored(&case.state(), &id).is_err());
    assert_eq!(case.keep().expect("kept"), id);
    stored(&case.state(), &id).expect("repaired");
}

#[test]
fn only_a_digest_names_a_stored_copy() {
    let case = Case::new();
    let id = case.keep().expect("kept");
    for bad in ["", "..", &format!("../{STORE}/{id}"), &id.to_uppercase()] {
        assert_eq!(
            stored(&case.state(), bad).map(drop),
            Err("folders_unknown"),
            "{bad}"
        );
    }
}

#[test]
fn files_are_listed_read_in_parts_and_dropped() {
    let case = Case::new();
    case.put("long", &"y".repeat(40_000));
    let id = case.keep().expect("kept");
    let caps = FolderCaps {
        state_root: &case.state(),
        owner_home: None,
        until: std::time::Instant::now(),
    };
    let listed: Vec<(String, u64, bool)> = caps
        .files("packs", id.clone())
        .expect("listed")
        .into_iter()
        .map(|file| (file.path, file.bytes, file.runs))
        .collect();
    assert_eq!(
        listed,
        [
            ("SKILL.md".to_owned(), 21, false),
            ("long".to_owned(), 40_000, false),
            ("scripts/run.sh".to_owned(), 10, true),
        ]
    );
    let first = caps
        .read("packs", id.clone(), "long".to_owned(), 0)
        .expect("read");
    assert!(first.more);
    let rest = caps
        .read(
            "packs",
            id.clone(),
            "long".to_owned(),
            first.data.len() as u64,
        )
        .expect("read");
    assert_eq!(first.data.len() + rest.data.len(), 40_000);
    assert!(!rest.more);
    for path in ["../long", "scripts", "/etc/hosts", "nothing"] {
        assert!(
            caps.read("packs", id.clone(), path.to_owned(), 0).is_err(),
            "{path}"
        );
    }
    assert_eq!(caps.drop("packs", id.clone()), Ok(true));
    assert!(case.store().is_empty());
    assert_eq!(caps.drop("packs", id.clone()), Ok(false));
    assert!(caps.files("packs", id).is_err());
    assert!(caps.drop("packs", "..".to_owned()).is_err());
    let _ = Tree::read(&case.picked()).expect("the picked folder is untouched");
}

#[test]
fn a_private_folder_is_made_alone_and_never_over_one_that_is_there() {
    use std::os::unix::fs::PermissionsExt as _;
    let case = Case::new();
    let folder = case.base().join("made");
    super::make_folder(&folder).expect("made");
    let mode = fs::metadata(&folder).expect("there").permissions().mode();
    assert_eq!(mode & 0o777, 0o700);
    let again = super::make_folder(&folder).expect_err("there already");
    assert_eq!(again.kind(), io::ErrorKind::AlreadyExists);
    let deep = super::make_folder(&case.base().join("no/such")).expect_err("no parent");
    assert_eq!(deep.kind(), io::ErrorKind::NotFound);
}

#[test]
fn a_tree_is_read_from_a_plain_path_with_its_names_in_order() {
    let case = Case::new();
    for name in ["b", "C", "a", ".hidden", "..x"] {
        case.put(name, "");
    }
    let tree = Tree::read(&case.picked()).expect("read");
    let paths: Vec<_> = tree
        .entries()
        .iter()
        .map(|entry| entry.path.clone())
        .collect();
    assert_eq!(
        paths,
        [
            "..x",
            ".hidden",
            "C",
            "SKILL.md",
            "a",
            "b",
            "scripts",
            "scripts/run.sh"
        ]
    );
    let climbing = case.picked().join("scripts/..");
    assert_eq!(Tree::read(&climbing).err(), Some("folders_link"));
    assert_eq!(Tree::read(Path::new("")).err(), Some("folders_link"));
}
