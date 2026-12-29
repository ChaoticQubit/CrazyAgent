use kernel_processes::exec::READ_BYTES_MAX;
use landing::diff::{self, DIFF_BYTES_MAX, FileDiff, FileStatus};
use sdk::generated::exec::{self, Launch, LaunchKind, Run};
use sdk::generated::landing::{self as capability, Diff, DiffFile, DiffStatus};
use sdk::{LIST_ITEMS_MAX, Refusal};
use std::time::{Duration, Instant};

/// A diff refused because a ref is empty, starts with a dash, holds `..`, a space or a control
/// character, so git could read it as an option, a range or a pathspec.
pub(crate) const REF_INVALID: &str = "landing_diff_ref_invalid";

/// A diff refused because `after` is past the number of files in the patch.
pub(crate) const AFTER_INVALID: &str = "landing_diff_after_invalid";

/// A diff that failed because the folder is not inside a git repository.
pub(crate) const NOT_A_REPO: &str = "landing_diff_not_a_repo";

/// A diff that failed because git knows no commit or tree under one of the refs.
pub(crate) const REF_UNKNOWN: &str = "landing_diff_ref_unknown";

/// A diff that failed because git exited with an error for another reason.
pub(crate) const GIT_FAILED: &str = "landing_diff_git_failed";

/// A diff that failed because the run's kept output moved on before the host read it, so
/// the front of the patch was lost and the rest is never parsed.
pub(crate) const OUTPUT_DROPPED: &str = "landing_diff_output_dropped";

/// A diff that failed because git did not finish within [`RUN_WAIT_MAX`].
pub(crate) const RUN_TIMED_OUT: &str = "landing_diff_run_timed_out";

/// A diff that failed because a path of the patch is not valid UTF-8.
pub(crate) const PATH_NOT_TEXT: &str = "landing_diff_path_not_text";

/// How long the host waits for git to end before it stops the run.
const RUN_WAIT_MAX: Duration = Duration::from_secs(120);

/// How long the host waits between two reads that found no new output.
const RUN_POLL: Duration = Duration::from_millis(2);

/// The most files one page of a diff holds.
pub(crate) const PAGE_FILES_MAX: usize = LIST_ITEMS_MAX;

const _: () = assert!(DIFF_BYTES_MAX > READ_BYTES_MAX);

/// The `landing.*` provider: it reads a landing diff by running git through the host's
/// `exec` provider for the calling plugin and parses the output with the landing crate.
pub struct LandingCaps<'e> {
    exec: &'e dyn exec::Provide,
}

impl<'e> LandingCaps<'e> {
    /// A provider that runs git through `exec`. Input: the exec provider. Output: the
    /// provider.
    pub fn new(exec: &'e dyn exec::Provide) -> Self {
        Self { exec }
    }
}

impl capability::Provide for LandingCaps<'_> {
    fn diff(
        &self,
        caller: &'static str,
        folder: String,
        from: String,
        to: String,
        after: u32,
    ) -> Result<Diff, Refusal> {
        let (bytes, cut) = read_patch(self.exec, caller, &folder, &from, &to, RUN_WAIT_MAX)?;
        let patch = diff::patch(&bytes, cut).map_err(failed)?;
        page(&patch.files, patch.overflow, after)
    }
}

/// A refusal of the caller's input. Input: the code. Output: the refusal.
fn rejected(code: &str) -> Refusal {
    Refusal::Rejected {
        code: code.to_owned(),
    }
}

/// A refusal of a well-formed call the host could not serve. Input: the code. Output: the
/// refusal.
fn failed(code: &str) -> Refusal {
    Refusal::Failed {
        code: code.to_owned(),
    }
}

/// Whether a ref is one git reads as a ref: not empty, not led by a dash, and with no `..`,
/// space, control character or NUL. Input: the ref. Output: the answer.
fn ref_valid(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('-')
        && !name.contains("..")
        && !name.chars().any(|found| found.is_control() || found == ' ')
}

/// Runs `diff-tree -r -p -M --no-ext-diff --no-textconv --no-color --end-of-options from to --`
/// in `folder` with replace objects, fsmonitor and every transport off, whatever the repository's
/// config says, as `caller` and reads its output until the run ends or the host holds more than
/// [`DIFF_BYTES_MAX`] bytes, in which case it stops the run and reports the read as cut.
/// A read that lost bytes before the oldest one kept is refused, never parsed.
/// Inputs: the exec provider, the caller, the folder, the two refs and how long to wait for
/// git to end. Output: the bytes and whether they were cut.
///
/// # Errors
///
/// A ref off [`ref_valid`] gives [`REF_INVALID`]; a refusal of the exec provider passes
/// through; lost output gives [`OUTPUT_DROPPED`]; git's own failure gives [`NOT_A_REPO`],
/// [`REF_UNKNOWN`] or [`GIT_FAILED`]; a run still going after `wait` gives [`RUN_TIMED_OUT`].
///
/// # Panics
///
/// When the provider answers a read with more than `READ_BYTES_MAX` bytes or a `next` that
/// is not the position read plus the bytes returned.
pub(crate) fn read_patch(
    provider: &dyn exec::Provide,
    caller: &'static str,
    folder: &str,
    from: &str,
    to: &str,
    wait: Duration,
) -> Result<(Vec<u8>, bool), Refusal> {
    if !ref_valid(from) || !ref_valid(to) {
        return Err(rejected(REF_INVALID));
    }
    let launch = Launch {
        kind: LaunchKind::Git,
        program: String::new(),
        args: [
            "--no-replace-objects",
            "-c",
            "advice.graftFileDeprecated=false",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "protocol.allow=never",
            "diff-tree",
            "-r",
            "-p",
            "-M",
            "--no-ext-diff",
            "--no-textconv",
            "--no-color",
            "--ignore-submodules=none",
            "--end-of-options",
            from,
            to,
            "--",
        ]
        .map(str::to_owned)
        .to_vec(),
        folder: folder.to_owned(),
        env: Vec::new(),
        terminal: false,
        rows: 0,
        cols: 0,
    };
    let run = provider.start(caller, launch)?;
    let read = collected(provider, caller, run, wait);
    if !matches!(read, Ok((_, false))) {
        let _ = provider.stop(caller, run);
    }
    read
}

