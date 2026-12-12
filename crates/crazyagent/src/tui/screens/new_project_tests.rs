use super::new_project::*;
use crate::config::{EffectiveConfig, resolve_config_bytes};
use crate::project_setup::{
    HARNESS_AGENTS_MAX, HarnessSlot, Platform, ResearchKind, TEAM_AGENTS_MAX, TeamPlan, catalog,
};
use crate::protocol::CredentialRef;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::collections::BTreeSet;

const POOLS: &str = r#"
timeout_ms = 1000
[model_access]
accounts = ["account-api", "account-codex", "account-claude"]
[[model_access.connections]]
id = "a-api"
provider = "provider-api"
harness = "rcli"
protocol = "openai"
account_ref = "account-api"
endpoint = { kind = "http", url = "http://127.0.0.1:9/v1" }
model = { id = "model-api", author = "author-api" }
auth = { method = "none" }
[[model_access.connections]]
id = "b-claude"
provider = "provider-claude"
harness = "claude"
protocol = "native"
account_ref = "account-claude"
endpoint = { kind = "native" }
model = { id = "model-claude", author = "author-claude" }
auth = { method = "native_managed", profile_ref = "profile-claude" }
[[model_access.connections]]
id = "c-codex"
provider = "provider-codex"
harness = "codex"
protocol = "native"
account_ref = "account-codex"
endpoint = { kind = "native" }
model = { id = "model-codex", author = "author-codex" }
auth = { method = "native_managed", profile_ref = "profile-codex" }
[[model_access.pools]]
id = "pool-main"
name = "Main"
members = ["a-api", "b-claude", "c-codex"]
projects = []
roles = []
fallback_allowed = false
[[model_access.pools]]
id = "pool-local"
members = ["a-api"]
projects = []
roles = []
fallback_allowed = false
"#;

pub(super) fn config() -> EffectiveConfig {
    resolve_config_bytes(POOLS, "").unwrap()
}

pub(super) fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

pub(super) fn shift(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::SHIFT)
}

pub(super) fn control(character: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(character), KeyModifiers::CONTROL)
}

pub(super) fn type_text(wizard: &mut Wizard, text: &str) {
    for character in text.chars() {
        assert_eq!(wizard.key(key(KeyCode::Char(character))), Reply::Handled);
    }
}

pub(super) fn wizard() -> Wizard {
    Wizard::new(pool_choices(&config()), None)
}

/// Serves the wizard the engine's own catalog for its pool and research, the default team
/// exactly as the engine builds it (DEC-147.1: no harness named, no cap). Takes the wizard
/// and the signed-in connection ids. Returns nothing.
pub(super) fn load_engine_catalog(wizard: &mut Wizard, signed_in: &[&str]) {
    let (pool, research, served) = engine_catalog(wizard, signed_in);
    wizard.apply_catalog(pool, research, Ok(served));
}

/// Serves the wizard the engine's catalog with a team the owner could pick for wizard row
/// tests: with research on, one row of the master's harness with one agent per toggle and
/// a team maximum of the master plus those agents; without research, the engine's team.
/// Takes the wizard and the signed-in connection ids. Returns nothing.
pub(super) fn load_catalog(wizard: &mut Wizard, signed_in: &[&str]) {
    let (pool, research, mut served) = engine_catalog(wizard, signed_in);
    let agents = u8::try_from(research.len().min(usize::from(HARNESS_AGENTS_MAX))).unwrap();
    if agents > 0 {
        let team = &mut served.default_team;
        assert!(team.sub_harnesses.is_empty());
        team.sub_harnesses = vec![HarnessSlot {
            harness: team.master.clone(),
            agents,
            tools: true,
        }];
        team.max_agents = 1 + agents;
        assert!(team.validate().is_ok());
    }
    wizard.apply_catalog(pool, research, Ok(served));
}

/// Reads the engine's catalog for the wizard's current request, with no Linux gap line, so
/// a frame is the same on every computer. Takes the wizard and the signed-in connection
/// ids. Returns the pool, the research and the catalog.
fn engine_catalog(
    wizard: &mut Wizard,
    signed_in: &[&str],
) -> (
    Option<CredentialRef>,
    Vec<ResearchKind>,
    crate::project_setup::ProjectCatalog,
) {
    let config = config();
    let signed: BTreeSet<CredentialRef> = signed_in
        .iter()
        .map(|id| CredentialRef::new(*id).unwrap())
        .collect();
    let (pool, research) = wizard.catalog_request().expect("catalog request");
    let mut served = catalog(&config, pool.as_ref(), &research, &signed, None).unwrap();
    for level in &mut served.agent_access {
        level.gaps.clear();
    }
    (pool, research, served)
}

#[test]
fn pools_come_from_settings_with_plain_names_and_harness_counts() {
    let pools = pool_choices(&config());
    assert_eq!(
        pools
            .iter()
            .map(|pool| (pool.name.as_str(), pool.accounts))
            .collect::<Vec<_>>(),
        [("Main", 3), ("Unnamed pool", 1)]
    );
    assert_eq!(pools[0].accounts_for("codex"), 1);
    assert_eq!(pools[0].accounts_for("opencode"), 0);
    let wizard = wizard();
    assert_eq!(wizard.pool_name(), Some("Main"));
}

#[test]
fn about_needs_a_name_and_continue_marks_the_step_done() {
    let mut wizard = wizard();
    assert_eq!(wizard.focused(), Control::Name);
    assert!(wizard.typing);
    assert_eq!(wizard.key(key(KeyCode::Enter)), Reply::Handled);
    assert_eq!(
        wizard
            .note
            .as_ref()
            .map(|n| (n.control, n.text.as_str(), n.error)),
        Some((Control::Name, "Give the project a name.", true))
    );
    type_text(&mut wizard, "  Tidepool");
    assert_eq!(wizard.note, None);
    wizard.key(key(KeyCode::Enter));
    assert_eq!(wizard.focused(), Control::About);
    type_text(&mut wizard, "Live buoys.");
    wizard.key(control('j'));
    type_text(&mut wizard, "Alerts?");
    assert_eq!(wizard.about.value(), "Live buoys.\nAlerts?");
    assert_eq!(wizard.key(key(KeyCode::Enter)), Reply::Handled);
    assert_eq!(wizard.step, Step::Stack);
    assert!(wizard.done[Step::About.index()]);
}

#[test]
fn leaving_an_empty_name_shows_the_error_under_it() {
    let mut wizard = wizard();
    wizard.key(key(KeyCode::Tab));
    assert_eq!(wizard.focused(), Control::About);
    assert_eq!(wizard.note.as_ref().map(|n| n.control), Some(Control::Name));
    wizard.key(key(KeyCode::BackTab));
    wizard.key(key(KeyCode::BackTab));
    assert_eq!(wizard.focused(), Control::Continue);
    assert!(!wizard.typing);
    wizard.key(key(KeyCode::Enter));
    assert_eq!(wizard.step, Step::About);
    assert_eq!(wizard.focused(), Control::Name);
}

