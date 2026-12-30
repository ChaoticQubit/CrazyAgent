use crate::owner_auth::packet::{OwnerToken, owner_token, owner_token_copy};
use bus_gateway::{Confirmed, Confirms, Grants};
use kernel_security::secret::Zeroizing;
use kernel_storage::state_log::page::{self, PAGE_KINDS_MAX, Page};
use rusqlite::Connection;
use std::sync::Mutex;
use subtle::ConstantTimeEq;

#[cfg(test)]
mod tests;

/// The most client sessions the host holds open at once.
pub const SESSIONS_MAX: usize = 32;

/// The most session tokens the host holds unused at once.
pub const TOKENS_MAX: usize = 16;

/// How long a session token may wait for its client to open a session, in milliseconds.
pub const TOKEN_TTL_MS: u64 = 30_000;

/// How long an open session may go without a poll before the host drops it, in
/// milliseconds: 10 minutes, twenty times the token's wait. A connected client polls many
/// times a minute, so only one that vanished without a `close` reaches it, and its place frees
/// within one work break instead of staying lost until the host restarts. A client that was
/// quiet longer opens a session again.
pub const SESSION_IDLE_MS: u64 = 600_000;

/// The bytes of a token or a session id.
pub const SECRET_BYTES: usize = 32;

/// The refusal of a token that is unknown, already used or past its time. One code for all
/// three, so a client learns nothing about which.
pub const TOKEN_REFUSED: &str = "session_token_refused";

/// The refusal of a mint while [`TOKENS_MAX`] tokens are unused.
pub const TOKEN_LIMIT: &str = "session_token_limit";

/// The refusal of an open while [`SESSIONS_MAX`] sessions are open.
pub const SESSION_LIMIT: &str = "session_limit";

/// The refusal of a call naming a session that is closed or was never opened.
pub const SESSION_UNKNOWN: &str = "session_unknown";

/// The refusal of a mint when the system has no random bytes to give.
pub const ENTROPY: &str = "session_entropy_unavailable";

/// The refusal of a mint for a plugin the host does not bundle.
pub const PLUGIN_UNKNOWN: &str = "session_plugin_unknown";

/// The refusal of a poll naming a stem the session's plugin may not read, or kinds the stem
/// does not emit, or none, or too many.
pub const KINDS_REFUSED: &str = "session_kinds_refused";

/// The refusal of a poll the store could not answer.
pub const STORE_FAILED: &str = "session_store_failed";

const _: () = assert!(
    SESSIONS_MAX > 0 && TOKENS_MAX > 0 && SECRET_BYTES == 32 && SESSION_IDLE_MS > TOKEN_TTL_MS
);

/// A token or a session id: 32 random bytes on the heap, wiped when dropped, compared only in
/// constant time. It has no `Debug`, no display and no `==`, so no log, error or comparison
/// can carry or time it.
pub struct Secret(OwnerToken);

impl Secret {
    /// A zeroed secret to read bytes into. Output: the secret.
    fn blank() -> Self {
        Self(owner_token())
    }

    /// The bytes of the secret. Output: them.
    pub fn bytes(&self) -> &[u8; SECRET_BYTES] {
        &self.0
    }

    /// The bytes of the secret, to write. Output: them.
    pub fn bytes_mut(&mut self) -> &mut [u8; SECRET_BYTES] {
        &mut self.0
    }

    /// A second holder's copy, wiped when dropped as well. Output: the copy.
    fn copy(&self) -> Self {
        Self(owner_token_copy(self.bytes()))
    }

    /// Whether two secrets are equal, in time that does not depend on where they differ.
    /// Input: the other secret. Output: the answer.
    pub fn same(&self, other: &Self) -> bool {
        bool::from(self.bytes()[..].ct_eq(&other.bytes()[..]))
    }
}

/// Fills a buffer with random bytes. Input: the buffer. Output: false when the system has no
/// random bytes to give.
pub type Fill = fn(&mut [u8; SECRET_BYTES]) -> bool;

/// The system's random bytes. Input: the buffer. Output: whether it was filled.
pub fn system_fill(buffer: &mut [u8; SECRET_BYTES]) -> bool {
    getrandom::fill(buffer).is_ok()
}

