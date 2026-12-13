use super::{
    AFTER_INVALID, GIT_FAILED, LandingCaps, NOT_A_REPO, OUTPUT_DROPPED, PAGE_FILES_MAX,
    PATH_NOT_TEXT, REF_INVALID, REF_UNKNOWN, RUN_TIMED_OUT, path_text, read_patch,
};
use crate::gateway::HostRefusals;
use crate::poll_support::poll_until;
use bus_gateway::{AllOn, Gateway, Grants};
use kernel_exec_cap::GIT_KIND_ENV;
use kernel_processes::exec::{KEPT_BYTES_MAX, Owner, READ_BYTES_MAX, RunId, Runs};
use landing::diff::DIFF_BYTES_MAX;
use sdk::generated::exec::{self, Launch, Output, Run};
use sdk::generated::landing::{self as capability, DiffStatus};
use sdk::{Refusal, Tier};
use sdk_host::{Bound, Providers};
use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

const READER: &str = "landing-reader";
const NO_GRANT: &str = "landing-none";
const WAIT: Duration = Duration::from_secs(60);

/// Puts the user's and the system's git config out of the way for a command run in `folder`:
/// the global config names a file that does not exist, which git reads as empty on every OS.
fn isolated(command: &mut Command, folder: &Path) {
    command
        .current_dir(folder)
        .env("GIT_CONFIG_GLOBAL", folder.join("no-global.gitconfig"))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE");
}

/// Runs git in a folder with the user's and the system's config out of the way.
fn git(folder: &Path, args: &[&str]) -> String {
    git_fed(folder, args, "")
}

/// Runs git as [`git`] does with `input` on its standard input.
fn git_fed(folder: &Path, args: &[&str], input: &str) -> String {
    let mut command = Command::new("git");
    command
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    isolated(&mut command, folder);
    let mut child = command.spawn().expect("git runs");
    child
        .stdin
        .take()
        .expect("piped")
        .write_all(input.as_bytes())
        .expect("git reads its input");
    let out = child.wait_with_output().expect("git ends");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).expect("git prints text")
}

/// A temp repository, made with real git.
struct Repo {
    dir: tempfile::TempDir,
}

impl Repo {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("a temp folder");
        git(dir.path(), &["init", "-q", "-b", "main"]);
        git(dir.path(), &["config", "user.name", "Fixture"]);
        git(
            dir.path(),
            &["config", "user.email", "fixture@example.invalid"],
        );
        git(dir.path(), &["config", "commit.gpgsign", "false"]);
        Self { dir }
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }

    fn folder(&self) -> String {
        self.path().to_str().expect("a UTF-8 path").to_owned()
    }

    fn write(&self, name: &str, text: &str) {
        fs::write(self.path().join(name), text).expect("a fixture file");
    }

    fn commit(&self, message: &str) -> String {
        git(self.path(), &["add", "-A"]);
        git(self.path(), &["commit", "-q", "-m", message]);
        git(self.path(), &["rev-parse", "HEAD"]).trim().to_owned()
    }
}

/// Numbered lines of text, `count` of them, each 40 bytes long with its newline.
fn lines(prefix: &str, count: usize) -> String {
    (0..count)
        .map(|index| format!("{prefix}{index:0>width$}\n", width = 39 - prefix.len()))
        .collect()
}

fn failed(code: &str) -> Refusal {
    Refusal::Failed {
        code: code.to_owned(),
    }
}

/// An exec provider over a real run table that starts the launch's real git, unconfined, in
/// the launch's folder, with the variables the sandbox sets on every git launch. With `settle` it waits for each run to end before it returns, so the
/// run's output is read after the ring has moved on.
struct RealRuns {
    runs: Runs,
    settle: bool,
    stops: AtomicUsize,
}

impl RealRuns {
    fn new(settle: bool) -> Self {
        Self {
            runs: Runs::default(),
            settle,
            stops: AtomicUsize::new(0),
        }
    }
}

impl exec::Provide for RealRuns {
    fn start(&self, _: &'static str, launch: Launch) -> Result<Run, Refusal> {
        let mut command = Command::new("git");
        command.args(&launch.args);
        isolated(&mut command, Path::new(&launch.folder));
        command.envs(GIT_KIND_ENV);
        let id = self
            .runs
            .start(Owner(1), &mut command, &std::env::temp_dir(), false)
            .map_err(failed)?;
        if self.settle {
            assert!(poll_until(Instant::now() + WAIT, || {
                self.runs
                    .read(Owner(1), id, 0)
                    .is_ok_and(|out| out.exit_code.is_some())
            }));
        }
        Ok(Run::from_kernel(id.0))
    }

