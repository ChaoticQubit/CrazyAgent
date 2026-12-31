use std::fs;
use std::io::Write as _;
use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;
use std::process::Command;

use sdk::Refusal;
use sdk::generated::git_publish::{Approved, Committed, Local, Prepared, Provide as _, Scan};

use kernel_processes::finding::Places;

use super::{GitPublish, OwnerGit};
use crate::layout::{HostLayout, LayoutScope, host_finding_seed};
use crate::sdk_exec::ExecCaps;
use crate::sdk_install::Installs;

#[path = "git_publish_tests/editor_asked.rs"]
mod editor_asked;
#[path = "git_publish_tests/editor_blocks.rs"]
mod editor_blocks;
#[path = "git_publish_tests/editor_forms.rs"]
mod editor_forms;
#[path = "git_publish_tests/editor_includes.rs"]
mod editor_includes;
#[path = "git_publish_tests/editor_index.rs"]
mod editor_index;
#[path = "git_publish_tests/editor_links.rs"]
mod editor_links;
#[path = "git_publish_tests/editor_named.rs"]
mod editor_named;
#[path = "git_publish_tests/editor_places.rs"]
mod editor_places;
#[path = "git_publish_tests/editor_plan.rs"]
mod editor_plan;
#[path = "git_publish_tests/editor_push.rs"]
mod editor_push;
#[path = "git_publish_tests/editor_reach.rs"]
mod editor_reach;
#[path = "git_publish_tests/editor_web.rs"]
mod editor_web;
#[cfg(target_os = "macos")]
#[path = "git_publish_tests/editor_whole.rs"]
mod editor_whole;
#[path = "git_publish_tests/hostile.rs"]
mod hostile;
#[path = "git_publish_tests/ignored.rs"]
mod ignored;
#[path = "git_publish_tests/interrupted.rs"]
mod interrupted;
#[path = "git_publish_tests/kept.rs"]
mod kept;
#[path = "git_publish_tests/pieces.rs"]
mod pieces;
#[path = "git_publish_tests/scanned.rs"]
mod scanned;
#[path = "git_publish_tests/unseen.rs"]
mod unseen;

const CALLER: &str = "github";
const PROJECT: &str = "p1";

fn token() -> String {
    ["gh", "p_", "A1b2C3d4E5f6G7h8I9j0"].concat()
}

fn key_block() -> String {
    ["-----BEGIN ", "RSA PRIVATE ", "KEY-----\nabc\n"].concat()
}

struct Case {
    folder: tempfile::TempDir,
    project: PathBuf,
    layout: HostLayout,
}

impl Case {
    fn new() -> Self {
        let folder = tempfile::tempdir().expect("a folder");
        let root = folder.path().canonicalize().expect("canonical");
        let project = root.join("project");
        fs::create_dir(&project).expect("project");
        let home = root.join("home");
        fs::create_dir(&home).expect("home");
        let layout = HostLayout::from_env(|name| {
            ["HOME", "LOCALAPPDATA"]
                .contains(&name)
                .then(|| home.clone().into_os_string())
        })
        .expect("the layout resolves");
        layout.prepare().expect("the layout's folders");
        crate::store::open(layout.state_root()).expect("the database");
        Self {
            folder,
            project,
            layout,
        }
    }

    fn repository() -> Self {
        let case = Self::new();
        case.git(&["init", "-q", "-b", "main"]);
        case
    }

    fn git(&self, args: &[&str]) -> String {
        let out = Command::new("/usr/bin/git")
            .args(args)
            .current_dir(&self.project)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_AUTHOR_NAME", "o")
            .env("GIT_AUTHOR_EMAIL", "o@example.invalid")
            .env("GIT_COMMITTER_NAME", "o")
            .env("GIT_COMMITTER_EMAIL", "o@example.invalid")
            .output()
            .expect("git runs");
        assert!(out.status.success(), "git {args:?}: {out:?}");
        String::from_utf8_lossy(&out.stdout).trim_end().to_owned()
    }

    fn write(&self, path: &str, text: impl AsRef<[u8]>) {
        let file = self.project.join(path);
        fs::create_dir_all(file.parent().expect("a parent")).expect("folders");
        fs::write(file, text).expect("written");
    }

    /// The made-up owner's home.
    fn home(&self) -> PathBuf {
        self.folder
            .path()
            .canonicalize()
            .expect("a path")
            .join("home")
    }

