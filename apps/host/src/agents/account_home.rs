use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use kernel_security::secret::{Zeroizing, sized_json, wipe_owned};
use serde_json::{Value, json};

/// The folder under the host's state folder that holds every account's own sign-in home.
pub(crate) const SIGN_INS_FOLDER: &str = "sign-ins";

/// The most bytes of one sign-in record.
const RECORD_BYTES_MAX: usize = 64 * 1024;

/// A copy that lapses sooner than this is not handed to an agent.
const USABLE_MIN: Duration = Duration::from_secs(60);

/// The signature put in place of an id token's own, so the token cannot be exchanged.
const UNEXCHANGEABLE: &str = "unexchangeable";

/// The account has no sign-in in its home.
pub(super) const MISSING: &str = "agents_sign_in_missing";
/// The sign-in's access token has lapsed.
pub(super) const EXPIRED: &str = "agents_sign_in_expired";
/// The sign-in is not a subscription one.
const UNSUPPORTED: &str = "agents_sign_in_unsupported";
/// The sign-in record cannot be read as one.
const UNREADABLE: &str = "agents_sign_in_unreadable";
/// The copy could not be written into the agent's home.
const UNWRITTEN: &str = "agents_sign_in_unwritten";

/// The sign-in home of one account. Inputs: the host's state folder, the harness id and the
/// account's number. Output: the folder, which only that harness's sign-in writes.
pub(crate) fn sign_in_home(state_root: &Path, harness: &str, account: u64) -> PathBuf {
    state_root
        .join(SIGN_INS_FOLDER)
        .join(harness)
        .join(account.to_string())
}

/// The most bytes of an access token a usage call sends.
const TOKEN_BYTES_MAX: usize = 8 * 1024;

/// The most bytes of the ChatGPT account id a usage call sends.
const ACCOUNT_ID_BYTES_MAX: usize = 128;

/// What one usage call sends of a sign-in.
pub(crate) struct UsageSignIn {
    /// The access token.
    pub token: Zeroizing<String>,
    /// Codex's ChatGPT account id.
    pub account_id: Option<String>,
}

/// Reads a sign-in home's record, as [`STORED_SIGN_IN`] does. A test gives its own in place
/// of the keychain.
pub(crate) type SignInRecord = fn(&Path, bool) -> Result<Zeroizing<Vec<u8>>, &'static str>;

/// The record where the harness's sign-in put it.
pub(crate) const STORED_SIGN_IN: SignInRecord = source_record;

/// Reads the access token of a sign-in for a usage call, renewing and writing nothing
/// itself. Inputs: the sign-in home, whether the harness is Codex and the record's reader.
/// Output: the token, `usage_sign_in_lapsed` for a missing or lapsed one, or
/// `usage_poll_failed` for a record that is not a sign-in.
pub(crate) fn usage_sign_in(
    home: &Path,
    codex: bool,
    record: SignInRecord,
) -> Result<UsageSignIn, &'static str> {
    const LAPSED: &str = "usage_sign_in_lapsed";
    const FAILED: &str = "usage_poll_failed";
    let bytes = record(home, codex).map_err(|code| match code {
        MISSING | EXPIRED => LAPSED,
        _ => FAILED,
    })?;
    let record: Value = serde_json::from_slice(&bytes).map_err(|_| FAILED)?;
    let held = if codex {
        &record["tokens"]
    } else {
        &record["claudeAiOauth"]
    };
    let token = filled(&held[if codex { "access_token" } else { "accessToken" }])
        .filter(|token| {
            token.len() <= TOKEN_BYTES_MAX && token.bytes().all(|byte| byte.is_ascii_graphic())
        })
        .map(|token| Zeroizing::new(token.to_owned()));
    let expires = if codex {
        token
            .as_ref()
            .and_then(|token| jwt_expiry(token))
            .map(Duration::from_secs)
    } else {
        held["expiresAt"].as_u64().map(Duration::from_millis)
    };
    let account_id = filled(&held["account_id"])
        .filter(|id| {
            codex
                && id.len() <= ACCOUNT_ID_BYTES_MAX
                && id
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte))
        })
        .map(str::to_owned);
    wiped(record);
    let token = token.ok_or(FAILED)?;
    if expires.ok_or(FAILED)? <= since_epoch() {
        return Err(LAPSED);
    }
    Ok(UsageSignIn { token, account_id })
}

