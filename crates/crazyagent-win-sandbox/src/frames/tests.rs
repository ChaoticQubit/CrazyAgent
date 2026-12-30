use super::*;
use std::io;

/// Hands out its bytes `step` at a time, as a pipe may, then ends or fails.
struct Pipe {
    bytes: Vec<u8>,
    at: usize,
    step: usize,
    fails: bool,
}

impl Pipe {
    fn of(bytes: Vec<u8>, step: usize) -> Self {
        Self {
            bytes,
            at: 0,
            step,
            fails: false,
        }
    }
}

impl Read for Pipe {
    fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
        let left = &self.bytes[self.at..];
        if left.is_empty() && self.fails {
            return Err(io::Error::other("the pipe failed"));
        }
        let count = left.len().min(into.len()).min(self.step);
        into[..count].copy_from_slice(&left[..count]);
        self.at += count;
        Ok(count)
    }
}

fn read(bytes: &[u8]) -> Result<Option<Frame>, &'static str> {
    next(&mut &bytes[..])
}

fn size(cols: u16, rows: u16) -> Size {
    Size::new(cols, rows).unwrap()
}

#[test]
fn typed_bytes_and_sizes_arrive_whole_and_in_order_however_the_pipe_splits_them() {
    let long: Vec<u8> = (0..INPUT_BYTES_MAX).map(|at| at as u8).collect();
    let said = [
        Frame::Input(b"k".to_vec()),
        Frame::Resize(size(100, 40)),
        Frame::Input(long.clone()),
        Frame::Resize(size(1, CELLS_MAX)),
        Frame::Input(b"s\x04\x00i\x01\x00".to_vec()),
    ];
    let mut bytes = Vec::new();
    for frame in &said {
        bytes.extend(match frame {
            Frame::Input(typed) => input(typed).unwrap(),
            Frame::Resize(size) => resize(*size),
        });
    }
    for step in [1, 2, 3, 5, 4096, usize::MAX] {
        let mut pipe = Pipe::of(bytes.clone(), step);
        for frame in &said {
            assert_eq!(next(&mut pipe).as_ref(), Ok(&Some(frame.clone())), "{step}");
        }
        assert_eq!(next(&mut pipe), Ok(None), "{step}");
        assert_eq!(next(&mut pipe), Ok(None), "{step}");
    }
}

#[test]
fn the_frames_are_these_bytes() {
    assert_eq!(input(b"hi").unwrap(), b"i\x02\x00hi");
    assert_eq!(resize(size(0x0102, 0x0304)), b"s\x04\x00\x02\x01\x04\x03");
}

#[test]
fn a_frame_cut_at_any_place_is_broken_and_an_end_between_frames_is_not() {
    for whole in [input(b"hello").unwrap(), resize(size(80, 25))] {
        assert_eq!(read(&[]), Ok(None));
        for end in 1..whole.len() {
            assert_eq!(read(&whole[..end]), Err(CUT_SHORT), "{end} of {whole:?}");
        }
        assert!(matches!(read(&whole), Ok(Some(_))));
    }
}

#[test]
fn every_kind_but_the_two_is_broken() {
    for kind in (0..=u8::MAX).filter(|kind| ![INPUT, RESIZE].contains(kind)) {
        assert_eq!(read(&[kind, 1, 0, 0]), Err(UNKNOWN_KIND), "{kind}");
    }
}

#[test]
fn a_length_out_of_bounds_is_broken_before_any_of_the_body_is_read() {
    for length in 0..=u16::MAX {
        let [low, high] = length.to_le_bytes();
        let typed = (1..=INPUT_BYTES_MAX).contains(&usize::from(length));
        let sized = usize::from(length) == SIZE_BYTES;
        for (kind, fits) in [(INPUT, typed), (RESIZE, sized)] {
            let mut pipe = Pipe::of(vec![kind, low, high, 7], usize::MAX);
            let told = next(&mut pipe);
            if fits && length == 1 {
                assert_eq!(told, Ok(Some(Frame::Input(vec![7]))));
            } else if fits {
                assert_eq!(told, Err(CUT_SHORT), "{kind} {length}");
            } else {
                assert_eq!(told, Err(WRONG_LENGTH), "{kind} {length}");
                assert_eq!(pipe.at, HEAD_BYTES, "{kind} {length}");
            }
        }
    }
}

#[test]
fn a_size_out_of_bounds_is_broken_in_a_frame_and_in_words() {
    for (cols, rows) in [
        (0, 25),
        (80, 0),
        (1001, 25),
        (80, 1001),
        (u16::MAX, u16::MAX),
    ] {
        let [a, b] = u16::to_le_bytes(cols);
        let [c, d] = u16::to_le_bytes(rows);
        assert_eq!(read(&[RESIZE, 4, 0, a, b, c, d]), Err(WRONG_SIZE));
        assert_eq!(Size::new(cols, rows), Err(WRONG_SIZE));
        assert_eq!(Size::parse(&format!("{cols}x{rows}")), Err(WRONG_SIZE));
    }
    for text in [
        "",
        "x",
        "80",
        "80x",
        "x25",
        "80x25x1",
        "+80x25",
        "080x25",
        "80 x25",
        "80X25",
        "-1x25",
        "80x65561",
        "8\u{660}x25",
    ] {
        assert_eq!(Size::parse(text), Err(WRONG_SIZE), "{text:?}");
    }
    for (cols, rows) in [(1, 1), (80, 25), (CELLS_MAX, CELLS_MAX)] {
        let size = size(cols, rows);
        assert_eq!((size.cols(), size.rows()), (cols, rows));
        assert_eq!(Size::parse(&size.to_string()), Ok(size));
    }
}

#[test]
fn a_host_cannot_frame_more_than_the_helper_takes() {
    assert_eq!(input(&[]), Err(WRONG_LENGTH));
    assert_eq!(input(&vec![0; INPUT_BYTES_MAX + 1]), Err(WRONG_LENGTH));
    assert!(input(&vec![0; INPUT_BYTES_MAX]).is_ok());
}

#[test]
fn a_failed_read_is_never_a_clean_end() {
    for given in [&b""[..], b"i", b"i\x02\x00h"] {
        let mut pipe = Pipe::of(given.to_vec(), usize::MAX);
        pipe.fails = true;
        assert_eq!(next(&mut pipe), Err(UNREADABLE), "{given:?}");
    }
}
