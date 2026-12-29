use std::fmt;
use std::path::PathBuf;

use kernel_security::secret::{SecretString, Zeroizing};

/// What a server's values are to a harness.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Under {
    /// Variables a command is run with.
    Variables,
    /// Headers sent to an address, each as a bearer token.
    Headers,
}

/// The values one server is given, each under its name.
pub(super) struct Keyed {
    pub(super) server: String,
    pub(super) under: Under,
    pub(super) values: Vec<(String, SecretString)>,
}

/// The files of one run that hold key values, removed when this is dropped.
#[derive(Default, Debug, PartialEq, Eq)]
pub(in crate::agents) struct KeyFiles(pub(super) Vec<PathBuf>);

impl Drop for KeyFiles {
    fn drop(&mut self) {
        let failed = self
            .0
            .iter()
            .filter_map(|file| std::fs::remove_file(file).err());
        for error in failed.filter(|error| error.kind() != std::io::ErrorKind::NotFound) {
            eprintln!("agents_key_file_left kind={:?}", error.kind());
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

/// Writes one of a server's values as it is given: a header's after `Bearer `.
fn given(out: &mut Vec<u8>, under: Under, value: &str) {
    let opening = out.len() + 1;
    quoted(out, value);
    if under == Under::Headers {
        out.splice(opening..opening, *b"Bearer ");
    }
}

/// The bytes a server's values take in either harness's file, names and punctuation in.
pub(super) fn room(keyed: &[&Keyed]) -> usize {
    keyed
        .iter()
        .map(|keyed| {
            let values = keyed.values.iter();
            let values: usize = values
                .map(|(name, value)| name.len() + quoted_max(value.expose()) + 16)
                .sum();
            keyed.server.len() + values + 32
        })
        .sum()
}

/// Writes the `env` or `headers` member of one server under Claude Code, after its other
/// members.
pub(super) fn claude_member(out: &mut Vec<u8>, keyed: &Keyed) {
    out.extend_from_slice(match keyed.under {
        Under::Variables => br#","env":{"#.as_slice(),
        Under::Headers => br#","headers":{"#,
    });
    for (at, (name, value)) in keyed.values.iter().enumerate() {
        if at > 0 {
            out.push(b',');
        }
        quoted(out, name);
        out.push(b':');
        given(out, keyed.under, value.expose());
    }
    out.push(b'}');
}

/// The `env` and `http_headers` tables of Codex's `config.toml`. Input: the servers with values, each
/// name a bare TOML key. Output: the text, wiped when dropped.
pub(super) fn codex_tables(keyed: &[&Keyed]) -> Zeroizing<Vec<u8>> {
    let mut out = Zeroizing::new(Vec::with_capacity(room(keyed)));
    for server in keyed {
        let table = match server.under {
            Under::Variables => "env",
            Under::Headers => "http_headers",
        };
        out.extend_from_slice(format!("[mcp_servers.{}.{table}]\n", server.server).as_bytes());
        for (name, value) in &server.values {
            out.extend_from_slice(name.as_bytes());
            out.extend_from_slice(b" = ");
            given(&mut out, server.under, value.expose());
            out.push(b'\n');
        }
    }
    out
}
