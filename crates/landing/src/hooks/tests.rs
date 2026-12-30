use std::cell::RefCell;
use std::ffi::OsString;
use std::fs;
use std::io::Write as _;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use super::*;
use crate::{IdentityKey, Lease, Prefix, RefKind, Verb, Why, argv, engine_identity};

const ID: &str = "0123456789abcdef0123456789abcdef";
const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

/// Settings beside hooks, filters, merge drivers and `diff.external` that name a program.
const PROGRAMS: [&str; 29] = [
    "alias.show",
    "core.alternateRefsCommand",
    "core.askPass",
    "core.editor",
    "core.gitProxy",
    "core.pager",
    "core.sshCommand",
    "credential.helper",
    "diff.d.command",
    "diff.d.textconv",
    "gc.recentObjectsHook",
    "gpg.program",
    "gpg.ssh.defaultKeyCommand",
    "gpg.ssh.program",
    "gpg.x509.program",
    "imap.tunnel",
    "interactive.diffFilter",
    "man.x.cmd",
    "mergetool.x.cmd",
    "pager.diff-tree",
    "pager.show",
    "remote.origin.receivepack",
    "remote.origin.uploadpack",
    "remote.origin.vcs",
    "sequence.editor",
    "tar.x.command",
    "trailer.x.cmd",
    "trailer.x.command",
    "uploadpack.packObjectsHook",
];

/// What ran at each verb that ran something.
type Seen = Vec<(String, BTreeSet<String>)>;

/// Every git of this computer's search path and the system's own, each once.
fn gits() -> Vec<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut found: Vec<PathBuf> = std::env::split_paths(&path)
        .chain([PathBuf::from("/usr/bin")])
        .map(|folder| folder.join("git"))
        .filter(|git| git.is_file())
        .filter_map(|git| fs::canonicalize(git).ok())
        .collect();
    found.sort();
    found.dedup();
    found
}

/// A project over one git, with a linked worktree's lease.
struct Project {
    git: PathBuf,
    _temp: tempfile::TempDir,
    root: PathBuf,
    lease: Lease,
}

impl Project {
    fn new(git: &Path, file: &str, leading: &[(&str, &str)]) -> Self {
        let temp = tempfile::tempdir().expect("a temp folder");
        let base = fs::canonicalize(temp.path()).expect("resolves");
        let root = base.join("project");
        fs::create_dir(&root).expect("made");
        let lease = Lease {
            gitdir: root.join(".git/worktrees/copy"),
            path: base.join("copy"),
        };
        let project = Self {
            git: git.to_path_buf(),
            _temp: temp,
            root,
            lease,
        };
        project.plain(&["init", "-q", "-b", "main"]);
        fs::write(project.root.join("a.txt"), "one\n").expect("written");
        fs::write(project.root.join(".gitattributes"), "* diff=d\n").expect("written");
        project.plain(&["config", "user.name", "Owner"]);
        project.plain(&["config", "user.email", "owner@example.invalid"]);
        project.plain(&["add", "-A"]);
        project.plain(&["commit", "-qm", "one"]);
        let side = project.plain(&["commit-tree", "-m", "side", "-p", "main", "main^{tree}"]);
        project.plain(&["update-ref", "refs/heads/side", &side]);
        project.planted(file, leading);
        project
    }

