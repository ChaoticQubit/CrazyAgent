use alloc::string::String;
use sdk::Refusal;
use sdk::generated::context_rows::{self, Mode};

/// The most bytes the launch text of one project may hold before the agent text.
pub const GIVEN_BYTES_MAX: usize = 64 * 1024;

/// The refusal a launch text past `GIVEN_BYTES_MAX` gets when the app text is the larger part.
pub const TOO_LARGE_APP: &str = "agent_instructions_too_large_app";

/// The refusal a launch text past `GIVEN_BYTES_MAX` gets when the project text is the larger
/// part.
pub const TOO_LARGE_PROJECT: &str = "agent_instructions_too_large_project";

/// The failure for texts whose chunks pass the text bound or hold a part the mode leaves out.
const TEXTS_INVALID: &str = "context_texts_invalid";

/// Joins the chunks of one text back into it. Input: the chunks. Output: the text, or none
/// when it would pass `TEXT_BYTES_MAX` bytes.
fn joined(chunks: &[String]) -> Option<String> {
    let size: usize = chunks.iter().map(String::len).sum();
    if size > crate::TEXT_BYTES_MAX {
        return None;
    }
    let mut text = String::with_capacity(size);
    for chunk in chunks {
        text.push_str(chunk);
    }
    assert!(text.len() == size);
    Some(text)
}

/// Builds what every agent of a project receives at a launch: the owner's app and project
/// texts the project's mode gives, read through `context_rows.texts`, joined under their
/// headings with repeated project lines left out unless the project keeps them. Inputs: the
/// host the kernel bound to this plugin and the project id. Output: at most
/// `GIVEN_BYTES_MAX` bytes, `TOO_LARGE_APP` or `TOO_LARGE_PROJECT` past it naming the larger
/// trimmed part, or the bus refusal.
pub fn given(host: &dyn sdk::Host, project: String) -> Result<String, Refusal> {
    let texts = context_rows::texts(host, project)?;
    let invalid = || Refusal::Failed {
        code: TEXTS_INVALID.into(),
    };
    let app = joined(&texts.app).ok_or_else(invalid)?;
    let own = joined(&texts.project).ok_or_else(invalid)?;
    let (gives_app, gives_project) = match texts.mode {
        Mode::ProjectOnly => (false, true),
        Mode::AppOnly => (true, false),
        Mode::Both => (true, true),
    };
    if (!gives_app && !app.is_empty()) || (!gives_project && !own.is_empty()) {
        return Err(invalid());
    }
    let repeated = match texts.repeated {
        context_rows::Repeated::LeaveOut => crate::Repeated::LeaveOut,
        context_rows::Repeated::Keep => crate::Repeated::Keep,
    };
    let text = crate::render(&app, &own, repeated);
    if text.len() > GIVEN_BYTES_MAX {
        let code = match app.trim().len() >= own.trim().len() {
            true => TOO_LARGE_APP,
            false => TOO_LARGE_PROJECT,
        };
        return Err(Refusal::Rejected { code: code.into() });
    }
    assert!(text.len() <= GIVEN_BYTES_MAX);
    Ok(text)
}
