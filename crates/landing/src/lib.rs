#![forbid(unsafe_code)]

pub mod check;
pub mod diff;
pub mod hooks;
pub mod merges;
pub mod reads;
pub mod tree;
pub mod write;

use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// A caller value starts with `-`, so git could read it as an option.
pub const OPTION_SHAPED: &str = "landing_value_option_shaped";
/// A branch name git refuses, an empty one or one over [`BRANCH_BYTES_MAX`].
pub const BRANCH_INVALID: &str = "landing_branch_invalid";
/// A commit that is not 40 or 64 lower-case hex.
pub const COMMIT_INVALID: &str = "landing_commit_invalid";
/// A path that is relative, climbs, holds a `.` component or a NUL, or is too long.
pub const PATH_INVALID: &str = "landing_path_invalid";
/// A skip list that is empty or longer than [`SKIP_PATHS_MAX`], or tips that are none or more
/// than [`TIPS_MAX`].
pub const TOO_MANY: &str = "landing_too_many";
/// A change-set id that is not 32 lower-case hex.
pub const ID_INVALID: &str = "landing_id_invalid";
/// A commit identity value that is blank, too long, or holds a control byte, `<` or `>`.
pub const IDENTITY_INVALID: &str = "landing_identity_invalid";
/// A `worktree list --porcelain -z` output that is not well formed.
pub const LISTING_INVALID: &str = "landing_listing_invalid";
/// A `worktree list --porcelain -z` output over its byte or entry bound.
pub const LISTING_TOO_LARGE: &str = "landing_listing_too_large";

/// The most bytes of a branch name.
pub const BRANCH_BYTES_MAX: usize = 255;
/// The most bytes of a path.
pub const PATH_BYTES_MAX: usize = 4096;
/// The most paths one skip list names.
pub const SKIP_PATHS_MAX: usize = 64;
/// The most commits one walk over an agent's commits starts and stops at.
pub const TIPS_MAX: usize = 16;
/// The most bytes of a worktree listing.
pub const LISTING_BYTES_MAX: usize = 8 * 1024 * 1024;
/// The most entries of a worktree listing.
pub const LISTING_ENTRIES_MAX: usize = 512;
/// The most bytes of a commit identity's name or email.
pub const IDENTITY_BYTES_MAX: usize = 256;

/// The words no verb's own fixed words may hold: a prune or a forced write.
const BANNED_WORDS: [&str; 2] = ["prune", "--force"];

/// The fixed settings every git starts with before its own words: no replace objects,
/// optional locks or lazy fetch, no hooks, fsmonitor, pager, submodule recursion,
/// transport, signature program, attributes file or background maintenance.
const SETTINGS: [&str; 13] = [
    "core.fsmonitor=false",
    "core.pager=cat",
    "submodule.recurse=false",
    "protocol.allow=never",
    "gpg.program=",
    "gpg.x509.program=",
    "gpg.ssh.program=",
    "log.showSignature=false",
    "core.attributesFile=",
    "gc.auto=0",
    "maintenance.auto=false",
    "core.commitGraph=false",
    "advice.graftFileDeprecated=false",
];

/// The repository every verb runs in, the value its hook folder, signature programs
/// and attributes file are set to, which git cannot start or read, and the hooks its settings
/// name ([`hooks::named`]), each of which is switched off.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prefix {
    pub repo: PathBuf,
    pub none: String,
    pub hooks: Vec<String>,
}

/// The metadata folder and the folder of one leased worktree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lease {
    pub gitdir: PathBuf,
    pub path: PathBuf,
}

/// The name and email a commit and a reflog line are made with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    pub name: String,
    pub email: String,
}

/// The identity the plugin's own merge and reset commits carry.
pub fn engine_identity() -> Identity {
    Identity {
        name: "CrazyAgent".to_owned(),
        email: "engine@crazyagent.invalid".to_owned(),
    }
}

/// Which identity setting a config read asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdentityKey {
    Name,
    Email,
}

/// Which of the plugin's own refs a change set's commits are kept under.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefKind {
    Pending,
    Discarded,
}

/// Why a branch moves, which names its reflog line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    Accept,
    Undo,
    CommitFirst,
    Reset,
}

/// How git ends once it staged a whole working copy but for what it could not.
pub const STAGED_PARTLY: i32 = 1;

