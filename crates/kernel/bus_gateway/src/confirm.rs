use kernel_plugin_host::generated::permissions::CONFIRMED;
use sha2::{Digest, Sha256};

/// The most confirm tokens live at once.
pub const CONFIRM_TOKENS_MAX: usize = 16;

/// How long a confirm token may wait for its call, in milliseconds.
pub const CONFIRM_TTL_MS: u64 = 60_000;

/// The refusal of a mint for a capability the owner does not confirm.
pub const CONFIRM_NOT_GUARDED: &str = "confirm_not_guarded";

/// The refusal of a mint while [`CONFIRM_TOKENS_MAX`] tokens are live.
pub const CONFIRM_LIMIT: &str = "confirm_limit";

/// The refusal of a token that is unknown, used, past its time or bound to another session,
/// capability or input. One code for all, so a client learns nothing about which.
pub const CONFIRM_REFUSED: &str = "confirm_refused";

type Digest32 = [u8; 32];

/// The proof that one owner token was spent for one capability. Only [`Confirms::spend`]
/// makes one, and a gateway takes it by value.
pub struct Confirmed(&'static str);

impl Confirmed {
    /// The confirmed capability's name.
    pub(crate) fn capability(&self) -> &'static str {
        self.0
    }
}

struct Held {
    token: Digest32,
    session: Digest32,
    capability: &'static str,
    input: Digest32,
    expires_ms: u64,
}

/// The live confirm tokens, each bound to one session, one capability and the SHA-256 of one
/// exact input, single use. Only digests are kept, so the table holds no secret.
#[derive(Default)]
pub struct Confirms {
    held: Vec<Held>,
}

fn digest(bytes: &[u8]) -> Digest32 {
    Sha256::digest(bytes).into()
}

impl Confirms {
    /// An empty table.
    pub fn new() -> Self {
        Self::default()
    }

    /// Records a fresh random token the owner's click made, after sweeping expired ones.
    ///
    /// # Errors
    ///
    /// [`CONFIRM_NOT_GUARDED`] for a capability the owner does not confirm, or
    /// [`CONFIRM_LIMIT`] while the table is full; a live token is never dropped for a new one.
    pub fn mint(
        &mut self,
        token: &[u8],
        session: &[u8],
        capability: &str,
        input: &[u8],
        now_ms: u64,
    ) -> Result<(), &'static str> {
        let capability = CONFIRMED
            .iter()
            .copied()
            .find(|name| *name == capability)
            .ok_or(CONFIRM_NOT_GUARDED)?;
        self.held.retain(|held| held.expires_ms > now_ms);
        if self.held.len() >= CONFIRM_TOKENS_MAX {
            return Err(CONFIRM_LIMIT);
        }
        self.held.push(Held {
            token: digest(token),
            session: digest(session),
            capability,
            input: digest(input),
            expires_ms: now_ms.saturating_add(CONFIRM_TTL_MS),
        });
        assert!(self.held.len() <= CONFIRM_TOKENS_MAX);
        Ok(())
    }

    /// Uses a token up and proves the confirmation. A known token is removed even when its
    /// binding does not match.
    ///
    /// # Errors
    ///
    /// [`CONFIRM_REFUSED`].
    pub fn spend(
        &mut self,
        token: &[u8],
        session: &[u8],
        capability: &str,
        input: &[u8],
        now_ms: u64,
    ) -> Result<Confirmed, &'static str> {
        let token = digest(token);
        let at = self
            .held
            .iter()
            .position(|held| held.token == token)
            .ok_or(CONFIRM_REFUSED)?;
        let held = self.held.swap_remove(at);
        let bound = held.expires_ms > now_ms
            && held.session == digest(session)
            && held.capability == capability
            && held.input == digest(input);
        match bound {
            true => Ok(Confirmed(held.capability)),
            false => Err(CONFIRM_REFUSED),
        }
    }

    /// Drops every token of a session that ended.
    pub fn drop_session(&mut self, session: &[u8]) {
        let session = digest(session);
        self.held.retain(|held| held.session != session);
    }
}
