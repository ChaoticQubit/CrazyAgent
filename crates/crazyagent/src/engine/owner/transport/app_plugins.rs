use super::*;
use crate::app_plugins::{Command, Done};
use crate::engine::owner::AccountSecret;
use crate::protocol::encode_frame;
use kernel_plugin_host::usage::{ChangeNotice, TurnOff};
use kernel_plugin_host::views::{Listing, Preview};
use serde::{Deserialize, Serialize};

const REQUEST_BYTES_MAX: usize = crate::protocol::FRAME_BYTES_MAX;
const KEY_BYTES_MAX: usize = 8192;

/// The longest credentials answer the engine reads: a whole Windows packed buffer, and on
/// macOS at least the longest password the directory check takes.
const ANSWER_BYTES_MAX: usize = 8192;

#[cfg(windows)]
const _: () = assert!(ANSWER_BYTES_MAX == crazyagent_win_sandbox::PACKED_BYTES_MAX);

#[cfg(target_os = "macos")]
const _: () = assert!(ANSWER_BYTES_MAX >= crazyagent_macos_fs::od_password::PASSWORD_BYTES_MAX);
const NAME_BYTES_MAX: usize = 64;
const ACCOUNT_BYTES_MAX: usize = 128;
const FOLDER_BYTES_MAX: usize = 4096;
const ACTION_TIME: Duration = Duration::from_secs(30);
const NONCE_HEX: usize = kernel_security::owner_proof::NONCE_BYTES * 2;
const OWNER_CHECK_WAIT: Duration = Duration::from_secs(30);

/// Every code an App plugins request can answer an owner client with: the plugin store's
/// refusals, this protocol's own, the owner connection's, and storage's change that waits
/// its turn.
pub const APP_PLUGINS_CODES: &[&str] = &[
    "access_change_pending",
    "app_plugin_account_has_no_key",
    "app_plugin_account_not_found",
    "app_plugin_bundled",
    "app_plugin_changed",
    "app_plugin_essential",
    "app_plugin_folder_unavailable",
    "app_plugin_folder_unsafe",
    "app_plugin_key_invalid",
    "app_plugin_key_store_unavailable",
    "app_plugin_name_taken",
    "app_plugin_name_used",
    "app_plugin_needs_review",
    "app_plugin_not_found",
    "app_plugin_outcome_unknown",
    "app_plugin_past_cap",
    "app_plugin_port_handed_out",
    "app_plugin_refused",
    "app_plugin_request_bounds",
    "app_plugin_request_invalid",
    "app_plugin_secret_not_declared",
    "app_plugin_setting_unavailable",
    "app_plugin_setting_unreadable",
    "app_plugin_setting_unsafe",
    "app_plugins_readonly",
    "app_plugins_unavailable",
    "owner_actor_stopped_outcome_unknown",
    "owner_authentication_failed",
    "owner_authority_unavailable",
    "owner_busy",
    "owner_entropy_unavailable",
    "owner_grant_stale_or_revoked",
    "owner_outcome_unknown_reconcile_same_identity",
    "owner_request_failed",
    "owner_root_replaced_or_unsafe",
    "owner_root_unavailable",
    "owner_socket_replaced",
    "owner_socket_unsafe",
    "peer_owner_mismatch",
    "plugin_code_unloadable",
    "plugin_owner_proof_account_refused",
    "plugin_owner_proof_backoff",
    "plugin_owner_proof_busy",
    "plugin_owner_proof_refused",
    "plugin_owner_proof_timeout",
    "plugin_owner_proof_unavailable",
    "plugin_owner_proof_unsigned_client",
];

/// One App plugins request. Reads: `list`, `preview` (the trust screen of a folder the
/// owner picked), `review` (the trust screen of a plugin already in the plugins folder) and
/// `users` (the runs holding a plugin, for the turn-off confirm). Changes: add a picked
/// folder, trust, turn on or off (off with a one-time choice of what happens to runs
/// holding it), remove, bind a secret to an account or to a key sent in the frame after
/// the request, and unbind.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Action {
    List {},
    Preview {
        folder: PathBuf,
    },
    Review {
        name: String,
    },
    Add {
        folder: PathBuf,
        sha256: String,
        replace: bool,
    },
    Trust {
        name: String,
        sha256: String,
    },
    SetEnabled {
        name: String,
        enabled: bool,
        #[serde(default)]
        when_off: Option<TurnOff>,
    },
    Users {
        name: String,
    },
    Remove {
        name: String,
    },
    BindAccount {
        name: String,
        secret: String,
        account: String,
    },
    SetKey {
        name: String,
        secret: String,
    },
    Unbind {
        name: String,
        secret: String,
    },
    SetWhenOff {
        when_off: TurnOff,
    },
    AdvancedChallenge {},
    SetAdvanced {
        on: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        nonce: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        answer: Option<AdvancedAnswer>,
    },
}

