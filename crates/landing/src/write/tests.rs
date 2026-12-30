use super::*;
use crate::{
    COMMIT_INVALID, ID_INVALID, IDENTITY_BYTES_MAX, IDENTITY_INVALID, Identity, IdentityKey, Lease,
    OPTION_SHAPED, PATH_BYTES_MAX, PATH_INVALID, Prefix, RefKind, TOO_MANY, Verb, Why, argv,
};
use std::path::PathBuf;

/// A full SHA-1 object id the rows use as a valid commit.
const OID: &str = "0123456789abcdef0123456789abcdef01234567";
/// A second full SHA-1 object id.
const NEW: &str = "89abcdef0123456789abcdef0123456789abcdef";
/// A full SHA-256 object id.
const OID256: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
/// A change-set id: 32 lower-case hex.
const ID: &str = "0123456789abcdef0123456789abcdef";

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

/// The value a hook folder and every signature program are set to on this system.
fn none() -> String {
    if cfg!(windows) {
        "C:/Windows/System32/crazyagent-none".to_owned()
    } else {
        "/dev/null".to_owned()
    }
}

/// The prefix the rows build every verb with.
fn prefix() -> Prefix {
    Prefix {
        repo: at("/w/repo"),
        none: none(),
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

/// The owner identity the rows sign with.
fn owner() -> Identity {
    Identity {
        name: "Repo Owner".to_owned(),
        email: "owner@example.invalid".to_owned(),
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

/// One of every write verb, each with valid values.
fn write_verbs() -> Vec<Verb> {
    vec![
        Verb::MergeTree {
            base: OID.to_owned(),
            ours: NEW.to_owned(),
            theirs: OID.to_owned(),
        },
        Verb::CommitTree {
            tree: OID.to_owned(),
            parents: vec![NEW.to_owned()],
            identity: owner(),
        },
        Verb::MoveBranch {
            branch: "main".to_owned(),
            new: NEW.to_owned(),
            old: OID.to_owned(),
            why: Why::Accept,
            id: ID.to_owned(),
            identity: owner(),
        },
        Verb::KeepRef {
            kind: RefKind::Pending,
            id: ID.to_owned(),
            new: NEW.to_owned(),
        },
        Verb::DropRef {
            kind: RefKind::Discarded,
            id: ID.to_owned(),
            old: OID.to_owned(),
        },
        Verb::SwitchFiles {
            lease: None,
            from: OID.to_owned(),
            to: NEW.to_owned(),
        },
        Verb::SwitchFiles {
            lease: Some(lease()),
            from: OID.to_owned(),
            to: NEW.to_owned(),
        },
        Verb::StagedSame {
            commit: OID.to_owned(),
        },
        Verb::IsAncestor {
            older: OID.to_owned(),
            newer: NEW.to_owned(),
        },
        Verb::Subject {
            commit: OID.to_owned(),
        },
        Verb::Parent {
            commit: OID.to_owned(),
        },
        Verb::IdentityGet {
            key: IdentityKey::Name,
        },
        Verb::IdentityFile {
            key: IdentityKey::Email,
            file: at("/home/owner/.gitconfig"),
        },
        Verb::PrivateRead {
            tip: OID.to_owned(),
        },
        Verb::PrivateInfo,
        Verb::PrivateWrite,
        Verb::OwnerInfo,
        Verb::CheckAttr {
            tree: OID.to_owned(),
        },
    ]
}

/// Every write verb once per caller field, that field set to the value. Input: the value.
/// Output: the verbs.
fn with_each_field(value: &str) -> Vec<Verb> {
    let text = value.to_owned();
    let named = |name: &str, email: &str| Identity {
        name: name.to_owned(),
        email: email.to_owned(),
    };
    vec![
        Verb::MergeTree {
            base: text.clone(),
            ours: NEW.to_owned(),
            theirs: OID.to_owned(),
        },
        Verb::MergeTree {
            base: OID.to_owned(),
            ours: text.clone(),
            theirs: OID.to_owned(),
        },
        Verb::MergeTree {
            base: OID.to_owned(),
            ours: NEW.to_owned(),
            theirs: text.clone(),
        },
        Verb::CommitTree {
            tree: text.clone(),
            parents: vec![NEW.to_owned()],
            identity: owner(),
        },
        Verb::CommitTree {
            tree: OID.to_owned(),
            parents: vec![NEW.to_owned(), text.clone()],
            identity: owner(),
        },
        Verb::CommitTree {
            tree: OID.to_owned(),
            parents: vec![NEW.to_owned()],
            identity: named(value, "owner@example.invalid"),
        },
        Verb::CommitTree {
            tree: OID.to_owned(),
            parents: vec![NEW.to_owned()],
            identity: named("Repo Owner", value),
        },
        Verb::MoveBranch {
            branch: text.clone(),
            new: NEW.to_owned(),
            old: OID.to_owned(),
            why: Why::Undo,
            id: ID.to_owned(),
            identity: owner(),
        },
        Verb::MoveBranch {
            branch: "main".to_owned(),
            new: text.clone(),
            old: OID.to_owned(),
            why: Why::Undo,
            id: ID.to_owned(),
            identity: owner(),
        },
        Verb::MoveBranch {
            branch: "main".to_owned(),
            new: NEW.to_owned(),
            old: text.clone(),
            why: Why::Undo,
            id: ID.to_owned(),
            identity: owner(),
        },
        Verb::MoveBranch {
            branch: "main".to_owned(),
            new: NEW.to_owned(),
            old: OID.to_owned(),
            why: Why::Undo,
            id: text.clone(),
            identity: owner(),
        },
        Verb::MoveBranch {
            branch: "main".to_owned(),
            new: NEW.to_owned(),
            old: OID.to_owned(),
            why: Why::Undo,
            id: ID.to_owned(),
            identity: named(value, "owner@example.invalid"),
        },
        Verb::KeepRef {
            kind: RefKind::Pending,
            id: text.clone(),
            new: NEW.to_owned(),
        },
        Verb::KeepRef {
            kind: RefKind::Pending,
            id: ID.to_owned(),
            new: text.clone(),
        },
        Verb::DropRef {
            kind: RefKind::Discarded,
            id: text.clone(),
            old: OID.to_owned(),
        },
        Verb::DropRef {
            kind: RefKind::Discarded,
            id: ID.to_owned(),
            old: text.clone(),
        },
        Verb::SwitchFiles {
            lease: None,
            from: text.clone(),
            to: NEW.to_owned(),
        },
        Verb::SwitchFiles {
            lease: None,
            from: OID.to_owned(),
            to: text.clone(),
        },
        Verb::SwitchFiles {
            lease: Some(Lease {
                gitdir: PathBuf::from(value),
                path: at("/w/lease"),
            }),
            from: OID.to_owned(),
            to: NEW.to_owned(),
        },
        Verb::SwitchFiles {
            lease: Some(Lease {
                gitdir: at("/w/repo/.git/worktrees/lease"),
                path: PathBuf::from(value),
            }),
            from: OID.to_owned(),
            to: NEW.to_owned(),
        },
        Verb::StagedSame {
            commit: text.clone(),
        },
        Verb::IsAncestor {
            older: text.clone(),
            newer: NEW.to_owned(),
        },
        Verb::IsAncestor {
            older: OID.to_owned(),
            newer: text.clone(),
        },
        Verb::Subject {
            commit: text.clone(),
        },
        Verb::Parent {
            commit: text.clone(),
        },
        Verb::IdentityFile {
            key: IdentityKey::Name,
            file: PathBuf::from(value),
        },
        Verb::PrivateRead { tip: text.clone() },
        Verb::CheckAttr { tree: text },
    ]
}

/// The words every verb starts with: no replace objects, optional locks or lazy fetch,
/// every pathspec literal, the fixed settings, then the repository. Output: the words.
fn head() -> Vec<String> {
    let none = none();
    let repo = native("/w/repo");
    let git_dir = PathBuf::from(&repo)
        .join(".git")
        .into_os_string()
        .into_string()
        .unwrap();
    let mut head: Vec<String> = [
        "--no-replace-objects",
        "--no-optional-locks",
        "--no-lazy-fetch",
        "--literal-pathspecs",
        "-c",
    ]
    .map(str::to_owned)
    .to_vec();
    head.extend([
        format!("core.hooksPath={none}"),
        "-c".to_owned(),
        "core.fsmonitor=false".to_owned(),
        "-c".to_owned(),
        "core.pager=cat".to_owned(),
        "-c".to_owned(),
        "submodule.recurse=false".to_owned(),
        "-c".to_owned(),
        "protocol.allow=never".to_owned(),
        "-c".to_owned(),
        format!("gpg.program={none}"),
        "-c".to_owned(),
        format!("gpg.x509.program={none}"),
        "-c".to_owned(),
        format!("gpg.ssh.program={none}"),
        "-c".to_owned(),
        "log.showSignature=false".to_owned(),
        "-c".to_owned(),
        format!("core.attributesFile={none}"),
        "-c".to_owned(),
        "gc.auto=0".to_owned(),
        "-c".to_owned(),
        "maintenance.auto=false".to_owned(),
        "-c".to_owned(),
        "core.commitGraph=false".to_owned(),
        "-c".to_owned(),
        "advice.graftFileDeprecated=false".to_owned(),
    ]);
    for event in crate::hooks::EVENTS {
        head.extend(["-c".to_owned(), format!("hook.{event}.enabled=false")]);
    }
    head.extend([
        "--git-dir".to_owned(),
        git_dir,
        "--work-tree".to_owned(),
        repo,
    ]);
    assert_eq!(head.len(), 36 + 2 * 28);
    head
}

/// Owned copies of words. Input: the words. Output: the copies.
fn owned(words: &[&str]) -> Vec<String> {
    words.iter().map(|word| (*word).to_owned()).collect()
}

#[test]
fn an_option_shaped_value_in_any_write_field_is_refused() {
    let mut checked = 0;
    for value in OPTION_SHAPED_VALUES {
        for verb in with_each_field(value) {
            assert_eq!(words(&verb), Err(OPTION_SHAPED), "{verb:?}");
            checked += 1;
        }
        assert_eq!(
            super::attr_paths(&["ok".to_owned(), value.to_owned()]),
            Err(OPTION_SHAPED)
        );
        let entry = IndexEntry {
            mode: 0o100644,
            oid: OID.to_owned(),
            path: value.to_owned(),
        };
        assert_eq!(super::index_info(&[entry]), Err(OPTION_SHAPED));
        checked += 2;
    }
    assert_eq!(checked, 3 * (28 + 2));
    for verb in write_verbs() {
        assert!(words(&verb).is_ok(), "{verb:?}");
    }
}

#[test]
fn discard_restore_and_undo_take_only_explicit_paths_or_a_full_commit() {
    let not_commits = [
        "0123456",
        "0123456789ABCDEF0123456789ABCDEF01234567",
        "HEAD",
        "main",
        "refs/heads/x",
        "",
        "0123456789abcdef0123456789abcdef0123456g",
    ];
    for bad in not_commits {
        let destructive = [
            Verb::SwitchFiles {
                lease: None,
                from: bad.to_owned(),
                to: NEW.to_owned(),
            },
            Verb::SwitchFiles {
                lease: Some(lease()),
                from: OID.to_owned(),
                to: bad.to_owned(),
            },
            Verb::MoveBranch {
                branch: "main".to_owned(),
                new: bad.to_owned(),
                old: OID.to_owned(),
                why: Why::Reset,
                id: ID.to_owned(),
                identity: owner(),
            },
            Verb::MoveBranch {
                branch: "main".to_owned(),
                new: NEW.to_owned(),
                old: bad.to_owned(),
                why: Why::Reset,
                id: ID.to_owned(),
                identity: owner(),
            },
            Verb::KeepRef {
                kind: RefKind::Discarded,
                id: ID.to_owned(),
                new: bad.to_owned(),
            },
            Verb::DropRef {
                kind: RefKind::Pending,
                id: ID.to_owned(),
                old: bad.to_owned(),
            },
            Verb::PrivateRead {
                tip: bad.to_owned(),
            },
            Verb::MergeTree {
                base: bad.to_owned(),
                ours: OID.to_owned(),
                theirs: NEW.to_owned(),
            },
            Verb::CommitTree {
                tree: OID.to_owned(),
                parents: vec![bad.to_owned()],
                identity: owner(),
            },
        ];
        for verb in destructive {
            assert_eq!(words(&verb), Err(COMMIT_INVALID), "{verb:?}");
        }
    }
    let switched = words(&Verb::SwitchFiles {
        lease: None,
        from: OID256.to_owned(),
        to: OID256.to_owned(),
    })
    .unwrap();
    assert_eq!(switched.last().map(String::as_str), Some(OID256));
    for parents in [vec![], vec![OID.to_owned(); 3]] {
        let verb = Verb::CommitTree {
            tree: OID.to_owned(),
            parents,
            identity: owner(),
        };
        assert_eq!(words(&verb), Err(TOO_MANY));
    }

    let literal = ["*.rs", ":(glob)x", "a b/[c]", "x?"];
    let listed = super::attr_paths(&literal.map(str::to_owned)).unwrap();
    assert_eq!(listed, b"*.rs\0:(glob)x\0a b/[c]\0x?\0".to_vec());
    let removed = super::index_info(&[IndexEntry {
        mode: 0,
        oid: OID.to_owned(),
        path: "*.rs".to_owned(),
    }])
    .unwrap();
    assert_eq!(removed, format!("000000 {OID}\t*.rs\0").into_bytes());

    let not_paths = ["../x", "a/../../x", "/abs", "./x", "a/./b", "", "a\0b"];
    for bad in not_paths {
        assert_eq!(super::attr_paths(&[bad.to_owned()]), Err(PATH_INVALID));
        let entry = IndexEntry {
            mode: 0o100644,
            oid: OID.to_owned(),
            path: bad.to_owned(),
        };
        assert_eq!(super::index_info(&[entry]), Err(PATH_INVALID));
    }
    let long = "a".repeat(PATH_BYTES_MAX + 1);
    assert_eq!(super::attr_paths(&[long]), Err(PATH_INVALID));
    assert_eq!(super::attr_paths(&[]), Err(TOO_MANY));
    let many = vec!["a".to_owned(); crate::diff::FILES_MAX + 1];
    assert_eq!(super::attr_paths(&many), Err(TOO_MANY));
    assert_eq!(super::index_info(&[]), Err(TOO_MANY));

    for mode in [0o100664, 0o040000, 0o777, 1] {
        let entry = IndexEntry {
            mode,
            oid: OID.to_owned(),
            path: "a".to_owned(),
        };
        assert_eq!(
            super::index_info(&[entry]),
            Err(super::MODE_INVALID),
            "{mode:o}"
        );
    }
    let entries: Vec<IndexEntry> = [0o100644, 0o100755, 0o120000, 0o160000]
        .into_iter()
        .map(|mode| IndexEntry {
            mode,
            oid: NEW.to_owned(),
            path: format!("m{mode:o}"),
        })
        .collect();
    let info = super::index_info(&entries).unwrap();
    let expected = format!(
        "100644 {NEW}\tm100644\0100755 {NEW}\tm100755\0120000 {NEW}\tm120000\0160000 {NEW}\tm160000\0"
    );
    assert_eq!(info, expected.into_bytes());
    let short = IndexEntry {
        mode: 0o100644,
        oid: "abc".to_owned(),
        path: "a".to_owned(),
    };
    assert_eq!(super::index_info(&[short]), Err(COMMIT_INVALID));
}

#[test]
fn every_ref_the_builder_writes_is_its_own_namespace() {
    let mut refs = Vec::new();
    for kind in [RefKind::Pending, RefKind::Discarded] {
        let kept = words(&Verb::KeepRef {
            kind,
            id: ID.to_owned(),
            new: NEW.to_owned(),
        })
        .unwrap();
        let dropped = words(&Verb::DropRef {
            kind,
            id: ID.to_owned(),
            old: OID.to_owned(),
        })
        .unwrap();
        refs.push(kept[kept.len() - 2].clone());
        refs.push(dropped[dropped.len() - 2].clone());
    }
    assert_eq!(
        refs,
        [
            format!("refs/landing/pending/{ID}"),
            format!("refs/landing/pending/{ID}"),
            format!("refs/landing/discarded/{ID}"),
            format!("refs/landing/discarded/{ID}"),
        ]
    );
    for why in [Why::Accept, Why::Undo, Why::CommitFirst, Why::Reset] {
        let moved = words(&Verb::MoveBranch {
            branch: "feat/x".to_owned(),
            new: NEW.to_owned(),
            old: OID.to_owned(),
            why,
            id: ID.to_owned(),
            identity: owner(),
        })
        .unwrap();
        assert_eq!(moved[moved.len() - 3], "refs/heads/feat/x");
    }
    for verb in write_verbs() {
        let built = words(&verb).unwrap();
        assert!(
            !built.iter().any(|word| word.contains("refs/crazyagent/")),
            "{verb:?}"
        );
        let refs: Vec<&String> = built
            .iter()
            .filter(|word| word.starts_with("refs/"))
            .collect();
        assert!(
            refs.iter()
                .all(|word| word.starts_with("refs/landing/pending/")
                    || word.starts_with("refs/landing/discarded/")
                    || word.starts_with("refs/heads/")),
            "{verb:?}"
        );
    }
    let not_ids = [
        "0123456789ABCDEF0123456789ABCDEF",
        "0123456789abcdef0123456789abcde",
        "0123456789abcdef0123456789abcdef0",
        "../../heads/main",
        "x/y",
        "",
    ];
    for bad in not_ids {
        let kept = Verb::KeepRef {
            kind: RefKind::Pending,
            id: bad.to_owned(),
            new: NEW.to_owned(),
        };
        let dropped = Verb::DropRef {
            kind: RefKind::Discarded,
            id: bad.to_owned(),
            old: OID.to_owned(),
        };
        let moved = Verb::MoveBranch {
            branch: "main".to_owned(),
            new: NEW.to_owned(),
            old: OID.to_owned(),
            why: Why::Accept,
            id: bad.to_owned(),
            identity: owner(),
        };
        for verb in [kept, dropped, moved] {
            assert_eq!(words(&verb), Err(ID_INVALID), "{bad:?}");
        }
    }
    for bad in ["HEAD@{1}", "a..b", "x.lock", "a b", "@"] {
        let verb = Verb::MoveBranch {
            branch: bad.to_owned(),
            new: NEW.to_owned(),
            old: OID.to_owned(),
            why: Why::Accept,
            id: ID.to_owned(),
            identity: owner(),
        };
        assert_eq!(words(&verb), Err(crate::BRANCH_INVALID), "{bad:?}");
    }
}

#[test]
fn every_write_verb_builds_its_exact_words() {
    let head = head();
    let gitdir = native("/w/repo/.git/worktrees/lease");
    let path = native("/w/lease");
    let scoped: Vec<String> = vec![
        "-c".to_owned(),
        "core.protectHFS=true".to_owned(),
        "-c".to_owned(),
        "core.protectNTFS=true".to_owned(),
        "--git-dir".to_owned(),
        gitdir,
        "--work-tree".to_owned(),
        path.clone(),
        "-C".to_owned(),
        path,
    ];
    let signed = |tail: &[&str]| {
        let mut words = owned(&[
            "-c",
            "user.name=Repo Owner",
            "-c",
            "user.email=owner@example.invalid",
            "-c",
            "author.name=Repo Owner",
            "-c",
            "author.email=owner@example.invalid",
            "-c",
            "committer.name=Repo Owner",
            "-c",
            "committer.email=owner@example.invalid",
        ]);
        words.extend(owned(tail));
        words
    };
    let config = native("/home/owner/.gitconfig");
    let expected: Vec<(bool, Vec<String>)> = vec![
        (
            false,
            owned(&[
                "merge-tree",
                "--write-tree",
                "-z",
                "--name-only",
                "--no-messages",
                &format!("--merge-base={OID}"),
                "--end-of-options",
                NEW,
                OID,
            ]),
        ),
        (
            false,
            signed(&[
                "commit-tree",
                "--no-gpg-sign",
                "-p",
                NEW,
                "--end-of-options",
                OID,
            ]),
        ),
        (
            false,
            signed(&[
                "update-ref",
                "--no-deref",
                "-m",
                &format!("CrazyAgent: accept {ID}"),
                "--end-of-options",
                "refs/heads/main",
                NEW,
                OID,
            ]),
        ),
        (
            false,
            owned(&[
                "update-ref",
                "--no-deref",
                "--end-of-options",
                &format!("refs/landing/pending/{ID}"),
                NEW,
            ]),
        ),
        (
            false,
            owned(&[
                "update-ref",
                "--no-deref",
                "-d",
                "--end-of-options",
                &format!("refs/landing/discarded/{ID}"),
                OID,
            ]),
        ),
        (
            false,
            owned(&["read-tree", "-u", "-m", "--end-of-options", OID, NEW]),
        ),
        (
            true,
            owned(&["read-tree", "-u", "-m", "--end-of-options", OID, NEW]),
        ),
        (
            false,
            owned(&[
                "diff-index",
                "--cached",
                "--quiet",
                "--ignore-submodules=none",
                "--end-of-options",
                OID,
                "--",
            ]),
        ),
        (
            false,
            owned(&["merge-base", "--is-ancestor", "--end-of-options", OID, NEW]),
        ),
        (
            false,
            owned(&[
                "show",
                "-s",
                "--no-show-signature",
                "--format=%s",
                "--end-of-options",
                OID,
            ]),
        ),
        (
            false,
            owned(&[
                "rev-parse",
                "--verify",
                "-q",
                "--end-of-options",
                &format!("{OID}^1"),
            ]),
        ),
        (false, owned(&["config", "--get", "user.name"])),
        (
            false,
            owned(&[
                "config",
                "--includes",
                "--file",
                &config,
                "--get",
                "user.email",
            ]),
        ),
        (false, owned(&["read-tree", "--end-of-options", OID])),
        (false, owned(&["update-index", "-z", "--index-info"])),
        (false, owned(&["write-tree"])),
        (false, owned(&["update-index", "-z", "--index-info"])),
        (
            false,
            owned(&[
                "check-attr",
                "-z",
                "--stdin",
                &format!("--source={OID}"),
                "filter",
                "merge",
            ]),
        ),
    ];
    let verbs = write_verbs();
    assert_eq!(verbs.len(), expected.len());
    for (verb, (leased, tail)) in verbs.iter().zip(expected) {
        let mut want = head.clone();
        if leased {
            want.extend(scoped.clone());
        }
        want.extend(tail);
        assert_eq!(words(verb).unwrap(), want, "{verb:?}");
    }
    let sha256 = words(&Verb::KeepRef {
        kind: RefKind::Discarded,
        id: ID.to_owned(),
        new: OID256.to_owned(),
    })
    .unwrap();
    assert_eq!(sha256.last().unwrap(), OID256);
    let two = words(&Verb::CommitTree {
        tree: OID.to_owned(),
        parents: vec![NEW.to_owned(), OID.to_owned()],
        identity: crate::engine_identity(),
    })
    .unwrap();
    assert_eq!(
        &two[head.len()..],
        &owned(&[
            "-c",
            "user.name=CrazyAgent",
            "-c",
            "user.email=engine@crazyagent.invalid",
            "-c",
            "author.name=CrazyAgent",
            "-c",
            "author.email=engine@crazyagent.invalid",
            "-c",
            "committer.name=CrazyAgent",
            "-c",
            "committer.email=engine@crazyagent.invalid",
            "commit-tree",
            "--no-gpg-sign",
            "-p",
            NEW,
            "-p",
            OID,
            "--end-of-options",
            OID,
        ])[..]
    );
    let reflogs: Vec<String> = [Why::Accept, Why::Undo, Why::CommitFirst, Why::Reset]
        .into_iter()
        .map(|why| {
            let built = words(&Verb::MoveBranch {
                branch: "main".to_owned(),
                new: NEW.to_owned(),
                old: OID.to_owned(),
                why,
                id: ID.to_owned(),
                identity: owner(),
            })
            .unwrap();
            built[built.len() - 5].clone()
        })
        .collect();
    assert_eq!(
        reflogs,
        [
            format!("CrazyAgent: accept {ID}"),
            format!("CrazyAgent: undo {ID}"),
            format!("CrazyAgent: commit first {ID}"),
            format!("CrazyAgent: reset {ID}"),
        ]
    );
    for verb in [
        Verb::IdentityFile {
            key: IdentityKey::Name,
            file: PathBuf::from("relative/.gitconfig"),
        },
        Verb::IdentityFile {
            key: IdentityKey::Name,
            file: at("/home/owner/../x/.gitconfig"),
        },
    ] {
        assert_eq!(words(&verb), Err(PATH_INVALID));
    }
}

#[test]
fn the_commit_message_goes_on_stdin_and_never_in_argv() {
    let text = "Land the parser\n\nBody line";
    let stdin = super::message(text).unwrap();
    assert_eq!(stdin, b"Land the parser\n\nBody line\n".to_vec());
    for verb in write_verbs() {
        let built = words(&verb).unwrap();
        assert!(
            !built.iter().any(|word| word.contains("Land the parser")),
            "{verb:?}"
        );
    }
    let full = "x".repeat(super::MESSAGE_BYTES_MAX);
    assert_eq!(
        super::message(&full).unwrap().len(),
        super::MESSAGE_BYTES_MAX + 1
    );
    let over = "x".repeat(super::MESSAGE_BYTES_MAX + 1);
    for bad in [over.as_str(), "", " \n\t", "a\0b"] {
        assert_eq!(super::message(bad), Err(super::MESSAGE_INVALID), "{bad:?}");
    }

    let at_bound = "n".repeat(IDENTITY_BYTES_MAX);
    let over_bound = "n".repeat(IDENTITY_BYTES_MAX + 1);
    let commit = |name: &str, email: &str| Verb::CommitTree {
        tree: OID.to_owned(),
        parents: vec![NEW.to_owned()],
        identity: Identity {
            name: name.to_owned(),
            email: email.to_owned(),
        },
    };
    assert!(words(&commit(&at_bound, "o@example.invalid")).is_ok());
    let bad_values = [
        "",
        "   ",
        over_bound.as_str(),
        "Repo\nOwner",
        "Repo\u{7f}",
        "Repo <x>",
        "a>b",
        "a<b",
    ];
    for bad in bad_values {
        assert_eq!(
            words(&commit(bad, "o@example.invalid")),
            Err(IDENTITY_INVALID),
            "{bad:?}"
        );
        assert_eq!(
            words(&commit("Repo Owner", bad)),
            Err(IDENTITY_INVALID),
            "{bad:?}"
        );
        let moved = Verb::MoveBranch {
            branch: "main".to_owned(),
            new: NEW.to_owned(),
            old: OID.to_owned(),
            why: Why::Accept,
            id: ID.to_owned(),
            identity: Identity {
                name: bad.to_owned(),
                email: "o@example.invalid".to_owned(),
            },
        };
        assert_eq!(words(&moved), Err(IDENTITY_INVALID), "{bad:?}");
    }
    assert_eq!(
        words(&commit("-Owner", "o@example.invalid")),
        Err(OPTION_SHAPED)
    );
    assert_eq!(
        crate::engine_identity(),
        Identity {
            name: "CrazyAgent".to_owned(),
            email: "engine@crazyagent.invalid".to_owned(),
        }
    );
}

#[test]
fn the_merge_tree_reader_reads_the_tree_and_conflicts_and_refuses_the_rest() {
    let clean = format!("{OID}\0");
    let read = merged(clean.as_bytes(), 0).unwrap();
    assert_eq!(read.tree, OID);
    assert!(!read.conflict);
    assert!(read.conflicts.is_empty());
    let pathless = merged(clean.as_bytes(), 1).unwrap();
    assert_eq!(pathless.tree, OID);
    assert!(pathless.conflict);
    assert!(pathless.conflicts.is_empty());
    let wide = format!("{OID256}\0");
    assert_eq!(merged(wide.as_bytes(), 0).unwrap().tree, OID256);

    let conflicted = format!("{OID}\0src/a.rs\0a b/\u{e9}\0\0");
    let read = merged(conflicted.as_bytes(), 1).unwrap();
    assert_eq!(read.tree, OID);
    assert!(read.conflict);
    assert_eq!(
        read.conflicts,
        vec![&b"src/a.rs"[..], "a b/\u{e9}".as_bytes()]
    );

    let refused = [
        (String::new(), 0),
        (String::new(), 1),
        (format!("{OID}\0x\0"), 0),
        (format!("{OID}\0x\0"), 2),
        (format!("{OID}\0"), -1),
        (format!("{OID}\0"), 128),
        ("0123456\0".to_owned(), 0),
        (format!("{}\0", OID.to_uppercase()), 0),
        (format!("{OID}\n"), 0),
        ("\0".to_owned(), 0),
        (format!("{OID}\0a\0\0b\0"), 1),
        (format!("{OID}\0\0a\0"), 1),
    ];
    for (output, code) in refused {
        assert_eq!(
            merged(output.as_bytes(), code),
            Err(MERGE_TREE_INVALID),
            "{output:?} {code}"
        );
    }

    let long_path = format!("{OID}\0{}\0", "p".repeat(PATH_BYTES_MAX + 1));
    assert_eq!(merged(long_path.as_bytes(), 1), Err(MERGE_TREE_TOO_LARGE));
    let mut many = format!("{OID}\0");
    for at in 0..=crate::diff::FILES_MAX {
        many.push_str(&format!("{at}\0"));
    }
    assert!(many.len() <= crate::LISTING_BYTES_MAX);
    assert_eq!(merged(many.as_bytes(), 1), Err(MERGE_TREE_TOO_LARGE));
    let mut big = format!("{OID}\0").into_bytes();
    while big.len() <= crate::LISTING_BYTES_MAX {
        big.extend_from_slice(&[b'p'; 4000]);
        big.push(0);
    }
    assert_eq!(merged(&big, 1), Err(MERGE_TREE_TOO_LARGE));
}

#[test]
fn no_write_verb_forces_resets_or_cleans() {
    let banned = [
        "-f",
        "--force",
        "--force-remove",
        "--hard",
        "reset",
        "clean",
        "prune",
        "gc",
        "checkout",
        "stash",
        "rebase",
    ];
    let mut checked = 0;
    for verb in write_verbs() {
        let built = words(&verb).unwrap();
        for word in &built {
            assert!(!banned.contains(&word.as_str()), "{verb:?} {word}");
        }
        checked += 1;
    }
    assert_eq!(checked, 18);
}

#[test]
fn a_configured_filter_or_merge_driver_reads_as_configured() {
    assert_eq!(configured(b""), Ok(false));
    let quiet = b"a.rs\0filter\0unspecified\0a.rs\0merge\0unspecified\0\
b.bin\0filter\0unset\0b.bin\0merge\0union\0\
c\0merge\0set\0c\0merge\0unset\0c\0merge\0text\0c\0merge\0binary\0";
    assert_eq!(configured(quiet), Ok(false));
    let driven = [
        &b"big.psd\0filter\0lfs\0"[..],
        &b"a.rs\0merge\0ours-driver\0"[..],
        &b"a.rs\0filter\0unspecified\0x\0filter\0set\0"[..],
    ];
    for output in driven {
        assert_eq!(configured(output), Ok(true), "{output:?}");
    }
    let invalid = [
        &b"a.rs\0filter\0"[..],
        &b"a.rs\0filter\0lfs"[..],
        &b"a.rs\0diff\0set\0"[..],
        &b"\0filter\0lfs\0"[..],
        &b"a.rs\0merge\0\0"[..],
        &b"a.rs\0filter\0unset\0b\0"[..],
    ];
    for output in invalid {
        assert_eq!(configured(output), Err(ATTR_INVALID), "{output:?}");
    }
    let mut big = Vec::new();
    while big.len() <= crate::LISTING_BYTES_MAX {
        big.extend_from_slice(b"a.rs\0filter\0unspecified\0");
    }
    assert_eq!(configured(&big), Err(ATTR_TOO_LARGE));
}

#[test]
fn a_zero_object_never_moves_keeps_or_drops_a_ref() {
    let mut refused = 0;
    for zero in ["0".repeat(40), "0".repeat(64)] {
        let verbs = [
            Verb::MoveBranch {
                branch: "main".to_owned(),
                new: zero.clone(),
                old: OID.to_owned(),
                why: Why::Accept,
                id: ID.to_owned(),
                identity: owner(),
            },
            Verb::KeepRef {
                kind: RefKind::Pending,
                id: ID.to_owned(),
                new: zero.clone(),
            },
            Verb::DropRef {
                kind: RefKind::Discarded,
                id: ID.to_owned(),
                old: zero.clone(),
            },
        ];
        for verb in verbs {
            assert_eq!(words(&verb), Err(COMMIT_INVALID), "{verb:?}");
            refused += 1;
        }
        let removal = super::index_info(&[IndexEntry {
            mode: 0,
            oid: zero.clone(),
            path: "gone.txt".to_owned(),
        }])
        .unwrap();
        assert_eq!(removal, format!("000000 {zero}\tgone.txt\0").into_bytes());
    }
    assert_eq!(refused, 6);
    let almost = format!("{}1", "0".repeat(39));
    let built = words(&Verb::MoveBranch {
        branch: "main".to_owned(),
        new: almost.clone(),
        old: OID.to_owned(),
        why: Why::Undo,
        id: ID.to_owned(),
        identity: owner(),
    })
    .unwrap();
    assert_eq!(&built[built.len() - 2..], &owned(&[&almost, OID])[..]);
    let kept = words(&Verb::KeepRef {
        kind: RefKind::Pending,
        id: ID.to_owned(),
        new: NEW.to_owned(),
    })
    .unwrap();
    assert_eq!(kept.last().unwrap(), NEW);
}
