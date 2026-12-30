use alacritty_terminal::vte::ansi::{Handler, Processor};

/// The most bytes of one string sequence a parser is given before the string is dropped.
pub const STRING_BYTES_MAX: usize = 4 << 20;

const ESC: u8 = 0x1b;

/// Where the output stands, as far as the length of a string sequence asks.
#[derive(Clone, Copy, Default)]
enum At {
    #[default]
    Text,
    Escape,
    /// Inside OSC, DCS, SOS, PM or APC, with the bytes it holds so far. Only an OSC ends
    /// with a bell.
    String {
        bell: bool,
        held: usize,
    },
}

impl At {
    /// Reads on. Input: the next bytes. Output: where the first byte is that takes a string
    /// past its bound, the state then being at the bytes before it, or none.
    fn past(&mut self, bytes: &[u8]) -> Option<usize> {
        for (at, &byte) in bytes.iter().enumerate() {
            *self = match (*self, byte) {
                (_, ESC) => At::Escape,
                (At::Text, _) | (_, 0x18 | 0x1a) => At::Text,
                (At::Escape, b']') => At::String {
                    bell: true,
                    held: 0,
                },
                (At::Escape, b'P' | b'X' | b'^' | b'_') => At::String {
                    bell: false,
                    held: 0,
                },
                (At::Escape, 0x00..=0x1f | 0x7f..) => At::Escape,
                (At::Escape, _) => At::Text,
                (At::String { bell: true, .. }, 0x07) => At::Text,
                (
                    At::String {
                        held: STRING_BYTES_MAX,
                        ..
                    },
                    _,
                ) => return Some(at),
                (At::String { bell, held }, _) => At::String {
                    bell,
                    held: held + 1,
                },
            };
        }
        None
    }
}

/// A terminal output parser that holds a bounded part of any one string sequence. A longer
/// one is forgotten and what follows is read afresh. The 8-bit forms start no string here,
/// as the parser takes none of them.
#[derive(Default)]
pub struct Bounded {
    parser: Processor,
    at: At,
}

impl Bounded {
    /// Feeds output to the handler. Inputs: the handler and the bytes, cut anywhere.
    pub fn advance<H: Handler>(&mut self, handler: &mut H, mut bytes: &[u8]) {
        while let Some(past) = self.at.past(bytes) {
            let (held, rest) = bytes.split_at(past);
            self.parser.advance(handler, held);
            if self.parser.sync_bytes_count() > 0 {
                self.parser.stop_sync(handler);
            }
            *self = Bounded::default();
            bytes = rest;
        }
        self.parser.advance(handler, bytes);
    }
}
