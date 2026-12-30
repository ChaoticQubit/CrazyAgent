use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use kernel_processes::spawn_gate::{accept_tcp_std, bind_tcp_std, connect_tcp_std};
use kernel_sandbox::net::{SandboxNetwork, SandboxRemote};
use kernel_sandbox::policy::AgentNetwork;
use kernel_sandbox::ports::REMOTES_MAX;
use kernel_security::secret::SecretString;
use kernel_security::secrets::OwnerEntry;
use sdk::generated::agents::Provide;
use sdk::launch::{Key, Runs, Server};
use serde_json::{Value, json};

use super::mcp_tests::{HARNESSES, Owner};
use super::{CLAUDE_NONE, CODEX_NONE, Packs, Servers};
use crate::agents::AgentCaps;
use crate::agents::reach::Reach;
use crate::agents::records::State;
use crate::agents::tests::PLUGIN;
use crate::daemon::dispatch::SavedKeys;
use crate::daemon::dispatch::tests::MemoryStore;
use crate::poll_support::poll_until;

const KEY: &str = "pk-canary-0815-abcdef";

fn keyed(name: &str, url: &str) -> Server {
    Server {
        id: name.into(),
        name: name.into(),
        runs: Runs::Url(url.into()),
        secrets: vec![Key {
            name: "Authorization".into(),
            kept: Some("key-1".into()),
        }],
    }
}

fn saved(value: &'static str) -> impl Fn(&Server, &str) -> Option<SecretString> {
    move |_, _| SecretString::new(value.into()).ok()
}

fn sandboxed() -> Reach {
    Reach {
        network: SandboxNetwork::Only(Vec::new()),
        proxy: None,
        direct: false,
    }
}

fn listed(servers: &Servers) -> String {
    servers.listed(&Packs::default())
}

/// A server's stand-in, which keeps every request's head. Output: its port and what it heard.
fn web() -> (u16, Arc<Mutex<String>>) {
    let listener = bind_tcp_std(("127.0.0.1", 0)).expect("a port");
    let port = listener.local_addr().expect("an address").port();
    let heard = Arc::new(Mutex::new(String::new()));
    let kept = Arc::clone(&heard);
    std::thread::spawn(move || {
        while let Ok((mut stream, _)) = accept_tcp_std(&listener) {
            let mut head = [0; 4096];
            let count = stream.read(&mut head).unwrap_or(0);
            let text = String::from_utf8_lossy(&head[..count]).into_owned();
            kept.lock().expect("heard").push_str(&text);
            let body = format!("{text}ok");
            let reply = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", body.len());
            let _ = stream.write_all(format!("{reply}{body}").as_bytes());
        }
    });
    (port, heard)
}

