/// The built-in extension's way to the host.
pub mod bridge;
/// The pinned editor build: what it is, where it stands and how it is fetched.
pub mod build;
/// The extension every editor is started with.
pub mod builtin;
/// The variables the editor server starts with.
pub mod env;
/// The program a confined editor starts as git.
pub mod git_shim;
/// The edits of the pinned build for what no setting can do.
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

/// Makes a folder of this user that no other user can reach: a new one is 0700, and an
/// existing one that is open to others is narrowed to that. Input: the folder, whose parent
/// exists.
///
/// # Errors
///
/// When it cannot be made, or the name holds a link, a file or another user's folder.
pub(crate) fn private(folder: &std::path::Path) -> std::io::Result<()> {
    use rustix::fs::{Mode, OFlags};
    let owner_only = Mode::RWXU;
    if let Err(taken) = rustix::fs::mkdir(folder, owner_only)
        && taken != rustix::io::Errno::EXIST
    {
        return Err(taken.into());
    }
    if !crate::layout::private_folder(folder)? {
        let flags = OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        let held = rustix::fs::open(folder, flags, Mode::empty())?;
        rustix::fs::fchmod(&held, owner_only)?;
        if !crate::layout::private_folder(folder)? {
            return Err(std::io::Error::other("editor_folder_unsafe"));
        }
    }
    Ok(())
}

/// Puts a new file of this user only at a name, whole or not at all: a reader sees the old
/// bytes or the new ones, and a link at either name is replaced, never written through.
/// Inputs: a folder the editor server cannot write, where the file is made, then the name
/// and the bytes.
///
/// # Errors
///
/// When the file cannot be made there or moved to its name.
pub(crate) fn replace(
    staging: &std::path::Path,
    target: &std::path::Path,
    bytes: &[u8],
) -> std::io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let staged = staging.join(".staged");
    std::fs::remove_file(&staged).or_else(absent)?;
    let mut fresh = std::fs::File::options();
    fresh.write(true).create_new(true).mode(0o600);
    let mut file = fresh.open(&staged)?;
    std::io::Write::write_all(&mut file, bytes)
        .and_then(|()| file.sync_all())
        .and_then(|()| std::fs::rename(&staged, target))
}

/// Takes a removal that found nothing as done. Input: the removal's error.
fn absent(error: std::io::Error) -> std::io::Result<()> {
    match error.kind() {
        std::io::ErrorKind::NotFound => Ok(()),
        _ => Err(error),
    }
}

/// The bytes of a plain file, read through one handle that follows no link. Inputs: the file
/// and the most bytes it may hold.
///
/// # Errors
///
/// When it cannot be read, is anything but a plain file or holds more.
pub(crate) fn plain(file: &std::path::Path, most: u64) -> std::io::Result<Vec<u8>> {
    use std::os::unix::fs::OpenOptionsExt;
    let kind = rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::NONBLOCK;
    let mut options = std::fs::File::options();
    options.read(true).custom_flags(kind.bits().cast_signed());
    let mut held = options.open(file)?;
    let mut bytes = Vec::new();
    match held.metadata()? {
        about if about.is_file() && about.len() <= most => {
            std::io::Read::read_to_end(&mut held, &mut bytes)?;
            Ok(bytes)
        }
        _ => Err(std::io::ErrorKind::InvalidData.into()),
    }
}
