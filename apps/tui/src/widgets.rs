use super::keys::Key;
use super::theme::Theme;
use ratatui::text::{Line, Span};

/// An editable text, one line or several, held to a number of characters.
/// Input: built with `TextField::new` and edited with `key`. Output: the text and
/// the cursor; debug output shows only the number of characters.
pub struct TextField {
    value: String,
    cursor: usize,
    pub multiline: bool,
    pub max_chars: usize,
}

impl std::fmt::Debug for TextField {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(out, "TextField {{ chars: {}, .. }}", self.len())
    }
}

impl TextField {
    /// An empty single-line field.
    /// Input: the most characters it holds, above zero. Output: the field.
    pub fn new(max_chars: usize) -> Self {
        assert!(max_chars > 0);
        Self {
            max_chars,
            multiline: false,
            cursor: 0,
            value: String::new(),
        }
    }

    /// Lets the field hold several lines.
    /// Input: none. Output: the field.
    pub fn multiline(mut self) -> Self {
        self.multiline = true;
        self
    }

    /// Where typing goes. Output: the number of characters before it.
    pub fn cursor(&self) -> usize {
        self.cursor
    }

    /// What is typed. Output: the text.
    pub fn value(&self) -> &str {
        &self.value
    }

    /// Puts a new text in the field, as far as the field takes it.
    /// Input: the text. Output: none; the cursor follows it.
    pub fn set(&mut self, text: &str) {
        self.clear();
        self.insert(text);
    }

    /// Empties the field.
    /// Input: none. Output: none.
    pub fn clear(&mut self) {
        self.cursor = 0;
        self.value.clear();
    }

    /// Edits or moves by one key.
    /// Input: the key. Output: true when the field took it; a key that leaves the
    /// field is not taken.
    pub fn key(&mut self, key: &Key) -> bool {
        let taken = match self.destination(key) {
            Some(position) => {
                self.cursor = position;
                true
            }
            None => self.edit(key),
        };
        assert!(self.cursor <= self.len());
        taken
    }

    /// Where a key that only moves puts the cursor.
    fn destination(&self, key: &Key) -> Option<usize> {
        let end = self.len();
        Some(match key {
            Key::Home | Key::Ctrl('a') => 0,
            Key::End | Key::Ctrl('e') => end,
            Key::Left => self.cursor.saturating_sub(1),
            Key::Right => end.min(self.cursor + 1),
            _ => return None,
        })
    }

    fn edit(&mut self, key: &Key) -> bool {
        let here = self.cursor;
        match key {
            Key::Char(character) => self.put(*character),
            Key::Paste(text) => self.insert(text),
            Key::Ctrl('j') if self.multiline => self.put('\n'),
            Key::Backspace => self.remove(here.saturating_sub(1), here),
            Key::Delete => self.remove(here, here + 1),
            Key::Ctrl('w') => self.remove(self.word_start(), here),
            Key::Ctrl('u') => self.clear(),
            _ => return false,
        }
        true
    }

    fn len(&self) -> usize {
        self.value.chars().count()
    }

    fn byte_at(&self, position: usize) -> usize {
        match self.value.char_indices().nth(position) {
            Some((byte, _)) => byte,
            None => self.value.len(),
        }
    }

    fn insert(&mut self, text: &str) {
        text.chars().for_each(|character| self.put(character));
    }

    fn put(&mut self, character: char) {
        let welcome = match character {
            '\n' => self.multiline,
            other => !other.is_control(),
        };
        if welcome && self.len() < self.max_chars {
            self.value.insert(self.byte_at(self.cursor), character);
            self.cursor += 1;
        }
    }

    fn word_start(&self) -> usize {
        let before = &self.value[..self.byte_at(self.cursor)];
        match before.trim_end_matches(' ').rfind([' ', '\n']) {
            Some(gap) => before[..=gap].chars().count(),
            None => 0,
        }
    }

    /// Takes out the characters between two positions and leaves the cursor at the first.
    /// Inputs: both positions, in characters. Output: none.
    fn remove(&mut self, from: usize, to: usize) {
        self.cut(self.byte_at(from), self.byte_at(to));
        self.cursor = from;
    }

    /// Removes the text between two byte offsets on character boundaries, zeroing the bytes
    /// the removal leaves past the new end, so no removed or moved byte stays in the buffer.
    /// Inputs: the start and end offsets. Output: none; the buffer keeps its capacity.
    fn cut(&mut self, from: usize, to: usize) {
        assert!(from <= to && to <= self.value.len());
        let capacity = self.value.capacity();
        let mut bytes = std::mem::take(&mut self.value).into_bytes();
        let before = bytes.len();
        bytes.drain(from..to);
        let after = bytes.len();
        bytes.resize(before, 0);
        kernel_security::secret::wipe(&mut bytes[after..]);
        bytes.truncate(after);
        self.value = String::from_utf8(bytes).expect("a cut on character boundaries is UTF-8");
        assert_eq!(self.value.capacity(), capacity);
    }
}

/// Zeroes a secret text over its whole allocation, the bytes past its length included,
/// and leaves it empty. Input: the text. Output: none.
pub fn wipe(text: &mut String) {
    let mut bytes = std::mem::take(text).into_bytes();
    kernel_security::secret::wipe_owned(&mut bytes);
}

/// Draws buttons in a row, the focused one with a mark inside its brackets.
/// Inputs: the labels, the focused one if any and the theme. Output: one line.
pub fn buttons(labels: &[&str], focused: Option<usize>, theme: &Theme) -> Line<'static> {
    let mut drawn = Line::default();
    for (position, label) in labels.iter().enumerate() {
        if position > 0 {
            drawn.push_span(Span::raw("   "));
        }
        drawn.push_span(match focused == Some(position) {
            true => Span::styled(format!("[> {label} ]"), theme.selection),
            false => Span::raw(format!("[ {label} ]")),
        });
    }
    drawn
}

/// One choice of several.
/// Inputs: whether it is chosen and its label. Output: the text.
pub fn radio(on: bool, label: &str) -> String {
    let mark = if on { "(*)" } else { "( )" };
    [mark, " ", label].concat()
}

/// One box to tick.
/// Inputs: whether it is ticked and its label. Output: the text.
pub fn checkbox(on: bool, label: &str) -> String {
    let mark = if on { "[x]" } else { "[ ]" };
    [mark, " ", label].concat()
}

#[cfg(test)]
mod tests;
