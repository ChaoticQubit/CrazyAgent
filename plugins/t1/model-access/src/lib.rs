#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

mod accounts;
pub mod catalog;
pub mod gateway;
mod money;
pub mod number;
pub mod order;
pub mod pools;
pub mod request;
mod resets;
pub mod retry;
pub mod routing;
mod schedule;
pub mod serve;

pub use crate::serve::MODEL;

pub use crate::schedule::{FIRST_POOL, FIRST_POOL_NAME, PROJECTS_MAX};
