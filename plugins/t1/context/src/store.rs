use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use sdk::Refusal;
use sdk::generated::context_rows::{Edits, Mode, Order, Repeated, StoredOrder, Texts};
use sdk::generated::storage;

/// The refusal for a project id that is not 1 to `PROJECT_ID_BYTES_MAX` bytes of
/// lowercase letters, digits and hyphens.
pub const PROJECT_INVALID: &str = "context_project_invalid";

/// The refusal for a text past `TEXT_BYTES_MAX` bytes.
pub const TEXT_TOO_LARGE: &str = "process_text_too_large";

/// The refusal for a text that holds a NUL.
pub const TEXT_INVALID: &str = "process_text_invalid";

/// The refusal for an agent text named without its project.
pub const AGENT_NEEDS_PROJECT: &str = "context_agent_needs_project";

/// The refusal for a save that names another version than the stored one.
pub const STALE: &str = "stale_revision";

/// The most bytes of a project id.
pub const PROJECT_ID_BYTES_MAX: usize = 128;

/// The bytes of a text's head record: version, chunk count and byte count.
const HEAD_BYTES: usize = 13;

/// The bytes of a settings record: version, mode, repeated, edits and budget.
const SETTINGS_BYTES: usize = 15;

/// The records of the context plugin's namespace, reached by the plugin through `storage.*`
/// and by the host's `context_rows` provider.
pub trait Records {
    /// Reads one record. Input: the key. Output: its bytes, or none.
    fn get(&self, key: String) -> Result<Option<Vec<u8>>, Refusal>;
    /// Writes one record. Inputs: the key and the bytes.
    fn put(&self, key: String, value: Vec<u8>) -> Result<(), Refusal>;
    /// Removes one record. Input: the key. Output: whether it was there.
    fn remove(&self, key: String) -> Result<bool, Refusal>;
}

/// The plugin's own records through the host the gateway bound to it.
pub struct Own<'a>(pub &'a dyn sdk::Host);

impl Records for Own<'_> {
    fn get(&self, key: String) -> Result<Option<Vec<u8>>, Refusal> {
        storage::get(self.0, key)
    }

    fn put(&self, key: String, value: Vec<u8>) -> Result<(), Refusal> {
        storage::put(self.0, key, value)
    }

    fn remove(&self, key: String) -> Result<bool, Refusal> {
        storage::remove(self.0, key)
    }
}

/// Which of the owner's texts a record holds.
#[derive(Clone, Copy)]
pub enum Scope<'a> {
    App,
    Project(&'a str),
    Agent(&'a str, u64),
}

impl<'a> Scope<'a> {
    /// The scope a project and an agent name. Inputs: both. Output: the scope,
    /// `AGENT_NEEDS_PROJECT` for an agent with no project, or `PROJECT_INVALID`.
    pub fn of(project: Option<&'a str>, agent: Option<u64>) -> Result<Self, Refusal> {
        match (project, agent) {
            (None, None) => Ok(Self::App),
            (None, Some(_)) => Err(rejected(AGENT_NEEDS_PROJECT)),
            (Some(project), agent) => {
                project_id(project)?;
                Ok(match agent {
                    None => Self::Project(project),
                    Some(agent) => Self::Agent(project, agent),
                })
            }
        }
    }

    /// The folder of the scope's records. Output: the key prefix, ending in `/`.
    fn folder(self) -> String {
        match self {
            Self::App => "text/app/".into(),
            Self::Project(project) => format!("text/project/{project}/"),
            Self::Agent(project, agent) => format!("text/agent/{project}/{agent}/"),
        }
    }
}

/// Checks a project id before it enters a storage key. Input: the id. Output: nothing or
/// `PROJECT_INVALID`.
pub fn project_id(project: &str) -> Result<(), Refusal> {
    let shaped = (1..=PROJECT_ID_BYTES_MAX).contains(&project.len())
        && project
            .bytes()
            .all(|byte| matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'-'));
    match shaped {
        true => Ok(()),
        false => Err(rejected(PROJECT_INVALID)),
    }
}

