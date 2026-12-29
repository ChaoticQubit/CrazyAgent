/// The pinned editor build: what it is, where it stands and how it is fetched.
pub mod build;
/// The parts of the pinned build that no setting can hide.
pub mod hide;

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