#[test]
fn a_harness_is_given_the_relay_and_a_token_in_a_private_file_and_the_key_nowhere() {
    let (port, heard) = web();
    let servers = [keyed("docs", &format!("http://127.0.0.1:{port}/mcp"))];
    for codex in [false, true] {
        let home = tempfile::tempdir().expect("a folder");
        let mut reach = sandboxed();
        let (given, relay) = Servers::of(None, &servers, codex, saved(KEY))
            .reached(Some(AgentNetwork::Open))
            .guarded(Some(&mut reach));
        let relay = relay.expect("a relay");
        let given = given.opening(&mut reach);
        let only = SandboxNetwork::Only(vec![SandboxRemote::Loopback(relay.port())]);
        assert_eq!(reach.network, only, "the relay's port and not the server's");
        assert!(reach.direct);
        assert_eq!(listed(&given), "\n## Given at launch\n\n- docs\n");
        let none = if codex { CODEX_NONE } else { CLAUDE_NONE };
        let mut words = none.map(str::to_owned).to_vec();
        let files = given
            .apply(codex, Path::new("/w"), home.path(), &mut words)
            .expect("applied");
        let (_, address, token) = relay.given().next().expect("the server");
        let name = if codex {
            "config.toml"
        } else {
            "crazyagent-mcp.json"
        };
        let file = home.path().join(name);
        let text = fs::read_to_string(&file).expect("the file");
        let mode = fs::metadata(&file).expect("the file").permissions().mode();
        assert_eq!(mode & 0o777, 0o600, "{name}");
        let words = words.join("\n");
        assert!(!text.contains(KEY) && !words.contains(KEY), "{text}{words}");
        assert!(!words.contains(token), "{words}");
        assert!(!format!("{text}{words}").contains(&port.to_string()));
        match codex {
            true => {
                let table = "[mcp_servers.docs.http_headers]\nAuthorization = ";
                assert_eq!(text, format!("{table}\"Bearer {token}\"\n"));
                assert!(words.contains(&format!("url = \"{address}\"")), "{words}");
            }
            false => {
                let all: serde_json::Value = serde_json::from_str(&text).expect("json");
                let bearer = format!("Bearer {token}");
                let expected = serde_json::json!({
                    "type": "http", "url": address, "headers": { "Authorization": bearer },
                });
                assert_eq!(all["mcpServers"]["docs"], expected);
            }
        }
        let mut stream = connect_tcp_std(("127.0.0.1", relay.port())).expect("the relay");
        let ask = format!("GET /docs HTTP/1.1\r\nAuthorization: Bearer {token}\r\n\r\n");
        stream.write_all(ask.as_bytes()).expect("asked");
        let mut said = String::new();
        stream.read_to_string(&mut said).expect("answered");
        assert!(said.ends_with("ok"), "{said}");
        let mut heard = heard.lock().expect("heard");
        assert!(
            heard.contains(&format!("Authorization: Bearer {KEY}")),
            "{heard}"
        );
        assert!(!heard.contains(token), "{heard}");
        heard.clear();
        drop(files);
        assert!(!file.exists(), "{name} goes with the run");
    }
}

#[test]
fn a_keyed_server_is_given_only_where_the_saved_address_is_reached() {
    let servers = [
        keyed("web", "https://docs.example/mcp"),
        keyed("port", "https://docs.example:8443/mcp"),
        keyed("near", "http://127.0.0.1:8123/mcp"),
        keyed("lan", "https://10.0.0.9/mcp"),
        keyed("cloud", "https://169.254.169.254/mcp"),
    ];
    for (choice, wanted) in [
        (Some(AgentNetwork::None), &[][..]),
        (Some(AgentNetwork::Https), &["web", "lan"]),
        (Some(AgentNetwork::Open), &["web", "port", "near", "lan"]),
        (None, &["web", "port", "near", "lan"]),
    ] {
        let mut reach = sandboxed();
        let (given, relay) = Servers::of(None, &servers, false, saved(KEY))
            .reached(choice)
            .guarded(choice.map(|_| &mut reach));
        let held: Vec<String> = relay
            .iter()
            .flat_map(|relay| relay.given().map(|(name, ..)| name.to_owned()))
            .collect();
        assert_eq!(held, wanted, "{choice:?}");
        let text = listed(&given);
        for server in &servers {
            let left = text.contains(&format!("- {}: left out, ", server.name));
            assert_eq!(left, !wanted.contains(&server.name.as_str()), "{text}");
        }
        let SandboxNetwork::Only(remotes) = reach.network else {
            panic!("the network opened");
        };
        let ports = usize::from(choice.is_some() && relay.is_some());
        assert_eq!(remotes.len(), ports, "{choice:?}");
    }
}

#[test]
fn a_server_the_relay_cant_hold_is_left_out_with_why() {
    let servers = [keyed("docs", "https://docs.example/mcp")];
    let of = |value| Servers::of(None, &servers, false, saved(value));
    let (given, relay) = of("short").guarded(Some(&mut sandboxed()));
    assert!(relay.is_none());
    let text = listed(&given);
    assert!(
        text.contains("docs: left out, a key of it is shorter than 16"),
        "{text}"
    );
    let mut reach = sandboxed();
    let ports = 9000..9000 + u16::try_from(REMOTES_MAX).expect("few");
    reach.network = SandboxNetwork::Only(ports.map(SandboxRemote::Loopback).collect());
    let (given, relay) = of(KEY).guarded(Some(&mut reach));
    assert!(relay.is_none());
    let text = listed(&given);
    assert!(text.contains("docs: left out, too many ports"), "{text}");
}

