use std::path::Path;

/// Why [`move_into`] left a folder where it was: a name that is not one plain path part
/// (`Scope`), a link or reparse point where the folder should be (`Link`), a folder another
/// user owns (`Owner`), an entry already at the target name (`Exists`), a source on another
/// volume (`CrossVolume`), or the failed step (`Failed`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoveRefusal {
    Scope,
    Link,
    Owner,
    Exists,
    CrossVolume,
    Failed(&'static str),
}

#[cfg(test)]
thread_local! {
    pub(crate) static BEFORE_RENAME: std::cell::Cell<Option<fn(&Path)>> =
        const { std::cell::Cell::new(None) };
}

/// Moves the folder `source` into the projects home as `home/name` by one rename on its
/// volume, never through a link and never over an entry already there. Inputs: the saved
/// home, the project's registered folder and the target name. Output: Ok once the folder is
/// at `home/name`, or the refusal with the folder left where it was.
pub fn move_into(home: &Path, source: &Path, name: &str) -> Result<(), MoveRefusal> {
    let _ = (home, source, name);
    Err(MoveRefusal::Failed("rename"))
}

#[cfg(test)]
mod tests;