/// One git command the landing plugin runs, with its caller values typed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verb {
    Toplevel,
    ConfigList,
    ConfigWorktreeOn,
    Head,
    BranchRefs {
        branch: String,
    },
    BranchCommit {
        branch: String,
    },
    /// A branch's commit, that commit's tree and whether the repository's own checkout is
    /// on the branch, for [`reads::branch_tip`].
    BranchTip {
        branch: String,
    },
    Add {
        branch: String,
        path: PathBuf,
        commit: String,
    },
    TreeList {
        commit: String,
    },
    /// Every folder of a tree, or of a commit's, and every link to a commit of another repository
    /// in it, for [`tree::links`]. Its files are left out.
    Links {
        tree: String,
    },
    CatFileBatch,
    List,
    ReadTree {
        lease: Lease,
        commit: String,
    },
    SkipWorktree {
        lease: Lease,
        paths: Vec<String>,
    },
    /// The files the index of a working copy holds that are not in the copy, as raw records. No
    /// repository in the copy is read.
    Gone {
        lease: Lease,
    },
    /// Puts the entries of the input into the index of a working copy, each a mode, an object, a
    /// tab and a path ended by NUL.
    IndexInfo {
        lease: Lease,
    },
    Refresh {
        lease: Lease,
    },
    DiffFiles {
        lease: Lease,
    },
    StagedEntries {
        paths: Vec<String>,
    },
    StagedNames {
        commit: String,
    },
    HoldsDiff {
        lease: Lease,
        commit: String,
    },
    Untracked {
        lease: Lease,
    },
    Ignored {
        lease: Lease,
    },
    /// The files a worktree's index holds under one name of its top folder, in this letter case
    /// or in any. No file of the worktree is read.
    TrackedUnder {
        lease: Lease,
        name: String,
        any_case: bool,
    },
    ChangedTree {
        from: String,
        to: String,
    },
    TreeFolder {
        tree: String,
        folder: String,
    },
    MergeTree {
        base: String,
        ours: String,
        theirs: String,
    },
    CommitTree {
        tree: String,
        parents: Vec<String>,
        identity: Identity,
    },
    MoveBranch {
        branch: String,
        new: String,
        old: String,
        why: Why,
        id: String,
        identity: Identity,
    },
    KeepRef {
        kind: RefKind,
        id: String,
        new: String,
    },
    DropRef {
        kind: RefKind,
        id: String,
        old: String,
    },
    SwitchFiles {
        lease: Option<Lease>,
        from: String,
        to: String,
    },
    /// Whether a switch of files would be refused, with no file and no index written.
    MaySwitch {
        lease: Lease,
        from: String,
        to: String,
    },
    StagedSame {
        commit: String,
    },
    IsAncestor {
        older: String,
        newer: String,
    },
    /// The newest commits that `commit` and any of the `others` both hold, none of them held by
    /// another, for [`object_ids`]. Read in the repository of the `lease` when one is given. It
    /// ends with 1 when there are none.
    MergeBase {
        lease: Option<Lease>,
        commit: String,
        others: Vec<String>,
    },
    /// The commits the `tips` hold and no `known` commit does, for [`merges::outside`]. A
    /// `shallow` file is not heeded, so it hides no parent.
    OwnCommits {
        lease: Option<Lease>,
        tips: Vec<String>,
        known: Vec<String>,
    },
    Subject {
        commit: String,
    },
    Parent {
        commit: String,
    },
    IdentityGet {
        key: IdentityKey,
    },
    IdentityFile {
        key: IdentityKey,
        file: PathBuf,
    },
    /// Every value of the owner's name and email, for [`reads::identity`].
    OwnerIdentity,
    PrivateRead {
        tip: String,
    },
    PrivateInfo,
    PrivateWrite,
    OwnerInfo,
    CheckAttr {
        tree: String,
    },
    CurrentBranch,
    EffectiveConfig {
        lease: Lease,
    },
    Branches,
    /// Stages all of a working copy; `packed` writes the new contents as one pack, not as a
    /// file each. `eol` has git refuse a line ending change it could not undo; without it,
    /// git warns of no line ending, and it never warns of a repository inside. `whole` stages
    /// what lies outside a sparse checkout too, and what git cannot stage does not keep it from
    /// the rest: git then ends with [`STAGED_PARTLY`].
    StageAll {
        lease: Lease,
        packed: bool,
        eol: bool,
        whole: bool,
    },
    WriteTree {
        lease: Lease,
    },
    /// The patch between two commits, written to `file` so no byte of it is lost.
    Patch {
        from: String,
        to: String,
        file: PathBuf,
    },
    /// Every path that differs between two commits, with its modes, written to `file`.
    Changed {
        from: String,
        to: String,
        renames: bool,
        file: PathBuf,
    },
    /// The tree of a commit.
    TreeOf {
        commit: String,
    },
    DropBranch {
        branch: String,
        old: String,
    },
    Commit {
        tree: String,
        parents: Vec<String>,
        identity: Identity,
        message: String,
    },
    /// Commits a tree with no parent, a repository's first commit.
    RootCommit {
        tree: String,
        identity: Identity,
        message: String,
    },
    /// Packs the commits of `branch` that `base` lacks into `file`, reading the repository
    /// the lease names, which the host writes and which only borrows objects.
    Bundle {
        lease: Lease,
        file: PathBuf,
        base: String,
        branch: String,
    },
    /// Adds the objects of a packed `file` to the project's repository, each checked as it
    /// is added; no ref moves.
    Unbundle {
        lease: Option<Lease>,
        file: PathBuf,
    },
    CheckPack {
        lease: Lease,
        pack: PathBuf,
        index: PathBuf,
    },
}

impl Verb {
    /// Whether the command writes in a repository's git folder: an object, a ref, a setting, an
    /// index or a worktree's own folder. One that only takes a lock there, or whose objects no
    /// ref names, writes too. A command that writes a file the caller names elsewhere does not.
    pub fn writes(&self) -> bool {
        match self {
            Verb::ConfigWorktreeOn
            | Verb::Add { .. }
            | Verb::ReadTree { .. }
            | Verb::SkipWorktree { .. }
            | Verb::IndexInfo { .. }
            | Verb::Refresh { .. }
            | Verb::MergeTree { .. }
            | Verb::CommitTree { .. }
            | Verb::MoveBranch { .. }
            | Verb::KeepRef { .. }
            | Verb::DropRef { .. }
            | Verb::SwitchFiles { .. }
            | Verb::MaySwitch { .. }
            | Verb::PrivateRead { .. }
            | Verb::PrivateInfo
            | Verb::PrivateWrite
            | Verb::OwnerInfo
            | Verb::StageAll { .. }
            | Verb::WriteTree { .. }
            | Verb::DropBranch { .. }
            | Verb::Commit { .. }
            | Verb::RootCommit { .. }
            | Verb::Unbundle { .. } => true,
            Verb::Toplevel
            | Verb::ConfigList
            | Verb::Head
            | Verb::BranchRefs { .. }
            | Verb::BranchCommit { .. }
            | Verb::BranchTip { .. }
            | Verb::TreeList { .. }
            | Verb::Links { .. }
            | Verb::CatFileBatch
            | Verb::List
            | Verb::DiffFiles { .. }
            | Verb::Gone { .. }
            | Verb::StagedEntries { .. }
            | Verb::StagedNames { .. }
            | Verb::HoldsDiff { .. }
            | Verb::Untracked { .. }
            | Verb::Ignored { .. }
            | Verb::TrackedUnder { .. }
            | Verb::ChangedTree { .. }
            | Verb::TreeFolder { .. }
            | Verb::StagedSame { .. }
            | Verb::IsAncestor { .. }
            | Verb::MergeBase { .. }
            | Verb::OwnCommits { .. }
            | Verb::Subject { .. }
            | Verb::Parent { .. }
            | Verb::IdentityGet { .. }
            | Verb::IdentityFile { .. }
            | Verb::OwnerIdentity
            | Verb::CheckAttr { .. }
            | Verb::CurrentBranch
            | Verb::EffectiveConfig { .. }
            | Verb::Branches
            | Verb::Patch { .. }
            | Verb::Changed { .. }
            | Verb::TreeOf { .. }
            | Verb::Bundle { .. }
            | Verb::CheckPack { .. } => false,
        }
    }

