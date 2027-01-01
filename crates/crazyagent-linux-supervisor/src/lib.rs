#![deny(unsafe_op_in_unsafe_fn)]
#![cfg_attr(not(target_os = "linux"), forbid(unsafe_code))]

pub mod acts;
pub mod filter;
#[cfg(all(test, unix))]
mod held_rows;
pub mod rules;
#[cfg(target_os = "linux")]
pub mod serve;
#[cfg(target_os = "linux")]
mod sys;
#[cfg(unix)]
pub mod writes;
