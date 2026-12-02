use super::*;

/// Opens a sealed dispatch folder without following links and checks its owner and mode.
/// Input: the canonical folder path. Output: its live (device, inode) pair, which the
/// caller compares with the seal under the whole-volume renumber rule.
pub(super) fn dispatch_directory(path: &Path) -> Result<(u64, u64), EngineError> {
    if !path.is_absolute()
        || path.components().count() > 64
        || std::fs::canonicalize(path).map_err(io_error)? != path
    {
        return Err(failure("dispatch_path_not_canonical"));
    }
    for ancestor in path.ancestors() {
        if std::fs::symlink_metadata(ancestor)
            .map_err(io_error)?
            .file_type()
            .is_symlink()
        {
            return Err(failure("dispatch_symlink_path"));
        }
    }
    let file = File::from(
        rustix::fs::open(
            path,
            OFlags::RDONLY
                | OFlags::DIRECTORY
                | OFlags::NOFOLLOW
                | OFlags::NONBLOCK
                | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(io_error)?,
    );
    let metadata = file.metadata().map_err(io_error)?;
    if !metadata.is_dir()
        || metadata.uid() != rustix::process::getuid().as_raw()
        || metadata.mode() & 0o022 != 0
    {
        return Err(failure("dispatch_filesystem_identity_changed"));
    }
    Ok((metadata.dev(), metadata.ino()))
}

/// Reads one small file of a leased worktree or its git folder that an agent may have
/// replaced: opened without following a link and without waiting on a FIFO or device, kept
/// only when it is this user's own regular file with one name, not group or world
/// writable, within `limit` bytes and unchanged while it was read. Inputs: the path and
/// the limit. Output: the bytes, or the refusal.
pub(super) fn dispatch_file(path: &Path, limit: usize) -> Result<Vec<u8>, EngineError> {
    let file = File::from(
        rustix::fs::open(
            path,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(io_error)?,
    );
    let before = file.metadata().map_err(io_error)?;
    if !before.is_file()
        || before.uid() != rustix::process::getuid().as_raw()
        || before.mode() & 0o022 != 0
        || before.nlink() != 1
        || before.len() > limit as u64
    {
        return Err(failure("dispatch_file_untrusted_or_capacity"));
    }
    let mut bytes = Vec::new();
    (&file)
        .take((limit + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(io_error)?;
    let after = file.metadata().map_err(io_error)?;
    let linked = std::fs::symlink_metadata(path).map_err(io_error)?;
    if bytes.len() > limit
        || Identity::of(&after) != Identity::of(&before)
        || Identity::of(&linked) != Identity::of(&before)
        || after.len() != before.len()
        || after.mtime() != before.mtime()
        || after.mtime_nsec() != before.mtime_nsec()
    {
        return Err(failure("dispatch_file_changed"));
    }
    assert!(bytes.len() <= limit);
    Ok(bytes)
}

/// The most bytes of a repository's `.git/config` a dispatch reads: the bound the
/// repository admission puts on the same config's listing, so a repository with thousands
/// of tracked branches that was admitted is also dispatched.
#[cfg(unix)]
const DISPATCH_CONFIG_BYTES_MAX: usize = 8 * 1024 * 1024;

#[cfg(unix)]
pub(super) fn dispatch_config(path: &Path) -> Result<(), EngineError> {
    crate::worktrees::validate_metadata(path)?;
    let bytes = dispatch_file(&path.join(".git/config"), DISPATCH_CONFIG_BYTES_MAX)?;
    let text = std::str::from_utf8(&bytes).map_err(io_error)?;
    let mut section = String::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if line.contains('\\') || line.contains('\0') {
            return Err(failure("dispatch_git_config_unsupported"));
        }
        if line.starts_with('[') {
            let value = line
                .strip_prefix('[')
                .and_then(|v| v.strip_suffix(']'))
                .ok_or_else(|| failure("dispatch_git_config_unsupported"))?
                .to_ascii_lowercase();
            section = if matches!(value.as_str(), "core" | "user" | "init" | "extensions") {
                value
            } else if value.starts_with("remote \"") && value.ends_with('"') {
                "remote".into()
            } else if value.starts_with("branch \"") && value.ends_with('"') {
                "branch".into()
            } else {
                return Err(failure("dispatch_git_config_unsupported"));
            };
            continue;
        }
        let (key, value) = line
            .split_once('=')
            .ok_or_else(|| failure("dispatch_git_config_unsupported"))?;
        let key = key.trim().to_ascii_lowercase();
        let value = value.trim();
        let allowed = match (section.as_str(), key.as_str()) {
            ("core", "repositoryformatversion") => value == "0",
            ("core", "bare") => value == "false",
            ("core", "filemode" | "logallrefupdates" | "ignorecase" | "precomposeunicode") => {
                matches!(value, "true" | "false")
            }
            ("extensions", "worktreeconfig") => value == "true",
            ("user", "name" | "email")
            | ("init", "defaultbranch")
            | ("remote", "url" | "fetch")
            | ("branch", "remote" | "merge") => true,
            _ => false,
        };
        if !allowed {
            return Err(failure("dispatch_git_config_unsupported"));
        }
    }
    for name in [
        "objects/info/alternates",
        "objects/info/http-alternates",
        "shallow",
        "info/grafts",
        "config.worktree",
        "commondir",
    ] {
        match std::fs::symlink_metadata(path.join(".git").join(name)) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            _ => return Err(failure("dispatch_git_metadata_unsupported")),
        }
    }
    Ok(())
}

#[cfg(unix)]
pub(super) fn dispatch_files(seal: &DispatchLeaseSeal) -> Result<PathBuf, EngineError> {
    let repository = Path::new(&seal.repository);
    let target = Path::new(&seal.path);
    let pinned = [
        &seal.admission_root,
        &seal.admission_metadata,
        &seal.directory,
        &seal.metadata,
    ]
    .map(|identity| (identity.device, identity.inode));
    let mut live = vec![
        dispatch_directory(repository)?,
        dispatch_directory(&repository.join(".git"))?,
        dispatch_directory(target)?,
    ];
    if !kernel_common::file_identity::same_files(&pinned[..live.len()], &live) {
        return Err(failure("dispatch_filesystem_identity_changed"));
    }
    dispatch_config(repository)?;
    let pointer = dispatch_file(&target.join(".git"), 4096)?;
    let pointer = std::str::from_utf8(&pointer).map_err(io_error)?;
    let metadata = PathBuf::from(
        pointer
            .strip_prefix("gitdir: ")
            .and_then(|value| value.strip_suffix('\n'))
            .ok_or_else(|| failure("dispatch_git_pointer_invalid"))?,
    );
    if metadata.parent() != Some(repository.join(".git/worktrees").as_path()) {
        return Err(failure("dispatch_git_metadata_escape"));
    }
    live.push(dispatch_directory(&metadata)?);
    if !kernel_common::file_identity::same_files(&pinned, &live) {
        return Err(failure("dispatch_filesystem_identity_changed"));
    }
    crate::worktrees::validate_admin(repository, &metadata)?;
    if dispatch_file(&metadata.join("commondir"), 32)? != b"../..\n"
        || dispatch_file(&metadata.join("gitdir"), 4096)?
            != format!("{}/.git\n", seal.path).as_bytes()
        || dispatch_file(&metadata.join("HEAD"), 256)?
            != format!("ref: refs/heads/{}\n", seal.branch).as_bytes()
    {
        return Err(failure("dispatch_git_backlink_or_branch_changed"));
    }
    if !crate::worktrees::remote_lock_kept(&metadata) {
        return Err(failure("dispatch_git_metadata_unsupported"));
    }
    Ok(metadata)
}