    /// The worktree a command that writes in a repository's git folder stands in. Output: its
    /// lease, or none for one in the repository's own folder and for one that does not write.
    pub fn written(&self) -> Option<&Lease> {
        match self {
            Verb::ReadTree { lease, .. }
            | Verb::SkipWorktree { lease, .. }
            | Verb::IndexInfo { lease }
            | Verb::Refresh { lease }
            | Verb::MaySwitch { lease, .. }
            | Verb::StageAll { lease, .. }
            | Verb::WriteTree { lease } => Some(lease),
            Verb::SwitchFiles { lease, .. } | Verb::Unbundle { lease, .. } => lease.as_ref(),
            _ => None,
        }
    }
}

/// One worktree of a `worktree list --porcelain -z` output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub path: PathBuf,
    pub head: Option<String>,
    pub branch: Option<String>,
    pub detached: bool,
    pub bare: bool,
    pub locked: bool,
    pub prunable: bool,
}

/// Builds the argv of one verb: the fixed prefix, the lease's own settings for a
/// lease-scoped verb, the verb's fixed words, then its checked caller values. Every caller
/// value is refused when it starts with `-` before any other check. Inputs: the prefix and
/// the verb. Output: the words after the program, or the refusal code.
pub fn argv(prefix: &Prefix, verb: &Verb) -> Result<Vec<OsString>, &'static str> {
    if values(prefix, verb)
        .iter()
        .any(|value| value.first() == Some(&b'-'))
    {
        return Err(OPTION_SHAPED);
    }
    let repo = text_path(&prefix.repo)?;
    no_program(&prefix.none)?;
    let mut words: Vec<String> = vec![
        "--no-replace-objects".into(),
        "--no-optional-locks".into(),
        "--no-lazy-fetch".into(),
        "--literal-pathspecs".into(),
        "-c".into(),
        format!("core.hooksPath={}", prefix.none),
    ];
    for setting in SETTINGS {
        words.push("-c".into());
        let named = if setting.ends_with('=') {
            format!("{setting}{}", prefix.none)
        } else {
            setting.to_owned()
        };
        words.push(named);
    }
    words.extend(hooks::off(&prefix.hooks)?);
    let git_dir = text_path(&prefix.repo.join(".git"))?;
    words.extend(["--git-dir".into(), git_dir, "--work-tree".into(), repo]);
    let tail: Vec<String> = match verb {
        Verb::Toplevel => fixed(&["rev-parse", "--show-toplevel"]),
        Verb::ConfigList => fixed(&["config", "--local", "--no-includes", "--null", "--list"]),
        Verb::ConfigWorktreeOn => {
            fixed(&["config", "--local", "extensions.worktreeConfig", "true"])
        }
        Verb::Head => fixed(&["rev-parse", "--verify", "HEAD^{commit}"]),
        Verb::BranchRefs { branch } => {
            let mut tail = fixed(&["for-each-ref", "--format=%(refname)"]);
            tail.push(format!("refs/heads/{}", branch_name(branch)?));
            tail
        }
        Verb::BranchCommit { branch } => {
            let mut tail = fixed(&["rev-parse", "--verify", "--end-of-options"]);
            tail.push(format!("refs/heads/{}^{{commit}}", branch_name(branch)?));
            tail
        }
        Verb::BranchTip { branch } => {
            let mut tail = fixed(&["for-each-ref", reads::TIP_FORMAT]);
            tail.push(format!("refs/heads/{}", branch_name(branch)?));
            tail
        }
        Verb::OwnerIdentity => {
            fixed(&["config", "--null", "--get-regexp", "^user\\.(name|email)$"])
        }
        Verb::Add {
            branch,
            path,
            commit,
        } => {
            let branch = branch_name(branch)?.to_owned();
            let path = text_path(path)?;
            let commit = object(commit)?.to_owned();
            let mut tail = fixed(&["worktree", "add", "--no-checkout", "-b"]);
            tail.extend([branch, "--".into(), path, commit]);
            tail
        }
        Verb::TreeList { commit } => {
            let mut tail = fixed(&["ls-tree", "-r", "-z", "-l"]);
            tail.push(object(commit)?.to_owned());
            tail
        }
        Verb::Links { tree } => {
            let mut tail = fixed(&["ls-tree", "-r", "-d", "-z"]);
            tail.push(object(tree)?.to_owned());
            tail
        }
        Verb::CatFileBatch => fixed(&["cat-file", "--batch"]),
        Verb::List => fixed(&["worktree", "list", "--porcelain", "-z"]),
        Verb::ReadTree { lease, commit } => {
            words.extend(scoped(lease)?);
            vec!["read-tree".into(), object(commit)?.to_owned()]
        }
        Verb::SkipWorktree { lease, paths } => {
            words.extend(scoped(lease)?);
            if paths.is_empty() || paths.len() > SKIP_PATHS_MAX {
                return Err(TOO_MANY);
            }
            let mut tail = fixed(&["update-index", "--skip-worktree", "--"]);
            for path in paths {
                tail.push(inside(path)?.to_owned());
            }
            tail
        }
        Verb::Gone { lease } => {
            words.extend(scoped(lease)?);
            fixed(&[
                "diff-files",
                "--raw",
                "-z",
                "--no-abbrev",
                "--diff-filter=D",
                "--ignore-submodules=all",
            ])
        }
        Verb::IndexInfo { lease } => {
            words.extend(scoped(lease)?);
            fixed(&["update-index", "-z", "--index-info"])
        }
        Verb::Refresh { lease } => {
            words.extend(scoped(lease)?);
            fixed(&["update-index", "-q", "--refresh"])
        }
        Verb::DiffFiles { lease } => {
            words.extend(scoped(lease)?);
            fixed(&["diff-files", "--name-only", "-z"])
        }
        Verb::StagedEntries { paths } => {
            if paths.is_empty() || paths.len() > check::STAGED_PATHS_MAX {
                return Err(TOO_MANY);
            }
            let mut tail = fixed(&["ls-files", "-s", "-z", "--"]);
            for path in paths {
                tail.push(inside(path)?.to_owned());
            }
            tail
        }
        Verb::StagedNames { commit } => {
            let mut tail = fixed(&[
                "diff-index",
                "--cached",
                "--name-only",
                "-z",
                "--no-renames",
                "--ignore-submodules=none",
                "--end-of-options",
            ]);
            tail.extend([object(commit)?.to_owned(), "--".into()]);
            tail
        }
        Verb::HoldsDiff { lease, commit } => {
            words.extend(scoped(lease)?);
            let mut tail = fixed(&[
                "diff-index",
                "--quiet",
                "--ignore-submodules=none",
                "--end-of-options",
            ]);
            tail.extend([object(commit)?.to_owned(), "--".into()]);
            tail
        }
        Verb::Untracked { lease } => {
            words.extend(scoped(lease)?);
            fixed(&["ls-files", "-z", "--others", "--exclude-standard"])
        }
        Verb::Ignored { lease } => {
            words.extend(scoped(lease)?);
            fixed(&[
                "ls-files",
                "-z",
                "--others",
                "--ignored",
                "--exclude-standard",
                "--directory",
            ])
        }
        Verb::TrackedUnder {
            lease,
            name,
            any_case,
        } => {
            let plain = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_');
            if name.is_empty() || !name.bytes().all(plain) {
                return Err(PATH_INVALID);
            }
            words.extend(scoped(lease)?);
            words.extend(["-c".into(), format!("core.ignoreCase={any_case}")]);
            let mut tail = fixed(&["ls-files", "-z", "--cached", "--ignored"]);
            tail.push(format!("--exclude=/{name}"));
            tail
        }
        Verb::TreeFolder { tree, folder } => {
            let tree = object(tree)?;
            let spec = if folder.is_empty() {
                tree.to_owned()
            } else {
                format!("{tree}:{}", inside(folder)?)
            };
            let mut tail = fixed(&["ls-tree", "-z", "--end-of-options"]);
            tail.push(spec);
            tail
        }
        Verb::CurrentBranch => fixed(&["symbolic-ref", "-q", "--short", "HEAD"]),
        Verb::EffectiveConfig { lease } => {
            words.extend(scoped(lease)?);
            fixed(&["config", "--null", "--list"])
        }
        Verb::Branches => fixed(&["for-each-ref", "--format=%(refname)", "refs/heads/"]),
        Verb::StageAll {
            lease,
            packed,
            eol,
            whole,
        } => {
            words.extend(scoped(lease)?);
            if *packed {
                words.extend(fixed(&["-c", "core.bigFileThreshold=1"]));
            }
            words.extend(["-c".into(), format!("core.safecrlf={eol}")]);
            let mut tail = fixed(&["add", "--no-warn-embedded-repo", "-A"]);
            if *whole {
                tail.extend(fixed(&["--sparse", "--ignore-errors"]));
            }
            tail
        }
        Verb::WriteTree { lease } => {
            words.extend(scoped(lease)?);
            fixed(&["write-tree"])
        }
        Verb::Bundle {
            lease,
            file,
            base,
            branch,
        } => {
            words.extend(scoped(lease)?);
            let mut tail = fixed(&["bundle", "create"]);
            tail.push(text_path(file)?);
            tail.push(format!("refs/heads/{}", branch_name(branch)?));
            tail.push(format!("^{}", object(base)?));
            tail
        }
        Verb::Unbundle { lease, file } => {
            if let Some(lease) = lease {
                words.extend(scoped(lease)?);
            }
            let mut tail = fixed(&["bundle", "unbundle"]);
            tail.push(text_path(file)?);
            tail
        }
        Verb::CheckPack { lease, pack, index } => {
            words.extend(scoped(lease)?);
            let mut tail = fixed(&["index-pack", "--strict", "-o"]);
            tail.push(text_path(index)?);
            tail.push(text_path(pack)?);
            tail
        }
        Verb::Commit {
            tree,
            parents,
            identity,
            message,
        } => {
            if parents.is_empty() || parents.len() > 2 {
                return Err(TOO_MANY);
            }
            write::message(message)?;
            let mut tail = signed(identity)?;
            tail.extend(fixed(&["commit-tree", "--no-gpg-sign", "-m"]));
            tail.push(message.clone());
            for parent in parents {
                tail.extend(["-p".into(), object(parent)?.to_owned()]);
            }
            tail.push(object(tree)?.to_owned());
            tail
        }
        Verb::RootCommit {
            tree,
            identity,
            message,
        } => {
            write::message(message)?;
            let mut tail = signed(identity)?;
            tail.extend(fixed(&["commit-tree", "--no-gpg-sign", "-m"]));
            tail.push(message.clone());
            tail.push(object(tree)?.to_owned());
            tail
        }
        Verb::Patch { from, to, file } => {
            let mut tail = fixed(&[
                "diff-tree",
                "-r",
                "-p",
                "-M",
                "--no-ext-diff",
                "--no-textconv",
                "--no-color",
                "--ignore-submodules=none",
            ]);
            tail.extend([
                format!("--output={}", text_path(file)?),
                "--end-of-options".into(),
                object(from)?.to_owned(),
                object(to)?.to_owned(),
                "--".into(),
            ]);
            tail
        }
        Verb::Changed {
            from,
            to,
            renames,
            file,
        } => {
            let mut tail = fixed(&[
                "diff-tree",
                "-r",
                "-z",
                "--raw",
                "--no-abbrev",
                "--ignore-submodules=none",
            ]);
            tail.extend(fixed(&[if *renames { "-M" } else { "--no-renames" }]));
            tail.extend([
                format!("--output={}", text_path(file)?),
                "--end-of-options".into(),
                object(from)?.to_owned(),
                object(to)?.to_owned(),
            ]);
            tail
        }
        Verb::TreeOf { commit } => {
            let mut tail = fixed(&["rev-parse", "--verify", "--end-of-options"]);
            tail.push(format!("{}^{{tree}}", object(commit)?));
            tail
        }
        Verb::OwnCommits { lease, tips, known } => {
            if let Some(lease) = lease {
                words.extend(scoped(lease)?);
            }
            if tips.is_empty() || tips.len() + known.len() > TIPS_MAX {
                return Err(TOO_MANY);
            }
            words.extend(["--shallow-file".into(), prefix.none.clone()]);
            let mut tail = fixed(&["rev-list", "--encoding=UTF-8", merges::FORMAT]);
            tail.push(format!("--max-count={}", merges::COMMITS_MAX + 1));
            tail.push("--end-of-options".into());
            for tip in tips {
                tail.push(merges::tip(tip)?.to_owned());
            }
            for commit in known {
                tail.push(format!("^{}", object(commit)?));
            }
            tail.push("--".into());
            tail
        }
        Verb::MergeBase {
            lease,
            commit,
            others,
        } => {
            if let Some(lease) = lease {
                words.extend(scoped(lease)?);
            }
            if others.is_empty() || others.len() > TIPS_MAX {
                return Err(TOO_MANY);
            }
            let mut tail = fixed(&["merge-base", "--all", "--end-of-options"]);
            for commit in [commit].into_iter().chain(others) {
                tail.push(object(commit)?.to_owned());
            }
            tail
        }
        Verb::DropBranch { branch, old } => {
            let reference = format!("refs/heads/{}", branch_name(branch)?);
            let mut tail = fixed(&["update-ref", "--no-deref", "-d", "--end-of-options"]);
            tail.extend([reference, real_object(old)?.to_owned()]);
            tail
        }
        Verb::ChangedTree { from, to } => {
            let mut tail = fixed(&[
                "diff-tree",
                "-r",
                "-z",
                "--raw",
                "--no-abbrev",
                "--no-renames",
                "--ignore-submodules=none",
                "--diff-filter=d",
                "--end-of-options",
            ]);
            tail.extend([object(from)?.to_owned(), object(to)?.to_owned()]);
            tail
        }
        _ => {
            let (scope, tail) = write_tail(verb)?;
            if let Some(lease) = scope {
                words.extend(scoped(lease)?);
            }
            tail
        }
    };
    words.extend(tail);
    assert!(words.len() <= 50 + SKIP_PATHS_MAX + hooks::WORDS_MAX);
    Ok(words.into_iter().map(OsString::from).collect())
}

