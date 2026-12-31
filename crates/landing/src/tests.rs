use super::*;
use std::ffi::OsString;
use std::path::PathBuf;

/// A full SHA-1 object id the rows use as a valid commit.
const OID: &str = "0123456789abcdef0123456789abcdef01234567";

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

/// The lease the rows build every lease-scoped verb with.
fn lease() -> Lease {
    Lease {
        gitdir: at("/w/repo/.git/worktrees/lease"),
        path: at("/w/lease"),
    }
}

/// One of every verb, each with valid values.
fn verbs() -> Vec<Verb> {
    vec![
        Verb::Toplevel,
        Verb::ConfigList,
        Verb::ConfigWorktreeOn,
        Verb::Head,
        Verb::BranchRefs {
            branch: "feat/x".to_owned(),
        },
        Verb::BranchCommit {
            branch: "feat/x".to_owned(),
        },
        Verb::Add {
            branch: "feat/x".to_owned(),
            path: at("/w/lease"),
            commit: OID.to_owned(),
        },
        Verb::TreeList {
            commit: OID.to_owned(),
        },
        Verb::Links {
            tree: OID.to_owned(),
        },
        Verb::CatFileBatch,
        Verb::List,
        Verb::ReadTree {
            lease: lease(),
            commit: OID.to_owned(),
        },
        Verb::SkipWorktree {
            lease: lease(),
            paths: vec!["docs/link".to_owned(), "a b/c".to_owned()],
        },
        Verb::Gone { lease: lease() },
        Verb::IndexInfo { lease: lease() },
        Verb::Refresh { lease: lease() },
        Verb::DiffFiles { lease: lease() },
    ]
}

/// A verb's argv as text. Inputs: the prefix and the verb. Output: the words, or the
/// refusal code.
fn words(prefix: &Prefix, verb: &Verb) -> Result<Vec<String>, &'static str> {
    argv(prefix, verb).map(|built: Vec<OsString>| {
        built
            .into_iter()
            .map(|word| word.into_string().unwrap())
            .collect()
    })
}

/// Every caller value LQ-R6 covers, one verb per field with that field option-shaped:
/// branch, commit, path, each lease path, each skip path, the repository and the `none`
/// value. Input: the option-shaped value. Output: the prefixes and verbs.
fn with_each_field(value: &str) -> Vec<(Prefix, Verb)> {
    let text = value.to_owned();
    let path = PathBuf::from(value);
    let bad_lease = |gitdir: PathBuf, at_path: PathBuf| Lease {
        gitdir,
        path: at_path,
    };
    vec![
        (
            prefix(),
            Verb::BranchRefs {
                branch: text.clone(),
            },
        ),
        (
            prefix(),
            Verb::BranchCommit {
                branch: text.clone(),
            },
        ),
        (
            prefix(),
            Verb::Add {
                branch: text.clone(),
                path: at("/w/lease"),
                commit: OID.to_owned(),
            },
        ),
        (
            prefix(),
            Verb::Add {
                branch: "feat/x".to_owned(),
                path: path.clone(),
                commit: OID.to_owned(),
            },
        ),
        (
            prefix(),
            Verb::Add {
                branch: "feat/x".to_owned(),
                path: at("/w/lease"),
                commit: text.clone(),
            },
        ),
        (
            prefix(),
            Verb::TreeList {
                commit: text.clone(),
            },
        ),
        (prefix(), Verb::Links { tree: text.clone() }),
        (
            prefix(),
            Verb::ReadTree {
                lease: lease(),
                commit: text.clone(),
            },
        ),
        (
            prefix(),
            Verb::Refresh {
                lease: bad_lease(path.clone(), at("/w/lease")),
            },
        ),
        (
            prefix(),
            Verb::Refresh {
                lease: bad_lease(at("/w/repo/.git/worktrees/lease"), path.clone()),
            },
        ),
        (
            prefix(),
            Verb::SkipWorktree {
                lease: lease(),
                paths: vec!["docs/link".to_owned(), text.clone()],
            },
        ),
        (
            prefix(),
            Verb::IndexInfo {
                lease: bad_lease(path.clone(), at("/w/lease")),
            },
        ),
        (
            prefix(),
            Verb::Gone {
                lease: bad_lease(at("/w/repo/.git/worktrees/lease"), path.clone()),
            },
        ),
        (
            Prefix {
                repo: path.clone(),
                none: none(),
                hooks: Vec::new(),
            },
            Verb::Head,
        ),
        (
            Prefix {
                repo: at("/w/repo"),
                none: text.clone(),
                hooks: Vec::new(),
            },
            Verb::Head,
        ),
    ]
}

