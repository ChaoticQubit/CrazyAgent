use std::fs;
use std::os::unix::fs::symlink;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use crazyagent_plugin_harnesses::launch::Account;
use kernel_processes::exec::Runs;
use kernel_sandbox::policy::{AgentAccess, AgentNetwork, AgentPolicy, HomeCaches, ToolCacheScope};
use kernel_sandbox::shared_folders::{SharedFolders, SharedScope};
use kernel_security::secret::SecretString;
use kernel_storage::questions::{ClosedBy, NewQuestion};
use sdk::Refusal;
use sdk::generated::agents::{Agent, Provide};
use sdk::generated::context_rows::Edits;
use sdk::launch::{Asked, Bundle, Key, Runs as ServerRuns, Server};

use super::policy::{saved_for, under};
use super::unconfirmed::unconfirming;
use super::{Case, PLUGIN, shown, signed_in_as};
use crate::agents::desk::{Briefing, Desk, Outcome};
use crate::agents::{Accounts, Picked};

const BOTH: &str = "found-yesyes-done";
const NEITHER: &str = "found-nono-done";

/// A harness that says which of the two caches it found, then fills both.
const PROBE: &str = "#!/bin/sh\nread -r task\n\
    seen=no; [ -f \"$HOME/.cache/probe\" ] && seen=yes\n\
    npm=no; [ -f \"$HOME/.npm/_cacache/probe\" ] && npm=yes\n\
    mkdir -p \"$HOME/.cache\" \"$HOME/.npm/_cacache\"\n\
    echo x > \"$HOME/.cache/probe\"; echo x > \"$HOME/.npm/_cacache/probe\"\n\
    echo \"found-$seen$npm-done\"\n";
const STAYS: &str = "while read -r line; do :; done\n";

type Raise = (&'static str, fn(&mut AgentPolicy));
type Saved = Arc<Mutex<AgentPolicy>>;

fn choosing(access: AgentAccess, choice: HomeCaches) -> (Case, Saved) {
    let (case, saved) = under(AgentPolicy {
        access,
        home_caches: choice,
        ..AgentPolicy::default()
    });
    case.fake("claude", &format!("{PROBE}{STAYS}"));
    (case, saved)
}

fn said(case: &Case, agent: &Agent) -> String {
    case.printed(agent, "-done");
    let out = case.caps.output(PLUGIN, agent.id.clone(), 0);
    let data = out.expect("output").data;
    let text = String::from_utf8_lossy(&data);
    let found = [BOTH, NEITHER].into_iter().find(|one| text.contains(one));
    found.map_or_else(|| text.into_owned(), str::to_owned)
}

fn started(case: &Case) -> Agent {
    let agent = case.start().expect("started");
    assert_eq!(said(case, &agent), NEITHER);
    agent
}

fn again(case: &Case, agent: &Agent) -> String {
    case.caps
        .restart(PLUGIN, agent.id.clone())
        .expect("restarted");
    said(case, agent)
}

fn stop(case: &Case, agent: &Agent) {
    case.caps.stop(PLUGIN, agent.id.clone()).expect("stopped");
}

fn shelves(case: &Case) -> Vec<String> {
    let listed = |folder| fs::read_dir(folder).into_iter().flatten().flatten();
    listed(case.state_root().join("tool-cache"))
        .flat_map(|project| listed(project.path()))
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| name.starts_with("home-"))
        .collect()
}

#[test]
fn under_the_default_a_cache_survives_a_restart_and_goes_at_a_raise() {
    let (case, saved) = choosing(AgentAccess::Sandboxed, HomeCaches::default());
    let agent = started(&case);
    stop(&case, &agent);
    assert_eq!(shelves(&case).len(), 1);
    assert_eq!(again(&case, &agent), BOTH);
    saved.lock().expect("saved").access = AgentAccess::Full;
    assert_eq!(again(&case, &agent), NEITHER);
}