#[test]
fn esc_leaves_the_field_first_and_then_keeps_the_draft() {
    let mut wizard = wizard();
    type_text(&mut wizard, "Tidepool?");
    assert_eq!(wizard.name.value(), "Tidepool?");
    assert_eq!(wizard.key(key(KeyCode::Esc)), Reply::Handled);
    assert!(!wizard.typing);
    assert_eq!(wizard.key(key(KeyCode::Char('?'))), Reply::Ignored);
    assert_eq!(wizard.key(key(KeyCode::Char(']'))), Reply::Handled);
    assert_eq!(wizard.step, Step::Stack);
    assert_eq!(wizard.key(key(KeyCode::Esc)), Reply::Leave);
    assert_eq!(wizard.name.value(), "Tidepool?");
}

#[test]
fn shift_arrows_and_brackets_move_between_steps_and_wrap() {
    let mut wizard = wizard();
    type_text(&mut wizard, "[x]");
    assert_eq!(wizard.name.value(), "[x]");
    assert_eq!(wizard.step, Step::About);
    wizard.key(shift(KeyCode::Right));
    assert_eq!(wizard.step, Step::Stack);
    assert!(!wizard.done[Step::About.index()]);
    wizard.key(shift(KeyCode::Left));
    wizard.key(shift(KeyCode::Left));
    assert_eq!(wizard.step, Step::Review);
    assert_eq!(wizard.focused(), Control::Continue);
    wizard.key(key(KeyCode::Char(']')));
    assert_eq!(wizard.step, Step::About);
    wizard.key(key(KeyCode::Char('[')));
    assert_eq!(wizard.step, Step::About);
    assert_eq!(wizard.name.value(), "[x][");
}

#[test]
fn team_defaults_come_from_the_engine_and_owner_edits_survive_a_reload() {
    let mut wizard = wizard();
    wizard.research = vec![
        ResearchKind::CompetitorResearch,
        ResearchKind::MarketResearch,
    ];
    load_engine_catalog(&mut wizard, &["c-codex"]);
    let team = wizard.team.clone().unwrap();
    let top = TEAM_AGENTS_MAX.to_string();
    assert_eq!(team.master, "codex");
    assert!(
        team.sub_harnesses.is_empty(),
        "research toggles name no harness and cap nothing (DEC-147.1)"
    );
    assert_eq!((team.min_agents, team.max_agents), (1, TEAM_AGENTS_MAX));
    assert_eq!(
        (wizard.min.value(), wizard.max.value()),
        ("1", top.as_str())
    );
    assert_eq!(wizard.catalog_request(), None);

    wizard.research.push(ResearchKind::DesignResearch);
    load_engine_catalog(&mut wizard, &["c-codex"]);
    assert!(wizard.team.as_ref().unwrap().sub_harnesses.is_empty());
    assert_eq!(wizard.max.value(), top.as_str());

    wizard.go(Step::Team);
    wizard.key(key(KeyCode::Char(' ')));
    assert!(wizard.team_edited);
    wizard.research.pop();
    load_engine_catalog(&mut wizard, &[]);
    let kept = wizard.team.clone().unwrap();
    assert_eq!(kept.master, "codex");
    assert!(!kept.master_tools, "the owner's edit survives the reload");
    assert_eq!(kept.max_agents, TEAM_AGENTS_MAX);

    let mut unsigned = Wizard::new(pool_choices(&config()), None);
    load_engine_catalog(&mut unsigned, &[]);
    let fallback = unsigned.team.unwrap();
    assert_eq!(
        fallback.master, "codex",
        "RCLI never leads the default team"
    );
    assert!(fallback.sub_harnesses.is_empty());
    assert_eq!(
        (fallback.min_agents, fallback.max_agents),
        (1, TEAM_AGENTS_MAX)
    );
}

#[test]
fn a_catalog_failure_keeps_the_draft_and_reports_the_problem() {
    let mut wizard = wizard();
    let (pool, research) = wizard.catalog_request().unwrap();
    assert_eq!(wizard.catalog_request(), None);
    wizard.apply_catalog(pool, research, Err("Not ready yet".into()));
    assert_eq!(wizard.catalog_problem.as_deref(), Some("Not ready yet"));
    assert!(wizard.team.is_none());
    assert!(wizard.catalog_request().is_some());
    assert_eq!(wizard.check(Step::Team), Ok(()));
}

#[test]
fn team_counts_follow_the_engine_rule_including_the_master() {
    let mut wizard = wizard();
    wizard.research = vec![ResearchKind::MarketResearch, ResearchKind::DesignResearch];
    load_catalog(&mut wizard, &["c-codex"]);
    wizard.go(Step::Team);
    assert_eq!(wizard.focused(), Control::Team);
    wizard.key(key(KeyCode::Down));
    wizard.key(key(KeyCode::Right));
    assert_eq!(wizard.team.as_ref().unwrap().sub_harnesses[0].agents, 3);
    let note = wizard.note.clone().unwrap();
    assert_eq!(note.control, Control::Max);
    assert_eq!(
        note.text,
        "Sub-agents add up to 3, plus the master makes 4, but Max is 3. Raise Max or lower a count."
    );
    wizard.go(Step::Team);
    wizard.focus_on(Control::Continue);
    wizard.key(key(KeyCode::Enter));
    assert_eq!(wizard.step, Step::Team);
    assert_eq!(wizard.focused(), Control::Max);
    assert!(wizard.typing);
    wizard.key(control('u'));
    type_text(&mut wizard, "x4");
    assert_eq!(wizard.max.value(), "4");
    assert_eq!(wizard.note, None);
    wizard.key(key(KeyCode::BackTab));
    wizard.key(control('u'));
    type_text(&mut wizard, "5");
    assert_eq!(
        wizard.note.as_ref().map(|n| n.text.as_str()),
        Some("Min is 5, but Max is 4. Min can't be more than Max.")
    );
    wizard.key(key(KeyCode::Backspace));
    assert_eq!(
        wizard.note.as_ref().map(|n| n.text.as_str()),
        Some("Type a number from 1 to 64.")
    );
    type_text(&mut wizard, "1");
    wizard.key(key(KeyCode::Enter));
    assert_eq!(wizard.focused(), Control::Max);
    wizard.key(key(KeyCode::Enter));
    assert_eq!(wizard.step, Step::Review);
    assert!(wizard.done[Step::Team.index()]);
}

