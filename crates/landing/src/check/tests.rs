use super::*;
use crate::diff::FILES_MAX;
use crate::{
    COMMIT_INVALID, LISTING_BYTES_MAX, Lease, OPTION_SHAPED, PATH_BYTES_MAX, PATH_INVALID, Prefix,
    TOO_MANY, Verb, argv,
};
use std::path::PathBuf;

/// A full SHA-1 object id the rows use.
const OID: &str = "0123456789abcdef0123456789abcdef01234567";
/// A second full SHA-1 object id.
const NEW: &str = "89abcdef0123456789abcdef0123456789abcdef";
/// The object id git prints for a side that does not exist.
const ZERO: &str = "0000000000000000000000000000000000000000";
/// The option-shaped values LQ-R6 names.
const OPTION_SHAPED_VALUES: [&str; 3] = ["-c x=y", "--upload-pack=touch /tmp/x", "-"];

/// An absolute path on this system from a Unix-shaped one: itself on Unix, under `C:` with
/// backslashes on Windows. Input: the Unix-shaped path. Output: the native text.
fn native(unix: &str) -> String {
    assert!(unix.starts_with('/'));
    if cfg!(windows) {
        format!("C:{}", unix.replace('/', "\\"))
    } else {
        unix.to_owned()
    }
}

/// The native absolute path of a Unix-shaped one. Input: the path. Output: the path.
fn at(unix: &str) -> PathBuf {
    PathBuf::from(native(unix))
}

/// The prefix the rows build every verb with.
fn prefix() -> Prefix {
    Prefix {
        repo: at("/w/repo"),
        none: if cfg!(windows) {
            "C:/Windows/System32/crazyagent-none".to_owned()
        } else {
            "/dev/null".to_owned()
        },
        hooks: Vec::new(),
    }
}

/// The lease the rows build a lease-scoped verb with.
fn lease() -> Lease {
    Lease {
        gitdir: at("/w/repo/.git/worktrees/lease"),
        path: at("/w/lease"),
    }
}

/// A verb's argv as text. Input: the verb. Output: the words, or the refusal code.
fn words(verb: &Verb) -> Result<Vec<String>, &'static str> {
    argv(&prefix(), verb).map(|built| {
        built
            .into_iter()
            .map(|word| word.into_string().unwrap())
            .collect()
    })
}

/// The words every verb starts with: the `rev-parse --show-toplevel` argv without its two
/// own words. Output: the words.
fn head() -> Vec<String> {
    let mut head = words(&Verb::Toplevel).unwrap();
    let own = head.split_off(head.len() - 2);
    assert_eq!(own, owned(&["rev-parse", "--show-toplevel"]));
    assert_eq!(head.len(), 36 + 2 * 28);
    head
}

/// The words a lease-scoped verb adds after the head.
fn scoped() -> Vec<String> {
    let path = native("/w/lease");
    vec![
        "-c".to_owned(),
        "core.protectHFS=true".to_owned(),
        "-c".to_owned(),
        "core.protectNTFS=true".to_owned(),
        "--git-dir".to_owned(),
        native("/w/repo/.git/worktrees/lease"),
        "--work-tree".to_owned(),
        path.clone(),
        "-C".to_owned(),
        path,
    ]
}

/// Owned copies of words. Input: the words. Output: the copies.
fn owned(words: &[&str]) -> Vec<String> {
    words.iter().map(|word| (*word).to_owned()).collect()
}

/// The check verbs with one caller field set to the value, for every field. Input: the
/// value. Output: the verbs.
fn with_each_field(value: &str) -> Vec<Verb> {
    let text = value.to_owned();
    let lease_with = |gitdir: PathBuf, path: PathBuf| Lease { gitdir, path };
    vec![
        Verb::StagedEntries {
            paths: vec!["ok.txt".to_owned(), text.clone()],
        },
        Verb::StagedNames {
            commit: text.clone(),
        },
        Verb::HoldsDiff {
            lease: lease(),
            commit: text.clone(),
        },
        Verb::HoldsDiff {
            lease: lease_with(PathBuf::from(value), at("/w/lease")),
            commit: OID.to_owned(),
        },
        Verb::HoldsDiff {
            lease: lease_with(at("/w/repo/.git/worktrees/lease"), PathBuf::from(value)),
            commit: OID.to_owned(),
        },
        Verb::Untracked {
            lease: lease_with(PathBuf::from(value), at("/w/lease")),
        },
        Verb::Untracked {
            lease: lease_with(at("/w/repo/.git/worktrees/lease"), PathBuf::from(value)),
        },
        Verb::Ignored {
            lease: lease_with(PathBuf::from(value), at("/w/lease")),
        },
        Verb::Ignored {
            lease: lease_with(at("/w/repo/.git/worktrees/lease"), PathBuf::from(value)),
        },
        Verb::TrackedUnder {
            lease: lease_with(PathBuf::from(value), at("/w/lease")),
            name: "out".to_owned(),
            any_case: true,
        },
        Verb::TrackedUnder {
            lease: lease_with(at("/w/repo/.git/worktrees/lease"), PathBuf::from(value)),
            name: "out".to_owned(),
            any_case: true,
        },
        Verb::TrackedUnder {
            lease: lease(),
            name: text.clone(),
            any_case: true,
        },
        Verb::ChangedTree {
            from: text.clone(),
            to: NEW.to_owned(),
        },
        Verb::ChangedTree {
            from: OID.to_owned(),
            to: text,
        },
    ]
}

