/// The built-in extension's way to the host.
pub mod bridge;
/// The pinned editor build: what it is, where it stands and how it is fetched.
pub mod build;
/// The variables the editor server starts with.
pub mod env;
/// The parts of the pinned build that no setting can hide.
pub mod hide;
/// The settings the owner's projects and extensions cannot change.
pub mod lock;
/// The loopback proxy that stands in front of the editor server.
pub mod proxy;
/// The owner's requests about the editor.
pub mod serve;
/// The one confined editor server of each project.
pub mod server;
/// The connection token of one server launch.
pub mod token;
/// The workspace file the editor opens.
pub mod workspace;

/// Makes a folder of this user that no other user can reach: created 0700, or an existing
/// real folder of this user narrowed to it. Input: the folder, whose parent exists.
pub(crate) fn private(folder: &std::path::Path) -> std::io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
    match std::fs::DirBuilder::new().mode(0o700).create(folder) {
        Err(error) if error.kind() != std::io::ErrorKind::AlreadyExists => return Err(error),
        _ => {}
    }
    let found = std::fs::symlink_metadata(folder)?;
    if !found.is_dir() || found.uid() != rustix::process::geteuid().as_raw() {
        return Err(std::io::Error::other("editor_folder_unsafe"));
    }
    if found.mode() & 0o077 != 0 {
        std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// Replaces a file whole with a new one of this user only, staged in a folder the editor
/// server cannot write, so a reader never sees half of it and a link at the target is
/// replaced, never written through. Inputs: the staging folder, the target and its bytes.
pub(crate) fn replace(
    staging: &std::path::Path,
    target: &std::path::Path,
    bytes: &[u8],
) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let temporary = staging.join(".staged");
    let _ = std::fs::remove_file(&temporary);
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temporary)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    std::fs::rename(&temporary, target)
}
