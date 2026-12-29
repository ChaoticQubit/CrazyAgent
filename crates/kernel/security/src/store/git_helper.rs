use std::ffi::OsString;
use std::io::{Read, Write};
use std::path::Path;

use super::{SecretRef, Store};
use crate::error::StoreError;
use crate::secret::Piece::Plain;
use crate::secret::{sized, wipe};
use crate::secrets::unframed;

/// The first argument that makes the host program answer git instead of starting.
pub const GIT_HELPER_COMMAND: &str = "git-credential";
const GIT_REQUEST_BYTES_MAX: u64 = 64 * 1024;
const USERNAME_BYTES_MAX: usize = 64;

/// Runs one `git-credential` call of the host program over this computer's store. Inputs:
/// the arguments after the command (namespace, reference, user name, on macOS the keychain
/// file, then git's operation), git's request and the answer stream. Output: what
/// [`answer_git_credential`] writes, or a refusal.
pub fn run_git_credential(
    args: &[OsString],
    input: impl Read,
    output: impl Write,
) -> Result<(), StoreError> {
    let invalid = || StoreError::code("credential_helper_arguments_invalid");
    let words = args
        .iter()
        .map(|arg| arg.to_str().ok_or_else(invalid))
        .collect::<Result<Vec<_>, _>>()?;
    #[cfg(target_os = "macos")]
    let (store, reference, username, operation) = match words.as_slice() {
        &[namespace, reference, username, keychain, operation] => (
            super::macos::Keychain::at(namespace, Path::new(keychain))?,
            reference,
            username,
            operation,
        ),
        _ => return Err(invalid()),
    };
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    let (store, reference, username, operation) = match words.as_slice() {
        &[namespace, reference, username, operation] => (
            super::open_os_keyring(namespace)?,
            reference,
            username,
            operation,
        ),
        _ => return Err(invalid()),
    };
    let reference = SecretRef::try_from(reference)?;
    #[cfg(target_os = "macos")]
    let store: &dyn Store = &store;
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    let store: &dyn Store = store.as_ref();
    answer_git_credential(store, &reference, username, operation, input, output)
}

/// Answers one git credential helper call for one stored item. Inputs: the store, the item,
/// the user name, git's operation, git's request and the answer stream. Output: `username`
/// and `password` lines for a `get` whose one `host` is among the hosts stored with the item
/// and whose protocol is `https`, or `http` for a loopback host; nothing for any other
/// request, so git never replaces or deletes the item. The password is the secret without
/// its host header.
pub fn answer_git_credential(
    store: &dyn Store,
    reference: &SecretRef,
    username: &str,
    operation: &str,
    input: impl Read,
    mut output: impl Write,
) -> Result<(), StoreError> {
    let failed = || StoreError::code("credential_helper_io_failed");
    let username = checked_username(username)?;
    let mut request = Vec::new();
    let read = input.take(GIT_REQUEST_BYTES_MAX).read_to_end(&mut request);
    let host = (operation == "get")
        .then(|| asked(&request))
        .flatten()
        .filter(|(protocol, host)| *protocol == Protocol::Https || loopback(host))
        .map(|(_, host)| host.to_owned());
    wipe(&mut request);
    read.map_err(|_| failed())?;
    let Some(host) = host else {
        return Ok(());
    };
    let (hosts, secret) = unframed(store.get(reference)?)?;
    if !hosts.iter().any(|known| known == &host) {
        return Ok(());
    }
    let mut answer = sized(&[
        Plain("username="),
        Plain(username),
        Plain("\npassword="),
        Plain(secret.expose()),
        Plain("\n"),
    ])
    .ok_or_else(failed)?;
    let written = output.write_all(&answer).and_then(|()| output.flush());
    wipe(&mut answer);
    written.map_err(|_| failed())
}

#[derive(Clone, Copy, PartialEq)]
enum Protocol {
    Https,
    Http,
}

/// The protocol and host git asks for: the lines up to the first empty one, holding
/// exactly one of each. Input: the request. Output: both, or none for anything else.
fn asked(request: &[u8]) -> Option<(Protocol, &str)> {
    let text = std::str::from_utf8(request).ok()?;
    let (mut protocol, mut host) = (None, None);
    for line in text.split('\n').take_while(|line| !line.is_empty()) {
        if let Some(word) = line.strip_prefix("protocol=") {
            let named = match word {
                "https" => Protocol::Https,
                "http" => Protocol::Http,
                _ => return None,
            };
            if protocol.replace(named).is_some() {
                return None;
            }
        } else if let Some(name) = line.strip_prefix("host=")
            && host.replace(name).is_some()
        {
            return None;
        }
    }
    Some((protocol?, host?))
}

/// Whether a host key is a loopback address, with or without a port.
fn loopback(host: &str) -> bool {
    ["127.0.0.1", "[::1]"].iter().any(|address| {
        host.strip_prefix(address)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with(':'))
    })
}

/// The git `credential.helper` value that runs a program's [`GIT_HELPER_COMMAND`] for one
/// item. Inputs: the absolute program, the namespace, the item, the user name and on macOS
/// the keychain file. Output: the value, which holds no secret, or a refusal for a path a
/// shell word cannot hold or a refused user name.
pub(super) fn helper_value(
    program: &Path,
    namespace: &str,
    reference: &SecretRef,
    username: &str,
    keychain: Option<&Path>,
) -> Result<String, StoreError> {
    let username = checked_username(username)?;
    let word = |path: &Path| {
        let shown = path
            .to_str()
            .filter(|text| path.is_absolute() && !text.chars().any(|c| c == '\'' || c.is_control()))
            .ok_or_else(|| StoreError::code("credential_store_unavailable"))?;
        Ok::<_, StoreError>(if cfg!(target_os = "windows") {
            shown.replace('\\', "/")
        } else {
            shown.to_owned()
        })
    };
    let mut value = format!(
        "!'{}' {GIT_HELPER_COMMAND} '{namespace}' '{}' '{username}'",
        word(program)?,
        reference.as_str()
    );
    if let Some(keychain) = keychain {
        value.push_str(&format!(" '{}'", word(keychain)?));
    }
    Ok(value)
}

fn checked_username(username: &str) -> Result<&str, StoreError> {
    if username.is_empty()
        || username.len() > USERNAME_BYTES_MAX
        || !username
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
    {
        return Err(StoreError::code("credential_name_invalid"));
    }
    Ok(username)
}

#[cfg(test)]
mod tests;
