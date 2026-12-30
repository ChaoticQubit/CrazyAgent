//! The first thing a terminal's console may say: where is the cursor? A console asked to take
//! over its caller's cursor draws nothing until it is told.

use std::borrow::Cow;

/// The console's question.
pub const QUESTION: &[u8] = b"\x1b[6n";
/// The answer: the top left cell, where an empty screen starts.
pub const ANSWER: &[u8] = b"\x1b[1;1R";

/// Watches the start of a console's output for its own cursor question. Only the very first
/// bytes count: a later question comes from a program, and whoever shows the screen answers it.
#[derive(Debug, Default)]
pub struct Opening {
    matched: usize,
    over: bool,
}

impl Opening {
    /// Takes the next piece of output. Output: what of it to show, without the question, and
    /// whether to answer now, which happens at most once.
    pub fn pass<'a>(&mut self, piece: &'a [u8]) -> (Cow<'a, [u8]>, bool) {
        if self.over {
            return (Cow::Borrowed(piece), false);
        }
        let before = self.matched;
        let more = QUESTION[before..]
            .iter()
            .zip(piece)
            .take_while(|(asked, shown)| asked == shown)
            .count();
        self.matched += more;
        assert!(self.matched <= QUESTION.len());
        if self.matched == QUESTION.len() {
            self.over = true;
            return (Cow::Borrowed(&piece[more..]), true);
        }
        if more == piece.len() {
            return (Cow::Borrowed(&[]), false);
        }
        self.over = true;
        (Cow::Owned([&QUESTION[..before], piece].concat()), false)
    }

    /// Whether the output is past its start, so no question will be answered any more.
    pub fn over(&self) -> bool {
        self.over
    }

    /// What was held back as a possible question when the output ended. Output: the bytes to
    /// show, usually none.
    pub fn held(&self) -> &'static [u8] {
        if self.over {
            &[]
        } else {
            &QUESTION[..self.matched]
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The shown bytes and the answers given when `output` arrives in pieces of `step`.
    fn shown(output: &[u8], step: usize) -> (Vec<u8>, usize) {
        let (mut opening, mut shown, mut answers) = (Opening::default(), Vec::new(), 0);
        for piece in output.chunks(step) {
            let (show, answer) = opening.pass(piece);
            shown.extend_from_slice(&show);
            answers += usize::from(answer);
            assert!(!answer || opening.over());
        }
        shown.extend_from_slice(opening.held());
        (shown, answers)
    }

    #[test]
    fn the_consoles_first_question_is_answered_once_and_not_shown() {
        for step in 1..12 {
            assert_eq!(shown(b"\x1b[6n", step), (vec![], 1), "{step}");
            let (rest, answers) = shown(b"\x1b[6nab\x1b[6nc", step);
            assert_eq!(rest, b"ab\x1b[6nc", "{step}");
            assert_eq!(answers, 1, "{step}");
        }
    }

    #[test]
    fn output_that_starts_otherwise_is_shown_unchanged_and_never_answered() {
        for output in [
            &b""[..],
            b"a",
            b"a\x1b[6n",
            b"\x1b",
            b"\x1b[",
            b"\x1b[6",
            b"\x1b[2J\x1b[6n",
            b"\x1b\x1b[6n",
            b"\x1b[66n",
            b"\x1b[?25h",
        ] {
            for step in 1..12 {
                assert_eq!(
                    shown(output, step),
                    (output.to_vec(), 0),
                    "{output:?} {step}"
                );
            }
        }
    }
}
