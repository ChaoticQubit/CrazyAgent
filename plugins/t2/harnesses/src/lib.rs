#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

/// The harness specs and their checks: the catalog of agent CLIs, the version a CLI's
/// version line names and how two versions compare, the found paths kept for a harness
/// and the one path an owner may choose. Pure logic, with no host call.
pub mod spec;

/// The harness launch builder: the checked words and the typed variable table one agent CLI
/// starts with, from a harness spec and typed launch inputs. Pure logic, with no host call.
pub mod launch;

/// The served `harness` stem: list, versions, find and the owner's chosen file, over the
/// host's program search and the plugin's own storage.
mod served;

pub use self::served::{HARNESS, Harnesses};