/// Reads a run from position 0 until it ends or the held bytes pass [`DIFF_BYTES_MAX`].
/// Inputs: the provider, the caller, the run and the wait. Output: the bytes and whether they were
/// cut, or the refusal; see [`read_patch`].
fn collected(
    provider: &dyn exec::Provide,
    caller: &'static str,
    run: Run,
    wait: Duration,
) -> Result<(Vec<u8>, bool), Refusal> {
    let deadline = Instant::now() + wait;
    let mut bytes: Vec<u8> = Vec::new();
    let mut at: u64 = 0;
    loop {
        let out = provider.read(caller, run, at)?;
        if out.dropped > 0 {
            return Err(failed(OUTPUT_DROPPED));
        }
        assert!(
            out.data.len() <= READ_BYTES_MAX,
            "a read returns at most READ_BYTES_MAX bytes"
        );
        assert!(
            out.next == at + out.data.len() as u64,
            "a read's next is its position plus its bytes"
        );
        at = out.next;
        let fresh = !out.data.is_empty();
        bytes.extend_from_slice(&out.data);
        if bytes.len() > DIFF_BYTES_MAX {
            bytes.truncate(DIFF_BYTES_MAX + 1);
            return Ok((bytes, true));
        }
        if out.ended {
            return match out.exit_code {
                Some(0) => Ok((bytes, false)),
                _ => Err(failed(git_code(&bytes))),
            };
        }
        if !fresh {
            if Instant::now() >= deadline {
                return Err(failed(RUN_TIMED_OUT));
            }
            std::thread::sleep(RUN_POLL);
        }
    }
}

/// The failure code git's message names: a missing repository, an unknown ref, or any other
/// error. Input: git's output. Output: the code.
fn git_code(output: &[u8]) -> &'static str {
    let message = String::from_utf8_lossy(output);
    if message.contains("not a git repository") {
        NOT_A_REPO
    } else if [
        "bad revision",
        "unknown revision",
        "bad object",
        "not a valid object",
    ]
    .iter()
    .any(|phrase| message.contains(phrase))
    {
        REF_UNKNOWN
    } else {
        GIT_FAILED
    }
}

/// A path's text. Input: the path bytes. Output: the text, or [`PATH_NOT_TEXT`].
fn path_text(path: Option<&Vec<u8>>) -> Result<Option<String>, Refusal> {
    path.map(|bytes| String::from_utf8(bytes.clone()).map_err(|_| failed(PATH_NOT_TEXT)))
        .transpose()
}

/// One patch file as a capability file. Input: the file. Output: the capability file, or
/// [`PATH_NOT_TEXT`].
fn diff_file(file: &FileDiff<'_>) -> Result<DiffFile, Refusal> {
    Ok(DiffFile {
        old_path: path_text(file.old_path.as_ref())?,
        new_path: path_text(file.new_path.as_ref())?,
        status: match file.status {
            FileStatus::Added => DiffStatus::Added,
            FileStatus::Deleted => DiffStatus::Deleted,
            FileStatus::Modified => DiffStatus::Modified,
            FileStatus::Renamed => DiffStatus::Renamed,
            FileStatus::Copied => DiffStatus::Copied,
        },
        old_mode: file.old_mode,
        new_mode: file.new_mode,
        similarity: file.similarity.map(u16::from),
        binary: file.binary,
        hunks: u32::try_from(file.hunks.len()).expect("a patch holds at most HUNKS_MAX hunks"),
    })
}

/// The page of a patch's files from `after`. Inputs: the files, whether the patch was cut,
/// and the index of the first file. Output: at most [`PAGE_FILES_MAX`] files with the total,
/// or [`AFTER_INVALID`] for an `after` past the total, or [`PATH_NOT_TEXT`].
fn page(files: &[FileDiff<'_>], cut: bool, after: u32) -> Result<Diff, Refusal> {
    let total = files.len();
    let start = usize::try_from(after).map_err(|_| rejected(AFTER_INVALID))?;
    if start > total {
        return Err(rejected(AFTER_INVALID));
    }
    let shown = files[start..]
        .iter()
        .take(PAGE_FILES_MAX)
        .map(diff_file)
        .collect::<Result<Vec<_>, _>>()?;
    assert!(shown.len() <= PAGE_FILES_MAX);
    Ok(Diff {
        files: shown,
        total: u32::try_from(total).expect("a patch holds at most FILES_MAX files"),
        cut,
    })
}

#[cfg(test)]
mod tests;
