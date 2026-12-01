use alloc::string::String;
use sdk::Refusal;
use sdk::generated::context::Bundle;
use sdk::generated::context_rows::{self, Mode, Texts};

/// The most bytes the launch text of one project may hold before the agent text.
pub const GIVEN_BYTES_MAX: usize = 64 * 1024;

/// The refusal a launch text past `GIVEN_BYTES_MAX` gets when the app text is the larger part.
pub const TOO_LARGE_APP: &str = "agent_instructions_too_large_app";

/// The refusal a launch text past `GIVEN_BYTES_MAX` gets when the project text is the larger
/// part.
pub const TOO_LARGE_PROJECT: &str = "agent_instructions_too_large_project";

/// The refusal a bundle gets for a budget past `GIVEN_BYTES_MAX`.
pub const BUDGET_OVER: &str = "context_budget_over";

/// The failure for texts whose chunks pass the text bound, hold a part the mode leaves out,
/// or hold an agent text the launch never asks for.
const TEXTS_INVALID: &str = "context_texts_invalid";

/// The most chunks a bundle of `JOINED_BYTES_MAX` bytes splits into: two chunks hold more
/// than one chunk's bytes, plus one open chunk.
const BUNDLE_CHUNKS_MAX: usize = 2 * crate::JOINED_BYTES_MAX.div_ceil(crate::CHUNK_BYTES_MAX) + 1;

const _: () = assert!(BUNDLE_CHUNKS_MAX <= sdk::LIST_ITEMS_MAX);
const _: () = assert!(GIVEN_BYTES_MAX <= crate::JOINED_BYTES_MAX);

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
/// texts the project's mode gives, read through `context_rows.texts` with no agent, joined
/// under their headings with repeated project lines left out unless the project keeps them.
/// Inputs: the host the kernel bound to this plugin and the project id. Output: at most
/// `GIVEN_BYTES_MAX` bytes, `TOO_LARGE_APP` or `TOO_LARGE_PROJECT` past it naming the larger
/// trimmed part, or the bus refusal.
pub fn given(host: &dyn sdk::Host, project: String) -> Result<String, Refusal> {
    let texts = context_rows::texts(host, project, None)?;
    if !texts.agent.is_empty() {
        return Err(invalid());
    }
    within(&texts, GIVEN_BYTES_MAX)
}

/// Builds the instructions one agent of a project receives: the given text of `given`,
/// bounded by `budget`, then the owner's text for that agent under its heading. The budget
/// bounds the given part only, as a launch bounds it; the agent part keeps its own
/// `TEXT_BYTES_MAX` bound. Inputs: the host, the project id, the agent id and the budget, at
/// most `GIVEN_BYTES_MAX`. Output: the text in chunks with its byte count, `BUDGET_OVER`
/// before any host call for a larger budget, `TOO_LARGE_APP` or `TOO_LARGE_PROJECT` for a
/// given part past the budget, or the bus refusal.
pub fn bundle(
    host: &dyn sdk::Host,
    project: String,
    agent: u64,
    budget: u32,
) -> Result<Bundle, Refusal> {
    let budget = usize::try_from(budget).unwrap_or(usize::MAX);
    if budget > GIVEN_BYTES_MAX {
        return Err(Refusal::Rejected {
            code: BUDGET_OVER.into(),
        });
    }
    let texts = context_rows::texts(host, project, Some(agent))?;
    let given = within(&texts, budget)?;
    let own = joined(&texts.agent).ok_or_else(invalid)?;
    let text = crate::with_agent(given, &own);
    assert!(text.len() <= crate::JOINED_BYTES_MAX);
    let items = crate::chunks(&text);
    assert!(items.len() <= BUNDLE_CHUNKS_MAX);
    let bytes = u32::try_from(text.len()).expect("a bundle is at most JOINED_BYTES_MAX bytes");
    Ok(Bundle { items, bytes })
}

/// The failure for texts the plugin cannot read. Output: the refusal.
fn invalid() -> Refusal {
    Refusal::Failed {
        code: TEXTS_INVALID.into(),
    }
}

/// Joins the app and project texts the mode gives under their headings and refuses a text
/// past the bound. Inputs: the texts and the bound, at most `GIVEN_BYTES_MAX`. Output: the
/// text, or `TOO_LARGE_APP` or `TOO_LARGE_PROJECT` naming the larger trimmed part.
fn within(texts: &Texts, bound: usize) -> Result<String, Refusal> {
    assert!(bound <= GIVEN_BYTES_MAX);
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
    if text.len() > bound {
        let code = match app.trim().len() >= own.trim().len() {
            true => TOO_LARGE_APP,
            false => TOO_LARGE_PROJECT,
        };
        return Err(Refusal::Rejected { code: code.into() });
    }
    assert!(text.len() <= bound);
    Ok(text)
}
