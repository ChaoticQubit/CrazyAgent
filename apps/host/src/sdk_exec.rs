//! The `exec.*` provider: confined pipe and git runs for a plugin's bound run, each launch in
//! its own sandbox, profile file and agent folders, with its output read back by position.

#[cfg(test)]
mod tests;
