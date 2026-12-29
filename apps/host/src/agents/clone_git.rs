//! The git folder of an agent's own copy.

pub(super) mod files;

/// The copy holds a link, or something else git keeps no work in, where its work is.
pub(super) const UNSAFE: &str = "agents_copy_unsafe";