#[test]
fn each_choice_does_what_it_says_at_each_next_start() {
    use AgentAccess::{Full, OwnBranch, Sandboxed};
    use HomeCaches::{ClearEveryLaunch, ClearWhenRaised, Keep};
    let cases = [
        (Keep, Sandboxed, Sandboxed, BOTH),
        (Keep, Sandboxed, Full, BOTH),
        (Keep, Full, OwnBranch, BOTH),
        (ClearWhenRaised, Sandboxed, Sandboxed, BOTH),
        (ClearWhenRaised, Sandboxed, Full, NEITHER),
        (ClearWhenRaised, Full, OwnBranch, BOTH),
        (ClearEveryLaunch, Sandboxed, Sandboxed, NEITHER),
        (ClearEveryLaunch, Sandboxed, Full, NEITHER),
        (ClearEveryLaunch, Full, OwnBranch, NEITHER),
    ];
    for (choice, first, next, found) in cases {
        let (case, saved) = choosing(first, choice);
        let agent = started(&case);
        stop(&case, &agent);
        let held = usize::from(choice != ClearEveryLaunch);
        assert_eq!(shelves(&case).len(), held, "{choice:?} {first:?}");
        saved.lock().expect("saved").access = next;
        assert_eq!(again(&case, &agent), found, "{choice:?} {first:?} {next:?}");
    }
}

#[test]
fn a_cache_a_narrow_run_filled_stays_narrow_through_a_wider_run() {
    let (case, saved) = choosing(AgentAccess::Sandboxed, HomeCaches::Keep);
    let agent = started(&case);
    let set = |access, choice| {
        let mut policy = saved.lock().expect("saved");
        (policy.access, policy.home_caches) = (access, choice);
    };
    set(AgentAccess::Full, HomeCaches::Keep);
    assert_eq!(again(&case, &agent), BOTH);
    set(AgentAccess::Full, HomeCaches::ClearWhenRaised);
    assert_eq!(again(&case, &agent), NEITHER);
}

/// Anything a run has that a run before it did not, at the same level, clears what that one left.
#[test]
fn more_than_a_wider_level_clears_the_caches() {
    let narrow = || AgentPolicy {
        access: AgentAccess::Sandboxed,
        network: AgentNetwork::None,
        tool_cache: ToolCacheScope::PerAgent,
        shared_folders: SharedFolders {
            scope: SharedScope::None,
            ..SharedFolders::default()
        },
        ..AgentPolicy::default()
    };
    let raises: [Raise; 4] = [
        ("network", |policy| policy.network = AgentNetwork::Open),
        ("tool cache", |policy| {
            policy.tool_cache = ToolCacheScope::Shared
        }),
        ("shared folders", |policy| {
            policy.shared_folders.scope = SharedScope::All;
        }),
        ("a secret", |policy| {
            policy.shared_folders.scope = SharedScope::All;
            policy.shared_folders.secrets = vec!["keys/.env".into()];
        }),
    ];
    for (what, raise) in raises {
        let (case, saved) = under(narrow());
        case.fake("claude", &format!("{PROBE}{STAYS}"));
        let agent = started(&case);
        assert_eq!(again(&case, &agent), BOTH, "{what}");
        raise(&mut saved.lock().expect("saved"));
        assert_eq!(again(&case, &agent), NEITHER, "{what}");
        *saved.lock().expect("saved") = narrow();
        assert_eq!(again(&case, &agent), BOTH, "{what}, taken back");
    }
}

/// After a restore that was refused nobody knows what the home holds, so even under Keep that
/// run leaves nothing.
#[test]
fn a_run_whose_caches_could_not_be_taken_in_carries_none_on() {
    let (case, _) = choosing(AgentAccess::Sandboxed, HomeCaches::Keep);
    let agent = started(&case);
    stop(&case, &agent);
    fs::remove_file(note(&case)).expect("removed");
    assert_eq!(again(&case, &agent), NEITHER);
    stop(&case, &agent);
    assert!(shelves(&case).is_empty());
    assert_eq!(again(&case, &agent), NEITHER);
    stop(&case, &agent);
    assert_eq!(shelves(&case).len(), 1);
}

#[test]
fn a_new_choice_counts_from_the_next_start_and_the_end_keeps_the_starts_choice() {
    let (case, saved) = choosing(AgentAccess::Sandboxed, HomeCaches::Keep);
    let agent = started(&case);
    saved.lock().expect("saved").home_caches = HomeCaches::ClearEveryLaunch;
    stop(&case, &agent);
    assert_eq!(shelves(&case).len(), 1, "the run started under Keep");
    assert_eq!(again(&case, &agent), NEITHER);
}