/// Every caller value of a prefix and a verb, as bytes. Inputs: the prefix and the verb.
/// Output: the values.
fn values<'a>(prefix: &'a Prefix, verb: &'a Verb) -> Vec<&'a [u8]> {
    let path = |path: &'a Path| path.as_os_str().as_encoded_bytes();
    let lease = |lease: &'a Lease| [path(&lease.gitdir), path(&lease.path)];
    let mut all = vec![path(&prefix.repo), prefix.none.as_bytes()];
    match verb {
        Verb::Toplevel
        | Verb::ConfigList
        | Verb::ConfigWorktreeOn
        | Verb::Head
        | Verb::CatFileBatch
        | Verb::CurrentBranch
        | Verb::Branches
        | Verb::OwnerIdentity
        | Verb::List => {}
        Verb::StageAll { lease: held, .. }
        | Verb::WriteTree { lease: held }
        | Verb::EffectiveConfig { lease: held } => {
            all.extend(lease(held));
        }
        Verb::Patch { from, to, file: at }
        | Verb::Changed {
            from, to, file: at, ..
        } => all.extend([from.as_bytes(), to.as_bytes(), path(at)]),
        Verb::TreeOf { commit } => all.push(commit.as_bytes()),
        Verb::RootCommit {
            tree,
            identity,
            message,
        } => {
            all.extend([tree.as_bytes(), message.as_bytes()]);
            all.extend([identity.name.as_bytes(), identity.email.as_bytes()]);
        }
        Verb::Commit {
            tree,
            parents,
            identity,
            message,
        } => {
            all.push(tree.as_bytes());
            all.extend(parents.iter().map(String::as_bytes));
            all.extend([
                identity.name.as_bytes(),
                identity.email.as_bytes(),
                message.as_bytes(),
            ]);
        }
        Verb::OwnCommits {
            lease: scope,
            tips,
            known,
        } => {
            all.extend(scope.iter().flat_map(&lease));
            all.extend(tips.iter().chain(known).map(String::as_bytes));
        }
        Verb::MergeBase {
            lease: scope,
            commit,
            others,
        } => {
            all.extend(scope.iter().flat_map(&lease));
            all.push(commit.as_bytes());
            all.extend(others.iter().map(String::as_bytes));
        }
        Verb::DropBranch { branch, old } => all.extend([branch.as_bytes(), old.as_bytes()]),
        Verb::BranchRefs { branch }
        | Verb::BranchCommit { branch }
        | Verb::BranchTip { branch } => {
            all.push(branch.as_bytes());
        }
        Verb::Add {
            branch,
            path: at,
            commit,
        } => all.extend([branch.as_bytes(), path(at), commit.as_bytes()]),
        Verb::TreeList { commit } => all.push(commit.as_bytes()),
        Verb::Links { tree } => all.push(tree.as_bytes()),
        Verb::ReadTree {
            lease: held,
            commit,
        } => {
            all.extend(lease(held));
            all.push(commit.as_bytes());
        }
        Verb::SkipWorktree { lease: held, paths } => {
            all.extend(lease(held));
            all.extend(paths.iter().map(String::as_bytes));
        }
        Verb::Refresh { lease: held }
        | Verb::DiffFiles { lease: held }
        | Verb::Gone { lease: held }
        | Verb::IndexInfo { lease: held }
        | Verb::Untracked { lease: held }
        | Verb::Ignored { lease: held } => {
            all.extend(lease(held));
        }
        Verb::TrackedUnder {
            lease: held, name, ..
        } => {
            all.extend(lease(held));
            all.push(name.as_bytes());
        }
        Verb::StagedEntries { paths } => all.extend(paths.iter().map(String::as_bytes)),
        Verb::HoldsDiff {
            lease: held,
            commit,
        } => {
            all.extend(lease(held));
            all.push(commit.as_bytes());
        }
        Verb::ChangedTree { from, to } => all.extend([from.as_bytes(), to.as_bytes()]),
        Verb::TreeFolder { tree, folder } => all.extend([tree.as_bytes(), folder.as_bytes()]),
        Verb::MergeTree { base, ours, theirs } => {
            all.extend([base.as_bytes(), ours.as_bytes(), theirs.as_bytes()]);
        }
        Verb::CommitTree {
            tree,
            parents,
            identity,
        } => {
            all.push(tree.as_bytes());
            all.extend(parents.iter().map(String::as_bytes));
            all.extend([identity.name.as_bytes(), identity.email.as_bytes()]);
        }
        Verb::MoveBranch {
            branch,
            new,
            old,
            id,
            identity,
            ..
        } => all.extend([
            branch.as_bytes(),
            new.as_bytes(),
            old.as_bytes(),
            id.as_bytes(),
            identity.name.as_bytes(),
            identity.email.as_bytes(),
        ]),
        Verb::KeepRef {
            id, new: commit, ..
        }
        | Verb::DropRef {
            id, old: commit, ..
        } => {
            all.extend([id.as_bytes(), commit.as_bytes()]);
        }
        Verb::SwitchFiles {
            lease: held,
            from,
            to,
        } => {
            if let Some(held) = held {
                all.extend(lease(held));
            }
            all.extend([from.as_bytes(), to.as_bytes()]);
        }
        Verb::MaySwitch {
            lease: held,
            from,
            to,
        } => {
            all.extend(lease(held));
            all.extend([from.as_bytes(), to.as_bytes()]);
        }
        Verb::StagedSame { commit }
        | Verb::StagedNames { commit }
        | Verb::Subject { commit }
        | Verb::Parent { commit }
        | Verb::PrivateRead { tip: commit }
        | Verb::CheckAttr { tree: commit } => all.push(commit.as_bytes()),
        Verb::IsAncestor { older, newer } => all.extend([older.as_bytes(), newer.as_bytes()]),
        Verb::IdentityFile { file, .. } => all.push(path(file)),
        Verb::IdentityGet { .. } | Verb::PrivateInfo | Verb::PrivateWrite | Verb::OwnerInfo => {}
        Verb::Bundle {
            lease: held,
            file,
            base,
            branch,
        } => {
            all.extend(lease(held));
            all.extend([path(file), base.as_bytes(), branch.as_bytes()]);
        }
        Verb::Unbundle { lease: scope, file } => {
            all.extend(scope.iter().flat_map(&lease));
            all.push(path(file));
        }
        Verb::CheckPack {
            lease: scope,
            pack,
            index,
        } => {
            all.extend(lease(scope));
            all.extend([path(pack), path(index)]);
        }
    }
    all
}