/// Reads hex text into a buffer, one byte per two digits, either case. Inputs: the text, which
/// must be twice the buffer's length, and the buffer. Output: whether every digit read; on
/// false the buffer holds no usable bytes.
pub fn hex_into(text: &[u8], bytes: &mut [u8]) -> bool {
    if text.len() != bytes.len() * 2 {
        return false;
    }
    let mut valid = true;
    let (pairs, _) = text.as_chunks::<2>();
    for (byte, [high, low]) in bytes.iter_mut().zip(pairs) {
        match (digit(*high), digit(*low)) {
            (Some(high), Some(low)) => *byte = (high << 4) | low,
            _ => valid = false,
        }
    }
    valid
}

/// Reads a secret from its hex text, straight into a wiped buffer. Input: the text, exactly
/// twice [`SECRET_BYTES`] hex digits. Output: the secret, or none for any other text.
pub fn secret_from_hex(text: &[u8]) -> Option<Secret> {
    let mut secret = Secret::blank();
    hex_into(text, secret.bytes_mut()).then_some(secret)
}

/// The value of one hex digit. Input: the character. Output: its value, or none.
fn digit(character: u8) -> Option<u8> {
    match character {
        b'0'..=b'9' => Some(character - b'0'),
        b'a'..=b'f' => Some(character - b'a' + 10),
        b'A'..=b'F' => Some(character - b'A' + 10),
        _ => None,
    }
}

/// A secret's lower-case hex text in a buffer wiped when dropped. Input: the secret. Output:
/// the text.
pub fn secret_hex(secret: &Secret) -> Zeroizing<Vec<u8>> {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut text = Zeroizing::new(Vec::with_capacity(SECRET_BYTES * 2));
    for byte in secret.bytes() {
        text.push(DIGITS[usize::from(byte >> 4)]);
        text.push(DIGITS[usize::from(byte & 15)]);
    }
    text
}

/// Whether no process has this id any more. Input: the id. Output: the answer, false
/// whenever the system does not say the process is gone.
#[cfg(unix)]
fn ended(process: u32) -> bool {
    i32::try_from(process)
        .ok()
        .and_then(rustix::process::Pid::from_raw)
        .is_some_and(|process| {
            rustix::process::test_kill_process(process) == Err(rustix::io::Errno::SRCH)
        })
}

/// Windows gives the host no client process id, so no session is judged ended.
#[cfg(not(unix))]
fn ended(_: u32) -> bool {
    false
}

/// The place of a presented secret among held ones. Every held secret is compared, so the
/// time depends only on how many are held. Inputs: the held secrets and the presented one.
/// Output: the place of the one that equals it.
fn position<'s>(held: impl Iterator<Item = &'s Secret>, presented: &Secret) -> Option<usize> {
    let mut found = None;
    for (place, secret) in held.enumerate() {
        if secret.same(presented) {
            found = Some(place);
        }
    }
    found
}

/// One token waiting to open a session.
struct Pending {
    secret: Secret,
    plugin: &'static str,
    client: u8,
    expires_ms: u64,
}

/// One open session: its random id, the plugin it was opened for and the time of its last
/// poll.
struct Open {
    id: Secret,
    plugin: &'static str,
    client: u8,
    process: Option<u32>,
    last_ms: u64,
    picked: Vec<String>,
}

/// The host's unused tokens and open sessions, held in memory only, so a restarted host
/// honours none. An id names the one plugin it was opened for, and nothing a poll carries
/// can change that.
pub struct Sessions {
    pending: Vec<Pending>,
    open: Vec<Open>,
    confirms: Confirms,
    left: Vec<String>,
    fill: Fill,
}

impl Sessions {
    /// No tokens and no sessions. Input: the source of random bytes. Output: the table.
    pub fn new(fill: Fill) -> Self {
        Self {
            pending: Vec::new(),
            open: Vec::new(),
            confirms: Confirms::new(),
            left: Vec::new(),
            fill,
        }
    }