/// One of every check verb, each with valid values.
fn check_verbs() -> Vec<Verb> {
    vec![
        Verb::StagedEntries {
            paths: vec!["a.txt".to_owned(), "b c/*.rs".to_owned()],
        },
        Verb::StagedNames {
            commit: OID.to_owned(),
        },
        Verb::HoldsDiff {
            lease: lease(),
            commit: OID.to_owned(),
        },
        Verb::Untracked { lease: lease() },
        Verb::Ignored { lease: lease() },
        Verb::TrackedUnder {
            lease: lease(),
            name: "made-out".to_owned(),
            any_case: true,
        },
        Verb::ChangedTree {
            from: OID.to_owned(),
            to: NEW.to_owned(),
        },
    ]
}

#[test]
fn an_option_shaped_value_in_any_check_field_is_refused() {
    let mut checked = 0;
    for value in OPTION_SHAPED_VALUES {
        for verb in with_each_field(value) {
            assert_eq!(words(&verb), Err(OPTION_SHAPED), "{verb:?}");
            checked += 1;
        }
    }
    assert_eq!(checked, 3 * 14);
    for verb in check_verbs() {
        assert!(words(&verb).is_ok(), "{verb:?}");
    }
}

#[test]
fn every_check_verb_builds_its_exact_words() {
    let head = head();
    let leased = |tail: &[&str]| {
        let mut all = scoped();
        all.extend(owned(tail));
        all
    };
    let expected = [
        owned(&["ls-files", "-s", "-z", "--", "a.txt", "b c/*.rs"]),
        owned(&[
            "diff-index",
            "--cached",
            "--name-only",
            "-z",
            "--no-renames",
            "--ignore-submodules=none",
            "--end-of-options",
            OID,
            "--",
        ]),
        leased(&[
            "diff-index",
            "--quiet",
            "--ignore-submodules=none",
            "--end-of-options",
            OID,
            "--",
        ]),
        leased(&["ls-files", "-z", "--others", "--exclude-standard"]),
        leased(&[
            "ls-files",
            "-z",
            "--others",
            "--ignored",
            "--exclude-standard",
            "--directory",
        ]),
        leased(&[
            "-c",
            "core.ignoreCase=true",
            "ls-files",
            "-z",
            "--cached",
            "--ignored",
            "--exclude=/made-out",
        ]),
        owned(&[
            "diff-tree",
            "-r",
            "-z",
            "--raw",
            "--no-abbrev",
            "--no-renames",
            "--ignore-submodules=none",
            "--diff-filter=d",
            "--end-of-options",
            OID,
            NEW,
        ]),
    ];
    let verbs = check_verbs();
    assert_eq!(verbs.len(), expected.len());
    for (verb, tail) in verbs.iter().zip(&expected) {
        let built = words(verb).unwrap();
        assert_eq!(&built[..head.len()], &head[..], "{verb:?}");
        assert_eq!(&built[head.len()..], &tail[..], "{verb:?}");
    }
    let refresh = words(&Verb::Refresh { lease: lease() }).unwrap();
    assert_eq!(
        &refresh[head.len()..],
        &leased(&["update-index", "-q", "--refresh"])[..]
    );
}

#[test]
fn a_name_tracked_files_are_asked_under_is_one_plain_name() {
    for name in ["", "a/b", "a*", "[a]", "!a", "a\\b", "a b", ".."] {
        let verb = Verb::TrackedUnder {
            lease: lease(),
            name: name.to_owned(),
            any_case: false,
        };
        assert_eq!(words(&verb), Err(PATH_INVALID), "{name:?}");
    }
}