#[test]
fn a_key_with_a_variable_in_it_is_no_reason_to_leave_an_address_out() {
    let servers = [keyed("docs", "https://docs.example/mcp")];
    let (given, relay) = Servers::of(None, &servers, false, saved("pk-${HOME}-canary-0815"))
        .guarded(Some(&mut sandboxed()));
    assert!(relay.is_some());
    assert_eq!(listed(&given), "\n## Given at launch\n\n- docs\n");
}

/// Asks the server it was given as a harness would, then the server itself past the relay.
/// It keeps its words, its variables, what it was told and the file its token was in, and
/// waits.
const ASKS: &str = r#"#!/bin/sh
prev=
for word in "$@"; do
  if [ "$prev" = --mcp-config ]; then
    file=$word
    url=$(/usr/bin/plutil -extract mcpServers.docs.url raw -o - "$file")
    bearer=$(/usr/bin/plutil -extract mcpServers.docs.headers.Authorization raw -o - "$file")
  fi
  [ "$prev" = -c ] && case $word in mcp_servers=*)
    file="$CODEX_HOME/config.toml"
    url=$(printf '%s' "$word" | /usr/bin/sed -n 's/.*docs = { url = "\([^"]*\)".*/\1/p')
    bearer=$(/usr/bin/sed -n 's/^Authorization = "\(.*\)"$/\1/p' "$file");;
  esac
  prev=$word
done
printf '%s\n' "$@" > words
/usr/bin/env > variables
/usr/bin/curl -s -m 20 -X POST -H "Authorization: $bearer" --data '{}' "$url" > answered
/usr/bin/curl -s -m 5 -o /dev/null -w '%{http_code}' DIRECT > direct
echo "$file" > seen.part; /bin/mv seen.part seen
while [ ! -f finish ]; do /bin/sleep 0.2; done
"#;

/// The files under a folder that hold a text.
fn holding(folder: &Path, text: &str, found: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let path = entry.path();
        match entry.file_type() {
            Ok(kind) if kind.is_dir() => holding(&path, text, found),
            Ok(kind) if kind.is_file() => {
                let bytes = fs::read(&path).unwrap_or_default();
                let mut parts = bytes.windows(text.len());
                if parts.any(|part| part == text.as_bytes()) {
                    found.push(path);
                }
            }
            _ => {}
        }
    }
}