/// When a JWT lapses, in seconds since the epoch. Input: the token. Output: its `exp`.
fn jwt_expiry(token: &str) -> Option<u64> {
    token
        .split('.')
        .nth(1)
        .and_then(|claims| URL_SAFE_NO_PAD.decode(claims.trim_end_matches('=')).ok())
        .and_then(|claims| serde_json::from_slice::<Value>(&claims).ok())
        .and_then(|claims| claims["exp"].as_u64())
}

/// Whether a sign-in home holds a sign-in, lapsed or not.
pub(super) fn present(home: &Path, codex: bool) -> bool {
    matches!(copied(home, codex), Ok(_) | Err(EXPIRED))
}

/// Removes the record a sign-in home holds, without following it.
pub(super) fn forget(home: &Path, codex: bool) -> Result<(), &'static str> {
    match fs::remove_file(home.join(record_name(codex))) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(UNWRITTEN),
        _ => Ok(()),
    }
}

/// An agent's copy of its account's sign-in, which holds nothing that can renew it. The
/// copy is removed from the agent's home when this value is dropped.
pub(super) struct Credential {
    file: PathBuf,
    expires: Duration,
    #[cfg(target_os = "macos")]
    keychain: Option<macos::AgentKeychain>,
}

impl Drop for Credential {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.file);
        #[cfg(target_os = "macos")]
        if let Some(keychain) = &self.keychain {
            keychain.forget();
        }
    }
}

/// A sign-in as an agent gets it: the record's bytes and when its access token lapses.
struct Copy {
    bytes: Zeroizing<Vec<u8>>,
    expires: Duration,
}

/// Where the agent's copy goes and comes from.
pub(super) struct Handoff<'a> {
    /// The account's own sign-in home.
    pub source: &'a Path,
    /// The agent's private home.
    pub agent_home: &'a Path,
    /// The folder agent homes lie below.
    pub agents: &'a Path,
    /// Whether the harness is Codex.
    pub codex: bool,
}

impl Credential {
    /// Writes a copy of the account's sign-in into the agent's home: Codex gets `auth.json`
    /// with an empty refresh token and no API key, Claude Code `.credentials.json` with its
    /// OAuth access token alone. On macOS a Claude Code agent's home also gets a keychain of
    /// its own, so it never asks for the owner's. Input: the handoff. Output: the copy, or
    /// the refusal of a missing, lapsed or unusable sign-in.
    pub(super) fn hand(handoff: &Handoff<'_>) -> Result<Self, &'static str> {
        let copy = copied(handoff.source, handoff.codex)?;
        let name = record_name(handoff.codex);
        #[cfg(target_os = "macos")]
        let keychain = if handoff.codex {
            None
        } else {
            Some(macos::AgentKeychain::new(
                handoff.agents,
                handoff.agent_home,
            )?)
        };
        let credential = Self {
            file: handoff.agent_home.join(name),
            expires: copy.expires,
            #[cfg(target_os = "macos")]
            keychain,
        };
        place(&credential.file, &copy.bytes)?;
        Ok(credential)
    }

    /// Whether the copy's access token has lapsed or is about to.
    pub(super) fn lapsing(&self) -> bool {
        self.expires <= since_epoch() + USABLE_MIN
    }

    /// Replaces the copy with the account's sign-in as it stands now. Inputs: the sign-in
    /// home and whether the harness is Codex. Output: the refusal of [`Credential::hand`].
    pub(super) fn replace(&mut self, source: &Path, codex: bool) -> Result<(), &'static str> {
        let copy = copied(source, codex)?;
        place(&self.file, &copy.bytes)?;
        self.expires = copy.expires;
        #[cfg(target_os = "macos")]
        if let Some(keychain) = &self.keychain {
            keychain.forget();
        }
        Ok(())
    }
}

