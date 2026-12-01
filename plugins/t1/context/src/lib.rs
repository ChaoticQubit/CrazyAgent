#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

mod repeats;
mod sections;

pub use self::repeats::{
    JOINED_BYTES_MAX, Repeated, TEXT_BYTES_MAX, render, repeated_line_numbers, repeated_lines,
    repeats_within, with_agent,
};
pub use self::sections::{changed_block, changed_sections};