/// LQ-R6: an option-shaped value in any caller field of any verb is refused before any
/// other check, so no caller value can reach git as an option.
#[test]
fn an_option_shaped_caller_value_is_refused_or_passed_after_the_separator() {
    let mut refused = 0;
    for value in OPTION_SHAPED_VALUES {
        for (prefix, verb) in with_each_field(value) {
            assert_eq!(
                words(&prefix, &verb).unwrap_err(),
                OPTION_SHAPED,
                "{value:?} in {verb:?} with {prefix:?}"
            );
            refused += 1;
        }
    }
    assert_eq!(refused, OPTION_SHAPED_VALUES.len() * 15);
    for verb in verbs() {
        let built = words(&prefix(), &verb).unwrap();
        assert!(
            built
                .iter()
                .all(|word| !OPTION_SHAPED_VALUES.contains(&word.as_str())),
            "{built:?}"
        );
    }
}

/// A branch name `git check-ref-format` refuses, an empty one and one over the bound are
/// refused in every verb that takes a branch, and so are the glob characters a
/// `for-each-ref` pattern would read; a plain name passes.
#[test]
fn a_branch_name_git_refuses_is_refused() {
    let long = "b".repeat(BRANCH_BYTES_MAX + 1);
    let refused = [
        "",
        "@",
        "a..b",
        "a@{b",
        "x.lock",
        "a/x.lock",
        "a\u{1}b",
        "a\u{7f}b",
        "a b",
        "a~b",
        "a^b",
        "a:b",
        "a?b",
        "a*b",
        "a[b",
        "a\\b",
        "a/",
        "a//b",
        ".a",
        "a/.b",
        "a.",
        long.as_str(),
    ];
    for branch in refused {
        for verb in [
            Verb::BranchRefs {
                branch: branch.to_owned(),
            },
            Verb::BranchCommit {
                branch: branch.to_owned(),
            },
            Verb::Add {
                branch: branch.to_owned(),
                path: at("/w/lease"),
                commit: OID.to_owned(),
            },
        ] {
            assert_eq!(
                words(&prefix(), &verb).unwrap_err(),
                BRANCH_INVALID,
                "{branch:?} in {verb:?}"
            );
        }
    }
    let longest = "b".repeat(BRANCH_BYTES_MAX);
    for branch in [
        "main",
        "feat/x",
        "a.b",
        "a-b",
        "a_b/c.d",
        "v2.5",
        longest.as_str(),
    ] {
        assert!(
            words(
                &prefix(),
                &Verb::BranchCommit {
                    branch: branch.to_owned()
                }
            )
            .is_ok(),
            "{branch:?}"
        );
    }
}