/// The whole path from the owner's page to a running agent: the server gets the key, the
/// agent never does, and its token ends with its run.
#[test]
fn an_agent_uses_a_server_that_wants_a_key_and_finds_the_key_nowhere() {
    let (port, heard) = web();
    let url = format!("http://127.0.0.1:{port}/mcp");
    let store = Arc::new(MemoryStore::default());
    let read = Arc::clone(&store);
    let script = ASKS.replace("DIRECT", &url);
    let owner = Owner::with([&script, &script], |desk, state| {
        desk.with_keys(SavedKeys::holding(state, read))
    });
    owner.dispatch.use_store(store);
    let keys = json!(["Authorization"]);
    let draft = json!({ "runs": null, "url": url, "keys": keys });
    owner.page(
        "mcp.add",
        &json!({ "id": "docs", "project": null, "draft": draft }),
    );
    let shown = json!({ "id": "docs", "runs": null, "url": url, "keys": keys, "project": null, "version": "1" });
    owner.page("mcp.approve", &shown);
    let input = json!({ "id": "docs", "name": "Authorization", "reaches": url }).to_string();
    let entry = OwnerEntry {
        plugin: "mcp",
        hosts: vec![format!("127.0.0.1:{port}")],
        value: SecretString::new(KEY.into()).expect("a value"),
    };
    let reply = owner
        .dispatch
        .paste("mcp-ui", "mcp.save_secret", input.as_bytes(), entry);
    let reply: Value = serde_json::from_slice(&reply).expect("a reply");
    assert!(reply.get("output").is_some(), "{reply}");
    let case = &owner.case;
    let anywhere = |text: &str| {
        let mut found = Vec::new();
        holding(&case.state_root(), text, &mut found);
        holding(&case.project, text, &mut found);
        found
    };
    for &harness in HARNESSES {
        let agent = case
            .caps
            .start(PLUGIN, "p1".into(), harness.into(), "do".into())
            .expect("started");
        let record = AgentCaps::record(&case.caps.held(), &agent.id).expect("a record");
        let folder = AgentCaps::worktree(&record);
        let limit = || Instant::now() + Duration::from_secs(60);
        assert!(poll_until(limit(), || folder.join("seen").exists()));
        let text = |name: &str| fs::read_to_string(folder.join(name)).expect(name);
        let answered = text("answered");
        assert!(answered.ends_with("ok"), "{harness}: {answered}");
        assert!(
            answered.contains("Authorization: Bearer ****"),
            "{answered}"
        );
        assert_eq!(
            text("direct"),
            "000",
            "{harness}: only the relay is open to it"
        );
        let given = fs::read_to_string(text("seen").trim()).expect("its file");
        let token = given.split("Bearer ").nth(1).expect("a token");
        let token = token.split('"').next().expect("a token").to_owned();
        assert_eq!(
            anywhere(&token).len(),
            1,
            "{harness}: {:?}",
            anywhere(&token)
        );
        assert_eq!(anywhere(KEY), Vec::<PathBuf>::new(), "{harness}");
        for name in ["words", "variables"] {
            let text = text(name);
            assert!(
                !text.contains(&token) && !text.contains(KEY),
                "{harness}: {text}"
            );
        }
        let kept = case.caps.given(PLUGIN, agent.id.clone()).expect("given");
        let kept = format!("{kept:?}");
        assert!(kept.contains("- docs") && !kept.contains(&token), "{kept}");
        let relay = case.caps.held().live[&agent.id]
            .server_relay
            .as_ref()
            .map(|relay| relay.port());
        let relay = relay.expect("a relay");
        fs::write(folder.join("finish"), "").expect("told to end");
        let ended = poll_until(limit(), || {
            let mut held = case.caps.held();
            case.caps.reap(&mut held).expect("reaped");
            AgentCaps::record(&held, &agent.id).expect("a record").state != State::Running
        });
        assert!(ended, "{harness}: still running");
        assert!(
            connect_tcp_std(("127.0.0.1", relay)).is_err(),
            "{harness}: the relay ended"
        );
        assert_eq!(anywhere(&token), Vec::<PathBuf>::new(), "{harness} after");
        case.caps.stop(PLUGIN, agent.id).expect("stopped");
    }
    let heard = heard.lock().expect("heard");
    let sent = format!("Authorization: Bearer {KEY}");
    assert_eq!(heard.matches(&sent).count(), HARNESSES.len(), "{heard}");
}

/// Holds a relay open for the sealed run of the installed harnesses, which starts this test
/// with a folder, a server's address and its key in `CA_SEALED_*`. It leaves each harness's
/// files and words in the folder, and ends when the folder holds `finish` or 120 s are over.
#[test]
#[ignore = "apps/desktop-shell/test/live/mcp-sealed.mjs starts it"]
fn a_relay_is_held_open_for_the_installed_harnesses() {
    let told = |name: &str| std::env::var(format!("CA_SEALED_{name}")).expect("told by the run");
    let (folder, url, key) = (PathBuf::from(told("FOLDER")), told("URL"), told("KEY"));
    let servers = [keyed("docs", &url)];
    let held = ["claude", "codex"].map(|harness| {
        let home = folder.join(harness);
        fs::create_dir_all(&home).expect("a folder");
        let value = |_: &Server, _: &str| SecretString::new(key.clone().into_bytes()).ok();
        let codex = harness == "codex";
        let (given, relay) = Servers::of(None, &servers, codex, value).guarded(None);
        let none = if codex { CODEX_NONE } else { CLAUDE_NONE };
        let mut words = none.map(str::to_owned).to_vec();
        let files = given.apply(codex, Path::new("/w"), &home, &mut words);
        let relay = relay.expect("a relay");
        let told = json!({ "words": words, "port": relay.port() }).to_string();
        fs::write(home.join("told.tmp"), told).expect("written");
        fs::rename(home.join("told.tmp"), home.join("told")).expect("told");
        (relay, files.expect("applied"))
    });
    let limit = Instant::now() + Duration::from_secs(120);
    assert!(poll_until(limit, || folder.join("finish").exists()));
    drop(held);
}