#[test]
fn the_staged_reader_reads_stage_zero_and_refuses_unmerged_or_twice_listed_paths() {
    let asked = owned(&["a.txt", "b c/d.sh", "gone.txt"]);
    let output =
        format!("100644 {OID} 0\ta.txt\0100755 {NEW} 0\tb c/d.sh\0100644 {OID} 2\tunasked.txt\0");
    let read = staged(output.as_bytes(), &asked).unwrap();
    assert_eq!(
        read.entries,
        vec![
            StagedEntry {
                mode: 0o100644,
                oid: OID,
                path: "a.txt",
            },
            StagedEntry {
                mode: 0o100755,
                oid: NEW,
                path: "b c/d.sh",
            },
        ]
    );
    assert_eq!(read.deleted, vec!["gone.txt"]);

    let none = staged(b"", &asked).unwrap();
    assert!(none.entries.is_empty());
    assert_eq!(none.deleted, vec!["a.txt", "b c/d.sh", "gone.txt"]);
    let link = format!("120000 {OID} 0\ta.txt\0160000 {NEW} 0\tgone.txt\0");
    let read = staged(link.as_bytes(), &asked).unwrap();
    assert_eq!(read.entries.len(), 2);
    assert_eq!(read.deleted, vec!["b c/d.sh"]);

    let unsupported = [
        format!("100644 {OID} 1\ta.txt\0"),
        format!("100644 {OID} 2\ta.txt\0100644 {NEW} 3\ta.txt\0"),
        format!("100644 {OID} 0\ta.txt\0100644 {NEW} 0\ta.txt\0"),
    ];
    for output in unsupported {
        assert_eq!(
            staged(output.as_bytes(), &asked),
            Err(STAGED_UNSUPPORTED),
            "{output:?}"
        );
    }
    let invalid = [
        format!("100644 {OID} 0\ta.txt"),
        format!("100644 {OID} 0 a.txt\0"),
        format!("100664 {OID} 0\ta.txt\0"),
        format!("040000 {OID} 0\ta.txt\0"),
        "100644 0123456 0\ta.txt\0".to_owned(),
        format!("100644 {} 0\ta.txt\0", OID.to_uppercase()),
        format!("100644 {OID} x\ta.txt\0"),
        format!("100644 {OID}\ta.txt\0"),
        format!("100644 {OID} 0\t\0"),
        format!("100644 {OID} 0\ta.txt\0\0"),
        "\0".to_owned(),
    ];
    for output in invalid {
        assert_eq!(
            staged(output.as_bytes(), &asked),
            Err(LISTING_INVALID),
            "{output:?}"
        );
    }
}

#[test]
fn the_staged_names_reader_reads_each_nul_ended_path() {
    assert_eq!(
        names(b"a.txt\0b c/d\0").unwrap(),
        vec![&b"a.txt"[..], &b"b c/d"[..]]
    );
    assert_eq!(names(b"\xff\xfe\0").unwrap(), vec![&b"\xff\xfe"[..]]);
    assert!(names(b"").unwrap().is_empty());
    for bad in [&b"a.txt"[..], b"a\0\0b\0", b"\0", b"a\0b"] {
        assert_eq!(names(bad), Err(LISTING_INVALID), "{bad:?}");
    }
}

#[test]
fn the_holds_only_answers_follow_the_exit_codes_and_an_empty_listing() {
    assert_eq!(held(0), Ok(true));
    assert_eq!(held(1), Ok(false));
    for code in [2, 128, -1, 129] {
        assert_eq!(held(code), Err(GIT_FAILED), "{code}");
    }
    assert_eq!(untracked_none(b"", 0), Ok(true));
    assert_eq!(untracked_none(b"x", 0), Ok(false));
    assert_eq!(untracked_none(b"\0", 0), Ok(false));
    for (output, code) in [(&b""[..], 1), (b"x", 128), (b"", -1)] {
        assert_eq!(untracked_none(output, code), Err(GIT_FAILED), "{code}");
    }
    for verb in [
        Verb::HoldsDiff {
            lease: lease(),
            commit: OID.to_owned(),
        },
        Verb::StagedNames {
            commit: OID.to_owned(),
        },
    ] {
        let built = words(&verb).unwrap();
        let ignore = built
            .iter()
            .position(|word| word == "--ignore-submodules=none")
            .unwrap();
        let end = built
            .iter()
            .position(|word| word == "--end-of-options")
            .unwrap();
        assert!(ignore < end, "{verb:?}");
        assert!(
            !built
                .iter()
                .any(|word| word.starts_with("--ignore-submodules=")
                    && word != "--ignore-submodules=none")
        );
    }
}