    fn command(&self) -> Command {
        let mut command = Command::new(&self.git);
        command
            .current_dir(&self.root)
            .env("HOME", &self.root)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_ATTR_NOSYSTEM", "1")
            .env("GIT_ALLOW_PROTOCOL", "");
        for name in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE"] {
            command.env_remove(name);
        }
        command
    }

    /// Runs the owner's own git. Input: its words. Output: what it printed.
    fn plain(&self, args: &[&str]) -> String {
        let out = self.command().args(args).output().expect("git runs");
        assert!(out.status.success(), "{args:?} {out:?}");
        let text = String::from_utf8(out.stdout).expect("utf-8");
        text.trim().to_owned()
    }

    /// What ran since the last look, each once.
    fn ran(&self) -> BTreeSet<String> {
        let mark = self.root.with_file_name("ran");
        let text = fs::read_to_string(&mark).unwrap_or_default();
        let _ = fs::remove_file(mark);
        let names = text.lines().filter_map(|line| line.split(' ').next());
        names.map(str::to_owned).collect()
    }

    /// Names a program for every event and every setting of [`PROGRAMS`], each adding its own
    /// name to the mark: the hooks in `file`, which `leading` settings bring git to.
    fn planted(&self, file: &str, leading: &[(&str, &str)]) {
        let mark = self.root.with_file_name("ran");
        let git_dir = self.root.join(".git");
        for setting in PROGRAMS {
            let script = self.root.with_file_name(setting);
            let text = format!("#!/bin/sh\necho {setting} >> '{}'\n", mark.display());
            fs::write(&script, text).expect("written");
            fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).expect("mode");
            self.plain(&["config", setting, script.to_str().expect("utf-8")]);
        }
        for (key, value) in leading {
            let key = key.replace("{git}", git_dir.to_str().expect("utf-8"));
            self.plain(&["config", &key, value]);
        }
        let file = git_dir.join(file);
        let mut text = fs::read_to_string(&file).unwrap_or_default();
        for event in EVENTS {
            text.push_str(&format!(
                "[hook \"on.{event} \\\"q\"]\n\tevent = {event}\n\tcommand = echo {event} >> '{}'; true\n",
                mark.display()
            ));
        }
        fs::write(file, text).expect("written");
    }

    /// Runs one verb as the host does, its hooks listed where it stands, or with the switches
    /// taken out. Inputs: the verb, its input and whether the switches stay. Output: what it
    /// printed.
    fn verb(&self, verb: &Verb, input: &[u8], switched: bool) -> Vec<u8> {
        let mut prefix = Prefix {
            repo: self.root.clone(),
            none: "/dev/null".to_owned(),
            hooks: Vec::new(),
        };
        if switched && verb.writes() {
            let own = Lease {
                gitdir: self.root.join(".git"),
                path: self.root.clone(),
            };
            let lease = verb.written().cloned().unwrap_or(own);
            let settings = self.verb(&Verb::EffectiveConfig { lease }, &[], true);
            prefix.hooks = named(&settings).expect("names");
        }
        let mut words = argv(&prefix, verb).expect("words");
        let hook = |word: &OsString| {
            let word = word.to_string_lossy();
            word.starts_with("hook.") && word.ends_with(".enabled=false")
        };
        while let Some(at) = words.iter().position(hook).filter(|_| !switched) {
            words.drain(at - 1..=at);
        }
        let mut child = self
            .command()
            .args(words)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("git starts");
        let mut told = child.stdin.take().expect("piped");
        told.write_all(input).expect("told");
        drop(told);
        let out = child.wait_with_output().expect("git ends");
        let said = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(0), "{verb:?}: {said}");
        let quiet = said.is_empty() || matches!(verb, Verb::Add { .. });
        assert!(quiet, "{verb:?}: {said}");
        out.stdout
    }

    /// Runs every verb of an agent's life. Input: whether the switches stay.
    fn life(&self, switched: bool) -> Seen {
        let seen = RefCell::new(Seen::new());
        let told = |verb: Verb, input: &[u8]| {
            let out = self.verb(&verb, input, switched);
            let ran = self.ran();
            if !ran.is_empty() {
                let name = format!("{verb:?}");
                let name = name.split([' ', '(']).next().unwrap_or_default();
                seen.borrow_mut().push((name.to_owned(), ran));
            }
            out
        };
        let run = |verb: Verb| told(verb, &[]);
        let id = |bytes: Vec<u8>| crate::object_id(&bytes).expect("an id");
        let lease = || self.lease.clone();
        let copied = |name: &str| fs::write(self.lease.path.join(name), "new\n").expect("written");
        let identity = engine_identity;
        let text = str::to_owned;

        let head = id(run(Verb::Head));
        run(Verb::ConfigWorktreeOn);
        run(Verb::Add {
            branch: text("agent/copy"),
            path: self.lease.path.clone(),
            commit: head.clone(),
        });
        run(Verb::SwitchFiles {
            lease: Some(lease()),
            from: text(EMPTY_TREE),
            to: head.clone(),
        });
        for (name, packed) in [("a.txt", true), ("c.txt", false)] {
            copied(name);
            run(Verb::StageAll {
                lease: lease(),
                packed,
            });
        }
        let tree = id(run(Verb::WriteTree { lease: lease() }));
        let made = id(run(Verb::Commit {
            tree: tree.clone(),
            parents: vec![head.clone()],
            identity: identity(),
            message: text("two"),
        }));
        run(Verb::RootCommit {
            tree: tree.clone(),
            identity: identity(),
            message: text("root"),
        });
        let parents = vec![head.clone()];
        let commit = Verb::CommitTree {
            tree: tree.clone(),
            parents,
            identity: identity(),
        };
        told(commit, b"text\n");
        run(Verb::MergeTree {
            base: head.clone(),
            ours: head.clone(),
            theirs: made.clone(),
        });
        run(Verb::KeepRef {
            kind: RefKind::Discarded,
            id: text(ID),
            new: made.clone(),
        });
        run(Verb::DropRef {
            kind: RefKind::Discarded,
            id: text(ID),
            old: made.clone(),
        });
        for (new, old, why) in [(&made, &head, Why::Accept), (&head, &made, Why::Undo)] {
            run(Verb::MoveBranch {
                branch: text("main"),
                new: new.clone(),
                old: old.clone(),
                why,
                id: text(ID),
                identity: identity(),
            });
        }
        let file = self.root.with_file_name("pack");
        run(Verb::Bundle {
            lease: lease(),
            file: file.clone(),
            base: head.clone(),
            branch: text("side"),
        });
        run(Verb::Unbundle { lease: None, file });
        run(Verb::MaySwitch {
            lease: lease(),
            from: head.clone(),
            to: head.clone(),
        });
        run(Verb::ReadTree {
            lease: lease(),
            commit: made.clone(),
        });
        run(Verb::Refresh { lease: lease() });
        fs::remove_file(self.lease.path.join("a.txt")).expect("removed");
        run(Verb::StagedOut {
            lease: lease(),
            path: text("a.txt"),
        });
        run(Verb::SkipWorktree {
            lease: lease(),
            paths: vec![text("a.txt")],
        });
        let blob = self.plain(&["rev-parse", "main:a.txt"]);
        let entry = format!("100644 {blob} 0\tz.txt\0");
        told(Verb::IndexInfo { lease: lease() }, entry.as_bytes());
        run(Verb::PrivateRead { tip: head.clone() });
        told(Verb::PrivateInfo, entry.as_bytes());
        told(Verb::OwnerInfo, entry.as_bytes());
        run(Verb::PrivateWrite);
        run(Verb::PrivateRead { tip: head.clone() });
        for verb in self.reads(&head, &made, &tree) {
            run(verb);
        }
        run(Verb::DropBranch {
            branch: text("side"),
            old: self.plain(&["rev-parse", "side"]),
        });
        seen.into_inner()
    }

    /// Every verb that only reads, each ending with 0 here. Inputs: two commits, the older
    /// first, and the newer one's tree.
    fn reads(&self, head: &str, made: &str, tree: &str) -> Vec<Verb> {
        let lease = || self.lease.clone();
        let branch = || "main".to_owned();
        let (from, to) = (|| head.to_owned(), || made.to_owned());
        let file = self.root.with_file_name("out");
        let paths = vec!["a.txt".to_owned()];
        let folder = String::new();
        let key = IdentityKey::Name;
        vec![
            Verb::Toplevel,
            Verb::ConfigList,
            Verb::BranchRefs { branch: branch() },
            Verb::BranchCommit { branch: branch() },
            Verb::BranchTip { branch: branch() },
            Verb::TreeList { commit: to() },
            Verb::CatFileBatch,
            Verb::List,
            Verb::DiffFiles { lease: lease() },
            Verb::Gone { lease: lease() },
            Verb::StagedEntries { paths },
            Verb::StagedSame { commit: from() },
            Verb::StagedNames { commit: to() },
            Verb::Untracked { lease: lease() },
            Verb::Ignored { lease: lease() },
            Verb::TrackedUnder {
                lease: lease(),
                name: "out".to_owned(),
                any_case: true,
            },
            Verb::ChangedTree {
                from: from(),
                to: to(),
            },
            Verb::TreeFolder {
                tree: tree.to_owned(),
                folder,
            },
            Verb::IsAncestor {
                older: from(),
                newer: to(),
            },
            Verb::Subject { commit: to() },
            Verb::Parent { commit: to() },
            Verb::OwnerIdentity,
            Verb::IdentityGet { key },
            Verb::CheckAttr { tree: to() },
            Verb::CurrentBranch,
            Verb::Branches,
            Verb::HoldsDiff {
                lease: lease(),
                commit: to(),
            },
            Verb::Patch {
                from: from(),
                to: to(),
                file: file.clone(),
            },
            Verb::Changed {
                from: from(),
                to: to(),
                renames: true,
                file,
            },
            Verb::TreeOf { commit: to() },
        ]
    }
}

