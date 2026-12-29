use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

/// One key press after normalization, the only key type screens see.
/// Input: built from a crossterm event by `Key::from_event`, or from a paste.
/// Output: plain variants; Ctrl letters are lowercase, Ctrl-] is `Ctrl(']')`,
/// Shift-arrows are named.
#[derive(Clone, PartialEq, Eq)]
pub enum Key {
    Char(char),
    Ctrl(char),
    Enter,
    Esc,
    Tab,
    BackTab,
    Backspace,
    Delete,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PageUp,
    PageDown,
    ShiftLeft,
    ShiftRight,
    Paste(String),
}

impl std::fmt::Debug for Key {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str(self.kind_name())?;
        match self {
            Self::Ctrl(letter) => write!(out, "({letter})"),
            Self::Paste(text) => write!(out, "({} chars)", text.chars().count()),
            _ => Ok(()),
        }
    }
}

/// Wipes a paste's text over its whole allocation when the key goes away, on every path
/// the key takes through the shell, so a pasted secret is not freed as readable bytes.
impl Drop for Key {
    fn drop(&mut self) {
        if let Self::Paste(text) = self {
            crate::widgets::wipe(text);
        }
    }
}

/// An action every screen shares, resolved before the screen sees the key.
/// Input: a key and whether a text field has focus, through `global`.
/// Output: the shared action.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Global {
    Quit,
    GoTo,
    Help,
    PreviousSection,
    NextSection,
}

/// What Shift-←→ do while the master's terminal has the keys, a choice kept on this
/// computer. Input: picked in Settings, Profile. Output: `SwitchTabs`, the default, leaves
/// the master view for the project's previous or next tab; `SendToAgent` types them in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ShiftArrows {
    #[default]
    SwitchTabs,
    SendToAgent,
}

impl ShiftArrows {
    /// Every choice with its label, in the order Settings shows them.
    pub const ALL: [(ShiftArrows, &'static str); 2] = [
        (Self::SwitchTabs, "Switch tabs"),
        (Self::SendToAgent, "Send to the agent"),
    ];
}

/// Whether the TUI asks the terminal for the enhanced keyboard protocol, so Shift-Enter
/// reaches it as its own key: `Auto` asks at start and turns the protocol on when the
/// terminal has it; `Off` never asks, and Ctrl-J stays the only new-line key.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ShiftEnter {
    #[default]
    Auto,
    Off,
}

