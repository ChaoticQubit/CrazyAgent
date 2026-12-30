//! The administrator step of the Windows installer: it opens four places to CrazyAgent's agents
//! only, keeps the two devices among them open after a restart, and takes all of it back when
//! the last account that installed CrazyAgent removes it.
#![forbid(unsafe_code)]

pub mod request;
pub mod steps;
pub mod task;
pub mod text;
