use crate::StorageError;

/// The checked copy's bounds, progress and refusals, logged by step and errno, never by path.
#[cfg_attr(all(windows, not(test)), expect(dead_code))]
mod copy;
/// The folders a projects home move holds for the whole call and the scope check on them,
/// the kernel side of the `fs.move_home` capability's guard.
pub mod held;
pub mod home;
/// The iCloud placeholder flag a copy refuses, and the placeholders rows mark by mode.
#[cfg(unix)]
mod icloud;
/// The one-rename move of a project folder into the projects home, the kernel side of the
/// `fs.move_project` capability.
pub mod move_dir;
/// The projects home move between the two held homes and the settle of its pending record,
/// the kernel side of the `fs.move_home` capability's disk work.
pub mod move_home;
/// The owner picks the kernel holds for plugins, which get only an id, the kernel side of
/// the `fs.move_home` capability's target.
pub mod pick;
/// The open folders a checked copy reads and writes under, every entry opened through its
/// parent with no link followed.
#[cfg_attr(windows, path = "fs_home/platform_windows.rs")]
#[cfg_attr(all(windows, not(test)), expect(dead_code))]
pub mod platform;
/// The move tickets the kernel holds while a project move runs, the kernel side of the
/// `fs.move_project` capability's guard.
pub mod ticket;
/// The checked copy a home move uses when a rename cannot cross: copy into staging, check,
/// place, then clear only the source entries the check matched.
#[cfg_attr(all(windows, not(test)), expect(dead_code))]
pub mod walk;
/// The live watch of the projects home's top-level folders, the kernel side of the
/// `fs.watch` capability.
pub mod watch;

/// The refusal for one code of this module's closed lists. Input: the code. Output: the
/// error carrying it and nothing else.
fn refused(code: &'static str) -> StorageError {
    StorageError(code.to_owned())
}