/// What a client answers the engine's challenge with after its own prompt: the typed
/// password (macOS) or credentials (Windows), in the secret frame after the request;
/// polkit, which asks the owner itself (Linux); or that the owner cancelled the prompt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum AdvancedAnswer {
    Credentials {},
    Polkit {},
    Cancelled {},
}

/// The owner check an answer goes through: the system's own in the engine, a fixed one in
/// rows that test what the transport does with its outcome.
type Verifier =
    fn(
        kernel_security::owner_proof::Peer,
        &[u8; kernel_security::owner_proof::NONCE_BYTES],
        kernel_security::owner_proof::Response<'_>,
    ) -> Result<kernel_security::owner_proof::Proof, kernel_security::owner_proof::Refusal>;

/// The owner gate an Advanced request goes through: who may ask, and the proof slot's
/// challenge, cancel and check. Outside tests only [`OwnerGate::system`] builds one.
pub(super) struct OwnerGate {
    signed_peer: fn(&Stream) -> Result<(), EngineError>,
    challenge: fn(
        kernel_security::owner_proof::Peer,
    ) -> Result<
        kernel_security::owner_proof::Challenge,
        kernel_security::owner_proof::Refusal,
    >,
    cancel: fn(
        kernel_security::owner_proof::Peer,
        &[u8; kernel_security::owner_proof::NONCE_BYTES],
    ) -> Result<(), kernel_security::owner_proof::Refusal>,
    verify: Verifier,
}

impl OwnerGate {
    /// The system's gate: the release signature check on macOS, and the engine's one proof
    /// slot with the system's own owner check. Output: the gate.
    pub(super) const fn system() -> Self {
        Self {
            signed_peer,
            challenge: kernel_security::owner_proof::challenge,
            cancel: kernel_security::owner_proof::cancel,
            verify: kernel_security::owner_proof::verify,
        }
    }

    /// A gate built from the given parts, for rows that test what the transport does with
    /// each outcome. Inputs: the peer check, challenge, cancel and check. Output: the gate.
    #[cfg(test)]
    pub(super) const fn fake(
        signed_peer: fn(&Stream) -> Result<(), EngineError>,
        challenge: fn(
            kernel_security::owner_proof::Peer,
        ) -> Result<
            kernel_security::owner_proof::Challenge,
            kernel_security::owner_proof::Refusal,
        >,
        cancel: fn(
            kernel_security::owner_proof::Peer,
            &[u8; kernel_security::owner_proof::NONCE_BYTES],
        ) -> Result<(), kernel_security::owner_proof::Refusal>,
        verify: Verifier,
    ) -> Self {
        Self {
            signed_peer,
            challenge,
            cancel,
            verify,
        }
    }
}

/// The engine's challenge for turning Advanced on: the nonce to answer, as hex, and how
/// long the answer may take.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdvancedChallenge {
    pub nonce: String,
    pub expires_in_ms: u64,
}

/// What the owner's own prompt answered: the typed credentials, held in memory zeroed on
/// drop; polkit, which asks the owner itself; or a cancel. It has no Debug, so the
/// credentials can never be printed.
pub enum OwnerAnswer {
    Credentials(zeroize::Zeroizing<Vec<u8>>),
    Polkit,
    Cancelled,
}

/// What the owner's prompt gave for a challenge: typed credentials, held zeroed on drop;
/// polkit, which asks the owner itself; or a cancel. It has no Debug, so the typed bytes
/// can never be printed.
pub enum Prompted {
    Typed(zeroize::Zeroizing<Vec<u8>>),
    Polkit,
    Cancelled,
}

/// Turns Advanced on: asks the engine for a challenge, asks the owner's prompt, then
/// answers with what it gave. A refused challenge returns its code before any prompt; an
/// empty entry answers as a cancel, so the engine frees its proof slot. Inputs: the
/// challenge call, the prompt and the answer call. Output: the page, or the refusal's code.
pub async fn advanced_on<C, CF, P, PF, A, AF>(
    challenge: C,
    prompt: P,
    answer: A,
) -> Result<AppPluginsPage, EngineError>
where
    C: FnOnce() -> CF,
    CF: std::future::Future<Output = Result<AdvancedChallenge, EngineError>>,
    P: FnOnce(&AdvancedChallenge) -> PF,
    PF: std::future::Future<Output = Prompted>,
    A: FnOnce(String, OwnerAnswer) -> AF,
    AF: std::future::Future<Output = Result<AppPluginsPage, EngineError>>,
{
    let asked = challenge().await?;
    let given = match prompt(&asked).await {
        Prompted::Typed(bytes) if !bytes.is_empty() => OwnerAnswer::Credentials(bytes),
        Prompted::Typed(_) | Prompted::Cancelled => OwnerAnswer::Cancelled,
        Prompted::Polkit => OwnerAnswer::Polkit,
    };
    answer(asked.nonce, given).await
}

