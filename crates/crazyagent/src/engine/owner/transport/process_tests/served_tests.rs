use super::*;
use crate::instruction_files::{EditDelivery, Mode};
use crate::sdk_context::CONTEXT_PLUGIN;
use crate::sdk_context::served::ServedRows;
use crate::sdk_slice::EngineRefusals;
use bus_gateway::{AllOn, Gateway, Grants};
use kernel_plugin_host::generated::permissions::PERMISSIONS;
use kernel_plugin_host::permission::{BundledGrant, Tier as GrantTier};
use rusqlite::{Transaction, TransactionBehavior};
use sdk::Refusal;
use sdk::generated::context::{self, Bundle, Order};
use sdk::generated::context_rows::{self, Provide};
use sdk_host::{Bound, Providers};

/// The test plugin of tier 1 that holds `context.read`.
const READER: &str = "reader";

/// The test plugin of tier 1 that holds no permission.
const BARE: &str = "bare";

/// The test plugin of tier 2 that holds no permission: a grant may not hold a permission a
/// capability above its tier needs, so the tier check alone refuses its save.
const WRITER_T2: &str = "writer-t2";

/// The test plugin of tier 3 that holds `context.settings_write`.
const WRITER_T3: &str = "writer-t3";

/// The grants the rows call under: the bundled context plugin as it ships and four
/// callers.
const TABLE: [BundledGrant; 5] = [
    BundledGrant {
        plugin: BARE,
        tier: GrantTier::T1,
        permissions: &[],
        essential: false,
        capabilities: &[],
        subscribes: &[],
    },
    BundledGrant {
        plugin: READER,
        tier: GrantTier::T1,
        permissions: &["context.read"],
        essential: false,
        capabilities: &[],
        subscribes: &[],
    },
    BundledGrant {
        plugin: WRITER_T2,
        tier: GrantTier::T2,
        permissions: &[],
        essential: false,
        capabilities: &[],
        subscribes: &[],
    },
    BundledGrant {
        plugin: WRITER_T3,
        tier: GrantTier::T3,
        permissions: &["context.settings_write"],
        essential: false,
        capabilities: &[],
        subscribes: &[],
    },
    BundledGrant {
        plugin: CONTEXT_PLUGIN,
        tier: GrantTier::T1,
        permissions: &["context_rows.read", "context_rows.write"],
        essential: true,
        capabilities: &["context"],
        subscribes: &[],
    },
];

/// A set-up project with an app and a project text and one team agent whose own text is
/// saved. Input: the engine root. Output: the project and the agent id.
fn agent_project(root: &Path) -> (ProjectId, i64) {
    let folder = root.join("project");
    fs::create_dir_all(folder.join(".crazyagent")).unwrap();
    let project = with_project(root, &folder);
    save(root, None, "App rule.\n", 0).unwrap();
    save(root, Some(project.clone()), "Project rule, longer.\n", 0).unwrap();
    let agent = team_agent(root, project.as_str(), "builder", "codex");
    agent_save(root, &project, agent, "Agent rule.\n", 0, None).unwrap();
    (project, agent)
}

/// Runs one served call as a calling plugin through the real gateway, the generated
/// serving host and the engine's `served()`, with the served `context_rows` provider in
/// the given transaction. Inputs: the transaction, the caller and the call. Output: the
/// call's result.
fn served_as<T>(
    tx: &Transaction<'_>,
    caller: &'static str,
    call: impl FnOnce(&dyn sdk::Host) -> Result<T, Refusal>,
) -> Result<T, Refusal> {
    let grants = Grants::from_table(&TABLE, &PERMISSIONS).expect("the test grants build");
    let refusals = EngineRefusals::new();
    let gateway = Gateway::new(&grants, &refusals, &AllOn);
    let rows = ServedRows::new(tx);
    let providers = Providers {
        context_rows: &rows,
        editor: &crate::security_caps::Absent,
        events: &crate::security_caps::Absent,
        fs: &crate::security_caps::Absent,
        message_rows: &crate::security_caps::Absent,
        model_rows: &crate::security_caps::Absent,
        net: &crate::security_caps::Absent,
        process: &crate::security_caps::Absent,
        project_rows: &crate::security_caps::Absent,
        sandbox: &crate::security_caps::Absent,
        secrets: &crate::security_caps::Absent,
        settings: &crate::security_caps::Absent,
        service: &crate::security_caps::Absent,
        storage: &crate::security_caps::Absent,
        update: &crate::security_caps::Absent,
        workflow_graphs: &crate::security_caps::Absent,
    };
    let served = crate::generated_served::served::served();
    let host = Bound::serving(gateway.bind(caller), &providers, &served);
    call(&host)
}