    fn with<T>(&self, run: impl FnOnce(&GitPublish<'_>) -> T) -> T {
        self.with_steps(&|| false, &|_| (), run)
    }

    fn with_stop<T>(
        &self,
        stopping: &dyn Fn() -> bool,
        run: impl FnOnce(&GitPublish<'_>) -> T,
    ) -> T {
        self.with_steps(stopping, &|_| (), run)
    }

    fn with_steps<T>(
        &self,
        stopping: &dyn Fn() -> bool,
        at: &dyn Fn(&str),
        run: impl FnOnce(&GitPublish<'_>) -> T,
    ) -> T {
        let _scope = LayoutScope::enter(&self.layout);
        let installs = Installs::default();
        let project = self.project.clone();
        let root_of = move |id: &str| (id == PROJECT).then(|| project.clone());
        run(&GitPublish {
            root_of: &root_of,
            sandbox: Box::new(|| {
                let folders = vec!["/usr/bin".into(), "/bin".into()];
                let places = Places::new(folders, None, host_finding_seed(&self.layout));
                let exec = ExecCaps::new(self.layout.clone(), places);
                Some((self.layout.clone(), exec))
            }),
            owner: Some(OwnerGit {
                home: self.home(),
                config: self.home().join(".config"),
                system: false,
            }),
            installs: &installs,
            stopping,
            at,
        })
    }

    /// Commits while `change` runs once at the named point of the commit.
    fn commit_changing(
        &self,
        point: &str,
        written: &[&str],
        change: impl Fn(),
    ) -> Result<String, String> {
        let reached = std::cell::Cell::new(false);
        let at = |now: &str| {
            if now == point && !reached.replace(true) {
                change();
            }
        };
        let done = self.with_steps(&|| false, &at, |publish| {
            self.commit_through(publish, written)
        });
        assert!(reached.get(), "the commit never reached {point}");
        done.map(|done| done.commit).map_err(code)
    }

    /// Commits through a provider what the project is now.
    fn commit_through(
        &self,
        publish: &GitPublish<'_>,
        written: &[&str],
    ) -> Result<Committed, Refusal> {
        let looked = publish.inspect(CALLER, PROJECT.into(), false);
        publish.commit(
            CALLER,
            PROJECT.into(),
            owned(written),
            false,
            Approved {
                head: self.head(),
                older_count: 0,
                digest: looked.ok().and_then(|local| local.digest),
            },
            "octo".into(),
            7,
        )
    }

    fn scan(&self, written: &[&str]) -> Result<Scan, Refusal> {
        self.with(|publish| publish.scan(CALLER, PROJECT.into(), owned(written), false))
    }

    fn commit(&self, written: &[&str]) -> Result<String, String> {
        self.commit_choosing(written, false)
    }

    fn commit_choosing(&self, written: &[&str], docs: bool) -> Result<String, String> {
        self.commit_approved(written, docs, self.head(), 0)
    }

    /// Looks at the project as the owner is shown it.
    fn look(&self, docs: bool) -> Local {
        self.with(|publish| publish.inspect(CALLER, PROJECT.into(), docs))
            .expect("inspected")
    }

    /// The digest of a look, none when the project cannot be looked at.
    fn seen(&self, docs: bool) -> Option<String> {
        self.with(|publish| publish.inspect(CALLER, PROJECT.into(), docs))
            .ok()?
            .digest
    }

    fn head(&self) -> Option<String> {
        let out = Command::new("/usr/bin/git")
            .args(["rev-parse", "--verify", "-q", "HEAD"])
            .current_dir(&self.project)
            .output()
            .expect("git runs");
        let head = String::from_utf8(out.stdout).expect("an id");
        out.status.success().then(|| head.trim_end().to_owned())
    }

    fn commit_approved(
        &self,
        written: &[&str],
        docs: bool,
        head: Option<String>,
        older: u32,
    ) -> Result<String, String> {
        self.commit_seen(written, docs, head, older, self.seen(docs))
    }

    fn commit_seen(
        &self,
        written: &[&str],
        docs: bool,
        head: Option<String>,
        older: u32,
        digest: Option<String>,
    ) -> Result<String, String> {
        self.with(|publish| {
            publish.commit(
                CALLER,
                PROJECT.into(),
                owned(written),
                docs,
                Approved {
                    head,
                    older_count: older,
                    digest,
                },
                "octo".into(),
                7,
            )
        })
        .map(|done| {
            assert_eq!(done.branch, "main");
            done.commit
        })
        .map_err(code)
    }

    fn prepare(&self, lines: &str, docs: bool) -> Result<Vec<String>, String> {
        let prepared = self.prepare_seen(lines, docs, self.seen(docs));
        prepared.map(|prepared| prepared.written)
    }

    fn prepare_seen(
        &self,
        lines: &str,
        docs: bool,
        seen: Option<String>,
    ) -> Result<Prepared, String> {
        self.with(|publish| {
            let (project, lines) = (PROJECT.into(), lines.into());
            publish.prepare(CALLER, project, lines, docs, true, true, seen)
        })
        .map_err(code)
    }

    fn state_of(&self) -> [Option<Vec<u8>>; 3] {
        let read = |name: &str| fs::read(self.project.join(".git").join(name)).ok();
        [read("HEAD"), read("refs/heads/main"), read("index")]
    }

    fn holds_object(&self, id: &str) -> bool {
        Command::new("/usr/bin/git")
            .args(["cat-file", "-e", id])
            .current_dir(&self.project)
            .stderr(std::process::Stdio::null())
            .status()
            .expect("git runs")
            .success()
    }
}

fn owned(words: &[&str]) -> Vec<String> {
    words.iter().map(|word| (*word).to_owned()).collect()
}

fn code(refusal: Refusal) -> String {
    match refusal {
        Refusal::Failed { code } | Refusal::Rejected { code } => code,
        other => panic!("{other:?}"),
    }
}

fn found(scan: &Scan) -> Vec<(&str, u32, &str)> {
    scan.findings
        .iter()
        .map(|finding| (finding.path.as_str(), finding.line, finding.kind.as_str()))
        .collect()
}

#[test]
fn a_key_in_a_staged_file_blocks_and_moves_no_ref_or_index() {
    let case = Case::repository();
    case.write("app.txt", format!("one\nkey {}\n", token()));
    case.git(&["add", "app.txt"]);
    let id = case.git(&["hash-object", "app.txt"]);
    let object = case
        .project
        .join(".git/objects")
        .join(&id[..2])
        .join(&id[2..]);
    fs::remove_file(object).expect("the staged object goes, to see whether publish writes it");
    let before = case.state_of();
    assert_eq!(case.commit(&[]), Err("github_publish_secret_found".into()));
    let scan = case.scan(&[]).expect("scanned");
    assert_eq!(found(&scan), [("app.txt", 2, "token")]);
    assert!(!scan.more);
    assert_eq!(case.state_of(), before);
    assert!(
        !case.holds_object(&id),
        "a blocked file is not written to the store"
    );
    assert!(!case.project.join(".git/index.lock").exists());
}

#[test]
fn a_clean_project_is_committed_as_scanned_and_left_clean() {
    let case = Case::repository();
    case.write("app.txt", "hello\n");
    case.write("skip.log", "noise\n");
    case.write(".gitignore", "*.log\n");
    let commit = case.commit(&[".gitignore"]).expect("committed");
    assert_eq!(case.git(&["rev-parse", "HEAD"]), commit);
    assert_eq!(case.git(&["status", "--porcelain"]), "");
    assert_eq!(case.git(&["ls-files"]), ".gitignore\napp.txt");
    assert_eq!(
        case.git(&["log", "--format=%an <%ae> %s"]),
        "octo <7+octo@users.noreply.github.com> Publish with CrazyAgent"
    );
    let scratch =
        fs::read_dir(case.layout.state_root().join("github-publish")).expect("the scratch folder");
    assert_eq!(scratch.count(), 0);
}

#[test]
fn nothing_the_project_names_is_run() {
    let case = Case::repository();
    let marker = case.folder.path().join("ran");
    let script = case.folder.path().join("run.sh");
    fs::write(
        &script,
        format!("#!/bin/sh\necho x >> '{}'\ncat\n", marker.display()),
    )
    .expect("script");
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).expect("mode");
    let script = script.to_str().expect("text");
    case.write("app.txt", "hello\n");
    case.git(&["add", "app.txt"]);
    case.git(&["commit", "-q", "-m", "one"]);
    case.write(".gitattributes", "* filter=x diff=x\n");
    case.write(".gitignore", "*.log\n");
    for key in [
        "filter.x.clean",
        "filter.x.smudge",
        "filter.x.process",
        "core.fsmonitor",
        "diff.x.textconv",
        "diff.external",
        "core.alternateRefsCommand",
        "hook.x.command",
    ] {
        case.git(&["config", key, script]);
    }
    case.git(&["config", "hook.x.event", "reference-transaction"]);
    for hook in ["pre-commit", "reference-transaction", "post-index-change"] {
        let path = case.project.join(".git/hooks").join(hook);
        fs::create_dir_all(path.parent().expect("hooks")).expect("hooks");
        fs::copy(script, &path).expect("a hook");
    }
    case.with(|publish| publish.inspect(CALLER, PROJECT.into(), false))
        .expect("inspected");
    case.prepare("*.tmp", false).expect("prepared");
    let written = [".gitignore"];
    case.scan(&written).expect("scanned");
    case.commit(&written).expect("committed");
    assert!(!marker.exists(), "a program of the project ran");
}

#[test]
fn an_object_that_is_not_what_its_name_says_blocks() {
    let case = Case::repository();
    case.write("app.txt", format!("key {}\n", token()));
    let named = case.git(&["hash-object", "app.txt"]);
    case.write("clean.txt", "nothing here\n");
    let clean = case.git(&["hash-object", "-w", "clean.txt"]);
    fs::remove_file(case.project.join("clean.txt")).expect("gone");
    let objects = case.project.join(".git/objects");
    fs::create_dir_all(objects.join(&named[..2])).expect("a folder");
    fs::copy(
        objects.join(&clean[..2]).join(&clean[2..]),
        objects.join(&named[..2]).join(&named[2..]),
    )
    .expect("planted");
    case.git(&[
        "update-index",
        "--add",
        "--cacheinfo",
        &format!("100644,{named},app.txt"),
    ]);
    case.git(&["commit", "-q", "-m", "planted"]);
    case.write(".gitignore", "*.log\n");
    let before = case.state_of();
    assert_eq!(
        case.commit(&[".gitignore"]),
        Err("github_publish_failed".into())
    );
    assert_eq!(case.state_of(), before);
}

#[test]
fn with_history_only_the_written_files_are_committed() {
    let case = Case::repository();
    case.write("app.txt", "one\n");
    case.git(&["add", "app.txt"]);
    case.git(&["commit", "-q", "-m", "one"]);
    let base = case.git(&["rev-parse", "HEAD"]);
    case.write("app.txt", "two\n");
    case.write("staged.txt", "staged\n");
    case.git(&["add", "staged.txt"]);
    case.write("loose.txt", "loose\n");
    let written = case.prepare("*.log", false).expect("prepared");
    assert_eq!(written, [".gitignore", "SECURITY.md"]);
    case.commit(&[".gitignore", "SECURITY.md"])
        .expect("committed");
    assert_eq!(case.git(&["rev-parse", "HEAD^"]), base);
    assert_eq!(
        case.git(&["diff", "--name-only", "HEAD^", "HEAD"]),
        ".gitignore\nSECURITY.md"
    );
    assert_eq!(
        case.git(&["status", "--porcelain"]),
        " M app.txt\nA  staged.txt\n?? loose.txt".trim_start_matches('\n')
    );
}

#[test]
fn a_secret_an_earlier_commit_holds_blocks() {
    let case = Case::repository();
    case.write(
        "old.env",
        format!("API_KEY={}\n", ["Zx9", "Qw8Er7Ty6"].concat()),
    );
    case.git(&["add", "old.env"]);
    case.git(&["commit", "-q", "-m", "one"]);
    case.git(&["rm", "-q", "old.env"]);
    case.git(&["commit", "-q", "-m", &format!("drop {}", token())]);
    let scan = case.scan(&[]).expect("scanned");
    let found = found(&scan);
    assert!(found.contains(&("old.env", 1, "named_value")), "{found:?}");
    assert!(
        found
            .iter()
            .any(|(path, _, kind)| path.starts_with("commit ") && *kind == "token")
    );
    assert_eq!(case.commit(&[]), Err("github_publish_secret_found".into()));
}

#[test]
fn every_byte_of_every_file_is_scanned() {
    let case = Case::repository();
    let mut big = vec![b'a'; 2 << 20];
    big.push(b'\n');
    big.extend_from_slice(key_block().as_bytes());
    case.write("big.txt", big);
    case.write(
        "blob.bin",
        [b"\0\0\n".as_slice(), token().as_bytes()].concat(),
    );
    let wide: Vec<u8> = [0xff, 0xfe]
        .into_iter()
        .chain(token().encode_utf16().flat_map(u16::to_le_bytes))
        .collect();
    case.write("wide.txt", wide);
    std::os::unix::fs::symlink(token(), case.project.join("link")).expect("a link");
    let scan = case.scan(&[]).expect("scanned");
    assert_eq!(
        found(&scan),
        [
            ("big.txt", 2, "private_key"),
            ("blob.bin", 2, "token"),
            ("link", 1, "token"),
            ("wide.txt", 1, "token"),
        ]
    );
}

#[test]
fn the_list_of_findings_is_cut_and_says_so() {
    let case = Case::repository();
    for number in 0..5 {
        case.write(
            &format!("f{number}.txt"),
            format!("{}\n", token()).repeat(30),
        );
    }
    let scan = case.scan(&[]).expect("scanned");
    assert_eq!(scan.findings.len(), 64);
    assert!(scan.more);
}

#[test]
fn a_file_that_cannot_be_read_blocks() {
    for path in ["locked.txt", "shut/inner.txt"] {
        let case = Case::repository();
        case.write("app.txt", "hello\n");
        case.write(path, "hidden\n");
        let locked = case.project.join(path.split('/').next().expect("a name"));
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).expect("locked");
        let refused = case.commit(&[]);
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o700)).expect("unlocked");
        assert_eq!(
            refused,
            Err("github_publish_unreadable_file".into()),
            "{path}"
        );
    }
}