#[test]
fn a_start_that_fails_puts_the_caches_back() {
    for (choice, held) in [
        (HomeCaches::Keep, 1),
        (HomeCaches::ClearWhenRaised, 1),
        (HomeCaches::ClearEveryLaunch, 0),
    ] {
        let (case, _) = choosing(AgentAccess::Sandboxed, choice);
        let agent = started(&case);
        stop(&case, &agent);
        case.fake("claude", "#!/nonexistent/shell\n");
        case.caps
            .restart(PLUGIN, agent.id.clone())
            .expect_err("no such program");
        assert_eq!(shelves(&case).len(), held, "{choice:?}");
        case.fake("claude", &format!("{PROBE}{STAYS}"));
        let found = if held == 1 { BOTH } else { NEITHER };
        assert_eq!(again(&case, &agent), found, "{choice:?}");
    }
}

#[test]
fn a_host_told_to_stop_and_one_that_closes_keep_the_caches() {
    for told in [true, false] {
        let (mut case, saved) = choosing(AgentAccess::Sandboxed, HomeCaches::Keep);
        let agent = started(&case);
        if told {
            case.caps.close(true).expect("closed");
            assert_eq!(shelves(&case).len(), 1);
        }
        let mut host = case.restarted();
        host.projects = saved_for(&case, &saved);
        drop(std::mem::replace(&mut case.caps, host));
        assert_eq!(shelves(&case).len(), 1, "{told}");
        assert_eq!(again(&case, &agent), BOTH, "{told}");
    }
}

#[test]
fn an_agent_that_ended_by_itself_keeps_its_caches_at_its_next_start() {
    let (case, _) = choosing(AgentAccess::Sandboxed, HomeCaches::Keep);
    case.fake("claude", PROBE);
    let agent = started(&case);
    assert_eq!(again(&case, &agent), BOTH);
}

/// While a run is on, its caches are only in its home, so a host that stops then loses them.
/// An end that is not confirmed keeps them there too.
#[test]
fn nothing_waits_while_a_run_is_on_or_after_an_end_that_is_not_confirmed() {
    let (mut case, _) = choosing(AgentAccess::Sandboxed, HomeCaches::Keep);
    let agent = started(&case);
    stop(&case, &agent);
    assert_eq!(again(&case, &agent), BOTH);
    assert!(shelves(&case).is_empty(), "while a run is on");
    stop(&case, &agent);
    case.caps.runs = Arc::new(Runs::contained(unconfirming));
    assert_eq!(again(&case, &agent), BOTH);
    assert_eq!(
        case.caps.stop(PLUGIN, agent.id.clone()),
        Err(Refusal::Failed {
            code: "agents_stop_unconfirmed".into()
        })
    );
    assert!(shelves(&case).is_empty());
}

#[test]
fn a_shelf_without_an_agent_goes_at_the_host_start() {
    for unreadable in [false, true] {
        let (mut case, _) = choosing(AgentAccess::Sandboxed, HomeCaches::Keep);
        let agent = started(&case);
        stop(&case, &agent);
        case.caps = case.restarted();
        case.caps.discard_removed_caches();
        assert_eq!(shelves(&case).len(), 1, "a stopped agent keeps its caches");
        let records = case.records_folder();
        fs::remove_file(records.join(format!("{}.json", agent.id))).expect("removed");
        if unreadable {
            fs::write(records.join("broken.json"), "{").expect("written");
        }
        case.caps = case.restarted();
        case.caps.discard_removed_caches();
        assert_eq!(shelves(&case).len(), usize::from(unreadable));
    }
}

#[test]
fn a_discarded_agent_takes_its_caches_with_it() {
    let (case, _) = choosing(AgentAccess::Sandboxed, HomeCaches::Keep);
    let agent = started(&case);
    stop(&case, &agent);
    let tree = shown(&case, &agent);
    case.caps
        .discard(PLUGIN, agent.id.clone(), tree)
        .expect("discarded");
    assert!(shelves(&case).is_empty());
}

const KEY_VALUE: &str = "a-key-value";

/// A desk that gives every launch the servers it holds, each key with a value.
struct Serves(Arc<Mutex<Vec<Server>>>);

impl Desk for Serves {
    fn server_key(&self, _: &Server, _: &str) -> Option<SecretString> {
        SecretString::new(KEY_VALUE.as_bytes().to_vec()).ok()
    }

    fn briefing(&self, _: &str) -> Result<Briefing, Refusal> {
        Ok(Briefing {
            owner: String::new(),
            edits: Edits::Restart,
        })
    }

