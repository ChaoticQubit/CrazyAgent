use alloc::collections::BTreeMap;
use alloc::string::ToString;
use alloc::vec;
use sdk::launch::{Asked, Role, Runs};

use super::*;
use crate::launch::given;

#[derive(Default)]
pub(crate) struct Kept(BTreeMap<String, Vec<u8>>);

impl Store for Kept {
    fn get(&self, key: &str) -> Result<Option<Vec<u8>>, Refusal> {
        Ok(self.0.get(key).cloned())
    }

    fn put(&mut self, key: &str, value: Vec<u8>) -> Result<(), Refusal> {
        self.0.insert(key.into(), value);
        Ok(())
    }

    fn remove(&mut self, key: &str) -> Result<(), Refusal> {
        self.0.remove(key);
        Ok(())
    }

    fn keys(&self) -> Result<Vec<String>, Refusal> {
        Ok(self.0.keys().cloned().collect())
    }
}

fn words(words: &[&str]) -> Option<Vec<String>> {
    Some(words.iter().map(|word| word.to_string()).collect())
}

pub(crate) fn command(run: &[&str]) -> Draft {
    Draft {
        keys: Vec::new(),
        runs: words(run),
        url: None,
    }
}

fn url(url: &str) -> Draft {
    Draft {
        keys: Vec::new(),
        runs: None,
        url: Some(url.into()),
    }
}

fn approve_shown(store: &mut Kept, id: &str) -> Result<(), Refusal> {
    let shown = list(store, None)?
        .into_iter()
        .find(|server| server.id == id)
        .ok_or_else(|| refused("absent"))?;
    let form = Form {
        runs: shown.runs,
        url: shown.url,
        keys: shown.keys.into_iter().map(|key| key.name).collect(),
    };
    approve(store, id, form, shown.project.as_deref(), shown.version)
}

fn launched(store: &Kept, project: &str) -> Vec<(String, Runs)> {
    let asked = Asked {
        project,
        harness: "claude_code",
        role: Role::Agent,
    };
    given(store, &asked)
        .expect("the launch reads the store")
        .servers
        .into_iter()
        .map(|server| (server.name, server.runs))
        .collect()
}

fn state(store: &Kept) -> ServerState {
    list(store, None).expect("listed")[0].state
}

pub(crate) fn code(refusal: Result<(), Refusal>) -> String {
    match refusal {
        Err(Refusal::Rejected { code }) => code,
        other => panic!("not refused: {other:?}"),
    }
}

#[test]
fn a_changed_argument_returns_the_server_to_needs_approval_and_launches_leave_it_out() {
    let mut store = Kept::default();
    add(
        &mut store,
        "docs",
        None,
        command(&["/bin/docs", "--port", "1"]),
    )
    .expect("added");
    assert_eq!(state(&store), ServerState::NeedsApproval);
    assert_eq!(launched(&store, "p1"), Vec::new());
    approve_shown(&mut store, "docs").expect("approved");
    assert_eq!(state(&store), ServerState::Approved);
    assert_eq!(
        launched(&store, "p1"),
        vec![(
            "docs".into(),
            Runs::Command {
                program: "/bin/docs".into(),
                args: vec!["--port".into(), "1".into()],
            }
        )]
    );
    change(
        &mut store,
        "docs",
        command(&["/bin/docs", "--port", "2"]),
        1,
    )
    .expect("changed");
    assert_eq!(state(&store), ServerState::NeedsApproval);
    assert_eq!(launched(&store, "p1"), Vec::new());
    change(
        &mut store,
        "docs",
        command(&["/bin/docs", "--port", "1"]),
        2,
    )
    .expect("changed back");
    assert_eq!(
        state(&store),
        ServerState::NeedsApproval,
        "an old approval is gone"
    );
}

#[test]
fn a_stored_form_that_differs_from_the_approved_one_never_launches() {
    let mut store = Kept::default();
    add(&mut store, "docs", None, command(&["/bin/docs"])).expect("added");
    approve_shown(&mut store, "docs").expect("approved");
    let mut tampered = record(&store, "docs").expect("stored");
    tampered.form.runs = words(&["/bin/other"]);
    save(&mut store, "docs", &tampered).expect("saved");
    assert_eq!(state(&store), ServerState::NeedsApproval);
    assert_eq!(launched(&store, "p1"), Vec::new());
}

