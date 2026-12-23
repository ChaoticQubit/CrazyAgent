use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use sdk::Refusal;
use sdk::generated::context::{Item, Source, SourceSpec};
use sdk::generated::{context_rows, storage};

/// The refusal for a source that claims the owner's instructions.
pub const SOURCE_RESERVED: &str = "context_source_reserved";

/// The refusal for a source that asks for any weight but 0.
pub const SOURCE_WEIGHT: &str = "context_source_weight";

/// The refusal for a source name that is not 1 to `NAME_BYTES_MAX` bytes.
pub const SOURCE_NAME: &str = "context_source_name";

/// The failure for a stored item the plugin cannot read.
pub const RECORD_INVALID: &str = "context_record_invalid";

/// The most bytes of a source name.
pub const NAME_BYTES_MAX: usize = 64;

/// The most stored keys one search walks, the namespace's own record cap.
const KEYS_MAX: usize = 4_096;

/// The bytes before an item's text: its source tag and the text length.
const HEAD_BYTES: usize = 5;

/// The folder of the specs in the plugin's namespace.
const SPEC_FOLDER: &str = "source/";

/// The folder of the items in the plugin's namespace.
pub(crate) const ITEM_FOLDER: &str = "item/";

/// The storage key of one registered source. Input: the registering plugin's id. Output:
/// the key.
pub fn spec_key(plugin: &str) -> String {
    format!("{SPEC_FOLDER}{plugin}")
}

/// The stored bytes of a spec: its source tag, its weight and its name. Input: the spec.
/// Output: the bytes.
pub fn spec_value(spec: &SourceSpec) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(3 + spec.name.len());
    bytes.push(tag(spec.source));
    bytes.extend_from_slice(&spec.weight.to_be_bytes());
    bytes.extend_from_slice(spec.name.as_bytes());
    bytes
}

/// The storage key of one pushed item. Inputs: the project, the pushing plugin and the
/// item id. Output: the key, which a search for the project lists by its prefix.
pub fn item_key(project: &str, from: &str, id: &str) -> String {
    format!("{ITEM_FOLDER}{project}/{from}/{id}")
}

/// The stored bytes of an item: its source tag, its text length and its text. Inputs: the
/// source and the text. Output: the bytes.
pub fn item_value(source: Source, text: &str) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(HEAD_BYTES + text.len());
    bytes.push(tag(source));
    bytes.extend_from_slice(&(text.len() as u32).to_be_bytes());
    bytes.extend_from_slice(text.as_bytes());
    bytes
}

/// Registers the spec of the calling plugin, replacing its earlier one. The name is checked
/// first, then the reserved source, then the weight, all before any host call. Inputs: the
/// host bound to the context plugin, the plugin the gateway bound and the spec. Output:
/// nothing or the refusal.
pub fn register_source(
    host: &dyn sdk::Host,
    caller: &'static str,
    spec: SourceSpec,
) -> Result<(), Refusal> {
    if spec.name.is_empty() || spec.name.len() > NAME_BYTES_MAX {
        return Err(rejected(SOURCE_NAME));
    }
    if spec.source == Source::Instructions {
        return Err(rejected(SOURCE_RESERVED));
    }
    if spec.weight != 0 {
        return Err(rejected(SOURCE_WEIGHT));
    }
    storage::put(host, spec_key(caller), spec_value(&spec))
}