/// Calls `context.bundle` as a plugin in a read transaction. Inputs: the root, the caller,
/// the project id, the agent id and the budget. Output: the bundle or the refusal.
fn bundle_as(
    root: &Path,
    caller: &'static str,
    project: &str,
    agent: u64,
    budget: u32,
) -> Result<Bundle, Refusal> {
    let connection = read_only(root).unwrap();
    let tx = connection.unchecked_transaction().unwrap();
    served_as(&tx, caller, |host| {
        context::bundle(host, project.to_owned(), agent, budget)
    })
}

/// Calls `context.save_settings` as a plugin in one immediate transaction, committed only
/// when the save landed. Inputs: the root, the caller, the project and the order. Output:
/// the save's result.
fn save_as(
    root: &Path,
    caller: &'static str,
    project: &ProjectId,
    order: Order,
) -> Result<(), Refusal> {
    let mut connection = rusqlite::Connection::open(root.join("engine.db")).unwrap();
    let tx = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    let saved = served_as(&tx, caller, |host| {
        context::save_settings(host, project.as_str().to_owned(), order)
    });
    match saved.is_ok() {
        true => tx.commit().unwrap(),
        false => tx.rollback().unwrap(),
    }
    saved
}

/// What 2.4.4 gives one team agent, without the instruction files section a bundle never
/// holds: the verbatim 2.4.4 launch text and agent join the oracle rows keep, over the
/// engine's own reads. Inputs: the root, the project and the agent. Output: the text and
/// the bytes of its given part.
fn oracle(root: &Path, project: &ProjectId, agent: i64) -> (String, usize) {
    use crate::sdk_context::oracle_tests::{home, text_2_4_4};
    let connection = read_only(root).unwrap();
    let tx = connection.unchecked_transaction().unwrap();
    let launch = crate::launch_context::agent_project(&tx, project).unwrap();
    let (own, _) = crate::storage::agent_text::read(&tx, project, agent).unwrap();
    let given = text_2_4_4(&launch).unwrap();
    let before = given.len();
    (home::with_agent(given, &own), before)
}

/// The stored settings and version of a project as the owner read shows them. Inputs: the
/// root and the project. Output: both.
fn current(root: &Path, project: &ProjectId) -> (InstructionSettings, u64) {
    let view = instruction_settings(root, project, None).unwrap();
    (view.settings, view.version)
}

/// A rejection with a code. Input: the code. Output: the refusal.
fn rejected(code: &str) -> Refusal {
    Refusal::Rejected {
        code: code.to_owned(),
    }
}

/// An order with the fixed budget. Inputs: the mode and edit delivery. Output: the order.
fn order(mode: context::Mode, edits: context::Edits) -> Order {
    Order {
        mode,
        repeated: context::Repeated::Keep,
        edits,
        budget: crazyagent_plugin_context::BUDGET,
    }
}

/// A plugin holding `context.read` gets, through the context plugin, the text 2.4.4 gives
/// the agent less the instruction files section, byte for byte, with its byte count; an
/// agent with no text of its own gets the given text alone.
#[test]
fn served_bundle_equals_given_plus_agent() {
    let (_guard, root) = root();
    let (project, agent) = agent_project(&root);
    let (expected, given) = oracle(&root, &project, agent);
    assert!(expected.contains("Agent rule.") && expected.contains("Project rule, longer."));
    let budget = u32::try_from(crazyagent_plugin_context::GIVEN_BYTES_MAX).unwrap();
    let bundle = bundle_as(&root, READER, project.as_str(), agent as u64, budget).unwrap();
    assert_eq!(bundle.items.concat(), expected);
    assert_eq!(bundle.bytes as usize, expected.len());
    let quiet = team_agent(&root, project.as_str(), "tester", "codex");
    let (alone, _) = oracle(&root, &project, quiet);
    assert_eq!(alone.len(), given);
    let bundle = bundle_as(&root, READER, project.as_str(), quiet as u64, budget).unwrap();
    assert_eq!(bundle.items.concat(), alone);
}