#[test]
fn a_repository_the_publish_cannot_vouch_for_is_refused() {
    let nested = Case::repository();
    nested.write("inner/a.txt", "a\n");
    nested.git(&["init", "-q", "inner"]);
    assert_eq!(
        nested.commit(&[]),
        Err("github_publish_nested_repository".into())
    );

    let borrowing = Case::repository();
    borrowing.write("app.txt", "a\n");
    borrowing.write(".git/objects/info/alternates", "/tmp\n");
    assert_eq!(
        borrowing.commit(&[]),
        Err("github_publish_not_plain_repo".into())
    );

    let linked = Case::new();
    linked.write("app.txt", "a\n");
    std::os::unix::fs::symlink("/tmp", linked.project.join(".git")).expect("a link");
    assert_eq!(
        linked.commit(&[]),
        Err("github_publish_not_plain_repo".into())
    );

    let detached = Case::repository();
    detached.write("app.txt", "a\n");
    detached.git(&["add", "app.txt"]);
    detached.git(&["commit", "-q", "-m", "one"]);
    detached.git(&["checkout", "-q", "--detach"]);
    assert_eq!(detached.commit(&[]), Err("github_publish_detached".into()));
}

#[test]
fn the_hosts_own_provider_scans_and_commits() {
    let case = Case::repository();
    case.write("app.txt", "hello\n");
    let _scope = LayoutScope::enter(&case.layout);
    let installs = Installs::default();
    let project = case.project.clone();
    let root_of = move |id: &str| (id == PROJECT).then(|| project.clone());
    let mut publish = GitPublish::host(&root_of, &installs, &|| false);
    publish.owner = None;
    if cfg!(target_os = "linux") {
        publish.sandbox = Box::new(|| {
            let folders = vec!["/usr/bin".into(), "/bin".into()];
            let places = Places::new(folders, None, host_finding_seed(&case.layout));
            let exec = ExecCaps::new(case.layout.clone(), places);
            Some((case.layout.clone(), exec))
        });
    }
    let scan = publish.scan(CALLER, PROJECT.into(), Vec::new(), false);
    assert!(scan.expect("scanned").findings.is_empty());
    let local = publish.inspect(CALLER, PROJECT.into(), false);
    let done = publish.commit(
        CALLER,
        PROJECT.into(),
        Vec::new(),
        false,
        Approved {
            head: case.head(),
            older_count: 0,
            digest: local.expect("inspected").digest,
        },
        "octo".into(),
        7,
    );
    assert_eq!(
        done.expect("committed").commit,
        case.git(&["rev-parse", "HEAD"])
    );
}