/// A repository, worktree or lease path that is relative, climbs, holds a `.` component, a
/// NUL or more bytes than the bound is refused, and so is a skip path that is absolute or
/// climbs, and a skip list over its bound.
#[test]
fn a_path_that_is_relative_or_climbs_is_refused() {
    let long = native(&format!("/w/{}", "p".repeat(PATH_BYTES_MAX)));
    let refused = [
        PathBuf::from("repo"),
        PathBuf::from("w/repo"),
        PathBuf::from(""),
        at("/w/../etc"),
        at("/w/./repo"),
        PathBuf::from(native("/w/re\0po")),
        PathBuf::from(long),
    ];
    for path in &refused {
        let cases = [
            (
                Prefix {
                    repo: path.clone(),
                    none: none(),
                    hooks: Vec::new(),
                },
                Verb::Head,
            ),
            (
                prefix(),
                Verb::Add {
                    branch: "feat/x".to_owned(),
                    path: path.clone(),
                    commit: OID.to_owned(),
                },
            ),
            (
                prefix(),
                Verb::Refresh {
                    lease: Lease {
                        gitdir: path.clone(),
                        path: at("/w/lease"),
                    },
                },
            ),
            (
                prefix(),
                Verb::DiffFiles {
                    lease: Lease {
                        gitdir: at("/w/repo/.git/worktrees/lease"),
                        path: path.clone(),
                    },
                },
            ),
        ];
        for (prefix, verb) in cases {
            assert_eq!(
                words(&prefix, &verb).unwrap_err(),
                PATH_INVALID,
                "{path:?} in {verb:?}"
            );
        }
    }
    for skip in ["", "/etc/passwd", "../x", "a/../b", "./a", "a/./b", "a\0b"] {
        let verb = Verb::SkipWorktree {
            lease: lease(),
            paths: vec![skip.to_owned()],
        };
        assert_eq!(
            words(&prefix(), &verb).unwrap_err(),
            PATH_INVALID,
            "{skip:?}"
        );
    }
    let full = Verb::SkipWorktree {
        lease: lease(),
        paths: (0..SKIP_PATHS_MAX).map(|n| format!("l/{n}")).collect(),
    };
    assert!(words(&prefix(), &full).is_ok());
    let over = Verb::SkipWorktree {
        lease: lease(),
        paths: (0..=SKIP_PATHS_MAX).map(|n| format!("l/{n}")).collect(),
    };
    assert_eq!(words(&prefix(), &over).unwrap_err(), TOO_MANY);
    let empty = Verb::SkipWorktree {
        lease: lease(),
        paths: Vec::new(),
    };
    assert_eq!(words(&prefix(), &empty).unwrap_err(), TOO_MANY);
}

/// Every verb builds the fixed hardening prefix, then its fixed words, then its caller
/// values after `--` or `--end-of-options` where git takes one, pinned word for word.
#[test]
fn every_verb_builds_its_fixed_words_then_the_separator() {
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
    for event in hooks::EVENTS {
        head.extend(["-c".to_owned(), format!("hook.{event}.enabled=false")]);
    }
    head.extend([
        "--git-dir".to_owned(),
        git_dir,
        "--work-tree".to_owned(),
        repo,
    ]);
    assert_eq!(head.len(), 36 + 2 * 28);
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
        path.clone(),
    ];
    let tails: Vec<(bool, Vec<String>)> = [
        (false, vec!["rev-parse", "--show-toplevel"]),
        (
            false,
            vec!["config", "--local", "--no-includes", "--null", "--list"],
        ),
        (
            false,
            vec!["config", "--local", "extensions.worktreeConfig", "true"],
        ),
        (false, vec!["rev-parse", "--verify", "HEAD^{commit}"]),
        (
            false,
            vec!["for-each-ref", "--format=%(refname)", "refs/heads/feat/x"],
        ),
        (
            false,
            vec![
                "rev-parse",
                "--verify",
                "--end-of-options",
                "refs/heads/feat/x^{commit}",
            ],
        ),
        (
            false,
            vec![
                "worktree",
                "add",
                "--no-checkout",
                "-b",
                "feat/x",
                "--",
                "@PATH",
                OID,
            ],
        ),
        (false, vec!["ls-tree", "-r", "-z", "-l", OID]),
        (false, vec!["ls-tree", "-r", "-d", "-z", OID]),
        (false, vec!["cat-file", "--batch"]),
        (false, vec!["worktree", "list", "--porcelain", "-z"]),
        (true, vec!["read-tree", OID]),
        (
            true,
            vec![
                "update-index",
                "--skip-worktree",
                "--",
                "docs/link",
                "a b/c",
            ],
        ),
        (
            true,
            vec![
                "diff-files",
                "--raw",
                "-z",
                "--no-abbrev",
                "--diff-filter=D",
                "--ignore-submodules=all",
            ],
        ),
        (true, vec!["update-index", "-z", "--index-info"]),
        (true, vec!["update-index", "-q", "--refresh"]),
        (true, vec!["diff-files", "--name-only", "-z"]),
    ]
    .into_iter()
    .map(|(leased, tail)| {
        let tail = tail
            .into_iter()
            .map(|word| {
                if word == "@PATH" {
                    path.clone()
                } else {
                    word.to_owned()
                }
            })
            .collect();
        (leased, tail)
    })
    .collect();
    let built = verbs();
    assert_eq!(built.len(), tails.len());
    for (verb, (leased, tail)) in built.iter().zip(tails) {
        let mut expected = head.clone();
        if leased {
            expected.extend(scoped.iter().cloned());
        }
        expected.extend(tail);
        assert_eq!(words(&prefix(), verb).unwrap(), expected, "{verb:?}");
    }
}

