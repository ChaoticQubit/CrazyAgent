#![deny(unsafe_op_in_unsafe_fn)]
#![cfg_attr(not(target_os = "linux"), forbid(unsafe_code))]

pub mod acts;
#[cfg(any(target_os = "linux", test))]
mod climb;
pub mod filter;
mod held;
#[cfg(all(test, unix))]
mod held_rows;
mod later;
#[cfg(all(test, unix))]
mod later_rows;
#[cfg(target_os = "linux")]
mod pins;
pub mod rules;
#[cfg(target_os = "linux")]
pub mod serve;
#[cfg(all(test, unix))]
mod spelled_rows;
#[cfg(target_os = "linux")]
mod sys;
#[cfg(unix)]
pub mod writes;
