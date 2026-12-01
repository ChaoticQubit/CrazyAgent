use std::convert::Infallible;

use kernel_security::owner_proof::Proof;
use rusqlite::{Connection, OptionalExtension};

use crate::Refused;
use crate::manifest::Manifest;
use crate::problem::Problem;
use crate::store::sqlite;
use crate::store_log::{Event, record};

/// The refusal of every code plugin load while code plugins are off.
pub const CODE_OFF: &str = "plugin_code_off";
/// The refusal of a code plugin load while Advanced is on but this version runs no code.
pub const CODE_UNLOADABLE: &str = "plugin_code_unloadable";
/// The plugin store switch row that holds Advanced. A plugin id never holds a colon, so no
/// plugin's row takes this name.
pub(crate) const ADVANCED_ROW: &str = ":advanced";
/// The trust row that holds the owner's enrolled public key: its X coordinate in the hash
/// column and its Y coordinate in the hosts column, as lowercase hex. A plugin id never
/// holds a colon, so no plugin's row takes this name.
pub(crate) const OWNER_KEY_ROW: &str = ":owner_key";

/// Where a code plugin's files come from: shipped with the app, a folder of the owner's,
/// a git repository, or a project's `.crazyagent` folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodeSource {
    Bundled,
    Folder,
    Git,
    Project,
}

/// Whether the owner has turned on Advanced, which code plugins need, as the last logged
/// Advanced switch left it. Read once per code plugin load, never per call. Input: the
/// store. Output: the answer, off when never set, or `app_plugins_unavailable`.
pub fn advanced_enabled(db: &Connection) -> Result<bool, Refused> {
    let on: Option<bool> = db
        .query_row(
            "SELECT enabled FROM app_plugin_state WHERE name=?1",
            [ADVANCED_ROW],
            |row| row.get(0),
        )
        .optional()
        .map_err(sqlite)?;
    Ok(on.unwrap_or(false))
}

/// The one entry that loads a code plugin. With Advanced off it refuses every source; with
/// it on, this version still runs no code, so it refuses as unloadable. Inputs: the store,
/// a plugin's manifest and where its files come from. Output: `plugin_manifest_invalid` at
/// `kind` for a manifest with no code, `plugin_code_off`, `plugin_code_unloadable`, or
/// `app_plugins_unavailable` when the store cannot be read.
pub fn load_code(
    db: &Connection,
    manifest: &Manifest,
    source: CodeSource,
) -> Result<Infallible, Problem> {
    if manifest.code.is_none() {
        return Err(Problem::new("plugin_manifest_invalid", None, Some("kind")));
    }
    let on =
        advanced_enabled(db).map_err(|_| Problem::new("app_plugins_unavailable", None, None))?;
    match source {
        CodeSource::Bundled | CodeSource::Folder | CodeSource::Git | CodeSource::Project => Err(
            Problem::new(if on { CODE_UNLOADABLE } else { CODE_OFF }, None, None),
        ),
    }
}

/// Turns Advanced on or off as a logged switch. Turning it on takes a proof the device
/// owner gave for this very request and uses it up; turning it off takes none. Inputs: the
/// store inside the engine's capture, the state, the proof and the time in ms. Output: Ok,
/// `plugin_owner_proof_refused` for on with no proof, or the store's refusal.
pub fn set_advanced(
    db: &Connection,
    on: bool,
    proof: Option<Proof>,
    now_ms: i64,
) -> Result<(), Problem> {
    if on && proof.is_none() {
        return Err(Problem::new("plugin_owner_proof_refused", None, None));
    }
    let set_ms =
        u64::try_from(now_ms).map_err(|_| Problem::new("app_plugins_unavailable", None, None))?;
    record(db, Event::AdvancedSet { on, set_ms })
        .map_err(|_| Problem::new("app_plugins_unavailable", None, None))
}

/// Records the owner's presence-gated public key as a logged event, replacing any earlier
/// one. Only a client the engine checked is the signed release app enrolls. Inputs: the
/// store inside the engine's capture, the X9.63 key and the time in ms. Output: Ok,
/// `plugin_owner_proof_refused` for a key of the wrong shape, or the store's refusal.
pub fn enroll_owner_key(db: &Connection, public_x963: &[u8], now_ms: i64) -> Result<(), Problem> {
    let public_key: String = public_x963
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    if !crate::store_log::valid_owner_key(&public_key) {
        return Err(Problem::new("plugin_owner_proof_refused", None, None));
    }
    let enrolled_ms =
        u64::try_from(now_ms).map_err(|_| Problem::new("app_plugins_unavailable", None, None))?;
    record(
        db,
        Event::OwnerKeyEnrolled {
            public_key,
            enrolled_ms,
        },
    )
    .map_err(|_| Problem::new("app_plugins_unavailable", None, None))
}

/// The owner's enrolled public key in X9.63 form, as the last logged enrollment left it.
/// Input: the store. Output: the key, none when never enrolled, or `app_plugins_unavailable`.
pub fn owner_key(db: &Connection) -> Result<Option<Vec<u8>>, Refused> {
    let row: Option<(String, String)> = db
        .query_row(
            "SELECT sha256, hosts FROM app_plugin_trust WHERE name=?1",
            [OWNER_KEY_ROW],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(sqlite)?;
    let Some((x, y)) = row else {
        return Ok(None);
    };
    let hex = format!("04{x}{y}");
    if !crate::store_log::valid_owner_key(&hex) {
        return Err(crate::store::refused("app_plugins_unavailable"));
    }
    let key: Vec<u8> = (0..hex.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&hex[at..at + 2], 16).expect("checked hex"))
        .collect();
    assert_eq!(key.len(), 65);
    Ok(Some(key))
}