/// The `worktree list --porcelain -z` parser reads each record, skips a label it does not
/// know, refuses a malformed record and refuses input over its byte or entry bound.
#[test]
fn the_porcelain_list_parser_reads_entries_and_refuses_oversize_input() {
    let main = native("/w/repo");
    let leased = native("/w/lease");
    let bare = native("/w/bare.git");
    let text = format!(
        "worktree {main}\0HEAD {OID}\0branch refs/heads/main\0\0\
         worktree {leased}\0HEAD {OID}\0detached\0locked held by an agent\0prunable\0\
         later-label some value\0\0\
         worktree {bare}\0bare\0\0"
    );
    let entries = listing(text.as_bytes()).unwrap();
    assert_eq!(
        entries,
        vec![
            Entry {
                path: PathBuf::from(&main),
                head: Some(OID.to_owned()),
                branch: Some("main".to_owned()),
                detached: false,
                bare: false,
                locked: false,
                prunable: false,
            },
            Entry {
                path: PathBuf::from(&leased),
                head: Some(OID.to_owned()),
                branch: None,
                detached: true,
                bare: false,
                locked: true,
                prunable: true,
            },
            Entry {
                path: PathBuf::from(&bare),
                head: None,
                branch: None,
                detached: false,
                bare: true,
                locked: false,
                prunable: false,
            },
        ]
    );
    assert_eq!(listing(b""), Ok(Vec::new()));
    let malformed = [
        format!("HEAD {OID}\0\0"),
        "worktree relative\0\0".to_owned(),
        format!("worktree {main}\0HEAD nothex\0\0"),
        format!("worktree {main}\0branch refs/tags/v1\0\0"),
        format!("worktree {main}\0branch refs/heads/a..b\0\0"),
        format!("worktree {main}\0 no label\0\0"),
        format!("worktree {main}\0HEAD {OID}\0"),
        format!("worktree {main}\0\0worktree {leased}"),
        "\u{ff}".to_owned(),
    ];
    for bytes in &malformed {
        assert_eq!(
            listing(bytes.as_bytes()).unwrap_err(),
            LISTING_INVALID,
            "{bytes:?}"
        );
    }
    let record = format!("worktree {main}\0HEAD {OID}\0detached\0\0");
    assert!(listing(record.repeat(LISTING_ENTRIES_MAX).as_bytes()).is_ok());
    assert_eq!(
        listing(record.repeat(LISTING_ENTRIES_MAX + 1).as_bytes()).unwrap_err(),
        LISTING_TOO_LARGE
    );
    let skipped = format!(
        "worktree {main}\0later {}\0\0",
        "x".repeat(LISTING_BYTES_MAX)
    );
    assert_eq!(listing(skipped.as_bytes()).unwrap_err(), LISTING_TOO_LARGE);
}

/// No verb runs a prune, a remove or a forced or detached add: start fresh never deletes
/// or overwrites what it did not create.
#[test]
fn no_verb_prunes_or_forces() {
    let forbidden = [
        "prune", "remove", "--force", "-f", "-B", "--detach", "--orphan",
    ];
    let mut checked = 0;
    for verb in verbs() {
        let built = words(&prefix(), &verb).unwrap();
        for word in &built {
            assert!(!forbidden.contains(&word.as_str()), "{word} in {verb:?}");
        }
        checked += 1;
    }
    assert_eq!(checked, 17);
}

