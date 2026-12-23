use alloc::string::String;
use alloc::vec::Vec;
use sdk::Refusal;

use crate::page::{record_invalid, take};

/// The layout of every record this module reads and writes.
const VERSION: u8 = 1;

/// Writes a record field by field, after its version byte.
pub(crate) struct Writer(Vec<u8>);

impl Writer {
    /// An empty record holding only its version byte.
    pub(crate) fn new() -> Self {
        Self(alloc::vec![VERSION])
    }

    /// Appends one byte.
    pub(crate) fn byte(&mut self, value: u8) {
        self.0.push(value);
    }

    /// Appends a `u64`, little endian.
    pub(crate) fn number(&mut self, value: u64) {
        self.0.extend_from_slice(&value.to_le_bytes());
    }

    /// Appends a text with its `u16` LE length. Input: a text its caller has bounded.
    pub(crate) fn text(&mut self, value: &str) {
        let length = u16::try_from(value.len()).expect("a bounded text fits a u16 length");
        self.0.extend_from_slice(&length.to_le_bytes());
        self.0.extend_from_slice(value.as_bytes());
    }

    /// Appends a list of texts with its `u8` count. Input: a list its caller has bounded.
    pub(crate) fn texts(&mut self, values: &[String]) {
        self.byte(u8::try_from(values.len()).expect("a bounded list fits a u8 count"));
        for value in values {
            self.text(value);
        }
    }

    /// The finished bytes.
    pub(crate) fn finish(self) -> Vec<u8> {
        self.0
    }
}

/// Reads a record field by field, in the order it was written. Every read answers
/// `projects_record_invalid` when the bytes end early or are not what the field holds.
pub(crate) struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    /// A reader past the version byte. Output: the reader, or the refusal for another
    /// version.
    pub(crate) fn new(bytes: &'a [u8]) -> Result<Self, Refusal> {
        match bytes.split_first() {
            Some((&VERSION, rest)) => Ok(Self(rest)),
            _ => Err(record_invalid()),
        }
    }

    /// Reads the next `length` bytes.
    fn bytes(&mut self, length: usize) -> Result<&'a [u8], Refusal> {
        let (front, rest) = take(self.0, length)?;
        self.0 = rest;
        Ok(front)
    }

    /// Reads one byte.
    pub(crate) fn byte(&mut self) -> Result<u8, Refusal> {
        Ok(self.bytes(1)?[0])
    }

    /// Reads a `u64`, little endian.
    pub(crate) fn number(&mut self) -> Result<u64, Refusal> {
        let bytes = self.bytes(8)?.try_into().map_err(|_| record_invalid())?;
        Ok(u64::from_le_bytes(bytes))
    }

    /// Reads a text written by `Writer::text`.
    pub(crate) fn text(&mut self) -> Result<String, Refusal> {
        let length = self.bytes(2)?;
        let length = usize::from(u16::from_le_bytes([length[0], length[1]]));
        core::str::from_utf8(self.bytes(length)?)
            .map(String::from)
            .map_err(|_| record_invalid())
    }

    /// Reads a list written by `Writer::texts`.
    pub(crate) fn texts(&mut self) -> Result<Vec<String>, Refusal> {
        let count = self.byte()?;
        (0..count).map(|_| self.text()).collect()
    }

    /// Ends the read. Output: the refusal when bytes are left over.
    pub(crate) fn end(self) -> Result<(), Refusal> {
        if self.0.is_empty() {
            Ok(())
        } else {
            Err(record_invalid())
        }
    }
}