/// Runs every verb over a project whose hooks are in `file`, without the switches and with
/// them. A git that runs no configured hook is passed over and named.
fn nothing_runs(file: &str, leading: &[(&str, &str)]) {
    for git in gits() {
        let made = || Project::new(&git, file, leading);
        let project = made();
        project.plain(&["update-ref", "refs/x/one", "HEAD"]);
        if project.ran().is_empty() {
            eprintln!("skipped: {} runs no configured hook", git.display());
            continue;
        }
        let without = made().life(false);
        eprintln!("{} without the switches: {without:?}", git.display());
        let ran: BTreeSet<String> = without.into_iter().flat_map(|(_, ran)| ran).collect();
        let events = ["post-index-change", "reference-transaction"].map(str::to_owned);
        assert_eq!(ran, BTreeSet::from(events), "{}", git.display());
        assert_eq!(made().life(true), Seen::new(), "{}", git.display());
    }
}

#[test]
fn no_verb_runs_a_program_the_projects_settings_name() {
    nothing_runs("config", &[]);
}

#[test]
fn no_verb_runs_a_hook_an_included_file_names() {
    nothing_runs("shared.inc", &[("include.path", "shared.inc")]);
}

#[test]
fn no_verb_runs_a_hook_a_file_included_for_a_folder_or_branch_names() {
    let leading = [
        ("includeIf.gitdir:{git}.path", "shared.inc"),
        ("includeIf.gitdir:{git}/worktrees/**.path", "shared.inc"),
        ("includeIf.onbranch:agent/**.path", "shared.inc"),
    ];
    nothing_runs("shared.inc", &leading);
}

