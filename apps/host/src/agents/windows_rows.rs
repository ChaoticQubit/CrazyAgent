//! The parts of the agents code that need nothing but the folders of `kernel_storage`, built for
//! their rows on Windows, where the rest of it is not built yet.
#![allow(
    dead_code,
    unused_imports,
    reason = "the rows use a part of what the files hold"
)]

mod usage {
    mod held_rows;
    mod transcripts;
    mod unread_rows;
}