/// The request that answers a challenge, and the secret frame it carries: only credentials
/// carry one. Inputs: the challenge's nonce and the answer. Output: the action and frame.
fn answer_request(
    nonce: String,
    answer: OwnerAnswer,
) -> (Action, Option<zeroize::Zeroizing<Vec<u8>>>) {
    let (answer, frame) = match answer {
        OwnerAnswer::Credentials(bytes) => (AdvancedAnswer::Credentials {}, Some(bytes)),
        OwnerAnswer::Polkit => (AdvancedAnswer::Polkit {}, None),
        OwnerAnswer::Cancelled => (AdvancedAnswer::Cancelled {}, None),
    };
    let action = Action::SetAdvanced {
        on: true,
        nonce: Some(nonce),
        answer: Some(answer),
    };
    (action, frame)
}

/// Whether a request carries a secret frame after it: a key, or an answer's credentials.
/// Input: the action. Output: whether a frame follows.
fn carries_secret_frame(action: &Action) -> bool {
    matches!(
        action,
        Action::SetKey { .. }
            | Action::SetAdvanced {
                answer: Some(AdvancedAnswer::Credentials {}),
                ..
            }
    )
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    app_plugins: Action,
    secret_present: bool,
}

/// The plain words the owner reads for one permission a plugin may hold.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PermissionWords {
    pub name: String,
    pub words: String,
}

/// One holder of a plugin as the turn-off confirm names it: the run and its label.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginUser {
    pub run_id: String,
    pub label: String,
}

/// The App plugins page: every plugin, the plain words for each permission, and the change
/// notices not yet shown, one per trusted plugin whose plugin.toml changed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppPluginsPage {
    pub listing: Listing,
    pub words: Vec<PermissionWords>,
    pub notices: Vec<PluginChanged>,
    pub when_turned_off: WhenTurnedOff,
    pub advanced: bool,
}

/// The "When a plugin is turned off" setting in force, and whether a project settings file
/// sets it, which wins over the choice saved here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WhenTurnedOff {
    pub value: TurnOff,
    pub project_override: bool,
}

/// One change notice: the plugin and the SHA-256 it was trusted at and holds now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginChanged {
    pub plugin: String,
    pub trusted_sha256: String,
    pub current_sha256: String,
}

