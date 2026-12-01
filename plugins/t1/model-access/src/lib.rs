#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

pub mod number;
pub mod order;
pub mod pools;
pub mod request;
pub mod retry;
pub mod serve;

pub use crate::serve::MODEL;