fn record_name(codex: bool) -> &'static str {
    if codex {
        "auth.json"
    } else {
        ".credentials.json"
    }
}

fn since_epoch() -> Duration {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
}

/// The agent's form of the account's sign-in, refused once it has lapsed.
fn copied(source: &Path, codex: bool) -> Result<Copy, &'static str> {
    let record = source_record(source, codex)?;
    let copy = if codex {
        codex_copy(&record)?
    } else {
        claude_copy(&record)?
    };
    if copy.expires <= since_epoch() + USABLE_MIN {
        return Err(EXPIRED);
    }
    Ok(copy)
}

/// The account's own record: on macOS Claude Code keeps it in the sign-in home's keychain
/// once it made one, and every other sign-in is a file of the home.
fn source_record(source: &Path, codex: bool) -> Result<Zeroizing<Vec<u8>>, &'static str> {
    #[cfg(target_os = "macos")]
    if !codex
        && source.join("Library/Keychains").is_dir()
        && let Ok(record) = macos::keychain_record(source)
    {
        return Ok(record);
    }
    read_record(&source.join(record_name(codex)))
}

/// Reads one sign-in record: a plain file of this user with one name, reached through no
/// link, within the bound.
fn read_record(path: &Path) -> Result<Zeroizing<Vec<u8>>, &'static str> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(no_follow())
        .open(path)
        .map_err(|_| MISSING)?;
    let stat = file.metadata().map_err(|_| UNREADABLE)?;
    if !stat.is_file() || stat.nlink() != 1 || stat.uid() != rustix::process::geteuid().as_raw() {
        return Err(UNREADABLE);
    }
    let mut bytes = Zeroizing::new(Vec::with_capacity(RECORD_BYTES_MAX + 1));
    file.take(RECORD_BYTES_MAX as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| UNREADABLE)?;
    if bytes.len() > RECORD_BYTES_MAX {
        return Err(UNREADABLE);
    }
    Ok(bytes)
}

/// The open flag that refuses a link as the last part of a path.
pub(super) fn no_follow() -> i32 {
    i32::try_from(rustix::fs::OFlags::NOFOLLOW.bits()).expect("a flag fits an int")
}

/// Writes the copy as a new file only its owner reads, taking the place of any entry of
/// that name without following it.
fn place(file: &Path, bytes: &[u8]) -> Result<(), &'static str> {
    fs::remove_file(file)
        .or_else(|refused| match refused.kind() {
            std::io::ErrorKind::NotFound => Ok(()),
            _ => Err(refused),
        })
        .and_then(|()| {
            let mut fresh = OpenOptions::new();
            fresh.write(true).create_new(true).mode(0o600).open(file)
        })
        .and_then(|mut made| made.write_all(bytes))
        .map_err(|_| UNWRITTEN)
}

fn filled(value: &Value) -> Option<&str> {
    value.as_str().filter(|text| !text.is_empty())
}