/// The fixed words and checked values of a write verb, and the lease it runs in, if any.
/// Every commit is full hex, every ref is built here from a checked branch or change-set
/// id, and every `update-ref` names the value it replaces. Input: a write verb. Output:
/// the lease and the words after the prefix, or the refusal code.
fn write_tail(verb: &Verb) -> Result<(Option<&Lease>, Vec<String>), &'static str> {
    let mut lease = None;
    let tail = match verb {
        Verb::MergeTree { base, ours, theirs } => {
            let mut tail = fixed(&[
                "merge-tree",
                "--write-tree",
                "-z",
                "--name-only",
                "--no-messages",
            ]);
            tail.push(format!("--merge-base={}", object(base)?));
            tail.push("--end-of-options".into());
            tail.extend([object(ours)?.to_owned(), object(theirs)?.to_owned()]);
            tail
        }
        Verb::CommitTree {
            tree,
            parents,
            identity,
        } => {
            if parents.is_empty() || parents.len() > 2 {
                return Err(TOO_MANY);
            }
            let mut tail = signed(identity)?;
            tail.extend(fixed(&["commit-tree", "--no-gpg-sign"]));
            for parent in parents {
                tail.extend(["-p".into(), object(parent)?.to_owned()]);
            }
            tail.extend(["--end-of-options".into(), object(tree)?.to_owned()]);
            tail
        }
        Verb::MoveBranch {
            branch,
            new,
            old,
            why,
            id,
            identity,
        } => {
            let reference = format!("refs/heads/{}", branch_name(branch)?);
            let (new, old) = (real_object(new)?.to_owned(), object(old)?.to_owned());
            let word = match why {
                Why::Accept => "accept",
                Why::Undo => "undo",
                Why::CommitFirst => "commit first",
                Why::Reset => "reset",
            };
            let reflog = format!("CrazyAgent: {word} {}", change_id(id)?);
            let mut tail = signed(identity)?;
            tail.extend(fixed(&["update-ref", "--no-deref", "-m"]));
            tail.extend([reflog, "--end-of-options".into(), reference, new, old]);
            tail
        }
        Verb::KeepRef { kind, id, new } => {
            let reference = own_ref(*kind, id)?;
            let new = real_object(new)?.to_owned();
            let mut tail = fixed(&["update-ref", "--no-deref", "--end-of-options"]);
            tail.extend([reference, new]);
            tail
        }
        Verb::DropRef { kind, id, old } => {
            let reference = own_ref(*kind, id)?;
            let mut tail = fixed(&["update-ref", "--no-deref", "-d", "--end-of-options"]);
            tail.extend([reference, real_object(old)?.to_owned()]);
            tail
        }
        Verb::SwitchFiles {
            lease: held,
            from,
            to,
        } => {
            lease = held.as_ref();
            let mut tail = fixed(&["read-tree", "-u", "-m", "--end-of-options"]);
            tail.extend([object(from)?.to_owned(), object(to)?.to_owned()]);
            tail
        }
        Verb::MaySwitch {
            lease: held,
            from,
            to,
        } => {
            lease = Some(held);
            let mut tail = fixed(&["read-tree", "-n", "-u", "-m", "--end-of-options"]);
            tail.extend([object(from)?.to_owned(), object(to)?.to_owned()]);
            tail
        }
        Verb::StagedSame { commit } => {
            let mut tail = fixed(&[
                "diff-index",
                "--cached",
                "--quiet",
                "--ignore-submodules=none",
                "--end-of-options",
            ]);
            tail.extend([object(commit)?.to_owned(), "--".into()]);
            tail
        }
        Verb::IsAncestor { older, newer } => {
            let mut tail = fixed(&["merge-base", "--is-ancestor", "--end-of-options"]);
            tail.extend([object(older)?.to_owned(), object(newer)?.to_owned()]);
            tail
        }
        Verb::Subject { commit } => {
            let mut tail = fixed(&[
                "show",
                "-s",
                "--no-show-signature",
                "--format=%s",
                "--end-of-options",
            ]);
            tail.push(object(commit)?.to_owned());
            tail
        }
        Verb::Parent { commit } => {
            let mut tail = fixed(&["rev-parse", "--verify", "-q", "--end-of-options"]);
            tail.push(format!("{}^1", object(commit)?));
            tail
        }
        Verb::IdentityGet { key } => {
            let mut tail = fixed(&["config", "--get"]);
            tail.push(identity_key(*key).into());
            tail
        }
        Verb::IdentityFile { key, file } => {
            let mut tail = fixed(&["config", "--includes", "--file"]);
            tail.extend([text_path(file)?, "--get".into(), identity_key(*key).into()]);
            tail
        }
        Verb::PrivateRead { tip } => {
            let mut tail = fixed(&["read-tree", "--end-of-options"]);
            tail.push(object(tip)?.to_owned());
            tail
        }
        Verb::PrivateInfo => fixed(&["update-index", "-z", "--index-info"]),
        Verb::PrivateWrite => fixed(&["write-tree"]),
        Verb::OwnerInfo => fixed(&["update-index", "-z", "--index-info"]),
        Verb::CheckAttr { tree } => {
            let mut tail = fixed(&["check-attr", "-z", "--stdin"]);
            tail.push(format!("--source={}", object(tree)?));
            tail.extend(fixed(&["filter", "merge"]));
            tail
        }
        _ => unreachable!("read verbs build their words in argv"),
    };
    Ok((lease, tail))
}

