use crate::engine::EngineError;

/// The engine error of a code. Input: the code. Output: the error.
pub(crate) fn failure(code: &str) -> EngineError {
    EngineError(code.into())
}

/// Whether a text is a 64-character lowercase hex id. Input: the text. Output: the answer.
pub(crate) fn is_hex_id(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// A fresh 64-character lowercase hex id from 32 random bytes. Output: the id, or
/// `owner_entropy_unavailable` or `owner_identity_encoding`.
pub(crate) fn random_id() -> Result<String, EngineError> {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes).map_err(|_| failure("owner_entropy_unavailable"))?;
    use std::fmt::Write;
    let mut id = String::with_capacity(64);
    for byte in bytes {
        write!(&mut id, "{byte:02x}").map_err(|_| failure("owner_identity_encoding"))?;
    }
    assert!(is_hex_id(&id));
    Ok(id)
}
