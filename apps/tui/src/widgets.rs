use super::keys::Key;
use super::theme::Theme;
use ratatui::text::{Line, Span};

/// An editable text, one line or several.
/// Input: built with `TextField::new` and edited with `key`. Output: the text and
/// the cursor; debug output shows only the number of characters.
pub struct TextField {
    value: String,
    cursor: usize,
    pub multiline: bool,
    pub max_chars: usize,
}

impl std::fmt::Debug for TextField {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("TextField")
            .field("chars", &self.value.chars().count())
            .finish_non_exhaustive()
    }
}

/// Zeroes a secret text over its whole allocation, the bytes past its length included,
/// and leaves it empty. Input: the text. Output: none.
pub fn wipe(text: &mut String) {
    let mut bytes = std::mem::take(text).into_bytes();
    kernel_security::secret::wipe_owned(&mut bytes);
}

impl TextField {
    /// A single-line field.
    /// Input: maximum characters. Output: an empty field.
    pub fn new(max_chars: usize) -> Self {
        assert!(max_chars > 0);
        Self {
            value: String::new(),
            cursor: 0,
            multiline: false,
            max_chars,
        }
    }

    /// Lets Ctrl-J add lines.
    /// Input: none. Output: the field.
    pub fn multiline(mut self) -> Self {
        self.multiline = true;
        self
    }

    /// The text cursor. Output: the number of characters before it.
    pub fn cursor(&self) -> usize {
        self.cursor
    }

    /// The typed text. Output: the text.
    pub fn value(&self) -> &str {
        &self.value
    }

    fn len(&self) -> usize {
        self.value.chars().count()
    }

    /// Replaces the text, as when a form is prefilled.
    /// Input: the text. Output: none; the cursor moves to the end.
    pub fn set(&mut self, text: &str) {
        self.clear();
        self.insert(text);
    }

    /// Clears the text.
    /// Input: none. Output: none.
    pub fn clear(&mut self) {
        self.value.clear();
        self.cursor = 0;
    }

    fn byte_at(&self, cursor: usize) -> usize {
        self.value
            .char_indices()
            .nth(cursor)
            .map_or(self.value.len(), |(index, _)| index)
    }

    fn insert(&mut self, text: &str) {
        for character in text.chars() {
            self.insert_char(character);
        }
    }

    fn insert_char(&mut self, character: char) {
        let accepted = match character {
            '\n' => self.multiline,
            '\r' | '\t' => false,
            other => !other.is_control(),
        };
        if !accepted || self.len() >= self.max_chars {
            return;
        }
        let at = self.byte_at(self.cursor);
        self.value.insert(at, character);
        self.cursor += 1;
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

    /// Applies one editing key.
    /// Input: the key. Output: true when the field used it; Enter, Tab, Esc and
    /// arrows that leave the field return false.
    pub fn key(&mut self, key: &Key) -> bool {
        let count = self.len();
        match key {
            Key::Char(character) => self.insert_char(*character),
            Key::Paste(text) => self.insert(text),
            Key::Ctrl('j') if self.multiline => self.insert("\n"),
            Key::Backspace if self.cursor > 0 => {
                self.cursor -= 1;
                self.cut(self.byte_at(self.cursor), self.byte_at(self.cursor + 1));
            }
            Key::Backspace => {}
            Key::Delete if self.cursor < count => {
                self.cut(self.byte_at(self.cursor), self.byte_at(self.cursor + 1));
            }
            Key::Delete => {}
            Key::Left => self.cursor = self.cursor.saturating_sub(1),
            Key::Right => self.cursor = (self.cursor + 1).min(count),
            Key::Home | Key::Ctrl('a') => self.cursor = 0,
            Key::End | Key::Ctrl('e') => self.cursor = count,
            Key::Ctrl('u') => self.clear(),
            Key::Ctrl('w') => {
                let to = self.byte_at(self.cursor);
                let from = self.value[..to]
                    .trim_end_matches(' ')
                    .rfind([' ', '\n'])
                    .map_or(0, |at| at + 1);
                let start = self.value[..from].chars().count();
                self.cut(from, to);
                self.cursor = start;
            }
            _ => return false,
        }
        assert!(self.cursor <= self.len());
        true
    }
}

/// A row of buttons, the focused one as `[> Label ]` in the selection style.
/// Inputs: labels, the focused index if any, and the theme. Output: one line
/// with three spaces between buttons.
pub fn buttons(labels: &[&str], focused: Option<usize>, theme: &Theme) -> Line<'static> {
    let mut spans = Vec::new();
    for (index, label) in labels.iter().enumerate() {
        if index > 0 {
            spans.push(Span::raw("   "));
        }
        if focused == Some(index) {
            spans.push(Span::styled(format!("[> {label} ]"), theme.selection));
        } else {
            spans.push(Span::raw(format!("[ {label} ]")));
        }
    }
    Line::from(spans)
}

/// One radio choice, `(*) Label` or `( ) Label`.
/// Inputs: whether chosen and the label. Output: the text.
pub fn radio(on: bool, label: &str) -> String {
    format!("{} {label}", if on { "(*)" } else { "( )" })
}

/// One checkbox, `[x] Label` or `[ ] Label`.
/// Inputs: whether checked and the label. Output: the text.
pub fn checkbox(on: bool, label: &str) -> String {
    format!("{} {label}", if on { "[x]" } else { "[ ]" })
}

#[cfg(test)]
mod tests;