/// A saved text in its chunks with the version a save names.
pub struct StoredText {
    pub chunks: Vec<String>,
    pub version: u64,
}

/// Reads one saved text. Inputs: the records and the scope. Output: its chunks and
/// version, empty at version 0 when never saved, or `RECORD_INVALID` for records that do
/// not add up to the saved byte count, so no text is ever returned cut.
pub fn read_text(records: &dyn Records, scope: Scope<'_>) -> Result<StoredText, Refusal> {
    let folder = scope.folder();
    let Some(head) = records.get(format!("{folder}head"))? else {
        return Ok(StoredText {
            chunks: Vec::new(),
            version: 0,
        });
    };
    let (version, count, bytes) = head_of(&head)?;
    let mut chunks = Vec::with_capacity(usize::from(count));
    let mut found = 0;
    for index in 0..count {
        let value = records
            .get(format!("{folder}{index}"))?
            .ok_or_else(invalid)?;
        let chunk = String::from_utf8(value).map_err(|_| invalid())?;
        found += chunk.len();
        chunks.push(chunk);
    }
    match found == bytes && bytes <= crate::TEXT_BYTES_MAX {
        true => Ok(StoredText { chunks, version }),
        false => Err(invalid()),
    }
}

/// Saves one text whole over the version the owner read. Inputs: the records, the scope,
/// the text and that version. Output: the new version, `TEXT_TOO_LARGE` or `TEXT_INVALID`
/// before any record is read, `STALE` for another stored version, or the refusal.
pub fn write_text(
    records: &dyn Records,
    scope: Scope<'_>,
    text: &str,
    version: u64,
) -> Result<u64, Refusal> {
    if text.len() > crate::TEXT_BYTES_MAX {
        return Err(rejected(TEXT_TOO_LARGE));
    }
    if text.contains('\0') {
        return Err(rejected(TEXT_INVALID));
    }
    let folder = scope.folder();
    let head = records.get(format!("{folder}head"))?;
    let (stored, before) = match &head {
        Some(head) => head_of(head).map(|(version, count, _)| (version, count))?,
        None => (0, 0),
    };
    if stored != version {
        return Err(rejected(STALE));
    }
    let next = stored.checked_add(1).ok_or_else(invalid)?;
    let chunks = crate::chunks(text);
    let count = u8::try_from(chunks.len()).map_err(|_| invalid())?;
    for (index, chunk) in chunks.iter().enumerate() {
        records.put(format!("{folder}{index}"), chunk.as_bytes().to_vec())?;
    }
    for index in count..before {
        records.remove(format!("{folder}{index}"))?;
    }
    let mut bytes = Vec::with_capacity(HEAD_BYTES);
    bytes.extend_from_slice(&next.to_be_bytes());
    bytes.push(count);
    bytes.extend_from_slice(&(text.len() as u32).to_be_bytes());
    records.put(format!("{folder}head"), bytes)?;
    Ok(next)
}

/// Reads a head record. Input: its bytes. Output: the version, chunk count and byte count,
/// or `RECORD_INVALID`.
fn head_of(value: &[u8]) -> Result<(u64, u8, usize), Refusal> {
    let head: &[u8; HEAD_BYTES] = value.try_into().map_err(|_| invalid())?;
    let version = u64::from_be_bytes(head[..8].try_into().map_err(|_| invalid())?);
    let bytes = u32::from_be_bytes(head[9..].try_into().map_err(|_| invalid())?);
    if usize::from(head[8]) > crate::CHUNKS_MAX {
        return Err(invalid());
    }
    Ok((version, head[8], bytes as usize))
}