#[test]
fn approving_takes_only_exactly_what_is_stored() {
    let mut store = Kept::default();
    add(&mut store, "docs", None, command(&["/bin/docs", "a"])).expect("added");
    let shown = |run: &[&str]| Form {
        runs: words(run),
        url: None,
        keys: Vec::new(),
    };
    let stale = approve(&mut store, "docs", shown(&["/bin/docs", "a"]), None, 2);
    assert_eq!(code(stale), "mcp_server_changed");
    let other = approve(&mut store, "docs", shown(&["/bin/docs", "b"]), None, 1);
    assert_eq!(code(other), "mcp_server_changed");
    let elsewhere = approve(
        &mut store,
        "docs",
        shown(&["/bin/docs", "a"]),
        Some("p1"),
        1,
    );
    assert_eq!(code(elsewhere), "mcp_server_changed");
    assert_eq!(state(&store), ServerState::NeedsApproval);
}

#[test]
fn a_server_reaches_only_the_projects_it_is_on_in() {
    let mut store = Kept::default();
    add(&mut store, "all", None, url("https://docs.example.com/mcp")).expect("added");
    add(&mut store, "one", Some("p1".into()), command(&["/bin/one"])).expect("added");
    approve_shown(&mut store, "all").expect("approved");
    approve_shown(&mut store, "one").expect("approved");
    let names = |store: &Kept, project: &str| -> Vec<String> {
        launched(store, project)
            .into_iter()
            .map(|(name, _)| name)
            .collect()
    };
    assert_eq!(names(&store, "p1"), ["all", "one"]);
    assert_eq!(names(&store, "p2"), ["all"]);
    set_on(&mut store, "all", Some("p2"), false).expect("off in one project");
    assert_eq!(names(&store, "p2"), Vec::<String>::new());
    assert!(!list(&store, Some("p2")).expect("listed")[0].on_here);
    set_on(&mut store, "all", None, false).expect("off");
    assert_eq!(names(&store, "p1"), ["one"]);
    set_on(&mut store, "all", None, true).expect("on");
    assert_eq!(
        names(&store, "p1"),
        ["all", "one"],
        "switching keeps the approval"
    );
    remove(&mut store, "one").expect("removed");
    remove(&mut store, "all").expect("removed");
    assert_eq!(names(&store, "p1"), Vec::<String>::new());
}

#[test]
fn a_name_that_could_break_a_settings_file_or_pass_for_the_apps_own_is_refused() {
    let mut store = Kept::default();
    for name in [
        "",
        "-x",
        "_x",
        "A",
        "a b",
        "a.b",
        "a\nb",
        "crazyagent-team",
        "workspace",
        "claude-in-chrome",
        "computer-use",
    ] {
        let refused = add(&mut store, name, None, command(&["/bin/x"]));
        assert_eq!(code(refused), "mcp_name_invalid", "{name:?}");
    }
    add(&mut store, "x", None, command(&["/bin/x"])).expect("added");
    let again = add(&mut store, "x", Some("p1".into()), command(&["/bin/y"]));
    assert_eq!(code(again), "mcp_name_taken");
}

#[test]
fn a_form_a_harness_would_not_take_as_written_is_refused() {
    let mut store = Kept::default();
    let long = "a".repeat(1025);
    let many = ["a"; 33];
    let mut too_many = vec!["/bin/x"];
    too_many.extend(many);
    for (run, expected) in [
        (&["npx"][..], "mcp_command_invalid"),
        (&["./server"], "mcp_command_invalid"),
        (&["/bin/x", ""], "mcp_args_invalid"),
        (&["/bin/x", "  "], "mcp_args_invalid"),
        (&["/bin/x", &long], "mcp_args_invalid"),
        (&too_many, "mcp_args_invalid"),
        (&["/bin/x", "a\nb"], "mcp_text_refused"),
        (&["/bin/x", "a\u{202e}b"], "mcp_text_refused"),
        (&["/bin/x", "${HOME}"], "mcp_text_refused"),
    ] {
        let refused = add(&mut store, "x", None, command(run));
        assert_eq!(code(refused), expected, "{run:?}");
    }
    for bad in [
        "http://example.com",
        "http://127.0.0.1.example.com",
        "https://user@example.com",
        "https://",
        "ftp://example.com",
        "https://exa mple.com",
        "https://example.com\\@evil.com",
        "https://example.com:port",
    ] {
        assert_eq!(
            code(add(&mut store, "x", None, url(bad))),
            "mcp_url_invalid",
            "{bad}"
        );
    }
    for (name, good) in [
        ("a", "https://example.com/mcp?x=1"),
        ("b", "http://127.0.0.1:8080/mcp"),
        ("c", "http://localhost/mcp"),
        ("d", "http://[::1]:9/mcp"),
    ] {
        add(&mut store, name, None, url(good)).expect(good);
    }
    let both = Draft {
        runs: words(&["/bin/x"]),
        url: Some("https://example.com".into()),
        keys: Vec::new(),
    };
    assert_eq!(code(add(&mut store, "e", None, both)), "mcp_server_empty");
}

