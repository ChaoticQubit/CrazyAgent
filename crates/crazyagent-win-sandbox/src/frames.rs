//! What the host may say to the boundary helper while a contained program runs on a terminal:
//! typed bytes and a new size, one frame after another on the helper's standard input. Nothing
//! travels the other way as a frame: the helper's output is only what the terminal draws, so
//! nothing a contained program prints is ever read as one.

use std::fmt;
use std::io::{ErrorKind, Read};

/// The first byte of a frame of typed bytes.
pub const INPUT: u8 = b'i';
/// The first byte of a frame with a new size.
pub const RESIZE: u8 = b's';
/// The bytes before a frame's body: its kind and the body's length, low byte first.
pub const HEAD_BYTES: usize = 3;
/// The most typed bytes one frame carries.
pub const INPUT_BYTES_MAX: usize = 16 * 1024;
/// The bytes of a size: columns, then rows, low byte first each.
pub const SIZE_BYTES: usize = 4;
/// The most columns or rows of a terminal.
pub const CELLS_MAX: u16 = 1000;

/// A frame of a kind the helper does not know.
pub const UNKNOWN_KIND: &str = "the host sent a terminal frame of an unknown kind";
/// A frame with no body, a body over its bound, or a size that is not four bytes long.
pub const WRONG_LENGTH: &str = "the host sent a terminal frame of a wrong length";
/// A size of no columns or rows, or of more than [`CELLS_MAX`].
pub const WRONG_SIZE: &str = "a terminal has 1 to 1000 columns and 1 to 1000 rows";
/// The input ended inside a frame.
pub const CUT_SHORT: &str = "the host's terminal frame was cut short";
/// Windows failed the read.
pub const UNREADABLE: &str = "the host's terminal frames could not be read";

const _: () = assert!(INPUT_BYTES_MAX <= u16::MAX as usize);
const _: () = assert!(CELLS_MAX <= i16::MAX as u16);

/// A terminal's size in character cells, 1 to [`CELLS_MAX`] each way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Size {
    cols: u16,
    rows: u16,
}

impl Size {
    /// The size, or [`WRONG_SIZE`]. Inputs: the columns and the rows.
    pub fn new(cols: u16, rows: u16) -> Result<Self, &'static str> {
        let fits = |cells: u16| (1..=CELLS_MAX).contains(&cells);
        if !fits(cols) || !fits(rows) {
            return Err(WRONG_SIZE);
        }
        Ok(Self { cols, rows })
    }

    pub fn cols(self) -> u16 {
        self.cols
    }

    pub fn rows(self) -> u16 {
        self.rows
    }

    /// Reads a size as it is displayed, such as `80x25`: two plain numbers with no sign, space
    /// or leading zero. Input: the text. Output: the size, or [`WRONG_SIZE`].
    pub fn parse(text: &str) -> Result<Self, &'static str> {
        let cells = |text: &str| {
            text.parse::<u16>()
                .ok()
                .filter(|cells| cells.to_string() == text)
                .ok_or(WRONG_SIZE)
        };
        let (cols, rows) = text.split_once('x').ok_or(WRONG_SIZE)?;
        Self::new(cells(cols)?, cells(rows)?)
    }
}

impl fmt::Display for Size {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}x{}", self.cols, self.rows)
    }
}

/// One thing the host said.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Frame {
    /// 1 to [`INPUT_BYTES_MAX`] bytes for the terminal's input.
    Input(Vec<u8>),
    Resize(Size),
}

/// The frame that carries typed bytes. Input: 1 to [`INPUT_BYTES_MAX`] bytes. Output: the
/// frame, or [`WRONG_LENGTH`].
pub fn input(typed: &[u8]) -> Result<Vec<u8>, &'static str> {
    if typed.is_empty() || typed.len() > INPUT_BYTES_MAX {
        return Err(WRONG_LENGTH);
    }
    Ok(framed(INPUT, typed))
}

/// The frame that carries a new size. Input: the size. Output: the frame.
pub fn resize(size: Size) -> Vec<u8> {
    let [a, b] = size.cols.to_le_bytes();
    let [c, d] = size.rows.to_le_bytes();
    framed(RESIZE, &[a, b, c, d])
}

fn framed(kind: u8, body: &[u8]) -> Vec<u8> {
    let length = u16::try_from(body.len()).expect("every frame's bound fits its length");
    let [low, high] = length.to_le_bytes();
    let mut frame = vec![kind, low, high];
    frame.extend_from_slice(body);
    assert_eq!(frame.len(), HEAD_BYTES + body.len());
    frame
}

/// Reads and judges the next frame. The kind and length are judged before any of the body is
/// read, and no more than one frame is ever held. Input: the host's side of the pipe. Output:
/// the frame, none when the input ended between two frames, or why the frame is broken, after
/// which nothing more may be read.
pub fn next(from: &mut impl Read) -> Result<Option<Frame>, &'static str> {
    let mut head = [0u8; HEAD_BYTES];
    match filled(from, &mut head)? {
        0 => return Ok(None),
        HEAD_BYTES => {}
        _ => return Err(CUT_SHORT),
    }
    let [kind, low, high] = head;
    let length = usize::from(u16::from_le_bytes([low, high]));
    let bounds = match kind {
        INPUT => 1..=INPUT_BYTES_MAX,
        RESIZE => SIZE_BYTES..=SIZE_BYTES,
        _ => return Err(UNKNOWN_KIND),
    };
    if !bounds.contains(&length) {
        return Err(WRONG_LENGTH);
    }
    let mut body = vec![0u8; length];
    if filled(from, &mut body)? != length {
        return Err(CUT_SHORT);
    }
    if kind == INPUT {
        return Ok(Some(Frame::Input(body)));
    }
    let cells = |at: usize| u16::from_le_bytes([body[at], body[at + 1]]);
    Ok(Some(Frame::Resize(Size::new(cells(0), cells(2))?)))
}

/// Reads until `into` is full or the input ends. Output: the bytes read, or [`UNREADABLE`].
fn filled(from: &mut impl Read, into: &mut [u8]) -> Result<usize, &'static str> {
    let mut at = 0;
    while at < into.len() {
        match from.read(&mut into[at..]) {
            Ok(0) => break,
            Ok(count) => at += count,
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(_) => return Err(UNREADABLE),
        }
        assert!(at <= into.len());
    }
    Ok(at)
}

#[cfg(test)]
mod tests;
