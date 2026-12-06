use crate::{ParseError, SOURCE_BYTES_MAX, WORDS_BYTES_MAX};

/// The kinds of token the grammar has: a word (name, keyword or scalar, dots kept inside),
/// a quoted text (its token text without the quotes), the seven punctuation marks, the
/// arrow, and the end of the source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Word,
    Text,
    OpenBrace,
    CloseBrace,
    OpenParen,
    CloseParen,
    OpenAngle,
    CloseAngle,
    Comma,
    Colon,
    Arrow,
    End,
}

/// One token: its kind, its text in the source and the 1-based line and byte column it
/// starts at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Token<'s> {
    pub(crate) kind: Kind,
    pub(crate) text: &'s str,
    pub(crate) line: u32,
    pub(crate) column: u32,
}

impl Token<'_> {
    /// The refusal of this token. Input: the refusal code. Output: the refusal at its position.
    pub(crate) fn refuse(&self, code: &'static str) -> ParseError {
        ParseError {
            line: self.line,
            column: self.column,
            code,
        }
    }
}

/// Splits a source into tokens, ending with one `End` token. Only ASCII words, quoted texts,
/// the punctuation of the grammar and whitespace are accepted. Input: the source.
/// Output: the tokens, `cap_source_too_large`, `cap_unexpected_token` or a text refusal
/// ([`quoted`]).
pub(crate) fn lex(source: &str) -> Result<Vec<Token<'_>>, ParseError> {
    if source.len() > SOURCE_BYTES_MAX {
        return Err(ParseError {
            line: 1,
            column: 1,
            code: "cap_source_too_large",
        });
    }
    let bytes = source.as_bytes();
    let mut tokens = Vec::new();
    let (mut index, mut line, mut column) = (0usize, 1u32, 1u32);
    while index < bytes.len() {
        let start = index;
        let byte = bytes[index];
        let kind = match byte {
            b'\n' => {
                index += 1;
                line += 1;
                column = 1;
                continue;
            }
            b' ' | b'\t' | b'\r' => {
                index += 1;
                column += 1;
                continue;
            }
            b'{' => Kind::OpenBrace,
            b'}' => Kind::CloseBrace,
            b'(' => Kind::OpenParen,
            b')' => Kind::CloseParen,
            b'<' => Kind::OpenAngle,
            b'>' => Kind::CloseAngle,
            b',' => Kind::Comma,
            b':' => Kind::Colon,
            b'"' => {
                let len = quoted(bytes, index).map_err(|code| ParseError { line, column, code })?;
                tokens.push(Token {
                    kind: Kind::Text,
                    text: &source[index + 1..index + 1 + len],
                    line,
                    column,
                });
                index += len + 2;
                column += u32::try_from(len + 2).expect("a text fits the source bound");
                continue;
            }
            b'-' if bytes.get(index + 1) == Some(&b'>') => {
                index += 1;
                Kind::Arrow
            }
            b'a'..=b'z' | b'A'..=b'Z' => {
                while index + 1 < bytes.len() && is_word_byte(bytes[index + 1]) {
                    index += 1;
                }
                Kind::Word
            }
            _ => {
                return Err(ParseError {
                    line,
                    column,
                    code: "cap_unexpected_token",
                });
            }
        };
        index += 1;
        tokens.push(Token {
            kind,
            text: &source[start..index],
            line,
            column,
        });
        column += u32::try_from(index - start).expect("a token fits the source bound");
    }
    tokens.push(Token {
        kind: Kind::End,
        text: "",
        line,
        column,
    });
    assert!(tokens.len() <= source.len() + 1);
    Ok(tokens)
}

/// Measures the quoted text that opens at `open`: the bytes up to the closing quote on the
/// same line, none of them a backslash or a control character, at least one and at most
/// `WORDS_BYTES_MAX`. Inputs: the source bytes and the opening quote's index. Output: the
/// text's length, or `cap_unterminated_text`, `cap_empty_text` or `cap_text_too_long`.
fn quoted(bytes: &[u8], open: usize) -> Result<usize, &'static str> {
    assert_eq!(bytes[open], b'"');
    let start = open + 1;
    let len = bytes[start..]
        .iter()
        .position(|&byte| byte == b'"' || byte == b'\\' || byte < 0x20 || byte == 0x7F)
        .filter(|&at| bytes[start + at] == b'"')
        .ok_or("cap_unterminated_text")?;
    if len == 0 {
        return Err("cap_empty_text");
    }
    if len > WORDS_BYTES_MAX {
        return Err("cap_text_too_long");
    }
    Ok(len)
}

/// Whether a byte may continue a word: ASCII letters, digits, `_` and `.`.
/// Input: the byte. Output: true when it continues a word.
fn is_word_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'.'
}