/// The settings that make a commit and a reflog line carry an identity: its name and email,
/// each not blank, at most [`IDENTITY_BYTES_MAX`] bytes and free of control bytes, `<` and
/// `>`. Input: the identity. Output: the words, or [`IDENTITY_INVALID`].
fn signed(identity: &Identity) -> Result<Vec<String>, &'static str> {
    let plain = |value: &str| {
        !value.trim().is_empty()
            && value.len() <= IDENTITY_BYTES_MAX
            && !value
                .chars()
                .any(|c| c.is_control() || c == '<' || c == '>')
    };
    if !plain(&identity.name) || !plain(&identity.email) {
        return Err(IDENTITY_INVALID);
    }
    Ok(vec![
        "-c".into(),
        format!("user.name={}", identity.name),
        "-c".into(),
        format!("user.email={}", identity.email),
        "-c".into(),
        format!("author.name={}", identity.name),
        "-c".into(),
        format!("author.email={}", identity.email),
        "-c".into(),
        format!("committer.name={}", identity.name),
        "-c".into(),
        format!("committer.email={}", identity.email),
    ])
}

/// One of the plugin's own refs, `refs/landing/<kind>/<id>`. Inputs: the kind and the
/// change-set id. Output: the ref, or [`ID_INVALID`].
fn own_ref(kind: RefKind, id: &str) -> Result<String, &'static str> {
    let kind = match kind {
        RefKind::Pending => "pending",
        RefKind::Discarded => "discarded",
    };
    let reference = format!("refs/landing/{kind}/{}", change_id(id)?);
    assert!(reference.starts_with("refs/landing/"));
    assert_eq!(reference.len(), "refs/landing/".len() + kind.len() + 1 + 32);
    Ok(reference)
}