/// A commit that is not 40 or 64 lower-case hex is refused in every verb that takes one,
/// and the `rev-parse` readers take exactly one id or one absolute folder and a newline.
#[test]
fn a_commit_that_is_not_full_hex_is_refused_and_rev_parse_reads_one_id() {
    let long = "a".repeat(64);
    let refused = [
        "".to_owned(),
        OID[..39].to_owned(),
        format!("{OID}0"),
        OID.to_uppercase(),
        "g".repeat(40),
        "a".repeat(63),
        "a".repeat(65),
        "HEAD".to_owned(),
        format!("{OID}^{{commit}}"),
    ];
    for commit in &refused {
        for verb in [
            Verb::TreeList {
                commit: commit.clone(),
            },
            Verb::Links {
                tree: commit.clone(),
            },
            Verb::ReadTree {
                lease: lease(),
                commit: commit.clone(),
            },
            Verb::Add {
                branch: "feat/x".to_owned(),
                path: at("/w/lease"),
                commit: commit.clone(),
            },
        ] {
            assert_eq!(
                words(&prefix(), &verb).unwrap_err(),
                COMMIT_INVALID,
                "{commit:?} in {verb:?}"
            );
        }
    }
    for commit in [OID, long.as_str()] {
        assert!(
            words(
                &prefix(),
                &Verb::TreeList {
                    commit: commit.to_owned()
                }
            )
            .is_ok()
        );
        assert_eq!(
            object_id(format!("{commit}\n").as_bytes()),
            Ok(commit.to_owned())
        );
    }
    for bytes in [
        OID.to_owned(),
        format!("{OID}\n{OID}\n"),
        format!("{}\n", OID.to_uppercase()),
        "\n".to_owned(),
        String::new(),
    ] {
        assert_eq!(
            object_id(bytes.as_bytes()).unwrap_err(),
            COMMIT_INVALID,
            "{bytes:?}"
        );
    }
    let folder = native("/w/repo");
    assert_eq!(
        toplevel(format!("{folder}\n").as_bytes()),
        Ok(PathBuf::from(&folder))
    );
    let long_folder = native(&format!("/w/{}", "p".repeat(PATH_BYTES_MAX)));
    for bytes in [
        folder.clone(),
        "w/repo\n".to_owned(),
        format!("{folder}\n{folder}\n"),
        format!("{long_folder}\n"),
        "\n".to_owned(),
    ] {
        assert_eq!(
            toplevel(bytes.as_bytes()).unwrap_err(),
            PATH_INVALID,
            "{bytes:?}"
        );
    }
}

#[test]
fn a_caller_value_spelled_like_a_git_word_builds() {
    let paths: Vec<String> = ["prune", "--force", "refs/crazyagent/x", "remove"]
        .iter()
        .map(|path| (*path).to_owned())
        .collect();
    let skipped = words(
        &prefix(),
        &Verb::SkipWorktree {
            lease: lease(),
            paths: vec![paths[0].clone(), paths[2].clone(), paths[3].clone()],
        },
    )
    .unwrap();
    let dashes = skipped.iter().position(|word| word == "--").unwrap();
    assert_eq!(
        &skipped[dashes + 1..],
        &[paths[0].clone(), paths[2].clone(), paths[3].clone()][..]
    );
    let added = words(
        &prefix(),
        &Verb::Add {
            branch: "prune".to_owned(),
            path: at("/w/lease"),
            commit: OID.to_owned(),
        },
    )
    .unwrap();
    let named = added.iter().position(|word| word == "-b").unwrap();
    assert_eq!(added[named + 1], "prune");
    for verb in [
        Verb::BranchRefs {
            branch: "prune".to_owned(),
        },
        Verb::BranchCommit {
            branch: "prune".to_owned(),
        },
    ] {
        let built = words(&prefix(), &verb).unwrap();
        assert!(
            built
                .iter()
                .any(|word| word.starts_with("refs/heads/prune")),
            "{verb:?}"
        );
    }
    let forced = words(
        &prefix(),
        &Verb::SkipWorktree {
            lease: lease(),
            paths: vec![paths[1].clone()],
        },
    );
    assert_eq!(forced, Err(OPTION_SHAPED));
}