/// The budget bounds the given part only, as a launch bounds it: a budget of exactly the
/// given text's bytes serves a longer bundle, and one byte less refuses with the 2.4.4 code
/// of the larger part.
#[test]
fn the_budget_bounds_the_given_part_only() {
    let (_guard, root) = root();
    let (project, agent) = agent_project(&root);
    let (expected, given) = oracle(&root, &project, agent);
    let exact = u32::try_from(given).unwrap();
    let bundle = bundle_as(&root, READER, project.as_str(), agent as u64, exact).unwrap();
    assert!(bundle.bytes > exact);
    assert_eq!(bundle.items.concat(), expected);
    assert_eq!(
        bundle_as(&root, READER, project.as_str(), agent as u64, exact - 1),
        Err(rejected("agent_instructions_too_large_project"))
    );
}

/// An agent of another project, an agent id the store never holds, no such agent and an
/// unknown project are each `context_rows_request`, and no text is read for them.
#[test]
fn an_agent_of_another_project_is_context_rows_request() {
    let (_guard, root) = root();
    let (project, agent) = agent_project(&root);
    let other = team_agent(&root, "other-project", "builder", "codex");
    let budget = crazyagent_plugin_context::BUDGET;
    for (named, id) in [
        (project.as_str(), other as u64),
        (project.as_str(), 0),
        (project.as_str(), u64::MAX),
        (project.as_str(), (agent + 100) as u64),
        ("other-project", other as u64),
        ("Not A Project", agent as u64),
    ] {
        assert_eq!(
            bundle_as(&root, READER, named, id, budget),
            Err(rejected("context_rows_request")),
            "{named} {id}"
        );
    }
}

/// A budget past 65,536 is `context_budget_over` before any host call: the project named
/// would be refused by the provider, and is never asked.
#[test]
fn bundle_over_the_budget_cap_is_context_budget_over() {
    let (_guard, root) = root();
    let (_, agent) = agent_project(&root);
    for budget in [crazyagent_plugin_context::BUDGET + 1, u32::MAX] {
        assert_eq!(
            bundle_as(&root, READER, "Not A Project", agent as u64, budget),
            Err(rejected("context_budget_over"))
        );
    }
}

/// `context.save_settings` is tier 3: a tier 2 plugin holding its permission is refused by
/// tier and changes nothing; a tier 3 plugin saves the order over the stored settings,
/// keeping their transcripts and Edit with AI choices, as the next version.
#[test]
fn a_t2_caller_of_save_settings_is_refused_by_tier() {
    let (_guard, root) = root();
    let (project, _) = agent_project(&root);
    let (stored, version) = current(&root, &project);
    let owner = InstructionSettings {
        transcripts: !stored.transcripts,
        edit_with_ai: !stored.edit_with_ai,
        ..stored
    };
    instruction_settings(&root, &project, Some((owner, Some(version)))).unwrap();
    let before = current(&root, &project);
    assert_eq!(before.0, owner);
    let wanted = order(context::Mode::AppOnly, context::Edits::Badge);
    assert_eq!(
        save_as(&root, WRITER_T2, &project, wanted),
        Err(Refusal::TierTooHigh {
            capability: "context.save_settings"
        })
    );
    assert_eq!(current(&root, &project), before);
    save_as(&root, WRITER_T3, &project, wanted).unwrap();
    let after = current(&root, &project);
    assert_eq!(after.1, before.1 + 1);
    assert_eq!(after.0.mode, Mode::AppOnly);
    assert_eq!(after.0.edits, EditDelivery::Badge);
    assert_eq!(after.0.transcripts, before.0.transcripts);
    assert_eq!(after.0.edit_with_ai, before.0.edit_with_ai);
}

/// A served save with another budget is `context_budget_fixed` before any host call, and
/// a save naming a version older than the stored one is `stale_revision`, the 2.4.4 code,
/// and changes nothing.
#[test]
fn a_served_save_from_an_older_version_is_stale_revision() {
    let (_guard, root) = root();
    let (project, _) = agent_project(&root);
    let wanted = order(context::Mode::AppOnly, context::Edits::Badge);
    assert_eq!(
        save_as(
            &root,
            WRITER_T3,
            &project,
            Order {
                budget: 1,
                ..wanted
            }
        ),
        Err(rejected("context_budget_fixed"))
    );
    save_as(&root, WRITER_T3, &project, wanted).unwrap();
    let before = current(&root, &project);
    let mut connection = rusqlite::Connection::open(root.join("engine.db")).unwrap();
    let tx = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    let stale = ServedRows::new(&tx).save_settings(
        CONTEXT_PLUGIN,
        project.as_str().to_owned(),
        crate::sdk_context::settings::order(before.0),
        Some(before.1 - 1),
    );
    tx.rollback().unwrap();
    assert_eq!(
        stale,
        Err(Refusal::Failed {
            code: "stale_revision".to_owned()
        })
    );
    assert_eq!(current(&root, &project), before);
}