/// A change-set id: 32 lower-case hex. Input: the text. Output: the text, or
/// [`ID_INVALID`].
fn change_id(id: &str) -> Result<&str, &'static str> {
    let plain = id.len() == 32
        && id
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'));
    plain.then_some(id).ok_or(ID_INVALID)
}

/// The config key of an identity setting. Input: the key. Output: the key text.
fn identity_key(key: IdentityKey) -> &'static str {
    match key {
        IdentityKey::Name => "user.name",
        IdentityKey::Email => "user.email",
    }
}

/// Owned copies of fixed words. Input: the words. Output: the copies.
fn fixed(words: &[&str]) -> Vec<String> {
    assert!(!words.iter().any(|word| BANNED_WORDS.contains(word)));
    words.iter().map(|word| (*word).to_owned()).collect()
}

/// The settings a lease-scoped verb adds: path checks git applies on case-folding folders,
/// and the lease's metadata folder, work tree and working folder. Input: the lease.
/// Output: the words, or [`PATH_INVALID`].
fn scoped(lease: &Lease) -> Result<Vec<String>, &'static str> {
    let gitdir = text_path(&lease.gitdir)?;
    let path = text_path(&lease.path)?;
    Ok(vec![
        "-c".into(),
        "core.protectHFS=true".into(),
        "-c".into(),
        "core.protectNTFS=true".into(),
        "--git-dir".into(),
        gitdir,
        "--work-tree".into(),
        path.clone(),
        "-C".into(),
        path,
    ])
}

/// An absolute path as text with no `.` or `..` component, no NUL and at most
/// [`PATH_BYTES_MAX`] bytes. Input: the path. Output: the text, or [`PATH_INVALID`].
fn text_path(path: &Path) -> Result<String, &'static str> {
    let text = path.to_str().ok_or(PATH_INVALID)?;
    let plain = !text.is_empty()
        && text.len() <= PATH_BYTES_MAX
        && !text.contains('\0')
        && path.is_absolute()
        && !text
            .split(['/', '\\'])
            .any(|part| part == "." || part == "..");
    plain.then(|| text.to_owned()).ok_or(PATH_INVALID)
}

/// A path relative to the work tree that stays inside it. Input: the path. Output: the
/// path, or [`PATH_INVALID`].
fn inside(path: &str) -> Result<&str, &'static str> {
    let plain = !path.is_empty()
        && path.len() <= PATH_BYTES_MAX
        && !path.contains('\0')
        && !path.starts_with(['/', '\\'])
        && !Path::new(path).is_absolute()
        && !path
            .split(['/', '\\'])
            .any(|part| part == "." || part == "..");
    plain.then_some(path).ok_or(PATH_INVALID)
}

/// The value git cannot start or read: `/dev/null`, or a Windows `<letter>:/` folder path
/// of plain parts ending in `crazyagent-none`. Input: the value. Output: nothing, or
/// [`PATH_INVALID`].
fn no_program(none: &str) -> Result<(), &'static str> {
    if none == "/dev/null" {
        return Ok(());
    }
    let bytes = none.as_bytes();
    let lettered =
        bytes.len() > 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'/';
    let parts_plain = none.get(3..).is_some_and(|rest| {
        rest.ends_with("/crazyagent-none")
            && rest.split('/').all(|part| {
                !part.is_empty()
                    && part != "."
                    && part != ".."
                    && part
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
            })
    });
    (lettered && parts_plain && none.len() <= PATH_BYTES_MAX)
        .then_some(())
        .ok_or(PATH_INVALID)
}

