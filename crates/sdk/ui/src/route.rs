use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize};

use crate::check::{is_id, refuse};
use crate::{IDENTITY_BYTES_MAX, PAGE_ID_BYTES_MAX, UiRefusal};

/// The page a plugin with a single page serves: the default route.
pub const PAGE_MAIN: &str = "main";

/// A route id: which of its pages a plugin is asked to draw. It holds 1 to
/// [`PAGE_ID_BYTES_MAX`] bytes of lowercase ASCII letters, digits, `_` or `-`, starting with
/// a letter or digit. Only [`PageId::parse`], [`PageId::main`] and decoding build one, so a
/// held value is always well-formed. Which ids a plugin serves is the placement table's to
/// say, not this type's.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
#[serde(transparent)]
pub struct PageId(String);

impl PageId {
    /// Parses a route id. Input: the text. Output: the id, or `ui_bad_page`.
    pub fn parse(text: &str) -> Result<Self, UiRefusal> {
        let shaped = !text.is_empty() && text.len() <= PAGE_ID_BYTES_MAX;
        let bytes_ok = text
            .bytes()
            .all(|byte| matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-'));
        if !shaped || !bytes_ok || text.starts_with(['-', '_']) {
            return Err(refuse("ui_bad_page", None));
        }
        Ok(Self(text.to_owned()))
    }

    /// The default route, [`PAGE_MAIN`]. Output: the id.
    #[must_use]
    pub fn main() -> Self {
        Self::parse(PAGE_MAIN).expect("the main page id is well-formed")
    }

    /// The id as text. Output: the id, read only.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl<'de> Deserialize<'de> for PageId {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Self::parse(&text).map_err(|refusal| D::Error::custom(refusal.code))
    }
}

/// The engine identity of a project or a run a page is drawn for: 1 to
/// [`IDENTITY_BYTES_MAX`] bytes of ASCII letters, digits, `_`, `.`, `:` or `-`, the same set
/// an action id's target uses. Only [`TargetId::parse`] and decoding build one.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
#[serde(transparent)]
pub struct TargetId(String);

impl TargetId {
    /// Parses an identity. Input: the text. Output: the identity, or `ui_bad_target`.
    pub fn parse(text: &str) -> Result<Self, UiRefusal> {
        if text.len() > IDENTITY_BYTES_MAX || !is_id(text) {
            return Err(refuse("ui_bad_target", None));
        }
        Ok(Self(text.to_owned()))
    }

    /// The identity as text. Output: the identity, read only.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl<'de> Deserialize<'de> for TargetId {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Self::parse(&text).map_err(|refusal| D::Error::custom(refusal.code))
    }
}

/// What a page is drawn for: nothing in particular, one project or one run. A page that
/// needs a project cannot be handed a run id by mistake once it matches on the variant, and
/// no variant holds an empty or oversized identity. It encodes as `{"kind": "none"}` or
/// `{"kind": "project" | "run", "id": ...}`; any other shape fails to decode.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "RawTarget")]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Target {
    None,
    Project { id: TargetId },
    Run { id: TargetId },
}

/// A target as it arrives, before its kind and id are matched.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawTarget {
    kind: String,
    id: Option<TargetId>,
}

impl TryFrom<RawTarget> for Target {
    type Error = &'static str;

    fn try_from(raw: RawTarget) -> Result<Self, Self::Error> {
        match (raw.kind.as_str(), raw.id) {
            ("none", None) => Ok(Self::None),
            ("project", Some(id)) => Ok(Self::Project { id }),
            ("run", Some(id)) => Ok(Self::Run { id }),
            _ => Err("ui_bad_target"),
        }
    }
}