    fn bundle(&self, _: &Asked<'_>) -> Result<Bundle, Refusal> {
        Ok(Bundle {
            servers: self.0.lock().expect("servers").clone(),
            ..Bundle::default()
        })
    }

    fn ask(&self, _: &str, _: &NewQuestion) -> Result<u64, Refusal> {
        Ok(0)
    }

    fn outcome(&self, _: u64) -> Result<Outcome, Refusal> {
        Ok(Outcome::Dismissed)
    }

    fn close(&self, _: u64, _: ClosedBy) -> Result<(), Refusal> {
        Ok(())
    }

    fn end(&self, _: Option<&str>) -> Result<(), Refusal> {
        Ok(())
    }
}

fn server(name: &str, runs: ServerRuns, keys: &[&str]) -> Server {
    let kept = |name: &&str| Key {
        name: (*name).to_owned(),
        kept: Some((*name).to_owned()),
    };
    Server {
        id: name.to_owned(),
        name: name.to_owned(),
        runs,
        secrets: keys.iter().map(kept).collect(),
    }
}

fn program(program: &str, argument: &str) -> ServerRuns {
    ServerRuns::Command {
        program: program.to_owned(),
        args: vec![argument.to_owned()],
    }
}

/// A project under the open network whose launches are given the servers held.
fn serving(choice: HomeCaches, held: Vec<Server>) -> (Case, Saved, Arc<Mutex<Vec<Server>>>) {
    let (mut case, saved) = choosing(AgentAccess::Sandboxed, choice);
    saved.lock().expect("saved").network = AgentNetwork::Open;
    let servers = Arc::new(Mutex::new(held));
    case.caps = case
        .restarted()
        .with_desk(Arc::new(Serves(Arc::clone(&servers))));
    case.caps.projects = saved_for(&case, &saved);
    (case, saved, servers)
}

/// A server a run is given that the run before it was not, or one that is another program, has
/// another address or gets one more key, clears what that run left; a server or a key taken away
/// does not, and nor does a restart with the same ones.
#[test]
fn a_tool_server_or_key_the_filling_run_did_not_have_clears_the_caches() {
    let notes = |argument, keys: &[&str]| server("notes", program("/bin/echo", argument), keys);
    let docs = |url: &str| server("docs", ServerRuns::Url(url.to_owned()), &[]);
    let (first, second) = ("https://one.example/mcp", "https://two.example/mcp");
    let held = vec![notes("a-word", &["NOTES_KEY"]), docs(first)];
    let changes = [
        ("the same", held.clone(), BOTH),
        ("none", vec![], BOTH),
        ("a key less", vec![notes("a-word", &[]), docs(first)], BOTH),
        (
            "a server more",
            [
                held.clone(),
                vec![server("more", program("/bin/cat", ""), &[])],
            ]
            .concat(),
            NEITHER,
        ),
        (
            "a key more",
            vec![notes("a-word", &["NOTES_KEY", "OTHER_KEY"]), docs(first)],
            NEITHER,
        ),
        (
            "another argument",
            vec![notes("b-word", &["NOTES_KEY"]), docs(first)],
            NEITHER,
        ),
        (
            "another program",
            vec![
                server("notes", program("/bin/cat", "a-word"), &["NOTES_KEY"]),
                docs(first),
            ],
            NEITHER,
        ),
        (
            "another address",
            vec![notes("a-word", &["NOTES_KEY"]), docs(second)],
            NEITHER,
        ),
    ];
    let given = "for word in \"$@\"; do case $word in */crazyagent-mcp.json) /bin/cat \"$word\";; esac; done\n";
    let harness = PROBE.replacen("read -r task\n", &format!("read -r task\n{given}"), 1);
    for (what, next, found) in changes {
        let (case, _, servers) = serving(HomeCaches::ClearWhenRaised, held.clone());
        case.fake("claude", &format!("{harness}{STAYS}"));
        let agent = started(&case);
        for name in ["\"notes\"", "\"docs\"", "NOTES_KEY"] {
            case.printed(&agent, name);
        }
        stop(&case, &agent);
        let note = fs::read_to_string(note(&case)).expect("a note");
        for told in [KEY_VALUE, "a-word", "one.example"] {
            assert!(!note.contains(told), "{what}: {note}");
        }
        servers.lock().expect("servers").clone_from(&next);
        assert_eq!(again(&case, &agent), found, "{what}");
        for server in &next {
            case.printed(&agent, &format!("\"{}\"", server.name));
        }
        stop(&case, &agent);
    }
}

