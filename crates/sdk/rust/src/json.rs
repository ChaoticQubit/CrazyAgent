use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

use serde_json::{Number, Value};

use crate::Refusal;

/// The most bytes [`read`] takes.
pub const BYTES_MAX: usize = 1_048_576;
/// The most lists and objects [`read`] takes one inside another.
pub const DEPTH_MAX: usize = 64;

/// One JSON value. An object holds each field name once, and writes its fields in name order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Json(Node);

#[derive(Debug, Clone, PartialEq, Eq)]
enum Node {
    Null,
    Bool(bool),
    Number(Number),
    Text(String),
    List(Vec<Json>),
    Object(BTreeMap<String, Json>),
}

/// Reads one JSON value from `bytes`. A field name written twice keeps its last value.
///
/// # Errors
///
/// [`Refusal::Failed`] with code `json_too_large` over [`BYTES_MAX`] bytes, `json_too_deep`
/// over [`DEPTH_MAX`] levels, and `json_malformed` for anything that is not one UTF-8 JSON
/// value or holds a number outside the range of `f64`.
pub fn read(bytes: &[u8]) -> Result<Json, Refusal> {
    let refused = |code: &str| Refusal::Failed { code: code.into() };
    if bytes.len() > BYTES_MAX {
        return Err(refused("json_too_large"));
    }
    if too_deep(bytes) {
        return Err(refused("json_too_deep"));
    }
    serde_json::from_slice(bytes)
        .map(Json::from_value)
        .map_err(|_| refused("json_malformed"))
}

/// Tells whether brackets outside strings nest past [`DEPTH_MAX`]. Runs before the parser,
/// so depth has its own code at any size. Input: the bytes. Output: whether they do.
fn too_deep(bytes: &[u8]) -> bool {
    let (mut depth, mut quoted, mut escaped) = (0usize, false, false);
    for &byte in bytes {
        if quoted {
            quoted = escaped || byte != b'"';
            escaped = !escaped && byte == b'\\';
            continue;
        }
        match byte {
            b'"' => quoted = true,
            b'[' | b'{' => depth += 1,
            b']' | b'}' => depth = depth.saturating_sub(1),
            _ => {}
        }
        if depth > DEPTH_MAX {
            return true;
        }
    }
    false
}

impl Json {
    /// An object of `fields`. A name given twice keeps its last value.
    pub fn object<'a>(fields: impl IntoIterator<Item = (&'a str, Json)>) -> Json {
        let fields = fields.into_iter().map(|(name, value)| (name.into(), value));
        Json(Node::Object(fields.collect()))
    }

    /// A list of `items`, in order.
    pub fn list(items: impl IntoIterator<Item = Json>) -> Json {
        Json(Node::List(items.into_iter().collect()))
    }

    /// A string.
    pub fn text(value: &str) -> Json {
        Json(Node::Text(value.into()))
    }

    /// An integer.
    pub fn number(value: i64) -> Json {
        Json(Node::Number(value.into()))
    }

    /// `true` or `false`.
    pub fn bool(value: bool) -> Json {
        Json(Node::Bool(value))
    }

    /// `null`.
    pub fn null() -> Json {
        Json(Node::Null)
    }

    /// The value of the field `name`; `None` when absent or this is not an object.
    pub fn field(&self, name: &str) -> Option<&Json> {
        match &self.0 {
            Node::Object(fields) => fields.get(name),
            _ => None,
        }
    }

    /// Whether this is an object.
    pub fn is_object(&self) -> bool {
        matches!(self.0, Node::Object(_))
    }

    /// The names of this object's fields, in name order; none when this is not an object.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        let fields = match &self.0 {
            Node::Object(fields) => Some(fields),
            _ => None,
        };
        fields
            .into_iter()
            .flat_map(|fields| fields.keys().map(String::as_str))
    }

    /// This object with the field `name` set to `value`, every other field as it was. A value
    /// that is not an object comes back unchanged.
    pub fn with(mut self, name: &str, value: Json) -> Json {
        if let Node::Object(fields) = &mut self.0 {
            fields.insert(name.into(), value);
        }
        self
    }

    /// The item at `index`; `None` past the end or when this is not a list.
    pub fn item(&self, index: usize) -> Option<&Json> {
        self.list_items()?.get(index)
    }

    /// The number of items; `None` when this is not a list.
    pub fn length(&self) -> Option<usize> {
        self.list_items().map(<[Json]>::len)
    }

    /// The items in order; `None` when this is not a list.
    pub fn items(&self) -> Option<core::slice::Iter<'_, Json>> {
        self.list_items().map(<[Json]>::iter)
    }

    /// The string; `None` when this is not one.
    pub fn as_text(&self) -> Option<&str> {
        match &self.0 {
            Node::Text(text) => Some(text),
            _ => None,
        }
    }

    /// The integer; `None` when this is not a whole number from 0 to `u64::MAX`.
    pub fn as_unsigned(&self) -> Option<u64> {
        match &self.0 {
            Node::Number(number) => number.as_u64(),
            _ => None,
        }
    }

    /// The integer; `None` when this is not a whole number in the range of `i64`.
    pub fn as_signed(&self) -> Option<i64> {
        match &self.0 {
            Node::Number(number) => number.as_i64(),
            _ => None,
        }
    }

    /// The boolean; `None` when this is not one.
    pub fn as_bool(&self) -> Option<bool> {
        match self.0 {
            Node::Bool(value) => Some(value),
            _ => None,
        }
    }

    /// Whether this is `null`.
    pub fn is_null(&self) -> bool {
        matches!(self.0, Node::Null)
    }

    /// The value as compact UTF-8 JSON, every string escaped.
    pub fn write(&self) -> Vec<u8> {
        serde_json::to_vec(&self.to_value()).expect("a value with string keys encodes")
    }

    fn list_items(&self) -> Option<&[Json]> {
        match &self.0 {
            Node::List(items) => Some(items),
            _ => None,
        }
    }

    fn from_value(value: Value) -> Json {
        Json(match value {
            Value::Null => Node::Null,
            Value::Bool(value) => Node::Bool(value),
            Value::Number(number) => Node::Number(number),
            Value::String(text) => Node::Text(text),
            Value::Array(items) => Node::List(items.into_iter().map(Json::from_value).collect()),
            Value::Object(fields) => Node::Object(
                fields
                    .into_iter()
                    .map(|(name, value)| (name, Json::from_value(value)))
                    .collect(),
            ),
        })
    }

    fn to_value(&self) -> Value {
        match &self.0 {
            Node::Null => Value::Null,
            Node::Bool(value) => Value::Bool(*value),
            Node::Number(number) => Value::Number(number.clone()),
            Node::Text(text) => Value::String(text.clone()),
            Node::List(items) => Value::Array(items.iter().map(Json::to_value).collect()),
            Node::Object(fields) => Value::Object(
                fields
                    .iter()
                    .map(|(name, value)| (name.clone(), value.to_value()))
                    .collect(),
            ),
        }
    }
}
