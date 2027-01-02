#![deny(unsafe_op_in_unsafe_fn)]
#![cfg_attr(not(windows), forbid(unsafe_code))]
#![cfg_attr(not(test), deny(clippy::print_stderr))]

#[cfg(test)]
mod any_list;
pub mod back;
pub mod cuts;
pub mod dacl;
pub mod edit;
#[cfg(test)]
mod every_order;
pub mod frames;
pub mod front;
pub mod grants;
pub mod handed;
pub mod held;
pub mod limit;
pub mod marks;
pub mod name;
pub mod opening;
pub mod order;
pub mod others;
pub mod owned;
pub mod pipe;
pub mod places;
pub mod plan;
/// Test only: lowered principals a test thread impersonates, a restricted token (R4) and the
/// user's medium duplicate (R6), behind the `test-principals` feature that only a
/// dev-dependency turns on, so no release build carries them.
#[cfg(all(windows, feature = "test-principals"))]
pub mod principals;
#[cfg(all(feature = "test-principals", not(debug_assertions)))]
compile_error!(
    "test-principals impersonates lowered tokens for tests only and never reaches a release build"
);
#[cfg(all(feature = "test-watch", not(debug_assertions)))]
compile_error!("test-watch makes the helper fail on request and never reaches a release build");
pub mod private;
pub mod profile;
pub mod quote;
pub mod request;
pub mod say;
pub mod snapshot;
pub mod wait;
pub mod ways;
#[cfg(windows)]
mod win;
#[cfg(windows)]
pub use win::runs_under;

#[cfg(windows)]
pub use win::{
    Blocked, BoundaryError, Place, PlaceError, ProcessTree, access_lock, administrators_only,
    boot_id, changeable_part, closed_to_agents, container_sid, elevated, elevated_on_request,
    file_id, file_version, final_name, fixed_drives, listener_beside, makes_a_pipe, owner_only,
    program_files, program_trusted, release, release_left, release_run, run, since_boot,
    system_folder, unreadable_drive_root, unreadable_read_root, unreadable_root, wait_for_exit,
};