/// Carrying an agent's commits over names one branch and the commit it leaves out, reads
/// only the leased repository, and checks every object it adds; no ref is written.
#[test]
fn packing_and_adding_an_agents_commits_builds_exact_words() {
    let pack = Verb::Bundle {
        lease: lease(),
        file: at("/w/import.bundle"),
        base: OID.to_owned(),
        branch: "agent/ag-1".to_owned(),
    };
    let built = words(&prefix(), &pack).unwrap();
    let tail = [
        "bundle".to_owned(),
        "create".to_owned(),
        native("/w/import.bundle"),
        "refs/heads/agent/ag-1".to_owned(),
        format!("^{OID}"),
    ];
    assert_eq!(built[built.len() - tail.len()..], tail);
    let add = Verb::Unbundle {
        lease: None,
        file: at("/w/import.bundle"),
    };
    let built = words(&prefix(), &add).unwrap();
    assert_eq!(built.last(), Some(&native("/w/import.bundle")));
    let check = Verb::CheckPack {
        lease: lease(),
        pack: at("/w/p.pack"),
        index: at("/w/p.idx"),
    };
    let built = words(&prefix(), &check).unwrap();
    let tail = [
        "index-pack".to_owned(),
        "--strict".to_owned(),
        "-o".to_owned(),
        native("/w/p.idx"),
        native("/w/p.pack"),
    ];
    assert_eq!(built[built.len() - tail.len()..], tail);
    for bad in ["-x", "a..b"] {
        let pack = Verb::Bundle {
            lease: lease(),
            file: at("/w/import.bundle"),
            base: OID.to_owned(),
            branch: bad.to_owned(),
        };
        assert!(words(&prefix(), &pack).is_err(), "{bad}");
    }
}

#[test]
fn the_whole_reads_write_to_a_named_file_and_take_no_option_as_a_value() {
    let out = at("/w/home/out");
    let file = format!("--output={}", native("/w/home/out"));
    let patch = Verb::Patch {
        from: OID.to_owned(),
        to: OID.to_owned(),
        file: out.clone(),
    };
    let changed = |renames| Verb::Changed {
        from: OID.to_owned(),
        to: OID.to_owned(),
        renames,
        file: out.clone(),
    };
    let ends = |verb: &Verb, tail: &[&str]| {
        let built = words(&prefix(), verb).unwrap();
        assert!(
            built.ends_with(&tail.iter().map(|w| (*w).to_owned()).collect::<Vec<_>>()),
            "{built:?}"
        );
    };
    ends(
        &patch,
        &[
            "--no-color",
            "--ignore-submodules=none",
            &file,
            "--end-of-options",
            OID,
            OID,
            "--",
        ],
    );
    ends(
        &changed(true),
        &[
            "--no-abbrev",
            "--ignore-submodules=none",
            "-M",
            &file,
            "--end-of-options",
            OID,
            OID,
        ],
    );
    ends(
        &changed(false),
        &["--no-renames", &file, "--end-of-options", OID, OID],
    );
    let may = Verb::MaySwitch {
        lease: lease(),
        from: OID.to_owned(),
        to: OID.to_owned(),
    };
    ends(
        &may,
        &["read-tree", "-n", "-u", "-m", "--end-of-options", OID, OID],
    );
    let tree = format!("{OID}^{{tree}}");
    ends(
        &Verb::TreeOf {
            commit: OID.to_owned(),
        },
        &["rev-parse", "--verify", "--end-of-options", &tree],
    );
    let relative = Verb::Patch {
        from: OID.to_owned(),
        to: OID.to_owned(),
        file: PathBuf::from("out"),
    };
    assert_eq!(words(&prefix(), &relative), Err(PATH_INVALID));
    for value in OPTION_SHAPED_VALUES {
        let shaped = Verb::Changed {
            from: value.to_owned(),
            to: OID.to_owned(),
            renames: true,
            file: out.clone(),
        };
        assert_eq!(words(&prefix(), &shaped), Err(OPTION_SHAPED));
        let shaped = Verb::MaySwitch {
            lease: lease(),
            from: OID.to_owned(),
            to: value.to_owned(),
        };
        assert_eq!(words(&prefix(), &shaped), Err(OPTION_SHAPED));
    }
}

/// The best common commits are read in the leased repository when one is given, of full commits
/// alone, at least two and not too many, and writes nothing.
#[test]
fn common_commits_are_asked_of_full_commits() {
    let among = |lease: Option<Lease>, commit: &str, others: usize| Verb::MergeBase {
        lease,
        commit: commit.to_owned(),
        others: vec![OID.to_owned(); others],
    };
    let shared = |lease: Option<Lease>, commit: &str| among(lease, commit, 2);
    let built = words(&prefix(), &shared(Some(lease()), OID)).unwrap();
    let tail = ["merge-base", "--all", "--end-of-options", OID, OID, OID].map(str::to_owned);
    assert_eq!(built[built.len() - tail.len()..], tail);
    assert!(
        built.contains(&native("/w/repo/.git/worktrees/lease")),
        "{built:?}"
    );
    assert!(!shared(None, OID).writes());
    assert_eq!(words(&prefix(), &shared(None, "main")), Err(COMMIT_INVALID));
    assert_eq!(words(&prefix(), &shared(None, "-x")), Err(OPTION_SHAPED));
    words(&prefix(), &among(None, OID, TIPS_MAX)).unwrap();
    for others in [0, TIPS_MAX + 1] {
        assert_eq!(words(&prefix(), &among(None, OID, others)), Err(TOO_MANY));
    }
}

