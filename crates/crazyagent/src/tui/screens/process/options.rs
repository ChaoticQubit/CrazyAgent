use super::*;

/// The option Ctrl-F moves to from one option, in the order the page lists them.
/// Input: the option. Output: the next one, wrapping to the first.
pub(super) fn next_mode(mode: Mode) -> Mode {
    match mode {
        Mode::ProjectOnly => Mode::AppOnly,
        Mode::AppOnly => Mode::Both,
        Mode::Both => Mode::ProjectOnly,
    }
}

/// What one instructions option hands the project's agents, in one sentence.
/// Input: the option. Output: the sentence.
pub(super) fn mode_note(mode: Mode) -> &'static str {
    match mode {
        Mode::ProjectOnly => "Agents get only this project's instructions.md.",
        Mode::AppOnly => "Agents get only the app instructions from Settings.",
        Mode::Both => {
            "Agents get the app instructions, then this project's instructions.md appended."
        }
    }
}

/// The owner's words for one way an instruction edit reaches running agents. Input: the
/// choice. Output: its name.
pub(super) fn edits_label(edits: EditDelivery) -> &'static str {
    match edits {
        EditDelivery::NextMessage => "At next task",
        EditDelivery::Restart => "Restart when idle",
        EditDelivery::Badge => "Badge only",
    }
}

/// The choice Ctrl-R moves to from one choice, in the order the page lists them.
/// Input: the choice. Output: the next one, wrapping to the first.
pub(super) fn next_edits(edits: EditDelivery) -> EditDelivery {
    match edits {
        EditDelivery::NextMessage => EditDelivery::Restart,
        EditDelivery::Restart => EditDelivery::Badge,
        EditDelivery::Badge => EditDelivery::NextMessage,
    }
}

/// What one choice does when the owner edits the instructions, in one sentence.
/// Input: the choice. Output: the sentence.
pub(super) fn edits_note(edits: EditDelivery) -> &'static str {
    match edits {
        EditDelivery::NextMessage => {
            "A running agent's next task starts with the sections you changed, sent once."
        }
        EditDelivery::Restart => {
            "A running agent restarts when it is next idle and resumes its conversation with the new text."
        }
        EditDelivery::Badge => {
            "Nothing is sent. A running agent shows Instructions changed until it starts again."
        }
    }
}

/// The owner's words for whether project lines the app instructions already have are left
/// out. Input: the choice. Output: its name.
pub(super) fn repeated_label(repeated: Repeated) -> &'static str {
    match repeated {
        Repeated::LeaveOut => "Leave out",
        Repeated::Keep => "Keep",
    }
}

/// The choice Ctrl-L moves to from one choice. Input: the choice. Output: the other one.
pub(super) fn next_repeated(repeated: Repeated) -> Repeated {
    match repeated {
        Repeated::LeaveOut => Repeated::Keep,
        Repeated::Keep => Repeated::LeaveOut,
    }
}

/// What the repeated lines choice does for this project now, in one sentence naming how
/// many of its lines the app instructions already have. Inputs: the project's settings and
/// that count. Output: the sentence.
pub(super) fn repeated_note(settings: &InstructionSettings, repeats: u32) -> String {
    let (lines, repeat, are, them) = match repeats {
        1 => ("1 line".to_owned(), "repeats", "is", "it"),
        count => (format!("{count} lines"), "repeat", "are", "them"),
    };
    match (settings.mode, settings.repeated, repeats) {
        (Mode::ProjectOnly | Mode::AppOnly, _, _) => {
            "Repeated lines only matter when agents get both the app and the project instructions."
                .into()
        }
        (Mode::Both, _, 0) => "No line of this project's file repeats the app instructions.".into(),
        (Mode::Both, Repeated::LeaveOut, _) => format!(
            "{lines} of this project's file {repeat} the app instructions and {are} left out for agents. Only a line in the same place counts. Code blocks, tables and rules always stay."
        ),
        (Mode::Both, Repeated::Keep, _) => format!(
            "{lines} of this project's file {repeat} the app instructions, and agents get {them} twice."
        ),
    }
}