    /// A fresh secret that no held token or session id equals. Output: the secret, or
    /// [`ENTROPY`].
    ///
    /// # Panics
    ///
    /// When the random source gives a secret already held, which 256 random bits never do.
    fn fresh(&self) -> Result<Secret, &'static str> {
        let mut secret = Secret::blank();
        if !(self.fill)(secret.bytes_mut()) {
            return Err(ENTROPY);
        }
        let held = self
            .pending
            .iter()
            .map(|pending| &pending.secret)
            .chain(self.open.iter().map(|open| &open.id));
        assert!(
            position(held, &secret).is_none(),
            "a fresh secret equals no held secret"
        );
        Ok(secret)
    }

    /// Drops every token past its time and every session idle for [`SESSION_IDLE_MS`]. Input:
    /// the time.
    fn expire(&mut self, now_ms: u64) {
        self.pending.retain(|pending| pending.expires_ms > now_ms);
        self.end(|open| now_ms.saturating_sub(open.last_ms) >= SESSION_IDLE_MS);
    }

    /// Ends every session that `over` holds for. Output: how many there were.
    fn end(&mut self, over: impl Fn(&Open) -> bool) -> usize {
        let ended: Vec<_> = self.open.extract_if(.., |open| over(open)).collect();
        let count = ended.len();
        for open in ended {
            self.confirms.drop_session(open.id.bytes());
            self.left.extend(open.picked);
        }
        count
    }

    /// Notes a folder copy the owner picked on a session's page. Inputs: the session's id and
    /// the copy's.
    pub fn pick(&mut self, id: &Secret, copy: String) {
        match position(self.open.iter().map(|open| &open.id), id) {
            Some(at) if self.open[at].picked.contains(&copy) => {}
            Some(at) => self.open[at].picked.push(copy),
            None => self.left.push(copy),
        }
    }

    /// Takes the picked copies no open session holds any more. Output: their ids.
    pub fn left(&mut self) -> Vec<String> {
        let mut left = std::mem::take(&mut self.left);
        left.retain(|copy| !self.open.iter().any(|open| open.picked.contains(copy)));
        left
    }

    /// Mints one single-use token for a plugin's session. Inputs: the plugin, the kind of the
    /// owner client admitted for it and the time.
    /// Output: the token.
    ///
    /// # Errors
    ///
    /// [`TOKEN_LIMIT`] while [`TOKENS_MAX`] tokens are unused, or [`ENTROPY`].
    ///
    /// # Panics
    ///
    /// When the random source repeats a secret already held.
    pub fn mint(
        &mut self,
        plugin: &'static str,
        client: u8,
        now_ms: u64,
    ) -> Result<Secret, &'static str> {
        self.expire(now_ms);
        if self.pending.len() >= TOKENS_MAX {
            return Err(TOKEN_LIMIT);
        }
        let secret = self.fresh()?;
        self.pending.push(Pending {
            secret: secret.copy(),
            plugin,
            client,
            expires_ms: now_ms.saturating_add(TOKEN_TTL_MS),
        });
        Ok(secret)
    }

    /// Opens a session with a token and uses the token up, even when the open is refused for
    /// the limit, so a token never opens twice. Inputs: the token and the time. Output: the
    /// session id.
    ///
    /// # Errors
    ///
    /// [`TOKEN_REFUSED`] for a token that is unknown, used or past its time,
    /// [`SESSION_LIMIT`] while [`SESSIONS_MAX`] sessions are open after those idle for
    /// [`SESSION_IDLE_MS`] are dropped, or [`ENTROPY`].
    ///
    /// # Panics
    ///
    /// When the random source repeats a secret already held.
    pub fn open(&mut self, token: &Secret, now_ms: u64) -> Result<Secret, &'static str> {
        self.open_by(token, now_ms, None)
    }

    /// [`Sessions::open`] for a client process the host knows. While the table is full, the
    /// places of processes that have ended are given back first. Inputs: the token, the time
    /// and the client's process id as the kernel gives it, or none.
    ///
    /// # Errors
    ///
    /// As [`Sessions::open`].
    ///
    /// # Panics
    ///
    /// As [`Sessions::open`].
    pub fn open_by(
        &mut self,
        token: &Secret,
        now_ms: u64,
        process: Option<u32>,
    ) -> Result<Secret, &'static str> {
        self.expire(now_ms);
        let at = position(self.pending.iter().map(|pending| &pending.secret), token)
            .ok_or(TOKEN_REFUSED)?;
        let used = self.pending.swap_remove(at);
        if self.open.len() >= SESSIONS_MAX {
            self.drop_ended();
        }
        if self.open.len() >= SESSIONS_MAX {
            return Err(SESSION_LIMIT);
        }
        let id = self.fresh()?;
        self.open.push(Open {
            id: id.copy(),
            plugin: used.plugin,
            client: used.client,
            process,
            last_ms: now_ms,
            picked: Vec::new(),
        });
        Ok(id)
    }

    /// Drops every session whose client process has ended. A session of a process the host
    /// does not know stays until it is closed or idles out.
    fn drop_ended(&mut self) {
        self.end(|open| open.process.is_some_and(ended));
    }

    /// Renews an open session's idle time and names its plugin, after dropping what has idled
    /// past [`SESSION_IDLE_MS`]. Inputs: the id and the time. Output: the plugin the session
    /// was opened for, or none for an id that is closed, expired or never opened.
    pub fn touch(&mut self, id: &Secret, now_ms: u64) -> Option<&'static str> {
        self.expire(now_ms);
        let at = position(self.open.iter().map(|open| &open.id), id)?;
        let open = &mut self.open[at];
        open.last_ms = open.last_ms.max(now_ms);
        Some(open.plugin)
    }

    /// Mints the owner's confirm token for one call of an open session, bound to the
    /// session, the capability and the exact input, and renews the session's idle time.
    /// Output: the token and the kind of the owner client the session was admitted for.
    ///
    /// # Errors
    ///
    /// [`SESSION_UNKNOWN`], [`ENTROPY`], or the refusal of [`Confirms::mint`].
    pub fn confirm(
        &mut self,
        id: &Secret,
        capability: &str,
        input: &[u8],
        now_ms: u64,
    ) -> Result<(Secret, u8), &'static str> {
        self.touch(id, now_ms).ok_or(SESSION_UNKNOWN)?;
        let at = position(self.open.iter().map(|open| &open.id), id).ok_or(SESSION_UNKNOWN)?;
        let client = self.open[at].client;
        let token = self.fresh()?;
        self.confirms
            .mint(token.bytes(), id.bytes(), capability, input, now_ms)?;
        Ok((token, client))
    }

    /// Uses up a confirm token for one call of a session.
    ///
    /// # Errors
    ///
    /// The refusal of [`Confirms::spend`].
    pub fn spend(
        &mut self,
        id: &Secret,
        token: &Secret,
        capability: &str,
        input: &[u8],
        now_ms: u64,
    ) -> Result<Confirmed, &'static str> {
        self.confirms
            .spend(token.bytes(), id.bytes(), capability, input, now_ms)
    }

    /// Closes a session. Input: the id. Output: whether one was open.
    pub fn close(&mut self, id: &Secret) -> bool {
        self.end(|open| open.id.same(id)) > 0
    }
}