/// A plugin without `context.read` is not granted the served bundle.
#[test]
fn a_served_bundle_with_no_grant_is_not_granted() {
    let (_guard, root) = root();
    let (project, agent) = agent_project(&root);
    assert_eq!(
        bundle_as(&root, BARE, project.as_str(), agent as u64, 1),
        Err(Refusal::NotGranted {
            capability: "context.bundle",
            needs: "context.read"
        })
    );
}

/// The `context_rows` provider answers only the context plugin: the reader's own call to
/// it is refused, while the same reader's bundle, which the gateway runs as the context
/// plugin, reads it.
#[test]
fn the_provider_host_is_context_not_the_caller() {
    let (_guard, root) = root();
    let (project, agent) = agent_project(&root);
    let connection = read_only(&root).unwrap();
    let tx = connection.unchecked_transaction().unwrap();
    let rows = ServedRows::new(&tx);
    for caller in [READER, BARE, "projects"] {
        assert_eq!(
            rows.texts(caller, project.as_str().to_owned(), Some(agent as u64)),
            Err(rejected("context_rows_caller"))
        );
        assert_eq!(
            rows.settings(caller, project.as_str().to_owned()),
            Err(rejected("context_rows_caller"))
        );
    }
    let texts = rows
        .texts(
            CONTEXT_PLUGIN,
            project.as_str().to_owned(),
            Some(agent as u64),
        )
        .unwrap();
    assert_eq!(texts.agent.concat(), "Agent rule.\n");
    let budget = crazyagent_plugin_context::BUDGET;
    let bundle = bundle_as(&root, READER, project.as_str(), agent as u64, budget).unwrap();
    assert!(bundle.items.concat().contains("Agent rule."));
    assert!(matches!(
        served_as(&tx, READER, |host| context_rows::texts(
            host,
            project.as_str().to_owned(),
            Some(agent as u64)
        )),
        Err(Refusal::NotGranted { .. } | Refusal::TierTooHigh { .. })
    ));
}

/// A text of distinct numbered lines of exactly the given bytes, the last line padded.
/// Inputs: the line tag and the bytes. Output: the text.
fn filled(tag: &str, bytes: usize) -> String {
    let mut text = String::new();
    for index in 0.. {
        let line = format!("{tag} line {index:08}\n");
        if text.len() + line.len() > bytes {
            break;
        }
        text.push_str(&line);
    }
    let pad = bytes - text.len();
    if pad > 0 {
        text.push_str(&"x".repeat(pad - 1));
        text.push('\n');
    }
    assert_eq!(text.len(), bytes);
    text
}

/// The largest bundle: a given part just under the budget and a 64 KiB agent text still
/// fits the SDK's list bound and equals the 2.4.4 text byte for byte.
#[test]
fn the_largest_bundle_fits_and_equals_2_4_4() {
    let (_guard, root) = root();
    let folder = root.join("project");
    fs::create_dir_all(folder.join(".crazyagent")).unwrap();
    let project = with_project(&root, &folder);
    save(&root, None, &filled("app", 32_000), 0).unwrap();
    save(&root, Some(project.clone()), &filled("project", 33_000), 0).unwrap();
    let agent = team_agent(&root, project.as_str(), "builder", "codex");
    let own = filled("agent", crate::agent_home::TEXT_BYTES_MAX);
    agent_save(&root, &project, agent, &own, 0, None).unwrap();
    let (expected, given) = oracle(&root, &project, agent);
    assert!(given > 65_000 && given <= crazyagent_plugin_context::GIVEN_BYTES_MAX);
    let budget = crazyagent_plugin_context::BUDGET;
    let bundle = bundle_as(&root, READER, project.as_str(), agent as u64, budget).unwrap();
    assert_eq!(bundle.items.concat(), expected);
    assert_eq!(bundle.bytes as usize, expected.len());
    assert!(bundle.items.len() <= sdk::LIST_ITEMS_MAX);
    assert!(expected.len() > given + crate::agent_home::TEXT_BYTES_MAX - 2);
}