#[test]
fn a_value_that_looks_like_a_key_is_refused_and_never_stored_or_echoed() {
    let mut store = Kept::default();
    let openai = ["sk-", "proj-abcdefghijklmnop1234"].concat();
    let github = ["ghp_", "abcdefghijklmnopqrstuvwxyz0123456789"].concat();
    let amazon = ["AKIA", "ABCDEFGHIJKLMNOP"].concat();
    let named = "--api-key=Zq3vT9xLm2".to_string();
    let bearer = "Authorization: Bearer Zq3vT9xLm2Pp".to_string();
    let variable = "GITHUB_TOKEN=Zq3vT9xLm2".to_string();
    for run in [
        &["/bin/x", &openai][..],
        &["/bin/x", &github],
        &["/bin/x", &amazon],
        &["/bin/x", &named],
        &["/bin/x", "--token", "Zq3vT9xLm2"],
        &["/bin/x", "--header", &bearer],
        &["/bin/x", "-e", &variable],
    ] {
        let refused = add(&mut store, "x", None, command(run));
        assert_eq!(code(refused), "mcp_looks_like_key", "{run:?}");
    }
    let query = "https://example.com/mcp?token=Zq3vT9xLm2";
    assert_eq!(
        code(add(&mut store, "x", None, url(query))),
        "mcp_looks_like_key"
    );
    assert!(store.0.is_empty());
    add(
        &mut store,
        "x",
        None,
        command(&[
            "/usr/bin/npx",
            "-y",
            "@modelcontextprotocol/server-filesystem@2025.1.0",
            "--token-file=/etc/x/token",
            "--key",
            "/etc/x/key.pem",
            "--max-tokens=100000000",
            "task-runner-for-the-whole-team",
        ]),
    )
    .expect("ordinary words are not keys");
}

#[test]
fn a_password_in_an_address_argument_or_a_key_setting_is_refused() {
    let mut store = Kept::default();
    let database = "postgres://app:Zq3vT9xLm2@db.example.com/app";
    let attached = "--url=redis://:Zq3vT9xLm2@127.0.0.1:6379";
    for run in [
        &["/bin/x", database][..],
        &["/bin/x", attached],
        &["/bin/x", "--key", "Zq3vT9xLm2"],
        &["/bin/x", "--key=Zq3vT9xLm2"],
        &["/bin/x", "https://example.com/mcp?key=Zq3vT9xLm2"],
        &["/bin/x", "--passwd", "Zq3vT9xLm2"],
        &["/bin/x", "--pwd=Zq3vT9xLm2"],
        &["/bin/x", "--pass", "Zq3vT9xLm2"],
        &["/bin/x", "--db-pass=Zq3vT9xLm2"],
    ] {
        let refused = add(&mut store, "x", None, command(run));
        assert_eq!(code(refused), "mcp_looks_like_key", "{run:?}");
    }
    let query = "https://example.com/mcp?v=1&key=Zq3vT9xLm2";
    assert_eq!(
        code(add(&mut store, "x", None, url(query))),
        "mcp_looks_like_key"
    );
    assert!(store.0.is_empty());
    add(
        &mut store,
        "x",
        None,
        command(&[
            "/usr/bin/npx",
            "git+ssh://git@example.com/a/b.git",
            "postgres://app@db.example.com/app",
            "https://example.com/u:p@h",
            "--hotkey",
            "ctrl+shift+k",
            "--monkey=business-as-usual",
        ]),
    )
    .expect("no password in these");
}