#[test]
fn prepare_makes_the_repository_and_writes_only_plain_files() {
    let case = Case::new();
    case.write("Cargo.toml", "[package]\n");
    case.write(".crazyagent/context/notes.md", "n\n");
    case.write(".crazyagent/state", "s\n");
    let written = case.prepare("target/\n*.log", true).expect("prepared");
    assert_eq!(
        written,
        [".gitignore", "SECURITY.md", ".github/dependabot.yml"]
    );
    let local = case
        .with(|publish| publish.inspect(CALLER, PROJECT.into(), false))
        .expect("inspected");
    assert!(local.repository && !local.history && !local.workflows);
    assert_eq!(local.branch.as_deref(), Some("main"));
    assert!(local.gitignore.ends_with(b"target/\n*.log\n"));
    case.commit_choosing(&[".gitignore"], true)
        .expect("committed");
    assert!(
        case.git(&["ls-files"])
            .contains(".crazyagent/context/notes.md")
    );
    assert!(!case.git(&["ls-files"]).contains(".crazyagent/state"));

    let linked = Case::new();
    let outside = linked.folder.path().join("outside");
    fs::write(&outside, "kept\n").expect("outside");
    std::os::unix::fs::symlink(&outside, linked.project.join(".gitignore")).expect("a link");
    assert_eq!(
        linked.prepare("x", false),
        Err("github_publish_gitignore_invalid".into())
    );
    assert_eq!(fs::read(&outside).expect("read"), b"kept\n");
    for lines in ["trailing ", "a\u{7}b", &"x".repeat(257), &"a\n".repeat(201)] {
        assert_eq!(
            Case::new().prepare(lines, false),
            Err("github_publish_ignore_invalid".into())
        );
    }
}

