use std::os::unix::fs::PermissionsExt;

/// Makes a private folder for one row in the canonical `/tmp`, open to this user only, so a
/// fixture can keep its engine folder and its project folder apart. Input: the folder name's
/// prefix. Output: the folder, removed when dropped, whose path is already canonical.
pub(crate) fn private_tmp(prefix: &str) -> tempfile::TempDir {
    let folder = tempfile::Builder::new()
        .prefix(prefix)
        .tempdir_in(std::fs::canonicalize("/tmp").unwrap())
        .unwrap();
    std::fs::set_permissions(folder.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(folder.path().canonicalize().unwrap(), folder.path());
    folder
}
