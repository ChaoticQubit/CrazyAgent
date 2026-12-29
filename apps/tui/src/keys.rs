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
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Char(_) => formatter.write_str("Char"),
            Self::Paste(text) => write!(formatter, "Paste({} chars)", text.chars().count()),
            Self::Ctrl(letter) => write!(formatter, "Ctrl({letter})"),
            other => formatter.write_str(match other {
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
                _ => "ShiftRight",
            }),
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
        if event.kind == KeyEventKind::Release {
            return None;
        }
        let modifiers = event.modifiers;
        if modifiers.intersects(KeyModifiers::ALT | KeyModifiers::SUPER | KeyModifiers::META) {
            return None;
        }
        if modifiers.contains(KeyModifiers::CONTROL) {
            return match event.code {
                KeyCode::Char(letter) if letter.is_ascii_alphabetic() => {
                    match letter.to_ascii_lowercase() {
                        'i' => Some(Self::Tab),
                        'm' => Some(Self::Enter),
                        letter => Some(Self::Ctrl(letter)),
                    }
                }
                KeyCode::Char(']' | '5') => Some(Self::Ctrl(']')),
                KeyCode::Char('[' | '3') | KeyCode::Esc => Some(Self::Esc),
                KeyCode::Char('8') => Some(Self::Backspace),
                KeyCode::Backspace => Some(Self::Ctrl('h')),
                KeyCode::Enter => Some(Self::Enter),
                KeyCode::Tab => Some(Self::Tab),
                KeyCode::BackTab => Some(Self::BackTab),
                _ => None,
            };
        }
        let shift = modifiers.contains(KeyModifiers::SHIFT);
        Some(match event.code {
            KeyCode::Char(character) if !character.is_control() => Self::Char(character),
            KeyCode::Enter if shift => Self::Ctrl('j'),
            KeyCode::Enter => Self::Enter,
            KeyCode::Esc => Self::Esc,
            KeyCode::Tab if shift => Self::BackTab,
            KeyCode::Tab => Self::Tab,
            KeyCode::BackTab => Self::BackTab,
            KeyCode::Backspace => Self::Backspace,
            KeyCode::Delete => Self::Delete,
            KeyCode::Left if shift => Self::ShiftLeft,
            KeyCode::Right if shift => Self::ShiftRight,
            KeyCode::Left => Self::Left,
            KeyCode::Right => Self::Right,
            KeyCode::Up => Self::Up,
            KeyCode::Down => Self::Down,
            KeyCode::Home => Self::Home,
            KeyCode::End => Self::End,
            KeyCode::PageUp => Self::PageUp,
            KeyCode::PageDown => Self::PageDown,
            _ => return None,
        })
    }
}

/// Resolves the keys every screen shares.
/// Inputs: the key and whether a text field has focus. Output: the global
/// action; `?`, `[` and `]` type into a focused field instead.
pub fn global(key: &Key, typing: bool) -> Option<Global> {
    match key {
        Key::Ctrl('q' | 'c') => Some(Global::Quit),
        Key::Ctrl('k') => Some(Global::GoTo),
        Key::ShiftLeft => Some(Global::PreviousSection),
        Key::ShiftRight => Some(Global::NextSection),
        Key::Char('?') if !typing => Some(Global::Help),
        Key::Char('[') if !typing => Some(Global::PreviousSection),
        Key::Char(']') if !typing => Some(Global::NextSection),
        _ => None,
    }
}

#[cfg(test)]
mod tests;