#[test]
fn a_full_team_refuses_another_agent_and_says_to_lower_a_count() {
    let mut wizard = wizard();
    wizard.research = vec![ResearchKind::MarketResearch];
    load_catalog(&mut wizard, &["c-codex"]);
    let slot = wizard.team.as_ref().unwrap().sub_harnesses[0].clone();
    let team = wizard.team.as_mut().unwrap();
    team.sub_harnesses = [15, 15, 15, 15, 3]
        .into_iter()
        .map(|agents| HarnessSlot {
            agents,
            ..slot.clone()
        })
        .collect();
    team.max_agents = TEAM_AGENTS_MAX;
    wizard.max.set(&TEAM_AGENTS_MAX.to_string());
    assert_eq!(
        wizard.team.as_ref().unwrap().total_agents(),
        u32::from(TEAM_AGENTS_MAX)
    );
    let full = "A team runs at most 64 agents, counting the master. Lower a count or remove a sub-harness to add another.";
    let note = |wizard: &Wizard| wizard.note.as_ref().map(|n| (n.control, n.text.clone()));

    wizard.go(Step::Team);
    assert_eq!(wizard.focused(), Control::Team);
    for _ in 0..5 {
        wizard.key(key(KeyCode::Down));
    }
    wizard.key(key(KeyCode::Right));
    assert_eq!(wizard.team.as_ref().unwrap().sub_harnesses[4].agents, 3);
    assert_eq!(note(&wizard), Some((Control::Team, full.to_owned())));

    wizard.key(key(KeyCode::Down));
    assert_eq!(wizard.team_row, 6);
    wizard.key(key(KeyCode::Enter));
    assert!(wizard.picker.is_none());
    assert_eq!(wizard.team.as_ref().unwrap().sub_harnesses.len(), 5);
    assert_eq!(note(&wizard), Some((Control::Team, full.to_owned())));

    wizard.key(key(KeyCode::Up));
    wizard.key(key(KeyCode::Left));
    assert_eq!(wizard.team.as_ref().unwrap().sub_harnesses[4].agents, 2);
    assert_eq!(note(&wizard), None);
    wizard.key(key(KeyCode::Right));
    assert_eq!(wizard.team.as_ref().unwrap().sub_harnesses[4].agents, 3);
    assert_eq!(note(&wizard), None);

    wizard.team.as_mut().unwrap().sub_harnesses[4].agents = 4;
    assert_eq!(
        wizard.check_team().map_err(|n| (n.control, n.text)),
        Err((
            Control::Team,
            "Sub-agents add up to 64, plus the master makes 65, but a team runs at most 64. Lower a count or remove a sub-harness.".to_owned()
        ))
    );
}

#[test]
fn team_check_agrees_with_the_engine_validation() {
    let mut wizard = wizard();
    wizard.research = vec![ResearchKind::MarketResearch];
    load_catalog(&mut wizard, &["c-codex"]);
    let base: TeamPlan = wizard.team.clone().unwrap();
    for agents in 1..=4u8 {
        for min in 1..=6u8 {
            for max in 1..=6u8 {
                let mut team = base.clone();
                team.sub_harnesses[0].agents = agents;
                team.min_agents = min;
                team.max_agents = max;
                wizard.team = Some(team.clone());
                wizard.min.set(&min.to_string());
                wizard.max.set(&max.to_string());
                assert_eq!(
                    wizard.check_team().is_ok(),
                    team.validate().is_ok(),
                    "agents {agents} min {min} max {max}"
                );
            }
        }
    }
}

#[test]
fn the_harness_picker_lists_everything_but_picks_only_installed_harnesses() {
    let mut wizard = wizard();
    wizard.research = vec![ResearchKind::MarketResearch];
    load_catalog(&mut wizard, &["c-codex"]);
    wizard.go(Step::Team);
    assert_eq!(
        wizard
            .harness_choices()
            .iter()
            .map(|h| (h.name.as_str(), h.state))
            .collect::<Vec<_>>(),
        [
            ("RCLI", HarnessState::Unknown),
            ("Claude Code", HarnessState::Unknown),
            ("Codex", HarnessState::Unknown)
        ]
    );
    wizard.set_harnesses(vec![
        HarnessChoice {
            id: "codex".into(),
            name: "Codex".into(),
            state: HarnessState::Ready,
            limited: None,
        },
        HarnessChoice {
            id: "opencode".into(),
            name: "OpenCode".into(),
            state: HarnessState::NotInstalled,
            limited: None,
        },
        HarnessChoice {
            id: "claude-code".into(),
            name: "Claude Code".into(),
            state: HarnessState::Ready,
            limited: Some("Limited control: tools always on.".into()),
        },
    ]);
    wizard.key(key(KeyCode::Down));
    wizard.key(key(KeyCode::Down));
    assert_eq!(wizard.team_row, 2);
    wizard.key(key(KeyCode::Enter));
    assert_eq!(
        wizard.picker,
        Some(Picker {
            target: PickFor::NewSlot,
            cursor: 0
        })
    );
    wizard.key(key(KeyCode::Down));
    assert_eq!(wizard.key(key(KeyCode::Enter)), Reply::Handled);
    assert!(
        wizard.picker.is_some(),
        "a missing harness cannot be picked"
    );
    assert_eq!(wizard.key(key(KeyCode::Char('r'))), Reply::CheckHarnesses);
    wizard.key(key(KeyCode::Down));
    wizard.key(key(KeyCode::Enter));
    assert_eq!(wizard.picker, None);
    let team = wizard.team.clone().unwrap();
    assert_eq!(team.sub_harnesses[1].harness, "claude-code");
    assert_eq!(team.sub_harnesses[1].agents, 1);
    assert_eq!(
        team_summary(&team, wizard.harnesses.as_deref()),
        "Codex leads. Codex x1, Claude Code x1. Tools on."
    );
    assert_eq!(
        wizard.note.as_ref().map(|n| n.text.as_str()),
        Some(
            "Sub-agents add up to 2, plus the master makes 3, but Max is 2. Raise Max or lower a count."
        )
    );
    wizard.key(key(KeyCode::Char(' ')));
    wizard.key(key(KeyCode::Char('d')));
    assert_eq!(wizard.team.as_ref().unwrap().sub_harnesses.len(), 1);
    assert_eq!(wizard.note, None);
    wizard.key(key(KeyCode::Up));
    wizard.key(key(KeyCode::Up));
    wizard.key(key(KeyCode::Char(' ')));
    assert!(!wizard.team.as_ref().unwrap().master_tools);
    assert_eq!(
        team_summary(wizard.team.as_ref().unwrap(), None),
        "Codex leads. Codex x1. Tools on for some."
    );
    wizard.key(key(KeyCode::Enter));
    wizard.key(key(KeyCode::Down));
    wizard.key(key(KeyCode::Esc));
    assert_eq!(wizard.picker, None);
    assert_eq!(wizard.team.as_ref().unwrap().master, "codex");
    wizard.team.as_mut().unwrap().master = "opencode".into();
    assert_eq!(
        wizard.check_team().unwrap_err().text,
        "OpenCode is not installed. Pick another harness."
    );
}

#[test]
fn harness_ids_from_pools_teams_and_the_catalog_name_the_same_harness() {
    assert!(same_harness("claude", "claude-code"));
    assert!(same_harness("claude-code", "claude"));
    assert!(same_harness("codex", "codex"));
    assert!(!same_harness("codex", "claude"));
    assert!(same_harness("made-up", "made-up"));
    assert!(!same_harness("made-up", "codex"));
    let mut wizard = wizard();
    wizard.pool = Some(CredentialRef::new("pool-main").unwrap());
    assert_eq!(wizard.pool_accounts("claude-code"), Some(1));
    assert_eq!(wizard.pool_accounts("claude"), Some(1));
    let catalog = [HarnessChoice {
        id: "claude-code".into(),
        name: "Claude Code".into(),
        state: HarnessState::Ready,
        limited: None,
    }];
    assert_eq!(harness_name("claude", Some(&catalog)), "Claude Code");
}