    fn read(&self, _: &'static str, run: Run, from: u64) -> Result<Output, Refusal> {
        let out = self
            .runs
            .read(Owner(1), RunId(run.kernel_id()), from)
            .map_err(failed)?;
        Ok(Output {
            data: out.data,
            next: out.next,
            ended: out.ended,
            exit_code: out.exit_code.map(i32::cast_unsigned),
            dropped: out.dropped,
        })
    }

    fn write(&self, _: &'static str, _: Run, _: Vec<u8>) -> Result<(), Refusal> {
        Err(failed("unused"))
    }

    fn resize(&self, _: &'static str, _: Run, _: u16, _: u16) -> Result<(), Refusal> {
        Err(failed("unused"))
    }

    fn stop(&self, _: &'static str, run: Run) -> Result<(), Refusal> {
        self.stops.fetch_add(1, Ordering::SeqCst);
        self.runs
            .stop(Owner(1), RunId(run.kernel_id()))
            .map_err(failed)
    }
}

/// How a scripted run answers its reads.
enum Script {
    /// The bytes of a finished run with exit 0, served as the run table serves them.
    Bytes(Vec<u8>),
    /// A run that never prints and never ends.
    Silent,
    /// A read that returns this many bytes more than the bound allows.
    TooMuch,
    /// A read whose `next` is off by one.
    WrongNext,
}

/// An exec provider that serves bytes git printed, counting its starts, reads and stops.
struct Scripted {
    script: Script,
    starts: AtomicUsize,
    reads: AtomicUsize,
    stops: AtomicUsize,
}

impl Scripted {
    fn new(script: Script) -> Self {
        Self {
            script,
            starts: AtomicUsize::new(0),
            reads: AtomicUsize::new(0),
            stops: AtomicUsize::new(0),
        }
    }
}

impl exec::Provide for Scripted {
    fn start(&self, _: &'static str, _: Launch) -> Result<Run, Refusal> {
        self.starts.fetch_add(1, Ordering::SeqCst);
        Ok(Run::from_kernel(1))
    }

    fn read(&self, _: &'static str, _: Run, from: u64) -> Result<Output, Refusal> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        let at = usize::try_from(from).expect("a position fits");
        Ok(match &self.script {
            Script::Bytes(bytes) => {
                let end = (at + READ_BYTES_MAX).min(bytes.len());
                Output {
                    data: bytes[at..end].to_vec(),
                    next: end as u64,
                    ended: end == bytes.len(),
                    exit_code: (end == bytes.len()).then_some(0),
                    dropped: 0,
                }
            }
            Script::Silent => Output {
                data: Vec::new(),
                next: from,
                ended: false,
                exit_code: None,
                dropped: 0,
            },
            Script::TooMuch => Output {
                data: vec![b'x'; READ_BYTES_MAX + 1],
                next: from + READ_BYTES_MAX as u64 + 1,
                ended: false,
                exit_code: None,
                dropped: 0,
            },
            Script::WrongNext => Output {
                data: b"x".to_vec(),
                next: from + 2,
                ended: false,
                exit_code: None,
                dropped: 0,
            },
        })
    }

    fn write(&self, _: &'static str, _: Run, _: Vec<u8>) -> Result<(), Refusal> {
        Err(failed("unused"))
    }

    fn resize(&self, _: &'static str, _: Run, _: u16, _: u16) -> Result<(), Refusal> {
        Err(failed("unused"))
    }

