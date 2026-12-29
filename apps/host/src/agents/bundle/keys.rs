use std::fmt;
use std::path::PathBuf;

use kernel_security::secret::{SecretString, Zeroizing};

/// The saved values one server is started with, each under its name.
pub(super) struct Keyed {
    pub(super) server: String,
    pub(super) values: Vec<(String, SecretString)>,
}

/// The files of one run that hold key values, removed when this is dropped.
#[derive(Default, Debug, PartialEq, Eq)]
pub(in crate::agents) struct KeyFiles(pub(super) Vec<PathBuf>);

impl Drop for KeyFiles {
    fn drop(&mut self) {
        for file in &self.0 {
            match std::fs::remove_file(file) {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                    eprintln!("agents_key_file_left kind={:?}", error.kind());
                }
                _ => {}
            }
        }
    }
}

impl fmt::Debug for Keyed {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(out, "Keyed({})", self.server)
    }
}

/// The bytes a quoted value adds at most: every byte escaped and the two quotes.
fn quoted_max(value: &str) -> usize {
    value.len() * 2 + 2
}

/// Writes a value as a JSON string, which is also a TOML basic string for the printable
/// ASCII a saved value holds. Inputs: a buffer with room and the value.
fn quoted(out: &mut Vec<u8>, value: &str) {
    serde_json::to_writer(out, value).expect("a string writes to memory");
}

/// The bytes a server's values take in either harness's file, names and punctuation in.
pub(super) fn room(keyed: &[&Keyed]) -> usize {
    keyed
        .iter()
        .map(|keyed| {
            let values = keyed.values.iter();
            let values: usize = values
                .map(|(name, value)| name.len() + quoted_max(value.expose()) + 8)
                .sum();
            keyed.server.len() + values + 32
        })
        .sum()
}

/// Writes the `env` member of one server under Claude Code, after its other members.
pub(super) fn claude_env(out: &mut Vec<u8>, keyed: &Keyed) {
    out.extend_from_slice(br#","env":{"#);
    for (at, (name, value)) in keyed.values.iter().enumerate() {
        if at > 0 {
            out.push(b',');
        }
        quoted(out, name);
        out.push(b':');
        quoted(out, value.expose());
    }
    out.push(b'}');
}

/// The environment tables of Codex's `config.toml`. Input: the servers with values, each
/// name a bare TOML key. Output: the text, wiped when dropped.
pub(super) fn codex_tables(keyed: &[&Keyed]) -> Zeroizing<Vec<u8>> {
    let mut out = Zeroizing::new(Vec::with_capacity(room(keyed)));
    for server in keyed {
        out.extend_from_slice(format!("[mcp_servers.{}.env]\n", server.server).as_bytes());
        for (name, value) in &server.values {
            out.extend_from_slice(name.as_bytes());
            out.extend_from_slice(b" = ");
            quoted(&mut out, value.expose());
            out.push(b'\n');
        }
    }
    out
}
