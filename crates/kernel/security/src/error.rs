use std::fmt;

/// A credential store failure as a stable snake_case code; it never carries secret text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoreError(pub String);

impl StoreError {
    /// Builds the error from its stable code. Input: the snake_case code. Output: the error.
    pub fn code(code: &str) -> Self {
        Self(code.to_owned())
    }

    /// The code as an owned string, cloned straight from the field rather than through the
    /// `Display` formatter. Input: the error. Output: the same text `Display` writes.
    #[allow(clippy::inherent_to_string_shadow_display)]
    #[inline]
    pub fn to_string(&self) -> String {
        self.0.clone()
    }

    /// The stable code borrowed from the error, for callers that need the text, not a copy.
    /// Input: the error. Output: the code as a `&str`.
    #[inline]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for StoreError {
    #[inline]
    fn fmt(&self, output: &mut fmt::Formatter<'_>) -> fmt::Result {
        output.write_str(&self.0)
    }
}