#[test]
fn a_placeholder_does_not_hide_the_key_after_it_on_the_same_line() {
    let case = Case::repository();
    let value = ["Zx9", "Qw8Er7Ty6"].concat();
    case.write(
        "settings.json",
        format!("{{\"token\":\"changeme\",\"api_key\":\"{value}\"}}\n"),
    );
    let scan = case.scan(&[]).expect("scanned");
    assert_eq!(found(&scan), [("settings.json", 1, "named_value")]);
}

#[test]
fn a_held_index_lock_stops_the_commit() {
    let case = Case::repository();
    case.write("app.txt", "a\n");
    case.write(".git/index.lock", "");
    let before = case.state_of();
    assert_eq!(case.commit(&[]), Err("github_publish_index_locked".into()));
    assert_eq!(case.state_of(), before);
    assert!(case.project.join(".git/index.lock").exists());
}

#[test]
fn inspect_gives_a_remote_without_its_sign_in() {
    let case = Case::repository();
    let secret = token();
    case.git(&[
        "remote",
        "add",
        "origin",
        &format!("https://x:{secret}@github.com/o/r.git"),
    ]);
    let local = case
        .with(|publish| publish.inspect(CALLER, PROJECT.into(), false))
        .expect("inspected");
    assert_eq!(local.remote.as_deref(), Some("https://github.com/o/r.git"));
}