/// Codex's copy: the ChatGPT tokens with the refresh token emptied, no API key and the id
/// token's signature replaced.
fn codex_copy(record: &[u8]) -> Result<Copy, &'static str> {
    let record: Value = serde_json::from_slice(record).map_err(|_| UNREADABLE)?;
    let tokens = &record["tokens"];
    if !tokens.is_object() {
        return Err(if filled(&record["OPENAI_API_KEY"]).is_some() {
            UNSUPPORTED
        } else {
            UNREADABLE
        });
    }
    let access = filled(&tokens["access_token"]).ok_or(UNREADABLE)?;
    let mut parts = filled(&tokens["id_token"]).ok_or(UNREADABLE)?.split('.');
    let (header, payload) = match (parts.next(), parts.next(), parts.next(), parts.next()) {
        (Some(header), Some(payload), Some(signature), None)
            if !header.is_empty() && !payload.is_empty() && !signature.is_empty() =>
        {
            (header, payload)
        }
        _ => return Err(UNREADABLE),
    };
    let expires = jwt_expiry(access).ok_or(UNREADABLE)?;
    let copy = json!({
        "OPENAI_API_KEY": null,
        "last_refresh": record["last_refresh"],
        "tokens": {
            "access_token": access,
            "account_id": tokens["account_id"],
            "id_token": format!("{header}.{payload}.{UNEXCHANGEABLE}"),
            "refresh_token": "",
        },
    });
    wiped(record.clone());
    Ok(Copy {
        bytes: written(copy)?,
        expires: Duration::from_secs(expires),
    })
}

/// Claude Code's copy: the fields it reads from the OAuth record, with no refresh token and
/// none of the account's other records. A scope of an organisation, or no inference scope,
/// is refused, so an agent never gets a credential that can create keys.
fn claude_copy(record: &[u8]) -> Result<Copy, &'static str> {
    let record: Value = serde_json::from_slice(record).map_err(|_| UNREADABLE)?;
    let oauth = &record["claudeAiOauth"];
    let access = filled(&oauth["accessToken"]).ok_or(MISSING)?;
    let listed = oauth["scopes"].as_array().ok_or(UNREADABLE)?;
    let mut inference = false;
    for scope in listed {
        let scope = scope
            .as_str()
            .ok_or(UNSUPPORTED)?
            .trim()
            .to_ascii_lowercase();
        if scope.starts_with("org:") {
            return Err(UNSUPPORTED);
        }
        inference |= scope == "user:inference";
    }
    if !inference {
        return Err(UNSUPPORTED);
    }
    let expires = oauth["expiresAt"].as_u64().ok_or(UNREADABLE)?;
    let mut copy = json!({
        "claudeAiOauth": {
            "accessToken": access,
            "expiresAt": expires,
            "refreshToken": null,
            "scopes": listed,
        },
    });
    if let Some(plan) = oauth.get("subscriptionType") {
        copy["claudeAiOauth"]["subscriptionType"] = plan.clone();
    }
    wiped(record.clone());
    Ok(Copy {
        bytes: written(copy)?,
        expires: Duration::from_millis(expires),
    })
}

/// The bytes of a copy, its parsed form wiped.
fn written(copy: Value) -> Result<Zeroizing<Vec<u8>>, &'static str> {
    let bytes = sized_json(&copy).map_err(|_| UNREADABLE);
    wiped(copy);
    bytes.map(Zeroizing::new)
}