#[test]
fn a_projects_own_server_switched_off_on_its_page_reads_off_in_settings_and_comes_back() {
    let mut store = Kept::default();
    add(&mut store, "one", Some("p1".into()), command(&["/bin/one"])).expect("added");
    approve_shown(&mut store, "one").expect("approved");
    let shown = |store: &Kept| {
        let server = list(store, None).expect("listed").remove(0);
        (server.on, launched(store, "p1").len())
    };
    set_on(&mut store, "one", Some("p1"), false).expect("off on its page");
    assert_eq!(shown(&store), (false, 0));
    set_on(&mut store, "one", None, true).expect("on in Settings");
    assert_eq!(shown(&store), (true, 1));
    set_on(&mut store, "one", None, false).expect("off in Settings");
    set_on(&mut store, "one", Some("p1"), true).expect("on on its page");
    assert_eq!(shown(&store), (true, 1));
    let mut kept = record(&store, "one").expect("kept");
    kept.off_in.push("p1".into());
    save(&mut store, "one", &kept).expect("stored the old way");
    assert_eq!(shown(&store), (false, 0));
    set_on(&mut store, "one", None, true).expect("on in Settings");
    assert_eq!(shown(&store), (true, 1));
}

#[test]
fn fifty_servers_are_the_most() {
    let mut store = Kept::default();
    for at in 0..50 {
        add(
            &mut store,
            &alloc::format!("s{at}"),
            None,
            command(&["/bin/x"]),
        )
        .expect("added");
    }
    let one_more = add(&mut store, "last", None, command(&["/bin/x"]));
    assert_eq!(code(one_more), "mcp_server_limit");
}

#[test]
fn an_address_on_this_computer_at_a_port_the_app_keeps_is_refused() {
    let mut store = Kept::default();
    for bad in [
        "http://127.0.0.1:2375/mcp",
        "http://localhost:1455",
        "http://[::1]:9229/",
        "https://localhost:11434/mcp",
    ] {
        assert_eq!(
            code(add(&mut store, "x", None, url(bad))),
            "mcp_port_reserved",
            "{bad}"
        );
    }
    add(
        &mut store,
        "far",
        None,
        url("https://docs.example.com:2375/mcp"),
    )
    .expect("elsewhere");
    add(&mut store, "near", None, url("http://127.0.0.1:2374/mcp")).expect("a free port");
}

#[test]
fn a_setting_that_only_ends_like_pass_is_no_key() {
    let mut store = Kept::default();
    let run = command(&["/bin/x", "--bypass", "everything", "--compass=northward"]);
    add(&mut store, "x", None, run).expect("added");
}

#[test]
fn an_address_no_launch_would_send_a_key_to_is_refused_on_saving() {
    let keyed = |url: &str, keys: &[&str]| Draft {
        runs: None,
        url: Some(url.to_string()),
        keys: keys.iter().map(|key| key.to_string()).collect(),
    };
    for url in [
        "https://docs.example/mcp#part",
        "https://docs.example./mcp",
        "https://169.254.169.254/mcp",
        "https://100.100.100.200/mcp",
        "https://0.0.0.0/mcp",
        "https://224.0.0.1/mcp",
        "https://2130706433/mcp",
        "https://010.0.0.1/mcp",
        "https://127.1:8443/mcp",
        "https://[::ffff:0:127.0.0.1]:8443/mcp",
        "https://[64:ff9b::1.1.1.1]/mcp",
        "https://[fd00:ec2::254]/mcp",
        "https://10.0.0.1:2375/mcp",
    ] {
        let mut store = Kept::default();
        let refused = add(&mut store, "docs", None, keyed(url, &["Authorization"]));
        assert!(refused.is_err(), "{url}");
        add(
            &mut store,
            "docs",
            None,
            keyed("https://docs.example/mcp", &[]),
        )
        .expect("added");
        let version = list(&store, None).expect("listed")[0].version;
        let changed = change(&mut store, "docs", keyed(url, &["Authorization"]), version);
        let why = match url.ends_with(":2375/mcp") {
            true => "mcp_port_reserved",
            false => "mcp_url_unkeyed",
        };
        assert_eq!(code(changed), why, "{url}");
        let mut plain = Kept::default();
        add(&mut plain, "docs", None, keyed(url, &[])).expect("taken without a key");
    }
}