/// Times one scan and one commit of the project `PUBLISH_BENCH` names: `many` for 19,000
/// files, `big` for one file of 190 MB in lines, `line` for one of 190 MB with no line end.
#[test]
#[ignore = "a measurement, run by hand"]
fn how_long_a_publish_takes() {
    let shape = std::env::var("PUBLISH_BENCH").expect("PUBLISH_BENCH names the project");
    let case = Case::repository();
    let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
    let mut word = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        format!("{seed:016x}")
    };
    match shape.as_str() {
        "many" => {
            for number in 0..19_000 {
                let text: String = (0..60)
                    .map(|_| format!("let {} = {};\n", word(), word()))
                    .collect();
                case.write(&format!("d{}/f{number}.rs", number / 100), text);
            }
        }
        "big" | "line" => {
            let end = if shape == "big" { "\n" } else { " " };
            let file = fs::File::create(case.project.join("big.txt")).expect("a file");
            let mut file = std::io::BufWriter::new(file);
            for _ in 0..(190 << 20) / 33 {
                write!(file, "{}{}{end}", word(), word()).expect("written");
            }
            file.flush().expect("written");
        }
        other => panic!("no project is named {other}"),
    }
    let since = std::time::Instant::now();
    assert!(case.scan(&[]).expect("scanned").findings.is_empty());
    let scanned = since.elapsed();
    let since = std::time::Instant::now();
    case.commit(&[]).expect("committed");
    println!("{shape} scan {scanned:?} commit {:?}", since.elapsed());
}