/// The note of the one shelf there is.
fn note(case: &Case) -> PathBuf {
    let projects = fs::read_dir(case.state_root().join("tool-cache")).expect("caches");
    let mut notes = projects
        .flatten()
        .map(|project| project.path().join(&shelves(case)[0]).join("note"))
        .filter(|note| note.is_file());
    notes.next().expect("a note")
}

/// A harness that says whether it found its probe in the granted pnpm store, then leaves one.
const STORE: &str = "#!/bin/sh\nread -r task\n\
    probe=\"$pnpm_config_store_dir/probe\"; seen=no; [ -f \"$probe\" ] && seen=yes\n\
    echo x > \"$probe\"\necho \"found-$seen$seen-done\"\n";

/// Every later start runs under this account.
struct On(u64);

impl Accounts for On {
    fn pick(&self, _: &str, _: &str, _: &str) -> Result<Picked, &'static str> {
        Ok(Picked {
            key: None,
            id: self.0,
            account: Account::Subscription,
            model: None,
        })
    }

    fn release(&self, _: u64) {}

    fn subscription(&self, _: &str, _: u64) -> Result<(), &'static str> {
        Ok(())
    }

    fn record_sign_in(&self, _: u64, _: bool) {}
}

fn on(case: &mut Case, account: u64) {
    signed_in_as(&case.state_root(), "claude-code", account, u64::MAX / 2);
    case.caps.accounts = Arc::new(On(account));
}

/// A run given a tool server or a key finds nothing in the uv and pnpm cache that a run without it
/// left, under both choices; runs given the same share, and one given none finds its own again.
#[test]
fn a_tool_cache_is_shared_only_by_runs_given_the_same_servers_and_keys() {
    let notes = |keys: &[&str]| vec![server("notes", program("/bin/echo", "a-word"), keys)];
    for scope in [ToolCacheScope::Shared, ToolCacheScope::PerAgent] {
        let (case, saved, servers) = serving(HomeCaches::default(), vec![]);
        saved.lock().expect("saved").tool_cache = scope;
        case.fake("claude", &format!("{STORE}{STAYS}"));
        let agent = started(&case);
        for (what, given, found) in [
            ("none, again", vec![], BOTH),
            ("a server", notes(&[]), NEITHER),
            ("a key", notes(&["NOTES_KEY"]), NEITHER),
            ("the key, again", notes(&["NOTES_KEY"]), BOTH),
            ("another key", notes(&["OTHER_KEY"]), NEITHER),
            ("the server, again", notes(&[]), BOTH),
            ("none, at the end", vec![], BOTH),
        ] {
            *servers.lock().expect("servers") = given;
            assert_eq!(again(&case, &agent), found, "{scope:?}: {what}");
        }
        *servers.lock().expect("servers") = notes(&["NOTES_KEY"]);
        let other = case.start().expect("started");
        let shared = match scope {
            ToolCacheScope::Shared => BOTH,
            ToolCacheScope::PerAgent => NEITHER,
        };
        assert_eq!(said(&case, &other), shared, "{scope:?}: another agent");
    }
}

/// A server left out because agents cannot read its program's folder counts as not given, so the
/// run that does get it finds nothing of the run that did not.
#[test]
fn a_server_that_was_left_out_does_not_count_as_given() {
    let (case, _, servers) = serving(HomeCaches::default(), vec![]);
    let beside = case.project.with_file_name("beside");
    let linked = case.project.with_file_name("linked");
    fs::create_dir(&beside).expect("a folder");
    fs::copy("/bin/echo", beside.join("notes")).expect("a program");
    symlink(&beside, &linked).expect("a link");
    let notes = linked.join("notes").display().to_string();
    *servers.lock().expect("servers") =
        vec![server("notes", program(&notes, "a-word"), &["NOTES_KEY"])];
    let given = "for word in \"$@\"; do case $word in */crazyagent-mcp.json) /bin/cat \"$word\";; esac; done\n";
    let harness = STORE.replacen("read -r task\n", &format!("read -r task\n{given}"), 1);
    case.fake("claude", &format!("{harness}{STAYS}"));
    let agent = started(&case);
    assert_eq!(again(&case, &agent), BOTH);
    fs::remove_file(&linked).expect("the link removed");
    fs::rename(&beside, &linked).expect("a folder in its place");
    assert_eq!(again(&case, &agent), NEITHER);
    case.printed(&agent, "NOTES_KEY");
}