/// A branch name git accepts after `refs/heads/`, by the rules of `git check-ref-format`:
/// not empty, not `@`, at most [`BRANCH_BYTES_MAX`] bytes, no control byte, space or any of
/// `~^:?*[\`, no `..` or `@{`, no trailing `.`, and no empty component or one starting with
/// `.` or ending in `.lock`. Input: the name. Output: the name, or [`BRANCH_INVALID`].
fn branch_name(name: &str) -> Result<&str, &'static str> {
    let plain = !name.is_empty()
        && name.len() <= BRANCH_BYTES_MAX
        && name != "@"
        && !name.starts_with('-')
        && !name.ends_with('.')
        && !name.contains("..")
        && !name.contains("@{")
        && !name
            .bytes()
            .any(|byte| byte < 0x20 || byte == 0x7f || b" ~^:?*[\\".contains(&byte))
        && name
            .split('/')
            .all(|part| !part.is_empty() && !part.starts_with('.') && !part.ends_with(".lock"));
    plain.then_some(name).ok_or(BRANCH_INVALID)
}

/// A full object id: 40 or 64 lower-case hex. Input: the text. Output: the text, or
/// [`COMMIT_INVALID`].
fn object(commit: &str) -> Result<&str, &'static str> {
    let plain = matches!(commit.len(), 40 | 64)
        && commit
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'));
    plain.then_some(commit).ok_or(COMMIT_INVALID)
}

/// A full object id that names an object: [`object`], and not all zeros, which git reads as
/// "no object" and would turn a ref update into a delete. Input: the text. Output: the
/// text, or [`COMMIT_INVALID`].
fn real_object(commit: &str) -> Result<&str, &'static str> {
    let commit = object(commit)?;
    if commit.bytes().all(|byte| byte == b'0') {
        return Err(COMMIT_INVALID);
    }
    Ok(commit)
}

/// Reads a `worktree list --porcelain -z` output: records of NUL-ended fields, each record
/// ended by an empty field and opened by `worktree <absolute path>`. A known label with a
/// bad value is refused; a label this parser does not know is skipped and still counts in
/// the bounds. Input: the output. Output: the entries, or [`LISTING_INVALID`] or
/// [`LISTING_TOO_LARGE`].
pub fn listing(bytes: &[u8]) -> Result<Vec<Entry>, &'static str> {
    if bytes.len() > LISTING_BYTES_MAX {
        return Err(LISTING_TOO_LARGE);
    }
    if bytes.is_empty() {
        return Ok(Vec::new());
    }
    let body = bytes.strip_suffix(b"\0\0").ok_or(LISTING_INVALID)?;
    let mut entries = Vec::new();
    for record in body
        .split(|byte| *byte == 0)
        .collect::<Vec<_>>()
        .split(|field| field.is_empty())
    {
        if entries.len() == LISTING_ENTRIES_MAX {
            return Err(LISTING_TOO_LARGE);
        }
        entries.push(entry(record)?);
    }
    assert!(entries.len() <= LISTING_ENTRIES_MAX);
    Ok(entries)
}

/// One record of a worktree listing. Input: its fields. Output: the entry, or
/// [`LISTING_INVALID`].
fn entry(fields: &[&[u8]]) -> Result<Entry, &'static str> {
    let (first, rest) = fields.split_first().ok_or(LISTING_INVALID)?;
    let first = std::str::from_utf8(first).map_err(|_| LISTING_INVALID)?;
    let path = first.strip_prefix("worktree ").ok_or(LISTING_INVALID)?;
    let path = text_path(Path::new(path)).map_err(|_| LISTING_INVALID)?;
    let mut found = Entry {
        path: PathBuf::from(path),
        head: None,
        branch: None,
        detached: false,
        bare: false,
        locked: false,
        prunable: false,
    };
    for field in rest {
        let field = std::str::from_utf8(field).map_err(|_| LISTING_INVALID)?;
        let (label, value) = match field.split_once(' ') {
            Some((label, value)) => (label, Some(value)),
            None => (field, None),
        };
        match (label, value) {
            ("", _) | ("worktree", _) => return Err(LISTING_INVALID),
            ("HEAD", Some(value)) => {
                found.head = Some(object(value).map_err(|_| LISTING_INVALID)?.to_owned());
            }
            ("branch", Some(value)) => {
                let name = value.strip_prefix("refs/heads/").ok_or(LISTING_INVALID)?;
                let name = branch_name(name).map_err(|_| LISTING_INVALID)?;
                found.branch = Some(name.to_owned());
            }
            ("detached", None) => found.detached = true,
            ("bare", None) => found.bare = true,
            ("locked", _) => found.locked = true,
            ("prunable", _) => found.prunable = true,
            ("HEAD" | "branch" | "detached" | "bare", _) => return Err(LISTING_INVALID),
            _ => {}
        }
    }
    Ok(found)
}

/// Reads a `rev-parse --verify` output: one full object id and a newline. Input: the
/// output. Output: the id, or [`COMMIT_INVALID`].
pub fn object_id(bytes: &[u8]) -> Result<String, &'static str> {
    let line = one_line(bytes).ok_or(COMMIT_INVALID)?;
    Ok(object(line)?.to_owned())
}

/// Reads a `merge-base --all` output: full object ids, each ended by a newline. Input: the
/// output. Output: the ids, [`TOO_MANY`] for more than [`TIPS_MAX`], or [`COMMIT_INVALID`].
pub fn object_ids(bytes: &[u8]) -> Result<Vec<String>, &'static str> {
    let mut ids = Vec::new();
    for line in bytes.split_inclusive(|byte| *byte == b'\n') {
        if ids.len() == TIPS_MAX {
            return Err(TOO_MANY);
        }
        ids.push(object_id(line)?);
    }
    Ok(ids)
}

/// Reads a `rev-parse --show-toplevel` output: one absolute folder and a newline. Input:
/// the output. Output: the folder, or [`PATH_INVALID`].
pub fn toplevel(bytes: &[u8]) -> Result<PathBuf, &'static str> {
    let line = one_line(bytes).ok_or(PATH_INVALID)?;
    Ok(PathBuf::from(text_path(Path::new(line))?))
}

/// The one line of an output that ends in its only newline. Input: the output. Output:
/// the line, or none.
fn one_line(bytes: &[u8]) -> Option<&str> {
    let line = std::str::from_utf8(bytes.strip_suffix(b"\n")?).ok()?;
    (!line.contains('\n')).then_some(line)
}

#[cfg(test)]
mod tests;