/// Searches the items of one project. The budget is checked before any host call, then the
/// project must be set up. Items of a listed source (all when none is listed) that hold the
/// query, whatever its case, rank by match count then key and are taken whole while they
/// fit the budget, at most `sdk::LIST_ITEMS_MAX` of them. Items past `sdk::TEXT_BYTES_MAX` are skipped. Inputs: the host bound to
/// the context plugin, the project, the query, the sources and the budget. Output: the
/// items, or the refusal.
pub fn search(
    host: &dyn sdk::Host,
    project: String,
    query: String,
    sources: Vec<Source>,
    budget: u32,
) -> Result<Vec<Item>, Refusal> {
    if budget > crate::BUDGET {
        return Err(rejected(crate::bundle::BUDGET_OVER));
    }
    context_rows::settings(host, project.clone())?;
    if query.is_empty() {
        return Ok(Vec::new());
    }
    let needle = query.to_lowercase();
    let prefix = format!("{ITEM_FOLDER}{project}/");
    let mut found: Vec<(String, Item)> = Vec::new();
    for key in item_keys(host, &prefix)? {
        let Some(value) = storage::get(host, key.clone())? else {
            continue;
        };
        let (source, text) = read_item(&value)?;
        if text.len() > sdk::TEXT_BYTES_MAX || (!sources.is_empty() && !sources.contains(&source)) {
            continue;
        }
        let matches = text.to_lowercase().matches(needle.as_str()).count();
        if matches == 0 {
            continue;
        }
        let id = key[prefix.len()..]
            .split_once('/')
            .map_or_else(String::new, |(_, id)| id.into());
        let score = u16::try_from(matches).unwrap_or(u16::MAX);
        found.push((
            key,
            Item {
                id,
                source,
                text,
                score,
            },
        ));
    }
    found.sort_by(|a, b| b.1.score.cmp(&a.1.score).then_with(|| a.0.cmp(&b.0)));
    let mut left = budget as usize;
    let mut kept = Vec::new();
    for (_, item) in found.into_iter().take(sdk::LIST_ITEMS_MAX) {
        if item.text.len() > left {
            break;
        }
        left -= item.text.len();
        kept.push(item);
    }
    Ok(kept)
}

/// Lists the keys under a prefix, walking at most `KEYS_MAX` stored keys. Inputs: the host
/// and the prefix. Output: the matching keys in order.
pub(crate) fn item_keys(host: &dyn sdk::Host, prefix: &str) -> Result<Vec<String>, Refusal> {
    let mut keys = Vec::new();
    let mut walked = 0;
    let mut after = Some(String::from(prefix));
    loop {
        let page = storage::keys(host, after.take())?;
        walked += page.keys.len();
        let mut past = false;
        for key in &page.keys {
            if key.starts_with(prefix) {
                keys.push(key.clone());
            } else if key.as_str() > prefix {
                past = true;
            }
        }
        match (page.more, past, page.keys.last(), walked < KEYS_MAX) {
            (true, false, Some(last), true) => after = Some(last.clone()),
            _ => return Ok(keys),
        }
    }
}

/// Reads a stored item. Input: the stored bytes. Output: its source and text, or
/// `RECORD_INVALID` for bytes that are short, of an unknown source or not text.
pub(crate) fn read_item(value: &[u8]) -> Result<(Source, String), Refusal> {
    let invalid = || Refusal::Failed {
        code: RECORD_INVALID.into(),
    };
    let (head, text) = value.split_at_checked(HEAD_BYTES).ok_or_else(invalid)?;
    let source = from_tag(head[0]).ok_or_else(invalid)?;
    let length = u32::from_be_bytes([head[1], head[2], head[3], head[4]]);
    if length as usize != text.len() {
        return Err(invalid());
    }
    let text = core::str::from_utf8(text).map_err(|_| invalid())?;
    Ok((source, text.into()))
}

/// The one byte that stands for a source in stored bytes. Input: the source. Output: its
/// tag. A new source variant fails to compile here until it has a tag.
fn tag(source: Source) -> u8 {
    match source {
        Source::Instructions => 0,
        Source::Sessions => 1,
        Source::Files => 2,
        Source::Logs => 3,
        Source::Memory => 4,
        Source::Qa => 5,
    }
}

/// The source a stored tag stands for. Input: the tag byte. Output: the source, or none for
/// a tag no source has.
fn from_tag(byte: u8) -> Option<Source> {
    Some(match byte {
        0 => Source::Instructions,
        1 => Source::Sessions,
        2 => Source::Files,
        3 => Source::Logs,
        4 => Source::Memory,
        5 => Source::Qa,
        _ => return None,
    })
}

/// A rejection with a code. Input: the code. Output: the refusal.
fn rejected(code: &str) -> Refusal {
    Refusal::Rejected { code: code.into() }
}