/// Agents share a cache only on the same account, given a tool server or none.
#[test]
fn a_shared_tool_cache_is_one_per_account() {
    let notes = server("notes", program("/bin/echo", "a-word"), &["NOTES_KEY"]);
    for given in [vec![], vec![notes]] {
        let (mut case, _, _) = serving(HomeCaches::default(), given.clone());
        case.fake("claude", &format!("{STORE}{STAYS}"));
        started(&case);
        for (account, found) in [(8, NEITHER), (7, BOTH), (8, BOTH)] {
            on(&mut case, account);
            let other = case.start().expect("started");
            assert_eq!(said(&case, &other), found, "{account}, {given:?}");
        }
    }
}

/// A run finds nothing of a run that had less, or more, and finds its own again once the choices
/// are what they were.
#[test]
fn a_tool_cache_is_found_again_only_with_the_same_choices() {
    for scope in [ToolCacheScope::Shared, ToolCacheScope::PerAgent] {
        let (case, saved) = choosing(AgentAccess::Sandboxed, HomeCaches::default());
        let choose = |network| {
            let mut saved = saved.lock().expect("saved");
            saved.tool_cache = scope;
            saved.network = network;
        };
        choose(AgentNetwork::None);
        case.fake("claude", &format!("{STORE}{STAYS}"));
        let agent = started(&case);
        for (network, found) in [
            (AgentNetwork::Open, NEITHER),
            (AgentNetwork::None, BOTH),
            (AgentNetwork::Open, BOTH),
        ] {
            choose(network);
            assert_eq!(again(&case, &agent), found, "{scope:?}: {network:?}");
        }
    }
}

/// Each account an agent runs on has a tool cache of its own, found again on its next run there.
#[test]
fn an_agents_tool_cache_is_not_the_one_it_had_on_another_account() {
    for scope in [ToolCacheScope::Shared, ToolCacheScope::PerAgent] {
        let (mut case, saved) = choosing(AgentAccess::Sandboxed, HomeCaches::default());
        saved.lock().expect("saved").tool_cache = scope;
        case.fake("claude", &format!("{STORE}{STAYS}"));
        let agent = started(&case);
        on(&mut case, 8);
        assert_eq!(again(&case, &agent), NEITHER, "{scope:?}");
        on(&mut case, 7);
        assert_eq!(again(&case, &agent), BOTH, "{scope:?}: back");
    }
}

/// Under the default a run on another account finds nothing, and each account's caches wait for its
/// next run; Keep carries them from account to account.
#[test]
fn home_caches_wait_for_the_account_that_filled_them_unless_all_are_kept() {
    let (mut case, saved) = choosing(AgentAccess::Sandboxed, HomeCaches::default());
    let agent = started(&case);
    on(&mut case, 8);
    assert_eq!(again(&case, &agent), NEITHER);
    for account in [7, 8] {
        on(&mut case, account);
        assert_eq!(again(&case, &agent), BOTH, "{account}");
    }
    stop(&case, &agent);
    assert_eq!(shelves(&case).len(), 2);
    saved.lock().expect("saved").home_caches = HomeCaches::ClearEveryLaunch;
    assert_eq!(again(&case, &agent), NEITHER);
    assert!(shelves(&case).is_empty(), "every account's are cleared");

    let (mut case, saved) = choosing(AgentAccess::Sandboxed, HomeCaches::Keep);
    let agent = started(&case);
    for account in [8, 7] {
        on(&mut case, account);
        assert_eq!(again(&case, &agent), BOTH, "{account} under Keep");
    }
    saved.lock().expect("saved").home_caches = HomeCaches::ClearWhenRaised;
    assert_eq!(again(&case, &agent), NEITHER, "filled on both accounts");
}

#[test]
fn a_discarded_agent_takes_the_caches_of_every_account_with_it() {
    let (mut case, _) = choosing(AgentAccess::Sandboxed, HomeCaches::default());
    let agent = started(&case);
    on(&mut case, 8);
    assert_eq!(again(&case, &agent), NEITHER);
    stop(&case, &agent);
    assert_eq!(shelves(&case).len(), 2);
    let tree = shown(&case, &agent);
    case.caps
        .discard(PLUGIN, agent.id.clone(), tree)
        .expect("discarded");
    assert!(shelves(&case).is_empty());
}
