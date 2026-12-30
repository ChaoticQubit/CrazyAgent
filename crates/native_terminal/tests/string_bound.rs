//! How much the terminal parser holds of a string sequence its program never ends.

#[path = "../src/pane/bound.rs"]
mod bound;

use alacritty_terminal::vte::ansi::Handler;
use bound::{Bounded, STRING_BYTES_MAX};
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

struct Counted;

// SAFETY: every call goes to the system allocator unchanged; only sizes are counted.
unsafe impl GlobalAlloc for Counted {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let live = LIVE.fetch_add(layout.size(), Ordering::SeqCst) + layout.size();
        PEAK.fetch_max(live, Ordering::SeqCst);
        // SAFETY: the caller's layout is passed on.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, at: *mut u8, layout: Layout) {
        LIVE.fetch_sub(layout.size(), Ordering::SeqCst);
        // SAFETY: `at` came from `alloc` above with this layout.
        unsafe { System.dealloc(at, layout) }
    }
}

#[global_allocator]
static HEAP: Counted = Counted;

#[derive(Default)]
struct Drawn {
    last: String,
    count: usize,
    title: Option<usize>,
}

impl Handler for Drawn {
    fn input(&mut self, c: char) {
        if self.last.len() >= 16 {
            self.last.remove(0);
        }
        self.last.push(c);
        self.count += 1;
    }

    fn set_title(&mut self, title: Option<String>) {
        self.title = title.map(|title| title.len());
    }
}

fn fed(parser: &mut Bounded, drawn: &mut Drawn, bytes: usize, read: usize) {
    let chunk = vec![b'a'; read];
    for _ in 0..bytes.div_ceil(read) {
        parser.advance(drawn, &chunk);
    }
}

#[test]
fn a_string_that_never_ends_is_held_only_up_to_its_bound() {
    for (at, (open, end)) in [
        ("\x1b]0;", "\x07"),
        ("\x1bP", "\x1b\\"),
        ("\x1bX", "\x1b\\"),
        ("\x1b^", "\x1b\\"),
        ("\x1b_", "\x1b\\"),
        ("\x1b\n]52;c;", "\x07"),
        ("\x1b[?2026h\x1b]0;", "\x07"),
    ]
    .into_iter()
    .enumerate()
    {
        let fill = if at == 0 {
            64 << 20
        } else {
            4 * STRING_BYTES_MAX
        };
        let (mut parser, mut drawn) = (Bounded::default(), Drawn::default());
        let start = LIVE.load(Ordering::SeqCst);
        PEAK.store(start, Ordering::SeqCst);
        parser.advance(&mut drawn, open.as_bytes());
        fed(&mut parser, &mut drawn, fill, 1 << 16);
        let grew = PEAK.load(Ordering::SeqCst) - start;
        assert!(grew < 4 * STRING_BYTES_MAX, "{open:?} grew {grew}");
        parser.advance(&mut drawn, format!("{end}after").as_bytes());
        assert!(drawn.last.ends_with("after"), "{open:?} {:?}", drawn.last);
    }

    let (mut parser, mut drawn) = (Bounded::default(), Drawn::default());
    parser.advance(&mut drawn, b"\x1b]0;");
    fed(&mut parser, &mut drawn, STRING_BYTES_MAX + 4096, 7);
    assert!(drawn.count > 0, "small reads pass the bound too");

    let (mut parser, mut drawn) = (Bounded::default(), Drawn::default());
    for _ in 0..3 {
        parser.advance(&mut drawn, b"\x1b]0;");
        fed(&mut parser, &mut drawn, STRING_BYTES_MAX / 2, 1 << 16);
        parser.advance(&mut drawn, b"\x07");
        assert_eq!(drawn.title, Some(STRING_BYTES_MAX / 2));
        drawn.title = None;
    }
    assert_eq!(drawn.count, 0, "a long title is taken whole, never drawn");
    for open in ["\x1b[m", "\x1b(B", "\x1b]0;t\x07", "\x1bP\x18"] {
        let before = drawn.count;
        parser.advance(&mut drawn, open.as_bytes());
        fed(&mut parser, &mut drawn, 2 * STRING_BYTES_MAX, 1 << 16);
        assert_eq!(drawn.count - before, 2 * STRING_BYTES_MAX, "{open:?}");
    }
}