#[test]
fn a_claude_subscription_counts_for_the_real_catalog_entry_and_its_aliases() {
    let entries =
        crate::harnesses::catalog(&crate::harnesses::Search::new(Vec::new(), None, Vec::new()));
    let claude = entries
        .iter()
        .find(|entry| entry.name == "Claude Code")
        .unwrap();
    assert!(!claude.aliases.is_empty());
    let mut wizard = wizard();
    wizard.pool = Some(CredentialRef::new("pool-main").unwrap());
    assert_eq!(wizard.pool_accounts(&claude.id), Some(1));
    for alias in &claude.aliases {
        assert_eq!(wizard.pool_accounts(alias), Some(1), "{alias}");
    }
}

#[test]
fn harnesses_that_cannot_run_team_agents_are_listed_but_not_picked() {
    use std::os::unix::fs::PermissionsExt;
    let bin = tempfile::Builder::new()
        .prefix("ca-tui-team-use-")
        .tempdir_in(std::fs::canonicalize("/tmp").unwrap())
        .unwrap();
    for name in ["codex", "opencode"] {
        let path = bin.path().join(name);
        std::fs::write(&path, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let entries = crate::harnesses::catalog(&crate::harnesses::Search::new(
        vec![bin.path().to_path_buf()],
        None,
        Vec::new(),
    ));
    let choices = super::new_project_page::harness_choices_from(&entries);
    let at = |id: &str| choices.iter().position(|choice| choice.id == id).unwrap();
    assert_eq!(choices[at("codex")].state, HarnessState::Ready);
    assert_eq!(choices[at("opencode")].state, HarnessState::CantStart);
    let mut wizard = wizard();
    wizard.research = vec![ResearchKind::MarketResearch];
    load_catalog(&mut wizard, &["c-codex"]);
    wizard.go(Step::Team);
    wizard.set_harnesses(choices.clone());
    assert_eq!(wizard.team.as_ref().unwrap().master, "codex");
    wizard.key(key(KeyCode::Enter));
    assert_eq!(wizard.picker.as_ref().unwrap().cursor, 0);
    for _ in 0..at("opencode") {
        wizard.key(key(KeyCode::Down));
    }
    wizard.key(key(KeyCode::Enter));
    assert!(wizard.picker.is_some(), "OpenCode is listed but not picked");
    assert_eq!(wizard.team.as_ref().unwrap().master, "codex");
    for _ in 0..at("opencode") {
        wizard.key(key(KeyCode::Up));
    }
    wizard.key(key(KeyCode::Enter));
    assert_eq!(wizard.picker, None);
    assert_eq!(wizard.team.as_ref().unwrap().master, "codex");
    assert!(wizard.check_team().is_ok());
    wizard.team.as_mut().unwrap().master = "opencode".into();
    assert_eq!(
        wizard.check_team().unwrap_err().text,
        "OpenCode can't run team agents yet. Pick another harness."
    );
}

/// DEC-180 addenda 1 and 2: a kept team that names a harness CrazyAgent no longer lists says
/// so by the product's plain name, for the master and for an agent row.
#[test]
fn a_team_that_names_a_removed_harness_says_it_is_no_longer_supported() {
    use std::os::unix::fs::PermissionsExt;
    let bin = tempfile::Builder::new()
        .prefix("ca-tui-team-gone-")
        .tempdir_in(std::fs::canonicalize("/tmp").unwrap())
        .unwrap();
    let path = bin.path().join("codex");
    std::fs::write(&path, "#!/bin/sh\nexit 0\n").unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    let entries = crate::harnesses::catalog(&crate::harnesses::Search::new(
        vec![bin.path().to_path_buf()],
        None,
        Vec::new(),
    ));
    let choices = super::new_project_page::harness_choices_from(&entries);
    let mut wizard = wizard();
    wizard.research = vec![ResearchKind::MarketResearch];
    load_catalog(&mut wizard, &["c-codex"]);
    wizard.go(Step::Team);
    wizard.set_harnesses(choices);
    assert!(wizard.check_team().is_ok());
    assert!(!wizard.team.as_ref().unwrap().sub_harnesses.is_empty());
    let kept = wizard.team.clone();
    for (id, name) in [
        ("antigravity", "Antigravity"),
        ("cursor-agent", "Cursor CLI"),
        ("amp", "Amp"),
        ("kiro", "Kiro CLI"),
        ("auggie", "Auggie"),
    ] {
        let wanted = format!("{name} is no longer supported. Pick another harness.");
        wizard.team.as_mut().unwrap().master = id.into();
        let note = wizard.check_team().unwrap_err();
        assert_eq!((note.control, note.text), (Control::Team, wanted.clone()));
        wizard.team = kept.clone();
        wizard.team.as_mut().unwrap().sub_harnesses[0].harness = id.into();
        assert_eq!(wizard.check_team().unwrap_err().text, wanted, "{id}");
        wizard.team = kept.clone();
        assert_eq!(harness_name(id, None), name);
        assert!(entries.iter().all(|entry| entry.id != id), "{id}");
    }
    assert!(wizard.check_team().is_ok());
}

/// v241 HR-L1: a harness the engine lists as Can't run is never Ready, so Home never counts
/// it, never the team default, listed but not picked, and a team kept on it says why.
#[test]
fn a_harness_the_engine_lists_as_cant_run_is_never_ready_the_default_or_picked() {
    use std::os::unix::fs::PermissionsExt;
    let bin = tempfile::Builder::new()
        .prefix("ca-tui-cant-run-")
        .tempdir_in(std::fs::canonicalize("/tmp").unwrap())
        .unwrap();
    for name in ["codex", "claude"] {
        let path = bin.path().join(name);
        std::fs::write(&path, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let mut entries = crate::harnesses::catalog(&crate::harnesses::Search::new(
        vec![bin.path().to_path_buf()],
        None,
        Vec::new(),
    ));
    let codex = entries
        .iter_mut()
        .find(|entry| entry.id == "codex")
        .unwrap();
    codex.status = crate::harnesses::HarnessStatus::CantRun {
        reason: "codex needs node, which is missing. Install Node.js from nodejs.org, or run \
                 brew install node in Terminal. Then try again."
            .into(),
    };
    codex.status_label = codex.status.label();
    let choices = super::new_project_page::harness_choices_from(&entries);
    let at = |id: &str| choices.iter().position(|choice| choice.id == id).unwrap();
    assert_ne!(choices[at("codex")].state, HarnessState::Ready);
    assert_eq!(choices[at("claude-code")].state, HarnessState::Ready);
    assert_eq!(
        choices
            .iter()
            .filter(|choice| choice.state == HarnessState::Ready)
            .count(),
        1,
        "Home counts only the harness that can start"
    );
    let mut wizard = wizard();
    wizard.research = vec![ResearchKind::MarketResearch];
    load_catalog(&mut wizard, &["c-codex"]);
    wizard.go(Step::Team);
    wizard.set_harnesses(choices.clone());
    assert_eq!(
        wizard.team.as_ref().unwrap().master,
        "claude-code",
        "the default moves off a harness that can't run"
    );
    wizard.key(key(KeyCode::Enter));
    assert_eq!(wizard.picker.as_ref().unwrap().cursor, 0);
    for _ in 0..at("codex") {
        wizard.key(key(KeyCode::Down));
    }
    wizard.key(key(KeyCode::Enter));
    assert!(wizard.picker.is_some(), "Codex is listed but not picked");
    assert_eq!(wizard.team.as_ref().unwrap().master, "claude-code");
    wizard.team.as_mut().unwrap().master = "codex".into();
    assert_eq!(
        wizard.check_team().unwrap_err().text,
        format!(
            "Codex can't run on {}. Pick another harness.",
            super::THIS_COMPUTER
        )
    );
}

#[test]
fn a_master_only_harness_is_picked_for_the_master_but_never_for_agents() {
    use std::os::unix::fs::PermissionsExt;
    let bin = tempfile::Builder::new()
        .prefix("ca-tui-master-only-")
        .tempdir_in(std::fs::canonicalize("/tmp").unwrap())
        .unwrap();
    for name in ["codex", "crazyagent-rcli"] {
        let path = bin.path().join(name);
        std::fs::write(&path, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let entries = crate::harnesses::catalog(&crate::harnesses::Search::new(
        vec![bin.path().to_path_buf()],
        None,
        Vec::new(),
    ));
    let choices = super::new_project_page::harness_choices_from(&entries);
    let at = |id: &str| choices.iter().position(|choice| choice.id == id).unwrap();
    let mut wizard = wizard();
    wizard.research = vec![ResearchKind::MarketResearch];
    load_catalog(&mut wizard, &["c-codex"]);
    wizard.go(Step::Team);
    wizard.set_harnesses(choices.clone());
    let rows = wizard.team.as_ref().unwrap().sub_harnesses.len();
    assert_eq!(wizard.team.as_ref().unwrap().master, "codex");
    assert!(rows >= 1, "the default team has an agent row");
    wizard.key(key(KeyCode::Enter));
    for _ in 0..at("rcli") {
        wizard.key(key(KeyCode::Down));
    }
    wizard.key(key(KeyCode::Enter));
    assert_eq!(wizard.picker, None, "RCLI is picked for the master");
    assert_eq!(wizard.team.as_ref().unwrap().master, "rcli");
    assert!(
        wizard.check_team().is_ok(),
        "{:?}",
        wizard.check_team().err()
    );
    for _ in 0..=rows {
        wizard.key(key(KeyCode::Down));
    }
    assert_eq!(wizard.team_row, rows + 1);
    wizard.key(key(KeyCode::Enter));
    assert_eq!(
        wizard.picker,
        Some(Picker {
            target: PickFor::NewSlot,
            cursor: 0
        })
    );
    for _ in 0..at("rcli") {
        wizard.key(key(KeyCode::Down));
    }
    wizard.key(key(KeyCode::Enter));
    assert!(
        wizard.picker.is_some(),
        "RCLI is listed for agents but not picked"
    );
    assert_eq!(wizard.team.as_ref().unwrap().sub_harnesses.len(), rows);
    wizard.team.as_mut().unwrap().sub_harnesses[0].harness = "rcli".into();
    assert_eq!(
        wizard.check_team().unwrap_err().text,
        "RCLI runs only as the master. Pick another harness."
    );
}

#[test]
fn the_default_team_moves_off_harnesses_that_are_not_installed() {
    let mut fresh = wizard();
    fresh.research = vec![
        ResearchKind::MarketResearch,
        ResearchKind::CompetitorResearch,
    ];
    load_engine_catalog(&mut fresh, &["c-codex"]);
    let team = fresh.team.clone().unwrap();
    assert_eq!(team.master, "codex");
    assert!(team.sub_harnesses.is_empty());
    let catalog = |codex: HarnessState| {
        vec![
            HarnessChoice {
                id: "codex".into(),
                name: "Codex".into(),
                state: codex,
                limited: None,
            },
            HarnessChoice {
                id: "claude-code".into(),
                name: "Claude Code".into(),
                state: HarnessState::Ready,
                limited: None,
            },
            HarnessChoice {
                id: "opencode".into(),
                name: "OpenCode".into(),
                state: HarnessState::Ready,
                limited: None,
            },
        ]
    };
    fresh.set_harnesses(catalog(HarnessState::NotInstalled));
    let fitted = fresh.team.clone().unwrap();
    assert_eq!(fitted.master, "claude-code");
    assert!(fitted.sub_harnesses.is_empty());
    assert_eq!((fitted.min_agents, fitted.max_agents), (1, TEAM_AGENTS_MAX));
    assert!(fresh.check_team().is_ok());

    let mut edited = wizard();
    edited.research = vec![ResearchKind::MarketResearch];
    load_engine_catalog(&mut edited, &["c-codex"]);
    edited.go(Step::Team);
    edited.key(key(KeyCode::Char(' ')));
    assert!(!edited.team.as_ref().unwrap().master_tools);
    edited.set_harnesses(catalog(HarnessState::NotInstalled));
    assert_eq!(edited.team.as_ref().unwrap().master, "codex");
    assert_eq!(
        edited.check_team().unwrap_err().text,
        "Codex is not installed. Pick another harness."
    );

    let mut early = wizard();
    early.research = vec![ResearchKind::MarketResearch];
    early.set_harnesses(catalog(HarnessState::NotInstalled));
    assert_eq!(early.team, None);
    load_engine_catalog(&mut early, &["c-codex"]);
    assert_eq!(early.team.as_ref().unwrap().master, "claude-code");

    let mut none = wizard();
    none.research = vec![ResearchKind::MarketResearch];
    load_engine_catalog(&mut none, &["c-codex"]);
    none.set_harnesses(vec![HarnessChoice {
        id: "codex".into(),
        name: "Codex".into(),
        state: HarnessState::NotInstalled,
        limited: None,
    }]);
    assert_eq!(none.team.as_ref().unwrap().master, "codex");
}

#[test]
fn documents_by_path_check_type_size_count_and_duplicates() {
    let home = tempfile::tempdir().unwrap();
    let research = home.path().join("Research");
    std::fs::create_dir(&research).unwrap();
    std::fs::write(research.join("buoy-spec.pdf"), b"%PDF-1.7").unwrap();
    std::fs::write(research.join("notes.md"), "# Notes\n").unwrap();
    std::fs::write(research.join("clip.mov"), b"video").unwrap();
    std::fs::write(research.join(".hidden.md"), "x").unwrap();
    let big = std::fs::File::create(home.path().join("huge.pdf")).unwrap();
    big.set_len(51 * 1024 * 1024).unwrap();
    std::os::unix::fs::symlink(research.join("notes.md"), home.path().join("link.md")).unwrap();
    let mut wizard = Wizard::new(Vec::new(), Some(home.path().to_path_buf()));
    wizard.go(Step::Documents);
    assert_eq!(wizard.focused(), Control::Path);

    let add = |wizard: &mut Wizard, text: &str| {
        wizard.key(control('u'));
        type_text(wizard, text);
        wizard.key(key(KeyCode::Enter));
        wizard.note.as_ref().map(|n| n.text.clone())
    };
    assert_eq!(
        add(&mut wizard, "~/nope.pdf").as_deref(),
        Some("No file or folder at ~/nope.pdf.")
    );
    assert_eq!(
        add(&mut wizard, "relative.pdf").as_deref(),
        Some("Type a full path, starting with / or ~.")
    );
    assert_eq!(
        add(&mut wizard, "~/huge.pdf").as_deref(),
        Some("Too big: huge.pdf is 51 MB. The limit is 50 MB per file.")
    );
    assert_eq!(
        add(&mut wizard, "~/Research/clip.mov").as_deref(),
        Some(
            "clip.mov is not a supported type. Add PDF, Markdown, text, CSV, Word or image files."
        )
    );
    assert_eq!(add(&mut wizard, "~/Research"), None);
    assert_eq!(
        wizard
            .documents
            .iter()
            .map(|d| (d.name.as_str(), d.kind(), d.bytes))
            .collect::<Vec<_>>(),
        [("buoy-spec.pdf", "PDF", 8), ("notes.md", "Markdown", 8)]
    );
    assert_eq!(wizard.path.value(), "");
    assert!(
        wizard
            .documents
            .iter()
            .all(|d| std::path::Path::new(&d.path).is_absolute())
    );
    assert_eq!(
        add(&mut wizard, "~/link.md").as_deref(),
        Some("notes.md is already in the list.")
    );
    wizard.key(control('u'));
    wizard.key(key(KeyCode::Down));
    assert_eq!(wizard.focused(), Control::Documents);
    wizard.key(key(KeyCode::Down));
    wizard.key(key(KeyCode::Char('d')));
    assert_eq!(wizard.documents[0].name, "buoy-spec.pdf");
    assert_eq!(wizard.documents.len(), 1);
    wizard.key(key(KeyCode::Up));
    assert_eq!(wizard.focused(), Control::Path);
    assert_eq!(add(&mut wizard, "~/link.md"), None);
    let canonical = std::fs::canonicalize(research.join("notes.md")).unwrap();
    assert_eq!(
        wizard.documents.last().unwrap().path,
        canonical.to_str().unwrap()
    );

    let many = home.path().join("many");
    std::fs::create_dir(&many).unwrap();
    for index in 0..15 {
        std::fs::write(many.join(format!("{index:02}.txt")), "x").unwrap();
    }
    let before = wizard.documents.len();
    assert_eq!(
        add(&mut wizard, "~/many").as_deref(),
        Some("A project holds at most 16 documents. Remove one first.")
    );
    assert_eq!(wizard.documents.len(), before);
}

#[test]
fn a_folder_of_documents_adds_only_its_own_files_never_where_its_links_point() {
    let home = tempfile::tempdir().unwrap();
    let shared = home.path().join("Shared");
    std::fs::create_dir(&shared).unwrap();
    std::fs::write(shared.join("notes.md"), "# Notes\n").unwrap();
    std::fs::write(home.path().join("Passwords.csv"), "DUMMY-SECRET-106\n").unwrap();
    std::os::unix::fs::symlink("../Passwords.csv", shared.join("leak.csv")).unwrap();
    let mut wizard = Wizard::new(Vec::new(), Some(home.path().to_path_buf()));
    wizard.go(Step::Documents);
    wizard.key(control('u'));
    type_text(&mut wizard, "~/Shared");
    wizard.key(key(KeyCode::Enter));
    assert_eq!(wizard.note.as_ref().map(|n| n.text.clone()), None);
    let listed = std::fs::canonicalize(&shared).unwrap();
    assert_eq!(
        wizard
            .documents
            .iter()
            .map(|d| (d.name.as_str(), d.path.as_str()))
            .collect::<Vec<_>>(),
        [("notes.md", listed.join("notes.md").to_str().unwrap())],
        "a link in the folder is skipped, not followed to its target"
    );
}

#[test]
fn tab_completes_a_path_like_a_shell() {
    let home = tempfile::tempdir().unwrap();
    std::fs::create_dir(home.path().join("Research")).unwrap();
    std::fs::write(home.path().join("Research/report-a.md"), "a").unwrap();
    std::fs::write(home.path().join("Research/report-b.md"), "b").unwrap();
    let mut wizard = Wizard::new(Vec::new(), Some(home.path().to_path_buf()));
    wizard.go(Step::Documents);
    type_text(&mut wizard, "~/Res");
    wizard.key(key(KeyCode::Tab));
    assert_eq!(wizard.path.value(), "~/Research/");
    type_text(&mut wizard, "r");
    wizard.key(key(KeyCode::Tab));
    assert_eq!(wizard.path.value(), "~/Research/report-");
    assert_eq!(wizard.focused(), Control::Path);
    wizard.key(key(KeyCode::Tab));
    assert_eq!(wizard.focused(), Control::Back);
}

#[test]
fn the_stack_grid_toggles_filters_and_adds_custom_entries() {
    let mut wizard = wizard();
    load_catalog(&mut wizard, &[]);
    wizard.go(Step::Stack);
    assert_eq!(wizard.grid_shape(), (3, 4));
    wizard.key(key(KeyCode::Char(' ')));
    wizard.key(key(KeyCode::Down));
    wizard.key(key(KeyCode::Right));
    assert_eq!(wizard.grid, 5);
    wizard.key(key(KeyCode::Char(' ')));
    assert_eq!(wizard.tech, ["TypeScript", "Java"]);
    wizard.key(key(KeyCode::Right));
    wizard.key(key(KeyCode::Right));
    assert_eq!(wizard.grid, 9);
    wizard.key(key(KeyCode::Char('/')));
    assert!(wizard.filtering);
    type_text(&mut wizard, "post");
    assert_eq!(wizard.tech_options(), ["PostgreSQL"]);
    assert_eq!(wizard.grid, 0);
    wizard.key(key(KeyCode::Enter));
    assert!(!wizard.filtering);
    wizard.key(key(KeyCode::Char(' ')));
    assert_eq!(wizard.tech, ["TypeScript", "Java", "PostgreSQL"]);
    wizard.key(key(KeyCode::Char('/')));
    wizard.key(key(KeyCode::Esc));
    assert_eq!(wizard.tech_options().len(), 30);

    wizard.key(key(KeyCode::Tab));
    assert_eq!(wizard.focused(), Control::Custom);
    type_text(&mut wizard, "TimescaleDB");
    wizard.key(key(KeyCode::Enter));
    assert_eq!(
        wizard.note.as_ref().map(|n| (n.text.as_str(), n.error)),
        Some(("Added", false))
    );
    wizard.key(key(KeyCode::Enter));
    assert_eq!(
        wizard.note.as_ref().map(|n| n.text.as_str()),
        Some("TimescaleDB is already in the list.")
    );
    wizard.key(control('u'));
    type_text(&mut wizard, "react");
    wizard.key(key(KeyCode::Enter));
    assert_eq!(
        wizard.tech,
        ["TypeScript", "Java", "PostgreSQL", "TimescaleDB", "React"]
    );

    wizard.key(key(KeyCode::Tab));
    assert_eq!(wizard.focused(), Control::Platforms);
    wizard.key(key(KeyCode::Char(' ')));
    wizard.key(key(KeyCode::Down));
    wizard.key(key(KeyCode::Char(' ')));
    assert_eq!(wizard.platforms, [Platform::Website, Platform::ApiBackend]);
    wizard.width = 120;
    assert_eq!(wizard.grid_shape(), (4, 5));
}

#[test]
fn work_toggles_follow_the_engine_order_and_the_pool_radio_selects_as_it_moves() {
    let mut wizard = wizard();
    wizard.go(Step::Work);
    wizard.key(key(KeyCode::Down));
    wizard.key(key(KeyCode::Char(' ')));
    wizard.key(key(KeyCode::Up));
    wizard.key(key(KeyCode::Enter));
    assert_eq!(
        wizard.research,
        [
            ResearchKind::CompetitorResearch,
            ResearchKind::MarketResearch
        ]
    );
    assert_eq!(
        wizard.research_sorted(),
        [
            ResearchKind::MarketResearch,
            ResearchKind::CompetitorResearch
        ]
    );
    wizard.go(Step::Pool);
    assert_eq!(wizard.pool_name(), Some("Main"));
    wizard.key(key(KeyCode::Down));
    assert_eq!(wizard.pool_name(), Some("Unnamed pool"));
    wizard.key(key(KeyCode::Down));
    assert_eq!(wizard.pool, None);
    wizard.key(key(KeyCode::Down));
    assert_eq!(wizard.pool, None);
    wizard.key(key(KeyCode::Up));
    assert_eq!(wizard.pool_name(), Some("Unnamed pool"));
    assert_eq!(wizard.key(key(KeyCode::Char('a'))), Reply::CreatePool);
    wizard.set_pools(Vec::new());
    assert_eq!(wizard.pool, None);
    assert_eq!(wizard.key(key(KeyCode::Enter)), Reply::Handled);
    assert_eq!(wizard.step, Step::Team);
}

#[test]
fn create_sends_every_field_and_then_waits_for_the_engine() {
    let home = tempfile::tempdir().unwrap();
    std::fs::write(home.path().join("scope.csv"), "a,b\n").unwrap();
    let mut wizard = Wizard::new(pool_choices(&config()), Some(home.path().to_path_buf()));
    type_text(&mut wizard, "Tidepool ");
    wizard.key(key(KeyCode::Tab));
    wizard.paste(" Buoy\r\ndashboard \u{1b}");
    wizard.research = vec![ResearchKind::FrontEndDesign, ResearchKind::MarketResearch];
    wizard.platforms = vec![Platform::Cli, Platform::Website];
    wizard.tech = vec!["Rust".into()];
    load_engine_catalog(&mut wizard, &["c-codex"]);
    wizard.go(Step::Documents);
    type_text(&mut wizard, "~/scope.csv");
    wizard.key(key(KeyCode::Enter));
    wizard.publish.on = false;
    wizard.go(Step::Review);
    let Reply::Create(request) = wizard.key(key(KeyCode::Enter)) else {
        panic!("create expected");
    };
    let (spec, setup) = *request;
    assert_eq!(spec.name, "Tidepool");
    assert!(spec.repositories.is_empty());
    assert_eq!(setup.about, "Buoy\ndashboard");
    assert_eq!(setup.platforms, [Platform::Website, Platform::Cli]);
    assert_eq!(
        setup.research,
        [
            ResearchKind::MarketResearch,
            ResearchKind::FrontEndDesign,
            ResearchKind::RoadmapPlanning
        ]
    );
    assert_eq!(
        setup.pool.as_ref().map(CredentialRef::as_str),
        Some("pool-main")
    );
    assert_eq!(setup.team.as_ref().unwrap().max_agents, TEAM_AGENTS_MAX);
    assert!(setup.team.as_ref().unwrap().sub_harnesses.is_empty());
    assert_eq!(setup.documents.len(), 1);
    assert!(setup.documents[0].ends_with("/scope.csv"));
    assert!(setup.validate().is_ok());
    assert_eq!(
        wizard.phase,
        Phase::Creating {
            pool: true,
            created: false
        }
    );
    assert_eq!(wizard.key(key(KeyCode::Enter)), Reply::Ignored);
    assert_eq!(wizard.key(key(KeyCode::Esc)), Reply::Background);
    wizard.created();
    assert_eq!(
        wizard.phase,
        Phase::Creating {
            pool: true,
            created: true
        }
    );
}

/// On Linux, where agents run Sandboxed alone in this version, the form preselects Sandboxed,
/// so creating a project never asks the engine to save a level it refuses there with
/// `agent_access_unavailable`.
#[cfg(target_os = "linux")]
#[test]
fn review_preselects_sandboxed_where_own_branch_cannot_run() {
    use kernel_sandbox::policy::AgentAccess;
    let wizard = Wizard::new(pool_choices(&config()), None);
    assert_eq!(wizard.access, AgentAccess::Sandboxed);
}

#[cfg(target_os = "macos")]
#[test]
fn review_preselects_own_branch_and_left_and_right_change_the_agent_access() {
    use kernel_sandbox::policy::AgentAccess;
    let mut wizard = Wizard::new(pool_choices(&config()), None);
    type_text(&mut wizard, "Tidepool");
    load_catalog(&mut wizard, &["c-codex"]);
    wizard.publish.on = false;
    wizard.go(Step::Review);
    assert_eq!(wizard.access, AgentAccess::OwnBranch);
    assert_eq!(wizard.focused(), Control::Continue);
    assert_eq!(
        wizard.controls(),
        [Control::Access, Control::Back, Control::Continue]
    );
    wizard.focus_on(Control::Access);
    assert_eq!(wizard.key(key(KeyCode::Right)), Reply::Handled);
    assert_eq!(wizard.access, AgentAccess::Full);
    assert_eq!(wizard.key(key(KeyCode::Right)), Reply::Handled);
    assert_eq!(wizard.access, AgentAccess::Sandboxed);
    assert_eq!(wizard.key(key(KeyCode::Left)), Reply::Handled);
    assert_eq!(wizard.access, AgentAccess::Full);
    assert_eq!(wizard.key(key(KeyCode::Char(' '))), Reply::Handled);
    assert_eq!(wizard.access, AgentAccess::Sandboxed);
    assert_eq!(wizard.key(key(KeyCode::Left)), Reply::Handled);
    assert!(matches!(wizard.key(key(KeyCode::Enter)), Reply::Create(_)));
    assert_eq!(wizard.access, AgentAccess::Full);
    assert_eq!(wizard.key(key(KeyCode::Right)), Reply::Ignored);
    assert_eq!(wizard.access, AgentAccess::Full);
}

#[test]
fn create_jumps_to_the_first_step_that_needs_a_fix() {
    let mut wizard = wizard();
    wizard.go(Step::Review);
    assert_eq!(wizard.key(key(KeyCode::Enter)), Reply::Handled);
    assert_eq!(wizard.step, Step::About);
    assert_eq!(wizard.focused(), Control::Name);
    assert_eq!(wizard.phase, Phase::Editing);
}

#[test]
fn a_busy_engine_refusal_says_why_and_keeps_the_draft_on_review() {
    let mut wizard = wizard();
    wizard.go(Step::Review);
    wizard.failed("owner_busy");
    assert_eq!(
        wizard.phase,
        Phase::Failed {
            title: "CrazyAgent is busy with other windows.".into(),
            detail:
                "Your draft is kept. Wait a moment, then press Enter and create the project again."
                    .into(),
            step: Step::Review
        }
    );
}

#[test]
fn engine_failures_map_to_plain_copy_and_the_step_that_fixes_them() {
    let mut wizard = wizard();
    wizard.go(Step::Review);
    wizard.failed("pool_missing");
    assert_eq!(
        wizard.phase,
        Phase::Failed {
            title: "Could not create the project.".into(),
            detail: "Pool Main no longer exists. Pick another pool.".into(),
            step: Step::Pool
        }
    );
    assert_eq!(wizard.key(key(KeyCode::Char('x'))), Reply::Ignored);
    wizard.key(key(KeyCode::Enter));
    assert_eq!((wizard.step, &wizard.phase), (Step::Pool, &Phase::Editing));
    for (code, step) in [
        ("document_too_large", Step::Documents),
        ("team_agent_range_invalid", Step::Team),
        ("project_folder_exists", Step::Review),
        ("project_about_invalid", Step::About),
        ("home_new_project_failed", Step::Review),
    ] {
        wizard.failed(code);
        let Phase::Failed {
            step: shown,
            detail,
            ..
        } = &wizard.phase
        else {
            panic!("failed phase");
        };
        assert_eq!(*shown, step, "{code}");
        assert!(!detail.contains('_'), "{detail}");
    }
    wizard.failed("some_new_code");
    assert_eq!(
        wizard.phase,
        Phase::Failed {
            title: "Could not create the project.".into(),
            detail: "Press Enter to go back, then try again. (code: some_new_code)".into(),
            step: Step::Review
        }
    );
    assert_eq!(wizard.key(key(KeyCode::Esc)), Reply::Leave);
    assert_eq!(wizard.phase, Phase::Editing);
}

#[test]
fn sizes_paths_and_harness_names_read_plainly() {
    assert_eq!(size_label(800), "800 B");
    assert_eq!(size_label(38 * 1024), "38 KB");
    assert_eq!(size_label(2_516_582), "2.4 MB");
    assert_eq!(size_label(50 * 1024 * 1024), "50 MB");
    assert_eq!(size_label(1_288_490_189), "1.2 GB");
    let home = std::path::Path::new("/Users/owner");
    assert_eq!(
        display_path("/Users/owner/CrazyAgent/tidepool", Some(home)),
        "~/CrazyAgent/tidepool"
    );
    assert_eq!(
        display_path("/Users/ownerx/a", Some(home)),
        "/Users/ownerx/a"
    );
    assert_eq!(harness_name("claude", None), "Claude Code");
    assert_eq!(harness_name("mystery", None), "mystery");
}

#[test]
fn a_harness_named_without_a_catalog_at_hand_gets_the_name_its_manifest_gives_it() {
    let listed = crate::harnesses::specs();
    assert_eq!(listed.len(), 18);
    for spec in listed {
        assert_eq!(harness_name(spec.id, None), spec.name, "{}", spec.id);
    }
    assert_eq!(harness_name("rcli", None), "RCLI");
    assert_eq!(harness_name("claude", None), "Claude Code");
    assert_eq!(harness_name("kiro", None), "Kiro CLI");
    for unlisted in ["gemini", "claude-codex", "Codex", ""] {
        assert_eq!(harness_name(unlisted, None), unlisted, "{unlisted}");
    }
}

#[test]
fn new_project_toggle_defaults_on() {
    let mut wizard = wizard();
    assert!(
        wizard.roadmap,
        "a new project plans a roadmap after research by default"
    );
    for _ in 0..3 {
        wizard.key(shift(KeyCode::Right));
    }
    assert_eq!(wizard.step, Step::Work);
    assert_eq!(wizard.focused(), Control::Work);
    for _ in 0..ResearchKind::ALL.len() + 2 {
        wizard.key(key(KeyCode::Down));
    }
    let research = wizard.research.clone();
    assert_eq!(wizard.key(key(KeyCode::Char(' '))), Reply::Handled);
    assert!(!wizard.roadmap, "Space on the last row turns planning off");
    assert_eq!(wizard.research, research, "no research toggle moved");
    assert_eq!(wizard.key(key(KeyCode::Enter)), Reply::Handled);
    assert!(wizard.roadmap, "Enter turns it on again");
    wizard.key(key(KeyCode::Up));
    wizard.key(key(KeyCode::Char(' ')));
    assert!(
        wizard.roadmap,
        "a research row never changes the roadmap toggle"
    );
    assert!(
        wizard
            .research
            .contains(&ResearchKind::ALL[ResearchKind::ALL.len() - 1])
    );
}

/// The owner clears the research while its catalog read is still in flight and opens the
/// harness picker on the team's only slot; the reply for no research replaces the team with
/// one that has no slots. The picker closes with the team it was opened for, so Enter never
/// picks into a slot that is gone.
#[test]
fn a_catalog_reply_that_replaces_the_team_closes_an_open_harness_picker() {
    let mut wizard = wizard();
    wizard.research = vec![ResearchKind::MarketResearch];
    load_catalog(&mut wizard, &["b-claude", "c-codex"]);
    wizard.research.clear();
    let (pool, research) = wizard
        .catalog_request()
        .expect("the cleared research is read");
    wizard.go(Step::Team);
    assert_eq!(wizard.team.as_ref().unwrap().sub_harnesses.len(), 1);
    wizard.key(key(KeyCode::Down));
    wizard.key(key(KeyCode::Enter));
    assert_eq!(
        wizard.picker,
        Some(Picker {
            target: PickFor::Slot(0),
            cursor: 0
        })
    );

    let signed = BTreeSet::from([CredentialRef::new("c-codex").unwrap()]);
    let served = catalog(&config(), pool.as_ref(), &research, &signed, None).unwrap();
    assert!(served.default_team.sub_harnesses.is_empty());
    wizard.apply_catalog(pool, research, Ok(served));

    assert_eq!(
        wizard.picker, None,
        "the picker was open for the team the reply replaced"
    );
    assert_eq!(wizard.key(key(KeyCode::Enter)), Reply::Handled);
    assert!(wizard.team.as_ref().unwrap().sub_harnesses.is_empty());
}

#[test]
fn printable_shows_tag_and_hidden_characters_and_joins_lines() {
    assert_eq!(
        super::new_project_view::printable("tag\u{e0067}\nnext\u{feff}".into()),
        "tag\\u{e0067} next\\ufeff"
    );
}