impl ShiftEnter {
    /// Every choice with its label, in the order Settings shows them.
    pub const ALL: [(ShiftEnter, &'static str); 2] = [(Self::Auto, "Auto"), (Self::Off, "Off")];
}

/// The most characters of one paste the TUI takes; the rest is dropped.
pub const PASTE_CHARS_MAX: usize = 100_000;

impl Key {
    /// Makes the paste key from the text a terminal paste event carries, cut in place to at
    /// most [`PASTE_CHARS_MAX`] characters, so the text is never copied and the cut tail
    /// stays in the one buffer the key wipes when dropped. Input: the pasted text. Output:
    /// the paste key.
    pub fn paste(mut text: String) -> Self {
        let end = text
            .char_indices()
            .nth(PASTE_CHARS_MAX)
            .map_or(text.len(), |(at, _)| at);
        text.truncate(end);
        Self::Paste(text)
    }

    /// Normalizes one crossterm key event.
    /// Input: the event. Output: the key, or None for releases and keys the TUI
    /// does not use (function keys, Alt and Super chords). Terminals send Ctrl-]
    /// as byte 0x1d, which crossterm reports as Ctrl-5. Shift+Enter, where the
    /// terminal reports it, is Ctrl-J: the new-line key, a line feed to an agent.
    /// Ctrl chords a terminal reports under the enhanced keyboard protocol (Ctrl-Enter,
    /// Ctrl-I, Ctrl-M, Ctrl-Tab, Ctrl-Backspace, Ctrl-Esc, Ctrl-[, Ctrl-3, Ctrl-8) give the
    /// key the same chord gives from a legacy terminal, so the shell and an agent see the
    /// same key and bytes.
    pub fn from_event(event: KeyEvent) -> Option<Self> {
        let unused = KeyModifiers::ALT | KeyModifiers::SUPER | KeyModifiers::META;
        if event.kind == KeyEventKind::Release || event.modifiers.intersects(unused) {
            return None;
        }
        if event.modifiers.contains(KeyModifiers::CONTROL) {
            Self::with_control(event.code)
        } else {
            Self::without_control(event.code, event.modifiers.contains(KeyModifiers::SHIFT))
        }
    }

    fn with_control(code: KeyCode) -> Option<Self> {
        Some(match code {
            KeyCode::Char('i' | 'I') | KeyCode::Tab => Self::Tab,
            KeyCode::Char('m' | 'M') | KeyCode::Enter => Self::Enter,
            KeyCode::Char('[' | '3') | KeyCode::Esc => Self::Esc,
            KeyCode::Char(']' | '5') => Self::Ctrl(']'),
            KeyCode::Char('8') => Self::Backspace,
            KeyCode::Char(letter) if letter.is_ascii_alphabetic() => {
                Self::Ctrl(letter.to_ascii_lowercase())
            }
            KeyCode::Backspace => Self::Ctrl('h'),
            KeyCode::BackTab => Self::BackTab,
            _ => return None,
        })
    }

    fn without_control(code: KeyCode, shift: bool) -> Option<Self> {
        Some(match (code, shift) {
            (KeyCode::Char(typed), _) if !typed.is_control() => Self::Char(typed),
            (KeyCode::Enter, true) => Self::Ctrl('j'),
            (KeyCode::Enter, false) => Self::Enter,
            (KeyCode::Tab, false) => Self::Tab,
            (KeyCode::Tab, true) | (KeyCode::BackTab, _) => Self::BackTab,
            (KeyCode::Left, true) => Self::ShiftLeft,
            (KeyCode::Left, false) => Self::Left,
            (KeyCode::Right, true) => Self::ShiftRight,
            (KeyCode::Right, false) => Self::Right,
            (KeyCode::Up, _) => Self::Up,
            (KeyCode::Down, _) => Self::Down,
            (KeyCode::Home, _) => Self::Home,
            (KeyCode::End, _) => Self::End,
            (KeyCode::PageUp, _) => Self::PageUp,
            (KeyCode::PageDown, _) => Self::PageDown,
            (KeyCode::Backspace, _) => Self::Backspace,
            (KeyCode::Delete, _) => Self::Delete,
            (KeyCode::Esc, _) => Self::Esc,
            _ => return None,
        })
    }

    fn kind_name(&self) -> &'static str {
        match self {
            Self::Char(_) => "Char",
            Self::Ctrl(_) => "Ctrl",
            Self::Paste(_) => "Paste",
            Self::Enter => "Enter",
            Self::Esc => "Esc",
            Self::Tab => "Tab",
            Self::BackTab => "BackTab",
            Self::Backspace => "Backspace",
            Self::Delete => "Delete",
            Self::Left => "Left",
            Self::Right => "Right",
            Self::Up => "Up",
            Self::Down => "Down",
            Self::Home => "Home",
            Self::End => "End",
            Self::PageUp => "PageUp",
            Self::PageDown => "PageDown",
            Self::ShiftLeft => "ShiftLeft",
            Self::ShiftRight => "ShiftRight",
        }
    }
}

/// Resolves the keys every screen shares.
/// Inputs: the key and whether a text field has focus. Output: the global
/// action; `?`, `[` and `]` type into a focused field instead.
pub fn global(key: &Key, typing: bool) -> Option<Global> {
    Some(match *key {
        Key::Char(printed) if !typing => return printed_global(printed),
        Key::ShiftLeft => Global::PreviousSection,
        Key::ShiftRight => Global::NextSection,
        Key::Ctrl('k') => Global::GoTo,
        Key::Ctrl('c' | 'q') => Global::Quit,
        _ => return None,
    })
}

fn printed_global(printed: char) -> Option<Global> {
    match printed {
        '?' => Some(Global::Help),
        '[' => Some(Global::PreviousSection),
        ']' => Some(Global::NextSection),
        _ => None,
    }
}

#[cfg(test)]
mod tests;