/// The host's client sessions over its store: single-use tokens, open sessions and the
/// `after` poll over the store's plugin events.
pub struct SessionStore {
    sessions: Mutex<Sessions>,
    db: Mutex<Connection>,
    grants: &'static Grants,
    known: fn(&str) -> Option<&'static str>,
}

impl SessionStore {
    /// A store of sessions reading one connection. Inputs: the read connection, the grants
    /// that say what a plugin may read, the lookup of a bundled plugin by id and the source
    /// of random bytes. Output: the store, with no token and no session.
    pub fn new(
        db: Connection,
        grants: &'static Grants,
        known: fn(&str) -> Option<&'static str>,
        fill: Fill,
    ) -> Self {
        Self {
            sessions: Mutex::new(Sessions::new(fill)),
            db: Mutex::new(db),
            grants,
            known,
        }
    }

    /// The table, locked. A holder that panicked left it whole, since every change is one
    /// step, so a poisoned lock is read through.
    fn table(&self) -> std::sync::MutexGuard<'_, Sessions> {
        self.sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Mints a single-use token for a session of a bundled plugin. The caller has admitted
    /// the owner. Inputs: the plugin id, the owner client's kind and the time. Output: the token.
    ///
    /// # Errors
    ///
    /// [`PLUGIN_UNKNOWN`], or the refusal of [`Sessions::mint`].
    ///
    /// # Panics
    ///
    /// When the random source repeats a secret already held.
    pub fn mint(&self, plugin: &str, client: u8, now_ms: u64) -> Result<Secret, &'static str> {
        let plugin = (self.known)(plugin).ok_or(PLUGIN_UNKNOWN)?;
        self.table().mint(plugin, client, now_ms)
    }

    /// Opens a session with a token, once. Inputs: the token and the time. Output: the
    /// session id.
    ///
    /// # Errors
    ///
    /// The refusal of [`Sessions::open`].
    ///
    /// # Panics
    ///
    /// When the random source repeats a secret already held.
    pub fn open(&self, token: &Secret, now_ms: u64) -> Result<Secret, &'static str> {
        self.table().open(token, now_ms)
    }

    /// As [`Sessions::open_by`].
    ///
    /// # Errors
    ///
    /// The refusal of [`Sessions::open_by`].
    ///
    /// # Panics
    ///
    /// When the random source repeats a secret already held.
    pub fn open_by(
        &self,
        token: &Secret,
        now_ms: u64,
        process: Option<u32>,
    ) -> Result<Secret, &'static str> {
        self.table().open_by(token, now_ms, process)
    }

    /// Renews an open session's idle time and names its plugin, as a poll does. Inputs: the id
    /// and the time. Output: the plugin the session was opened for, or none for an id that is
    /// closed, expired or never opened.
    pub fn touch(&self, id: &Secret, now_ms: u64) -> Option<&'static str> {
        self.table().touch(id, now_ms)
    }

    /// As [`Sessions::confirm`].
    ///
    /// # Errors
    ///
    /// The refusal of [`Sessions::confirm`].
    pub fn confirm(
        &self,
        id: &Secret,
        capability: &str,
        input: &[u8],
        now_ms: u64,
    ) -> Result<(Secret, u8), &'static str> {
        self.table().confirm(id, capability, input, now_ms)
    }

    /// As [`Sessions::spend`].
    ///
    /// # Errors
    ///
    /// The refusal of [`Sessions::spend`].
    pub fn spend(
        &self,
        id: &Secret,
        token: &Secret,
        capability: &str,
        input: &[u8],
        now_ms: u64,
    ) -> Result<Confirmed, &'static str> {
        self.table().spend(id, token, capability, input, now_ms)
    }

    /// Closes a session. Input: the id. Output: whether one was open.
    pub fn close(&self, id: &Secret) -> bool {
        self.table().close(id)
    }

    /// Notes a folder copy picked on a session's page, as [`Sessions::pick`] does.
    pub fn pick(&self, id: &Secret, copy: String) {
        self.table().pick(id, copy);
    }

    /// Takes the picked copies no open session holds any more. Output: their ids.
    pub fn left(&self) -> Vec<String> {
        self.table().left()
    }

    /// The `after` poll: the plugin events of one stem's kinds after a cursor, in seq order,
    /// one page. The session's plugin must read the stem, and each kind must be one the stem's
    /// provider emits under it. A poll of a live session renews its idle time, even when the
    /// stem or kinds are refused. Inputs: the session id, the stem, the bare kinds, the seq the
    /// client last saw and the time. Output: the page, its `next` the seq to poll after next.
    ///
    /// # Errors
    ///
    /// [`SESSION_UNKNOWN`] for a session that is closed, idle past [`SESSION_IDLE_MS`] or
    /// never opened, [`KINDS_REFUSED`] or [`STORE_FAILED`].
    pub fn after(
        &self,
        id: &Secret,
        stem: &str,
        kinds: &[&str],
        after: u64,
        now_ms: u64,
    ) -> Result<Page, &'static str> {
        let plugin = self.table().touch(id, now_ms).ok_or(SESSION_UNKNOWN)?;
        let provider = self.grants.event_source(stem).ok_or(KINDS_REFUSED)?;
        if !self.grants.reads_events(plugin, stem)
            || kinds.is_empty()
            || kinds.len() > PAGE_KINDS_MAX
            || kinds
                .iter()
                .any(|kind| self.grants.stem_of_kind(provider, kind) != Some(stem))
        {
            return Err(KINDS_REFUSED);
        }
        let stored: Vec<String> = kinds
            .iter()
            .map(|kind| format!("plugin.{provider}.{kind}"))
            .collect();
        let stored: Vec<&str> = stored.iter().map(String::as_str).collect();
        let db = self
            .db
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        page::read(&db, &stored, after).map_err(|_| STORE_FAILED)
    }
}
