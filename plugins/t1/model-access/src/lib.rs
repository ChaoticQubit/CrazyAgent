#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

pub mod number;
pub mod order;
pub mod serve;

pub use crate::serve::MODEL;