    fn stop(&self, _: &'static str, _: Run) -> Result<(), Refusal> {
        self.stops.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

fn diff_of(
    exec: &dyn exec::Provide,
    folder: &str,
    from: &str,
    to: &str,
    after: u32,
) -> Result<capability::Diff, Refusal> {
    capability::Provide::diff(
        &LandingCaps::new(exec),
        READER,
        folder.to_owned(),
        from.to_owned(),
        to.to_owned(),
        after,
    )
}

/// A small real diff, made by real git and read through a real run, reads into its files
/// and hunks: a changed file with two hunks, an added file, a deleted file and a rename.
#[test]
fn a_real_repo_diff_parses_into_files_and_hunks() {
    let repo = Repo::new();
    repo.write("a.txt", &lines("a", 60));
    repo.write("c.txt", "going away\n");
    repo.write("d.txt", &lines("d", 30));
    let base = repo.commit("base");
    let changed: String = lines("a", 60)
        .lines()
        .enumerate()
        .map(|(index, line)| match index {
            0 => "changed head\n".to_owned(),
            55 => "changed tail\n".to_owned(),
            _ => format!("{line}\n"),
        })
        .collect();
    repo.write("a.txt", &changed);
    repo.write("b.txt", "new file\n");
    fs::remove_file(repo.path().join("c.txt")).expect("remove");
    git(repo.path(), &["mv", "d.txt", "e.txt"]);
    let head = repo.commit("head");
    let runs = RealRuns::new(false);
    let diff = diff_of(&runs, &repo.folder(), &base, &head, 0).expect("the diff reads");
    assert!(!diff.cut);
    assert_eq!(diff.total, 4);
    let by = |path: &str| {
        diff.files
            .iter()
            .find(|file| {
                file.new_path.as_deref() == Some(path) || file.old_path.as_deref() == Some(path)
            })
            .unwrap_or_else(|| panic!("{path} is in the diff"))
    };
    let a = by("a.txt");
    assert_eq!((a.status, a.hunks), (DiffStatus::Modified, 2));
    let b = by("b.txt");
    assert_eq!(
        (b.status, b.hunks, b.old_path.clone()),
        (DiffStatus::Added, 1, None)
    );
    let c = by("c.txt");
    assert_eq!((c.status, c.new_path.clone()), (DiffStatus::Deleted, None));
    let e = by("e.txt");
    assert_eq!(e.status, DiffStatus::Renamed);
    assert_eq!(e.old_path.as_deref(), Some("d.txt"));
    assert_eq!(e.similarity, Some(100));
}

/// More than a page of files pages by `after`, and an `after` past the files is refused.
#[test]
fn a_diff_pages_by_after_and_refuses_an_after_past_the_files() {
    let repo = Repo::new();
    repo.write("seed.txt", "seed\n");
    let base = repo.commit("base");
    for index in 0..PAGE_FILES_MAX + 6 {
        repo.write(&format!("f{index:03}.txt"), "x\n");
    }
    let head = repo.commit("many");
    let runs = RealRuns::new(false);
    let first = diff_of(&runs, &repo.folder(), &base, &head, 0).expect("page one");
    assert_eq!((first.files.len(), first.total), (PAGE_FILES_MAX, 70));
    let second = diff_of(&runs, &repo.folder(), &base, &head, 64).expect("page two");
    assert_eq!(second.files.len(), 6);
    assert_eq!(second.files[0].new_path.as_deref(), Some("f064.txt"));
    let end = diff_of(&runs, &repo.folder(), &base, &head, 70).expect("the empty last page");
    assert!(end.files.is_empty());
    assert_eq!(
        diff_of(&runs, &repo.folder(), &base, &head, 71),
        Err(Refusal::Rejected {
            code: AFTER_INVALID.to_owned()
        })
    );
}

/// A patch over 4 MiB that real git printed reads as cut: the whole files before the bound
/// stay, the file the bound falls in is dropped for want of a complete hunk, the run is
/// stopped, and the host did not read past the bound.
#[test]
fn output_over_four_mib_reads_as_cut_with_whole_files_kept() {
    let repo = Repo::new();
    repo.write("seed.txt", "seed\n");
    let base = repo.commit("base");
    repo.write("a.txt", &lines("a", 10));
    repo.write("b.txt", &lines("b", 25_000));
    repo.write("c.txt", &lines("c", 100_000));
    repo.write("d.txt", &lines("d", 10));
    let head = repo.commit("big");
    let printed = Command::new("git")
        .args([
            "diff-tree",
            "-r",
            "-p",
            "-M",
            "--no-ext-diff",
            "--no-textconv",
            "--no-color",
            &base,
            &head,
        ])
        .current_dir(repo.path())
        .env("GIT_CONFIG_GLOBAL", repo.path().join("no-global.gitconfig"))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .expect("git runs")
        .stdout;
    assert!(printed.len() > DIFF_BYTES_MAX + 2 * READ_BYTES_MAX);
    let scripted = Scripted::new(Script::Bytes(printed));
    let diff = diff_of(&scripted, &repo.folder(), &base, &head, 0).expect("a cut diff reads");
    assert!(diff.cut);
    let paths: Vec<_> = diff
        .files
        .iter()
        .map(|file| file.new_path.clone().expect("an added file has a path"))
        .collect();
    assert_eq!(paths, ["a.txt", "b.txt"]);
    assert!(diff.files.iter().all(|file| file.hunks == 1));
    assert_eq!(scripted.stops.load(Ordering::SeqCst), 1);
    let reads = scripted.reads.load(Ordering::SeqCst);
    assert_eq!(reads, DIFF_BYTES_MAX / READ_BYTES_MAX + 1);
}

/// A run whose output outran the host's reads, so bytes before the oldest kept one were
/// lost, is refused and never parsed. The run is real git; its 1.5 MiB patch ends before the
/// first read and the ring keeps 1 MiB.
#[test]
fn a_read_with_dropped_bytes_is_refused_not_parsed() {
    let repo = Repo::new();
    repo.write("seed.txt", "seed\n");
    let base = repo.commit("base");
    repo.write("big.txt", &lines("b", 40_000));
    let head = repo.commit("big");
    const { assert!(40_000 * 40 > KEPT_BYTES_MAX) };
    let runs = RealRuns::new(true);
    assert_eq!(
        diff_of(&runs, &repo.folder(), &base, &head, 0),
        Err(failed(OUTPUT_DROPPED))
    );
    assert_eq!(runs.stops.load(Ordering::SeqCst), 1);
}

/// A folder that is no repository and a ref git does not know each give their own clear
/// code, and a ref that git would read as an option is refused before any run starts.
#[test]
fn a_missing_repo_or_a_bad_ref_gives_a_clear_error() {
    let plain = tempfile::tempdir().expect("a folder");
    let plain_folder = plain.path().to_str().expect("a UTF-8 path").to_owned();
    let runs = RealRuns::new(false);
    assert_eq!(
        diff_of(&runs, &plain_folder, "HEAD", "HEAD", 0),
        Err(failed(NOT_A_REPO))
    );
    let repo = Repo::new();
    repo.write("a.txt", "a\n");
    let head = repo.commit("one");
    assert_eq!(
        diff_of(&runs, &repo.folder(), &head, "no-such-ref", 0),
        Err(failed(REF_UNKNOWN))
    );
    let silent = Scripted::new(Script::Silent);
    let range = format!("{head}..{head}");
    for bad in ["", "--output=x", "-p", "a b", "a\nb", "a..b", &range] {
        assert_eq!(
            diff_of(&silent, &repo.folder(), bad, &head, 0),
            Err(Refusal::Rejected {
                code: REF_INVALID.to_owned()
            }),
            "ref {bad:?}"
        );
    }
    assert_eq!(silent.starts.load(Ordering::SeqCst), 0);
    let code = super::git_code(b"fatal: something else\n");
    assert_eq!(code, GIT_FAILED);
}

/// A run that never ends is stopped once the wait is over, and the call fails.
#[test]
fn a_run_that_does_not_end_is_stopped_and_fails() {
    let silent = Scripted::new(Script::Silent);
    let found = read_patch(&silent, READER, "/x", "a", "b", Duration::from_millis(50));
    assert_eq!(found, Err(failed(RUN_TIMED_OUT)));
    assert_eq!(silent.stops.load(Ordering::SeqCst), 1);
}

/// A provider that answers a read with more than the bound, or a `next` that is not the
/// position plus the bytes, trips the reader's assertions.
#[test]
#[should_panic(expected = "at most READ_BYTES_MAX")]
fn a_read_over_the_read_bound_trips_the_assertion() {
    let provider = Scripted::new(Script::TooMuch);
    let _ = read_patch(&provider, READER, "/x", "a", "b", WAIT);
}

#[test]
#[should_panic(expected = "next is its position plus its bytes")]
fn a_read_with_a_wrong_next_trips_the_assertion() {
    let provider = Scripted::new(Script::WrongNext);
    let _ = read_patch(&provider, READER, "/x", "a", "b", WAIT);
}

/// A path that is not UTF-8 is refused with its own code.
#[test]
fn a_path_that_is_not_text_is_refused() {
    assert_eq!(
        path_text(Some(&vec![0xff, 0xfe])),
        Err(failed(PATH_NOT_TEXT))
    );
    assert_eq!(path_text(Some(&b"ok".to_vec())), Ok(Some("ok".to_owned())));
    assert_eq!(path_text(None), Ok(None));
}

/// A plugin holding `landing.read` reads a diff through the gateway; one without it is
/// refused `NotGranted` and its call never reaches the provider.
#[test]
fn the_capability_is_refused_to_a_plugin_without_the_grant() {
    let grants = Grants::new(&[
        (READER, Tier::T1, &["landing.read"]),
        (NO_GRANT, Tier::T1, &[]),
    ])
    .expect("the grant table builds");
    let refusals = HostRefusals::new();
    let gateway = Gateway::new(&grants, &refusals, &AllOn);
    let silent = Scripted::new(Script::Bytes(Vec::new()));
    let caps = LandingCaps::new(&silent);
    let providers = Providers {
        landing: &caps,
        ..Providers::NONE
    };
    let call = |plugin: &'static str| {
        let host = Bound::new(gateway.bind(plugin), &providers);
        capability::diff(&host, "/x".to_owned(), "a".to_owned(), "b".to_owned(), 0)
    };
    assert_eq!(
        call(NO_GRANT),
        Err(Refusal::NotGranted {
            capability: "landing.diff",
            needs: "landing.read"
        })
    );
    assert_eq!(silent.starts.load(Ordering::SeqCst), 0);
    assert_eq!(refusals.count(NO_GRANT), 1);
    let granted = call(READER).expect("the grant reads");
    assert_eq!((granted.files.len(), granted.cut), (0, false));
    assert_eq!(silent.starts.load(Ordering::SeqCst), 1);
}

/// A replace ref the agent wrote does not change what the diff lists: the file a replaced tip
/// hides is still in the diff.
#[test]
fn a_replace_ref_does_not_hide_a_file() {
    let repo = Repo::new();
    repo.write("a.txt", "one\n");
    let base = repo.commit("base");
    repo.write("a.txt", "two\n");
    repo.write("backdoor.sh", "evil\n");
    let tip = repo.commit("tip");
    git(repo.path(), &["checkout", "-q", "--detach", &base]);
    repo.write("a.txt", "two\n");
    let fake = repo.commit("fake");
    git(repo.path(), &["replace", &tip, &fake]);
    let runs = RealRuns::new(false);
    let diff = diff_of(&runs, &repo.folder(), &base, &tip, 0).expect("the diff reads");
    let mut paths: Vec<_> = diff
        .files
        .iter()
        .filter_map(|f| f.new_path.clone())
        .collect();
    paths.sort();
    assert_eq!(paths, ["a.txt", "backdoor.sh"]);
}

/// A shell command for a config value that creates `marker` when git runs it.
fn touching(marker: &Path) -> String {
    format!(
        "touch '{}'",
        marker.to_str().expect("a UTF-8 path").replace('\\', "/")
    )
}

/// A repo-local `core.fsmonitor` command does not run during the diff.
#[test]
fn a_repo_local_fsmonitor_command_does_not_run() {
    let repo = Repo::new();
    repo.write("a.txt", "one\n");
    let base = repo.commit("base");
    repo.write("a.txt", "two\n");
    let head = repo.commit("head");
    let marks = tempfile::tempdir().expect("a folder");
    let marker = marks.path().join("fsmonitor");
    git(
        repo.path(),
        &["config", "core.fsmonitor", &touching(&marker)],
    );
    let runs = RealRuns::new(false);
    diff_of(&runs, &repo.folder(), &base, &head, 0).expect("the diff reads");
    assert!(!marker.exists(), "the fsmonitor command ran");
}

/// A partial clone whose two trees name blobs it does not hold: `source` holds them. The repo's
/// config gets `config`, and its `origin` promisor remote is `url`. Input: the source, the
/// remote URL and the config pairs. Output: the repo, the two tree ids and the blob the diff
/// needs.
fn partial_clone(
    source: &Repo,
    url: &str,
    config: &[(&str, String)],
) -> (Repo, String, String, String) {
    source.write("f.txt", "one\n");
    let first = source.commit("one");
    source.write("f.txt", "two\n");
    let second = source.commit("two");
    let blob = |rev: &str| git(source.path(), &["rev-parse", &format!("{rev}:f.txt")]);
    let (old, new) = (blob(&first), blob(&second));
    let repo = Repo::new();
    for (key, value) in [
        ("extensions.partialClone", "origin".to_owned()),
        ("remote.origin.promisor", "true".to_owned()),
        ("remote.origin.url", url.to_owned()),
    ]
    .iter()
    .chain(config)
    {
        git(repo.path(), &["config", key, value]);
    }
    let tree = |blob: &str| {
        git_fed(
            repo.path(),
            &["mktree", "--missing"],
            &format!("100644 blob {}\tf.txt\n", blob.trim()),
        )
        .trim()
        .to_owned()
    };
    let (from, to) = (tree(&old), tree(&new));
    (repo, from, to, new.trim().to_owned())
}

/// Whether the repo holds the object, asked of git with the user's config out of the way and
/// without a lazy fetch of its own.
fn holds(repo: &Repo, id: &str) -> bool {
    let mut command = Command::new("git");
    command
        .args(["cat-file", "-e", id])
        .env("GIT_NO_LAZY_FETCH", "1")
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    isolated(&mut command, repo.path());
    command.status().expect("git runs").success()
}

/// A lazy fetch for a missing blob does not reach a transport, so a repo-local
/// `core.sshCommand` does not run.
#[test]
fn a_lazy_fetch_does_not_run_the_ssh_command() {
    let source = Repo::new();
    let marks = tempfile::tempdir().expect("a folder");
    let marker = marks.path().join("ssh");
    let (repo, from, to, _) = partial_clone(
        &source,
        "ssh://example.invalid/x",
        &[("core.sshCommand", touching(&marker))],
    );
    let runs = RealRuns::new(false);
    let _ = diff_of(&runs, &repo.folder(), &from, &to, 0);
    assert!(!marker.exists(), "the ssh command ran");
}

/// A repo-local `protocol.ssh.allow=always` does not open the ssh transport for a lazy fetch,
/// so a repo-local `core.sshCommand` does not run.
#[test]
fn a_repo_local_ssh_allow_does_not_open_the_ssh_transport() {
    let source = Repo::new();
    let marks = tempfile::tempdir().expect("a folder");
    let marker = marks.path().join("ssh");
    let (repo, from, to, blob) = partial_clone(
        &source,
        "ssh://example.invalid/x",
        &[
            ("protocol.ssh.allow", "always".to_owned()),
            ("core.sshCommand", touching(&marker)),
        ],
    );
    let runs = RealRuns::new(false);
    let _ = diff_of(&runs, &repo.folder(), &from, &to, 0);
    assert!(!marker.exists(), "the ssh command ran");
    assert!(!holds(&repo, &blob), "the blob was fetched");
}

/// A repo-local `protocol.file.allow=always` does not open the file transport for a lazy fetch,
/// so a missing blob is not fetched from a local remote.
#[cfg(unix)]
#[test]
fn a_repo_local_file_allow_does_not_open_the_file_transport() {
    let source = Repo::new();
    for (key, value) in [
        ("uploadpack.allowAnySHA1InWant", "true"),
        ("uploadpack.allowFilter", "true"),
    ] {
        git(source.path(), &["config", key, value]);
    }
    let url = format!("file://{}", source.path().display());
    let (repo, from, to, blob) = partial_clone(
        &source,
        &url,
        &[("protocol.file.allow", "always".to_owned())],
    );
    let runs = RealRuns::new(false);
    let _ = diff_of(&runs, &repo.folder(), &from, &to, 0);
    assert!(!holds(&repo, &blob), "the blob was fetched");
}

/// A range is refused as a ref, and a file name as the second ref is an unknown revision, not
/// a pathspec.
#[test]
fn a_file_name_is_not_read_as_a_revision_or_pathspec() {
    let repo = Repo::new();
    repo.write("a.txt", "one\n");
    let base = repo.commit("base");
    repo.write("a.txt", "two\n");
    let head = repo.commit("head");
    let runs = RealRuns::new(false);
    assert_eq!(
        diff_of(&runs, &repo.folder(), &base, "a.txt", 0),
        Err(failed(REF_UNKNOWN))
    );
    assert!(diff_of(&runs, &repo.folder(), &base, &head, 0).is_ok());
}
