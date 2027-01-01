use std::collections::VecDeque;

/// The newest bytes of one pipe, of which the first sits at absolute position `start`, and
/// whether the pipe was read to its end.
#[derive(Default)]
pub(super) struct Ring {
    pub(super) bytes: VecDeque<u8>,
    pub(super) start: u64,
    pub(super) ended: bool,
}

impl Ring {
    /// Adds bytes, dropping the oldest past a bound. Inputs: the bytes and the bound.
    pub(super) fn keep(&mut self, chunk: &[u8], most: usize) {
        self.bytes.extend(chunk);
        let over = self.bytes.len().saturating_sub(most);
        self.bytes.drain(..over);
        self.start += over as u64;
        assert!(self.bytes.len() <= most);
    }

    /// The bytes still kept, oldest first.
    pub(super) fn held(&self) -> Vec<u8> {
        self.bytes.iter().copied().collect()
    }
}