#[test]
fn no_verb_runs_a_hook_the_worktree_settings_name() {
    nothing_runs("config.worktree", &[("extensions.worktreeConfig", "true")]);
}

fn listed(keys: &[&[u8]]) -> Vec<u8> {
    let mut all = Vec::new();
    for key in keys {
        all.extend_from_slice(key);
        all.extend_from_slice(b"\nvalue\0");
    }
    all
}

#[test]
fn every_named_hook_is_read_once_with_its_case_kept() {
    let settings = listed(&[
        b"core.bare",
        b"hook.jobs",
        b"hook.b.command",
        b"hook.b.event",
        b"hook.dot.ted.event",
        b"hook..command",
        b"hook.Case.command",
        b"hooks.x.command",
    ]);
    assert_eq!(named(&settings).unwrap(), ["", "Case", "b", "dot.ted"]);
    assert_eq!(named(b"").unwrap(), Vec::<String>::new());
}

#[test]
fn a_name_no_setting_can_hold_and_too_many_names_are_refused() {
    for key in [&b"hook.a=b.command"[..], b"hook.a\xffb.command"] {
        assert_eq!(named(&listed(&[key])), Err(UNSWITCHABLE));
    }
    let many = |count: usize| {
        let keys: Vec<String> = (0..count).map(|at| format!("hook.h{at}.command")).collect();
        let keys: Vec<&[u8]> = keys.iter().map(String::as_bytes).collect();
        named(&listed(&keys))
    };
    assert_eq!(many(NAMED_MAX).unwrap().len(), NAMED_MAX);
    assert_eq!(many(NAMED_MAX + 1), Err(UNSWITCHABLE));
    for name in ["a=b", "a\nb", "a\0b"] {
        assert_eq!(off(&[name.to_owned()]), Err(UNSWITCHABLE), "{name:?}");
    }
    assert_eq!(off(&vec![String::new(); NAMED_MAX + 1]), Err(UNSWITCHABLE));
}