#[test]
fn printed_commits_are_read_whole_or_refused() {
    let line = format!("{OID}\n");
    assert_eq!(object_ids(b""), Ok(Vec::new()));
    assert_eq!(
        object_ids(line.repeat(2).as_bytes()),
        Ok(vec![OID.to_owned(); 2])
    );
    for bad in [
        OID.to_owned(),
        format!("{line}\n"),
        format!("{line}short\n"),
    ] {
        assert_eq!(object_ids(bad.as_bytes()), Err(COMMIT_INVALID), "{bad:?}");
    }
    let many = line.repeat(TIPS_MAX + 1);
    assert_eq!(object_ids(many.as_bytes()), Err(TOO_MANY));
}

/// Which commands write in a git folder: every one whose fixed words git writes for, and none
/// that only prints or writes a file the caller names elsewhere.
#[test]
fn a_verb_that_writes_in_a_git_folder_says_so() {
    let lease = || Lease {
        gitdir: at("/r/.git/worktrees/one"),
        path: at("/r/one"),
    };
    let id = || OID.to_owned();
    let name = || "one".to_owned();
    let writing = [
        Verb::ConfigWorktreeOn,
        Verb::PrivateWrite,
        Verb::Add {
            branch: name(),
            path: at("/r/one"),
            commit: id(),
        },
        Verb::ReadTree {
            lease: lease(),
            commit: id(),
        },
        Verb::Refresh { lease: lease() },
        Verb::MergeTree {
            base: id(),
            ours: id(),
            theirs: id(),
        },
        Verb::SwitchFiles {
            lease: None,
            from: id(),
            to: id(),
        },
        Verb::MaySwitch {
            lease: lease(),
            from: id(),
            to: id(),
        },
        Verb::StageAll {
            eol: false,
            whole: true,
            lease: lease(),
            packed: true,
        },
        Verb::WriteTree { lease: lease() },
        Verb::DropBranch {
            branch: name(),
            old: id(),
        },
        Verb::Unbundle {
            lease: None,
            file: at("/h/pack"),
        },
    ];
    for verb in writing {
        assert!(verb.writes(), "{verb:?}");
    }
    let reading = [
        Verb::Toplevel,
        Verb::ConfigList,
        Verb::Head,
        Verb::List,
        Verb::CurrentBranch,
        Verb::OwnerIdentity,
        Verb::BranchTip { branch: name() },
        Verb::DiffFiles { lease: lease() },
        Verb::Untracked { lease: lease() },
        Verb::Patch {
            from: id(),
            to: id(),
            file: at("/h/patch"),
        },
        Verb::Bundle {
            lease: lease(),
            file: at("/h/pack"),
            base: id(),
            branch: name(),
        },
        Verb::CheckPack {
            lease: lease(),
            pack: at("/h/pack"),
            index: at("/h/index"),
        },
    ];
    for verb in reading {
        assert!(!verb.writes(), "{verb:?}");
    }
}

#[test]
fn a_copy_is_staged_with_what_lies_outside_its_checkout_only_when_all_of_it_is_asked_for() {
    for (whole, more) in [
        (false, &[][..]),
        (true, &["--sparse", "--ignore-errors"][..]),
    ] {
        let verb = Verb::StageAll {
            lease: lease(),
            packed: false,
            eol: false,
            whole,
        };
        let words = words(&prefix(), &verb).expect("words");
        let at = words.iter().position(|word| word == "add").expect("add");
        let tail = [&["--no-warn-embedded-repo", "-A"][..], more].concat();
        assert_eq!(words[at + 1..], tail, "{whole}");
    }
}