#[test]
fn the_changed_tree_reader_refuses_an_embedded_repository_and_collects_links() {
    let output = format!(
        ":100644 100644 {OID} {NEW} M\0a.txt\0:000000 120000 {ZERO} {NEW} A\0l/link\0:160000 100644 {OID} {NEW} T\0was-sub\0:100644 120000 {OID} {NEW} T\0now-link\0"
    );
    let read = changed(output.as_bytes()).unwrap();
    assert_eq!(
        read.paths,
        vec![
            &b"a.txt"[..],
            &b"l/link"[..],
            &b"was-sub"[..],
            &b"now-link"[..]
        ]
    );
    assert_eq!(read.links, vec![&b"l/link"[..], &b"now-link"[..]]);
    assert!(changed(b"").unwrap().paths.is_empty());

    let embedded = [
        format!(":000000 160000 {ZERO} {NEW} A\0sub\0"),
        format!(":160000 160000 {OID} {NEW} M\0sub\0"),
        format!(":100644 160000 {OID} {NEW} T\0sub\0"),
        format!(":100644 100644 {OID} {NEW} M\0a\0:000000 160000 {ZERO} {NEW} A\0sub\0"),
    ];
    for output in embedded {
        assert_eq!(
            changed(output.as_bytes()),
            Err(EMBEDDED_REPOSITORY),
            "{output:?}"
        );
    }
    let invalid = [
        format!(":100644 000000 {OID} {ZERO} D\0gone\0"),
        format!(":100644 100644 {OID} {NEW} R100\0a\0b\0"),
        format!(":100644 100644 {OID} {NEW} C100\0a\0b\0"),
        format!(":100644 100644 {OID} {NEW} U\0a\0"),
        format!(":100644 100644 {OID} {NEW} M\0"),
        format!(":100644 {OID} {NEW} M\0a\0"),
        "garbage\0".to_owned(),
    ];
    for output in invalid {
        assert_eq!(
            changed(output.as_bytes()),
            Err(LISTING_INVALID),
            "{output:?}"
        );
    }
}

#[test]
fn a_check_listing_over_its_bound_is_refused() {
    let asked = owned(&["a.txt"]);
    let mut big = Vec::new();
    while big.len() <= LISTING_BYTES_MAX {
        big.extend_from_slice(format!("100644 {OID} 0\t{}\0", "p".repeat(4000)).as_bytes());
    }
    assert_eq!(staged(&big, &asked), Err(TOO_LARGE));
    let mut names_big = Vec::new();
    while names_big.len() <= LISTING_BYTES_MAX {
        names_big.extend_from_slice(&[b'p'; 4000]);
        names_big.push(0);
    }
    assert_eq!(names(&names_big), Err(TOO_LARGE));
    let mut many = Vec::new();
    for at in 0..=FILES_MAX {
        many.extend_from_slice(format!("{at}\0").as_bytes());
    }
    assert!(many.len() <= LISTING_BYTES_MAX);
    assert_eq!(names(&many), Err(TOO_LARGE));
    let long = format!("{}\0", "p".repeat(PATH_BYTES_MAX + 1));
    assert_eq!(names(long.as_bytes()), Err(TOO_LARGE));
    let mut changed_big = Vec::new();
    while changed_big.len() <= LISTING_BYTES_MAX {
        changed_big.extend_from_slice(
            format!(":100644 100644 {OID} {NEW} M\0{}\0", "p".repeat(4000)).as_bytes(),
        );
    }
    assert_eq!(changed(&changed_big), Err(TOO_LARGE));
    let mut records = Vec::new();
    for at in 0..=FILES_MAX {
        records.extend_from_slice(format!("100644 {OID} 0\t{at}\0").as_bytes());
    }
    assert!(records.len() <= LISTING_BYTES_MAX);
    assert_eq!(staged(&records, &asked), Err(TOO_LARGE));
    let asked_over = vec!["a".to_owned(); STAGED_PATHS_MAX + 1];
    assert_eq!(staged(b"", &asked_over), Err(TOO_LARGE));

    let over = vec!["a".to_owned(); STAGED_PATHS_MAX + 1];
    for paths in [Vec::new(), over] {
        assert_eq!(words(&Verb::StagedEntries { paths }), Err(TOO_MANY));
    }
    let at_bound = vec!["a".to_owned(); STAGED_PATHS_MAX];
    assert!(words(&Verb::StagedEntries { paths: at_bound }).is_ok());
    for bad in ["../x", "a/../../x", "/abs", "./x", "a/./b", "", "a\0b"] {
        let verb = Verb::StagedEntries {
            paths: vec![bad.to_owned()],
        };
        assert_eq!(words(&verb), Err(PATH_INVALID), "{bad:?}");
    }
    for commit in ["0123456", "HEAD", "main", &OID.to_uppercase()] {
        for verb in [
            Verb::StagedNames {
                commit: commit.to_owned(),
            },
            Verb::HoldsDiff {
                lease: lease(),
                commit: commit.to_owned(),
            },
            Verb::ChangedTree {
                from: commit.to_owned(),
                to: NEW.to_owned(),
            },
        ] {
            assert_eq!(words(&verb), Err(COMMIT_INVALID), "{verb:?}");
        }
    }
}