impl From<ChangeNotice> for PluginChanged {
    fn from(notice: ChangeNotice) -> Self {
        Self {
            plugin: notice.plugin,
            trusted_sha256: notice.trusted_sha256,
            current_sha256: notice.current_sha256,
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Reply {
    Plugins { page: Box<AppPluginsPage> },
    Preview { preview: Box<Preview> },
    Users { users: Vec<PluginUser> },
    Challenge { nonce: String, expires_in_ms: u64 },
    Rejected { code: String },
}

fn unknown() -> EngineError {
    failure("app_plugin_outcome_unknown")
}

impl OwnerClient {
    /// Reads the App plugins page: bundled plugins, then the owner's, with the permission
    /// words and the change notices not yet shown. Output: the page.
    pub async fn app_plugins(&self) -> Result<AppPluginsPage, EngineError> {
        self.app_plugins_page(Action::List {}, None).await
    }

    /// Reads the trust screen of a folder the owner picked, saving nothing; the engine reads
    /// and hashes the folder itself. Input: the folder. Output: ready, or refused with the
    /// line or field and a plain sentence.
    pub async fn app_plugin_preview(&self, folder: PathBuf) -> Result<Preview, EngineError> {
        self.app_plugin_preview_of(Action::Preview { folder }).await
    }

    /// Reads the trust screen of a plugin already in the plugins folder. Input: the name.
    /// Output: ready or refused, as for a preview.
    pub async fn app_plugin_review(&self, name: String) -> Result<Preview, EngineError> {
        self.app_plugin_preview_of(Action::Review { name }).await
    }

    /// Copies a folder the owner approved on its trust screen into the plugins folder,
    /// trusted and on. Inputs: the folder, the SHA-256 the screen showed and whether it
    /// replaces a plugin of that name. Output: the page.
    pub async fn app_plugin_add(
        &self,
        folder: PathBuf,
        sha256: String,
        replace: bool,
    ) -> Result<AppPluginsPage, EngineError> {
        let action = Action::Add {
            folder,
            sha256,
            replace,
        };
        self.app_plugins_page(action, None).await
    }

    /// Trusts a plugin in the plugins folder after its trust screen. Inputs: the name and
    /// the SHA-256 the screen showed. Output: the page.
    pub async fn app_plugin_trust(
        &self,
        name: String,
        sha256: String,
    ) -> Result<AppPluginsPage, EngineError> {
        self.app_plugins_page(Action::Trust { name, sha256 }, None)
            .await
    }

    /// Turns one plugin on or off. Off follows the owner's setting for runs holding it,
    /// unless `when_off` picks another choice for this one call. Inputs: the name, the
    /// switch and the one-time choice. Output: the page.
    pub async fn app_plugin_set_enabled(
        &self,
        name: String,
        enabled: bool,
        when_off: Option<TurnOff>,
    ) -> Result<AppPluginsPage, EngineError> {
        let action = Action::SetEnabled {
            name,
            enabled,
            when_off,
        };
        self.app_plugins_page(action, None).await
    }

    /// Reads the runs holding one plugin, for the turn-off confirm. Input: the name.
    /// Output: the holders.
    pub async fn app_plugin_users(&self, name: String) -> Result<Vec<PluginUser>, EngineError> {
        match self
            .app_plugins_exchange(Action::Users { name }, None)
            .await?
        {
            Reply::Users { users } => Ok(users),
            _ => Err(unknown()),
        }
    }

    /// Removes one of the owner's plugins with its trust, bindings and the keys entered for
    /// it; account keys stay. Input: the name. Output: the page, or `app_plugin_bundled`.
    pub async fn app_plugin_remove(&self, name: String) -> Result<AppPluginsPage, EngineError> {
        self.app_plugins_page(Action::Remove { name }, None).await
    }

    /// Binds one declared secret to a saved API-key account's key. Inputs: the plugin, the
    /// secret and the account reference. Output: the page.
    pub async fn app_plugin_bind_account(
        &self,
        name: String,
        secret: String,
        account: String,
    ) -> Result<AppPluginsPage, EngineError> {
        let action = Action::BindAccount {
            name,
            secret,
            account,
        };
        self.app_plugins_page(action, None).await
    }

    /// Saves a key the owner entered for one declared secret, sent only in the frame after
    /// the request. Inputs: the plugin, the secret and the key. Output: the page.
    pub async fn app_plugin_set_key(
        &self,
        name: String,
        secret: String,
        key: AccountSecret,
    ) -> Result<AppPluginsPage, EngineError> {
        let key = zeroize::Zeroizing::new(key.into_bytes());
        self.app_plugins_page(Action::SetKey { name, secret }, Some(key))
            .await
    }

    /// Clears one secret's binding, deleting the key entered for it. Inputs: the plugin
    /// and the secret. Output: the page.
    pub async fn app_plugin_unbind(
        &self,
        name: String,
        secret: String,
    ) -> Result<AppPluginsPage, EngineError> {
        self.app_plugins_page(Action::Unbind { name, secret }, None)
            .await
    }

    /// Turns Advanced on or off with no challenge answer. Off needs none; on without an
    /// answer is refused, so turning it on goes through [`Self::app_plugin_advanced_challenge`]
    /// and [`Self::app_plugin_set_advanced_answer`]. Input: the state. Output: the page.
    pub async fn app_plugin_set_advanced(&self, on: bool) -> Result<AppPluginsPage, EngineError> {
        let action = Action::SetAdvanced {
            on,
            nonce: None,
            answer: None,
        };
        self.app_plugins_page(action, None).await
    }

    /// Asks the engine for a challenge to turn Advanced on, which the owner then answers in
    /// the client's own prompt. Output: the challenge, or the refusal's code.
    pub async fn app_plugin_advanced_challenge(&self) -> Result<AdvancedChallenge, EngineError> {
        match self
            .app_plugins_exchange(Action::AdvancedChallenge {}, None)
            .await?
        {
            Reply::Challenge {
                nonce,
                expires_in_ms,
            } => Ok(AdvancedChallenge {
                nonce,
                expires_in_ms,
            }),
            _ => Err(unknown()),
        }
    }

    /// Answers a challenge with what the owner's prompt gave, which turns Advanced on once
    /// the engine's check passes. Inputs: the challenge's nonce and the answer. Output: the
    /// page, or the refusal's code.
    pub async fn app_plugin_set_advanced_answer(
        &self,
        nonce: String,
        answer: OwnerAnswer,
    ) -> Result<AppPluginsPage, EngineError> {
        let (action, frame) = answer_request(nonce, answer);
        match self.app_plugins_exchange(action, frame).await? {
            Reply::Plugins { page } => Ok(*page),
            _ => Err(unknown()),
        }
    }

    /// Saves what happens to running work when a plugin is turned off, in the global
    /// settings file. Input: the choice. Output: the page, with the choice now in force.
    pub async fn app_plugin_set_when_off(
        &self,
        when_off: TurnOff,
    ) -> Result<AppPluginsPage, EngineError> {
        self.app_plugins_page(Action::SetWhenOff { when_off }, None)
            .await
    }

    async fn app_plugins_page(
        &self,
        action: Action,
        key: Option<zeroize::Zeroizing<Vec<u8>>>,
    ) -> Result<AppPluginsPage, EngineError> {
        match self.app_plugins_exchange(action, key).await? {
            Reply::Plugins { page } => Ok(*page),
            _ => Err(unknown()),
        }
    }

    async fn app_plugin_preview_of(&self, action: Action) -> Result<Preview, EngineError> {
        match self.app_plugins_exchange(action, None).await? {
            Reply::Preview { preview } => Ok(*preview),
            _ => Err(unknown()),
        }
    }

    async fn app_plugins_exchange(
        &self,
        action: Action,
        frame: Option<zeroize::Zeroizing<Vec<u8>>>,
    ) -> Result<Reply, EngineError> {
        tokio::time::timeout(self.timeout.max(ACTION_TIME), async {
            self.root.verify()?;
            let mut stream = self
                .connect_checked(|_| failure("app_plugins_unavailable"))
                .await?;
            let packet = crate::engine::secret_frame::owner_packet(
                b"CAO1",
                crate::engine::secret_frame::client_tag(self.kind),
                &self.token,
            );
            exchange_on(&mut stream, &packet, action, frame).await
        })
        .await
        .map_err(|_| unknown())?
    }
}

/// Sends one App plugins request on an open owner connection and reads its reply: the
/// handshake packet, the request, then the secret frame a key or credentials answer
/// carries. Inputs: the connection, the packet, the action and the frame. Output: the
/// reply, or the refusal's code.
async fn exchange_on(
    stream: &mut Stream,
    packet: &[u8; 37],
    action: Action,
    frame: Option<zeroize::Zeroizing<Vec<u8>>>,
) -> Result<Reply, EngineError> {
    assert_eq!(carries_secret_frame(&action), frame.is_some());
    let request = encode_frame(&Envelope {
        app_plugins: action,
        secret_present: frame.is_some(),
    })
    .map_err(|_| failure("app_plugin_request_bounds"))?;
    stream
        .write_all(packet)
        .await
        .map_err(|_| failure("app_plugins_unavailable"))?;
    stream
        .write_all(&request)
        .await
        .map_err(|_| failure("app_plugins_unavailable"))?;
    if let Some(bytes) = frame {
        crate::engine::secret_frame::write_secret_bytes(stream, bytes)
            .await
            .map_err(|_| failure("app_plugins_unavailable"))?;
    }
    let reply = read_frame(stream).await.map_err(|_| unknown())?;
    match serde_json::from_slice(&reply[4..]).map_err(|_| unknown())? {
        Reply::Rejected { code } => Err(EngineError(code)),
        reply => Ok(reply),
    }
}

/// Encodes this protocol's refusal of a request the engine did not run.
/// Input: the refusal code. Output: the reply frame.
pub(super) fn refusal(code: &str) -> Result<Vec<u8>, EngineError> {
    encode_frame(&Reply::Rejected { code: code.into() }).map_err(|_| unknown())
}

/// Answers one admitted App plugins request: reads the key frame a `set_key` announces,
/// runs the request in the storage worker and writes one reply frame. Inputs: the stream,
/// the engine, the authority, the handshake, the admission and the request body. Output:
/// Ok once the reply is written.
pub(super) async fn serve(
    stream: &mut Stream,
    engine: &Arc<Engine>,
    authority: &Arc<Authority>,
    packet: &[u8; 37],
    admission: &Admission,
    bytes: &[u8],
    gate: &OwnerGate,
) -> Result<(), EngineError> {
    let reply = match handle(stream, engine, authority, packet, admission, bytes, gate).await {
        Ok(reply) => reply,
        Err(error) => Reply::Rejected { code: error.0 },
    };
    let frame = match encode_frame(&reply) {
        Ok(frame) => frame,
        Err(_) => encode_frame(&Reply::Rejected {
            code: "app_plugin_request_bounds".into(),
        })
        .map_err(|_| unknown())?,
    };
    tokio::time::timeout(engine.timeout, stream.write_all(&frame))
        .await
        .map_err(|_| unknown())?
        .map_err(io_error)
}

async fn handle(
    stream: &mut Stream,
    engine: &Arc<Engine>,
    authority: &Arc<Authority>,
    packet: &[u8; 37],
    admission: &Admission,
    bytes: &[u8],
    gate: &OwnerGate,
) -> Result<Reply, EngineError> {
    let (action, key_present) = parse(bytes)?;
    if matches!(action, Action::AdvancedChallenge {}) {
        let peer = peer_of(stream)?;
        (gate.signed_peer)(stream)?;
        if &authority.authenticate(packet)? != admission {
            return Err(failure("owner_grant_stale_or_revoked"));
        }
        let challenge = (gate.challenge)(peer).map_err(|refusal| failure(refusal.code()))?;
        let expires_in_ms = u64::try_from(kernel_security::owner_proof::PROOF_WAIT.as_millis())
            .expect("the proof wait fits in u64 ms");
        return Ok(Reply::Challenge {
            nonce: hex(&challenge.nonce),
            expires_in_ms,
        });
    }
    let credentials = matches!(
        &action,
        Action::SetAdvanced {
            answer: Some(AdvancedAnswer::Credentials {}),
            ..
        }
    );
    let key = if key_present && !credentials {
        Some(receive_key(stream).await?)
    } else {
        None
    };
    let proof = match &action {
        Action::SetAdvanced {
            on: true,
            nonce: Some(nonce),
            answer: Some(answer),
        } => Some(answer_proof(stream, nonce, answer, gate).await?),
        _ => None,
    };
    let barrier = engine.owner_egress.write().await;
    if &authority.authenticate(packet)? != admission {
        return Err(failure("owner_grant_stale_or_revoked"));
    }
    let command = command(action, key.map(AccountSecret::into_bytes), proof);
    let done = engine
        .owner_job(|reply| Job::AppPlugins(command, reply))
        .await?;
    drop(barrier);
    Ok(match done {
        Done::Page {
            listing,
            notices,
            when_turned_off,
            project_override,
            advanced,
        } => Reply::Plugins {
            page: Box::new(AppPluginsPage {
                listing,
                words: crate::app_plugins::words::WORDS
                    .iter()
                    .map(|(name, words)| PermissionWords {
                        name: (*name).into(),
                        words: (*words).into(),
                    })
                    .collect(),
                notices: notices.into_iter().map(PluginChanged::from).collect(),
                when_turned_off: WhenTurnedOff {
                    value: when_turned_off,
                    project_override,
                },
                advanced,
            }),
        },
        Done::Preview(preview) => Reply::Preview {
            preview: Box::new(preview),
        },
        Done::Users(users) => Reply::Users {
            users: users
                .into_iter()
                .map(|holder| PluginUser {
                    run_id: holder.run_id,
                    label: holder.label,
                })
                .collect(),
        },
    })
}

/// The storage command for one parsed action. Inputs: the action and the key bytes that
/// came with a `set_key`. Output: the command.
fn command(
    action: Action,
    key: Option<Vec<u8>>,
    proof: Option<kernel_security::owner_proof::Proof>,
) -> Command {
    match action {
        Action::List {} => Command::List,
        Action::Preview { folder } => Command::Preview { folder },
        Action::Review { name } => Command::Review { name },
        Action::Add {
            folder,
            sha256,
            replace,
        } => Command::Add {
            folder,
            sha256,
            replace,
        },
        Action::Trust { name, sha256 } => Command::Trust { name, sha256 },
        Action::SetEnabled {
            name,
            enabled,
            when_off,
        } => Command::SetEnabled {
            name,
            enabled,
            when_off,
        },
        Action::Users { name } => Command::Users { name },
        Action::Remove { name } => Command::Remove { name },
        Action::BindAccount {
            name,
            secret,
            account,
        } => Command::BindAccount {
            name,
            secret,
            account,
        },
        Action::SetKey { name, secret } => Command::SetKey {
            name,
            secret,
            key: key.expect("parse admits set_key only with its key frame"),
        },
        Action::Unbind { name, secret } => Command::Unbind { name, secret },
        Action::SetWhenOff { when_off } => Command::SetWhenOff { when_off },
        Action::SetAdvanced { on, .. } => Command::SetAdvanced { on, proof },
        Action::AdvancedChallenge {} => {
            unreachable!("a challenge is answered before any command")
        }
    }
}

/// Reads one App plugins request from an owner frame body: the action and whether a key
/// frame follows, which only `set_key` may announce and must announce. Names, the account
/// and the folder are bounded here; the store checks them fully, and a folder must be an
/// absolute path. Input: the body. Output: the action and the flag, or
/// `app_plugin_request_bounds` or `app_plugin_request_invalid`.
fn parse(bytes: &[u8]) -> Result<(Action, bool), EngineError> {
    if bytes.len() > REQUEST_BYTES_MAX {
        return Err(failure("app_plugin_request_bounds"));
    }
    let Envelope {
        app_plugins,
        secret_present,
    } = serde_json::from_slice(bytes).map_err(|_| failure("app_plugin_request_invalid"))?;
    if carries_secret_frame(&app_plugins) != secret_present {
        return Err(failure("app_plugin_request_invalid"));
    }
    let names: Vec<&str> = match &app_plugins {
        Action::Review { name }
        | Action::Trust { name, .. }
        | Action::SetEnabled { name, .. }
        | Action::Users { name }
        | Action::Remove { name } => vec![name],
        Action::BindAccount { name, secret, .. }
        | Action::SetKey { name, secret }
        | Action::Unbind { name, secret } => vec![name, secret],
        Action::List {}
        | Action::Preview { .. }
        | Action::Add { .. }
        | Action::SetWhenOff { .. }
        | Action::AdvancedChallenge {}
        | Action::SetAdvanced { .. } => Vec::new(),
    };
    let folder_invalid =
        |folder: &PathBuf| !folder.is_absolute() || folder.as_os_str().len() > FOLDER_BYTES_MAX;
    let invalid = names
        .iter()
        .any(|name| name.is_empty() || name.len() > NAME_BYTES_MAX)
        || match &app_plugins {
            Action::BindAccount { account, .. } => {
                account.is_empty() || account.len() > ACCOUNT_BYTES_MAX
            }
            Action::Preview { folder } | Action::Add { folder, .. } => folder_invalid(folder),
            Action::SetAdvanced { on, nonce, answer } => {
                advanced_invalid(*on, nonce.as_deref(), answer.as_ref())
            }
            _ => false,
        };
    if invalid {
        return Err(failure("app_plugin_request_invalid"));
    }
    Ok((app_plugins, secret_present))
}

/// Whether a text is lowercase hex digits only. Input: the text. Output: the answer.
fn lower_hex(text: &str) -> bool {
    text.bytes()
        .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// Lowercase hex of bytes. Input: the bytes. Output: the text.
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Bytes of lowercase hex that [`parse`] already checked. Input: the text. Output: the
/// bytes.
fn unhex(text: &str) -> Vec<u8> {
    assert!(
        text.len().is_multiple_of(2) && lower_hex(text),
        "parse checked the hex"
    );
    (0..text.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&text[at..at + 2], 16).expect("checked hex"))
        .collect()
}

/// Whether an Advanced switch request has the wrong shape: off carries nothing; on carries
/// a 32-byte lowercase hex nonce and an answer. Inputs: the switch, the nonce and the
/// answer. Output: the answer.
fn advanced_invalid(on: bool, nonce: Option<&str>, answer: Option<&AdvancedAnswer>) -> bool {
    match (on, nonce, answer) {
        (false, None, None) => false,
        (true, Some(nonce), Some(_)) => nonce.len() != NONCE_HEX || !lower_hex(nonce),
        _ => true,
    }
}

/// Runs an owner check off the async runtime and gives up on it after `wait`, which
/// refuses as a timeout; the check keeps the proof slot until it returns, so another
/// answer meanwhile is busy. A check that panicked is an unknown outcome. Inputs: the wait
/// and the check. Output: its result, or the refusal's code.
async fn bounded<T: Send + 'static>(
    wait: Duration,
    check: impl FnOnce() -> Result<T, kernel_security::owner_proof::Refusal> + Send + 'static,
) -> Result<T, EngineError> {
    match tokio::time::timeout(wait, tokio::task::spawn_blocking(check)).await {
        Err(_) => Err(failure(
            kernel_security::owner_proof::Refusal::Timeout.code(),
        )),
        Ok(Err(_)) => Err(unknown()),
        Ok(Ok(checked)) => checked.map_err(|refusal| failure(refusal.code())),
    }
}

/// Reads a credentials answer's frame, then checks the answer: an empty, cut short or
/// oversized frame is refused before the signed client gate and before any check, so it
/// never counts as a wrong password. Inputs: the connection, the nonce, the answer and the
/// gate. Output: the proof, or the refusal's code.
async fn answer_proof(
    stream: &mut Stream,
    nonce: &str,
    answer: &AdvancedAnswer,
    gate: &OwnerGate,
) -> Result<kernel_security::owner_proof::Proof, EngineError> {
    let frame = match answer {
        AdvancedAnswer::Credentials {} => {
            let frame = receive_answer(stream).await?;
            (gate.signed_peer)(stream)?;
            Some(frame)
        }
        AdvancedAnswer::Polkit {} | AdvancedAnswer::Cancelled {} => None,
    };
    advanced_answer(stream, nonce, answer, frame, gate).await
}

/// Takes a client's answer to its challenge, off the storage worker and before any owner
/// write waits on it. A cancel frees the slot and refuses; polkit and a typed password are
/// checked off the runtime within [`OWNER_CHECK_WAIT`]. The password is zeroed when the
/// check returns. Inputs: the connection, the nonce, the answer, the secret frame, if
/// any, and the gate. Output: the proof, or the refusal's code.
async fn advanced_answer(
    stream: &Stream,
    nonce: &str,
    answer: &AdvancedAnswer,
    frame: Option<zeroize::Zeroizing<Vec<u8>>>,
    gate: &OwnerGate,
) -> Result<kernel_security::owner_proof::Proof, EngineError> {
    use kernel_security::owner_proof::{NONCE_BYTES, Response};
    let verify = gate.verify;
    let peer = peer_of(stream)?;
    let nonce: [u8; NONCE_BYTES] = unhex(nonce)
        .try_into()
        .expect("parse checked the nonce length");
    let password = match answer {
        AdvancedAnswer::Cancelled {} => {
            let _ = (gate.cancel)(peer, &nonce);
            return Err(failure("plugin_owner_proof_refused"));
        }
        AdvancedAnswer::Polkit {} => None,
        AdvancedAnswer::Credentials {} => {
            Some(frame.expect("parse admits credentials only with their frame"))
        }
    };
    bounded(OWNER_CHECK_WAIT, move || {
        let mut password = password;
        let response = match password.as_mut() {
            Some(bytes) => Response::Credentials(bytes.as_mut_slice()),
            None => Response::Polkit,
        };
        verify(peer, &nonce, response)
    })
    .await
}

fn proof_unavailable() -> EngineError {
    failure("plugin_owner_proof_unavailable")
}

/// The client on the other end of this connection, as the proof slot binds a challenge
/// to it: uid, pid and the process start, so a later process reusing the pid differs.
/// Input: the connection. Output: the peer, or `plugin_owner_proof_unavailable`.
#[cfg(target_os = "linux")]
fn peer_of(stream: &Stream) -> Result<kernel_security::owner_proof::Peer, EngineError> {
    let credentials = stream.peer_cred().map_err(|_| proof_unavailable())?;
    let pid = credentials
        .pid()
        .and_then(|pid| u32::try_from(pid).ok())
        .ok_or_else(proof_unavailable)?;
    let start = kernel_security::owner_proof::process_start(pid).ok_or_else(proof_unavailable)?;
    Ok(kernel_security::owner_proof::Peer::new(
        credentials.uid(),
        pid,
        start,
    ))
}

/// The client on the other end of this connection, from its audit token: uid, pid and the
/// pid's version. Input: the connection. Output: the peer, or
/// `plugin_owner_proof_unavailable`.
#[cfg(target_os = "macos")]
fn peer_of(stream: &Stream) -> Result<kernel_security::owner_proof::Peer, EngineError> {
    use std::os::fd::AsFd;
    let token =
        crazyagent_macos_fs::peer_code::peer_token(stream.as_fd()).ok_or_else(proof_unavailable)?;
    Ok(kernel_security::owner_proof::Peer::new(
        token.uid,
        token.pid,
        u64::from(token.version),
    ))
}

/// The client on the other end of this pipe: its process ID and creation time; Windows
/// has no uid, so the user is checked by the pipe's own peer check. Input: the connection.
/// Output: the peer, or `plugin_owner_proof_unavailable`.
#[cfg(windows)]
fn peer_of(stream: &Stream) -> Result<kernel_security::owner_proof::Peer, EngineError> {
    let (pid, created) = crate::ipc::client_process(stream).map_err(|_| proof_unavailable())?;
    Ok(kernel_security::owner_proof::Peer::new(0, pid, created))
}

/// No owner proof on this system. Output: `plugin_owner_proof_unavailable`.
#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn peer_of(_: &Stream) -> Result<kernel_security::owner_proof::Peer, EngineError> {
    Err(proof_unavailable())
}

/// On macOS only the signed release desktop app may ask for or enroll the owner key: the
/// peer's code signature, found by its audit token, must meet the release requirement.
/// Input: the connection. Output: Ok, or `plugin_owner_proof_unsigned_client`.
#[cfg(target_os = "macos")]
fn signed_peer(stream: &Stream) -> Result<(), EngineError> {
    use crazyagent_macos_fs::peer_code::{PeerCode, RELEASE_TEAM, check_release};
    use std::os::fd::AsFd;
    match check_release(stream.as_fd(), RELEASE_TEAM) {
        PeerCode::Valid => Ok(()),
        PeerCode::Invalid | PeerCode::Unavailable => {
            Err(failure("plugin_owner_proof_unsigned_client"))
        }
    }
}

/// Elsewhere the system's own check decides who may answer. Output: Ok.
#[cfg(not(target_os = "macos"))]
fn signed_peer(_: &Stream) -> Result<(), EngineError> {
    Ok(())
}

/// Reads a credentials answer's frame as raw bytes into memory zeroed on drop, so a packed
/// buffer with NULs and bytes that are not UTF-8 reaches the system's check unchanged.
/// Input: the connection. Output: the bytes, `app_plugin_request_bounds` when the frame is
/// over [`ANSWER_BYTES_MAX`] or cut short, or `app_plugin_request_invalid` when empty.
async fn receive_answer(stream: &mut Stream) -> Result<zeroize::Zeroizing<Vec<u8>>, EngineError> {
    tokio::time::timeout(Duration::from_secs(5), async {
        let bytes = zeroize::Zeroizing::new(
            crate::engine::secret_frame::read_secret_frame(stream, ANSWER_BYTES_MAX)
                .await
                .ok_or_else(|| failure("app_plugin_request_bounds"))?,
        );
        if bytes.is_empty() {
            return Err(failure("app_plugin_request_invalid"));
        }
        assert!(bytes.len() <= ANSWER_BYTES_MAX);
        Ok(bytes)
    })
    .await
    .map_err(|_| failure("app_plugin_request_bounds"))?
}

async fn receive_key(stream: &mut Stream) -> Result<AccountSecret, EngineError> {
    tokio::time::timeout(Duration::from_secs(5), async {
        let invalid = || failure("app_plugin_key_invalid");
        let bytes = crate::engine::secret_frame::read_secret_frame(stream, KEY_BYTES_MAX)
            .await
            .filter(|bytes| !bytes.is_empty())
            .ok_or_else(invalid)?;
        AccountSecret::new(bytes).map_err(|_| invalid())
    })
    .await
    .map_err(|_| failure("app_plugin_key_invalid"))?
}

#[cfg(test)]
#[path = "app_plugins_tests.rs"]
mod tests;