/// Overwrites every text of a parsed record before it is freed.
fn wiped(value: Value) {
    match value {
        Value::String(text) => wipe_owned(&mut text.into_bytes()),
        Value::Array(items) => items.into_iter().for_each(wiped),
        Value::Object(fields) => fields.into_iter().for_each(|(_, field)| wiped(field)),
        _ => {}
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use std::io::Read;
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command, ExitStatus, Stdio};
    use std::time::{Duration, Instant};

    use kernel_security::keychain::{forget_record, fresh_profile_keychain, open_profile_keychain};
    use kernel_security::secret::Zeroizing;

    use super::{MISSING, RECORD_BYTES_MAX, UNREADABLE, UNWRITTEN};

    const SECURITY: &str = "/usr/bin/security";
    const SECURITY_TIME: Duration = Duration::from_secs(10);

    /// The item name Claude Code files the sign-in of a home under: a fixed prefix and the
    /// first four bytes of the path's SHA-256. A path that is not ASCII has none.
    fn service(home: &Path) -> Result<String, &'static str> {
        use sha2::{Digest, Sha256};
        let path = home.to_str().filter(|path| path.is_ascii());
        let digest = Sha256::digest(path.ok_or(UNREADABLE)?);
        let lead = u32::from_be_bytes([digest[0], digest[1], digest[2], digest[3]]);
        Ok(format!("Claude Code-credentials-{lead:08x}"))
    }

    /// The keychain an agent's home was given, and the item name of its copy.
    pub(super) struct AgentKeychain {
        home: PathBuf,
        keychain: PathBuf,
        service: String,
    }

    impl AgentKeychain {
        pub(super) fn new(agents: &Path, home: &Path) -> Result<Self, &'static str> {
            service(home).and_then(|service| {
                fresh_profile_keychain(agents, home, &[])
                    .map(|keychain| Self {
                        home: home.to_owned(),
                        keychain,
                        service,
                    })
                    .map_err(|_| UNWRITTEN)
            })
        }

        /// Deletes what the harness filed there, so it reads the copy.
        pub(super) fn forget(&self) {
            if forget_record(&self.home, &self.keychain, &self.service).is_err() {
                eprintln!("agents_sign_in_keychain_kept");
            }
        }
    }

    /// Reads the account's Claude Code record from its sign-in home's own keychain.
    pub(super) fn keychain_record(home: &Path) -> Result<Zeroizing<Vec<u8>>, &'static str> {
        let keychain = open_profile_keychain(home).map_err(|_| MISSING)?;
        let mut lookup = Command::new(SECURITY);
        lookup
            .args(["find-generic-password", "-s", &service(home)?, "-w"])
            .arg(&keychain)
            .current_dir(home)
            .env_clear()
            .envs([("PATH", "/usr/bin:/bin")])
            .env("HOME", home)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .stdout(Stdio::piped());
        let mut asking =
            kernel_processes::spawn_gate::spawn(&mut lookup).map_err(|_| UNREADABLE)?;
        let mut record = printed(&mut asking)?;
        let kept = record.iter().rposition(|byte| *byte != b'\n');
        record.truncate(kept.map_or(0, |last| last + 1));
        Ok(record)
    }

    /// What a run prints, taken as it prints so that a long record cannot stop it. Input: the
    /// run, which ends what it prints with one newline. Output: the bytes, or the failure of
    /// a run that prints more than the bound.
    fn printed(asking: &mut Child) -> Result<Zeroizing<Vec<u8>>, &'static str> {
        const TAKEN_MAX: usize = RECORD_BYTES_MAX + 2;
        let mut printed = asking.stdout.take().ok_or(UNREADABLE)?;
        std::thread::scope(|scope| {
            let taking = scope.spawn(move || {
                let mut record = Zeroizing::new(Vec::with_capacity(TAKEN_MAX));
                let read = printed
                    .by_ref()
                    .take(TAKEN_MAX as u64)
                    .read_to_end(&mut record);
                read.map(|_| record)
            });
            let status = exit_within(asking, SECURITY_TIME);
            let taken = taking.join().map_err(|_| UNREADABLE)?;
            let record = taken.map_err(|_| UNREADABLE)?;
            match status {
                Some(_) if record.len() == TAKEN_MAX => Err(UNREADABLE),
                Some(status) if status.success() => Ok(record),
                Some(_) => Err(MISSING),
                None => Err(UNREADABLE),
            }
        })
    }

    /// The child's exit status, or none after killing and reaping one that outlasts `limit`
    /// or cannot be asked.
    fn exit_within(child: &mut Child, limit: Duration) -> Option<ExitStatus> {
        let started = Instant::now();
        while let Ok(state) = child.try_wait() {
            match state {
                Some(status) => return Some(status),
                None if started.elapsed() < limit => {
                    std::thread::sleep(Duration::from_millis(20));
                }
                None => break,
            }
        }
        let _ = child.kill();
        let _ = child.wait();
        None
    }
}

#[cfg(test)]
mod tests;