/// Reads a project's instruction settings. Inputs: the records and the project. Output: the
/// stored order with its version, both texts with repeated lines left out and edits at the
/// next message at version 0 when never saved, or the refusal.
pub fn read_settings(records: &dyn Records, project: &str) -> Result<StoredOrder, Refusal> {
    project_id(project)?;
    let Some(value) = records.get(format!("settings/{project}"))? else {
        return Ok(StoredOrder {
            order: Order {
                mode: Mode::Both,
                repeated: Repeated::LeaveOut,
                edits: Edits::NextMessage,
                budget: crate::BUDGET,
            },
            version: 0,
        });
    };
    let held: &[u8; SETTINGS_BYTES] = value.as_slice().try_into().map_err(|_| invalid())?;
    let version = u64::from_be_bytes(held[..8].try_into().map_err(|_| invalid())?);
    let mode = match held[8] {
        0 => Mode::ProjectOnly,
        1 => Mode::AppOnly,
        2 => Mode::Both,
        _ => return Err(invalid()),
    };
    let repeated = match held[9] {
        0 => Repeated::LeaveOut,
        1 => Repeated::Keep,
        _ => return Err(invalid()),
    };
    let edits = match held[10] {
        0 => Edits::NextMessage,
        1 => Edits::Restart,
        2 => Edits::Badge,
        _ => return Err(invalid()),
    };
    let budget = u32::from_be_bytes(held[11..].try_into().map_err(|_| invalid())?);
    Ok(StoredOrder {
        order: Order {
            mode,
            repeated,
            edits,
            budget,
        },
        version,
    })
}

/// Saves a project's instruction settings. Inputs: the records, the project, the order and
/// the version the owner read, none to replace settings that could not be read. Output:
/// nothing, `BUDGET_FIXED`, `STALE` or the refusal.
pub fn write_settings(
    records: &dyn Records,
    project: &str,
    order: &Order,
    version: Option<u64>,
) -> Result<(), Refusal> {
    project_id(project)?;
    if order.budget != crate::BUDGET {
        return Err(rejected(crate::BUDGET_FIXED));
    }
    let stored = match version {
        Some(named) => {
            let stored = read_settings(records, project)?.version;
            if stored != named {
                return Err(rejected(STALE));
            }
            stored
        }
        None => read_settings(records, project).map_or(0, |held| held.version),
    };
    let mut bytes = Vec::with_capacity(SETTINGS_BYTES);
    bytes.extend_from_slice(&stored.checked_add(1).ok_or_else(invalid)?.to_be_bytes());
    bytes.push(match order.mode {
        Mode::ProjectOnly => 0,
        Mode::AppOnly => 1,
        Mode::Both => 2,
    });
    bytes.push(match order.repeated {
        Repeated::LeaveOut => 0,
        Repeated::Keep => 1,
    });
    bytes.push(match order.edits {
        Edits::NextMessage => 0,
        Edits::Restart => 1,
        Edits::Badge => 2,
    });
    bytes.extend_from_slice(&order.budget.to_be_bytes());
    records.put(format!("settings/{project}"), bytes)
}

/// The instruction texts a project's mode gives, and one agent's own when asked. Inputs:
/// the records, the project and the agent. Output: the texts, the part the mode leaves out
/// empty, or the refusal.
pub fn read_texts(
    records: &dyn Records,
    project: &str,
    agent: Option<u64>,
) -> Result<Texts, Refusal> {
    let order = read_settings(records, project)?.order;
    let app = match order.mode {
        Mode::ProjectOnly => Vec::new(),
        Mode::AppOnly | Mode::Both => read_text(records, Scope::App)?.chunks,
    };
    let own = match order.mode {
        Mode::AppOnly => Vec::new(),
        Mode::ProjectOnly | Mode::Both => read_text(records, Scope::Project(project))?.chunks,
    };
    let agent = match agent {
        Some(agent) => read_text(records, Scope::Agent(project, agent))?.chunks,
        None => Vec::new(),
    };
    Ok(Texts {
        app,
        project: own,
        agent,
        mode: order.mode,
        repeated: order.repeated,
    })
}

/// The failure for a stored record the plugin cannot read. Output: the refusal.
fn invalid() -> Refusal {
    Refusal::Failed {
        code: crate::RECORD_INVALID.into(),
    }
}

/// A rejection with a code. Input: the code. Output: the refusal.
fn rejected(code: &str) -> Refusal {
    Refusal::Rejected { code: code.into() }
}
