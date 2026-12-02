use super::*;

/// A level above the project's is refused.
#[test]
fn a_terminal_above_the_projects_level_is_refused() {
    assert_eq!(
        terminal::terminal_level(AgentAccess::Sandboxed, AgentAccess::OwnBranch),
        Err("ide_terminal_above_project")
    );
}

/// The engine never starts a Full access terminal, even for a Full access project.
#[test]
fn an_engine_terminal_is_never_full_access() {
    assert_eq!(
        terminal::terminal_level(AgentAccess::Full, AgentAccess::Full),
        Err("ide_terminal_level_refused")
    );
}

/// A Full access project may still open a narrower terminal.
#[test]
fn a_full_access_project_can_open_a_narrower_terminal() {
    assert_eq!(
        terminal::terminal_level(AgentAccess::Full, AgentAccess::Sandboxed),
        Ok(AgentAccess::Sandboxed)
    );
}
