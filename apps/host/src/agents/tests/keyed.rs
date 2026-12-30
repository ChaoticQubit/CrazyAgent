#[cfg(target_os = "macos")]
use std::io::{BufRead as _, BufReader, Read as _, Write as _};
#[cfg(target_os = "macos")]
use std::net::TcpListener;
#[cfg(target_os = "macos")]
use std::path::Path;
use std::sync::{Arc, Mutex};

#[cfg(target_os = "macos")]
use crazyagent_plugin_harnesses::launch::Account;
#[cfg(target_os = "macos")]
use kernel_sandbox::policy::{AgentNetwork, AgentPolicy};
use kernel_security::secret::SecretString;
#[cfg(target_os = "macos")]
use sdk::generated::agents::Provide as _;

#[cfg(target_os = "macos")]
use super::policy::under;
#[cfg(target_os = "macos")]
use super::{Case, PLUGIN, provider};
use crate::agents::host::HostAccounts;
#[cfg(target_os = "macos")]
use crate::agents::terminal::{Action, Answer};
#[cfg(target_os = "macos")]
use crate::agents::{Accounts, Agent, Picked, RUNNING_MAX, SavedKey};
#[cfg(target_os = "macos")]
use crate::poll_support::poll_until;

const KEY: &str = "sk-fixture-9c1d7e";

#[cfg(target_os = "macos")]
const HARNESS: &str = r#"#!/bin/sh
read -r task
token=$(cat "$HOME/.key-relay-token")
echo "args=$*"
env
echo "base=$ANTHROPIC_BASE_URL."
ask() { curl -s -m 20 -o "$2" -w '%{http_code}' -X POST -H "x-api-key: $1" --data hello "$3/v1/messages"; }
echo "good=$(ask "$token" reply.txt "$ANTHROPIC_BASE_URL")."
echo "reply=$(cat reply.txt)."
echo "bad=$(ask wrong /dev/null "$ANTHROPIC_BASE_URL")."
other=$(printf %s "$task" | grep -o 'probe http://127.0.0.1:[0-9]*' | cut -d' ' -f2)
if [ -n "$other" ]; then echo "other=$(ask "$token" /dev/null "$other")."; fi
echo done-asking
while read -r line; do :; done
"#;

#[cfg(target_os = "macos")]
#[derive(Clone)]
struct Saved(String);

#[cfg(target_os = "macos")]
impl Accounts for Saved {
    fn pick(&self, _: &str, _: &str, _: &str) -> Result<Picked, &'static str> {
        Ok(Picked {
            id: 7,
            account: Account::Keyed {
                key_file: String::new(),
                base_url: None,
            },
            model: None,
            key: Some(SavedKey {
                upstream: self.0.clone(),
                value: Arc::new(SecretString::new(KEY.into()).expect("a key")),
            }),
        })
    }

    fn release(&self, _: u64) {}

    fn subscription(&self, _: &str, _: u64) -> Result<(), &'static str> {
        Err("agents_account_harness")
    }

    fn record_sign_in(&self, _: u64, _: bool) {}
}

#[cfg(target_os = "macos")]
/// A provider endpoint on loopback that keeps the head of every request it gets.
fn upstream() -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
    let address = format!("http://{}", listener.local_addr().expect("an address"));
    let seen = Arc::new(Mutex::new(Vec::new()));
    let kept = Arc::clone(&seen);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.expect("a connection");
            let mut reader = BufReader::new(stream.try_clone().expect("a handle"));
            let mut head = String::new();
            while reader.read_line(&mut head).expect("a line") > 2 {}
            let mut body = [0; 5];
            reader.read_exact(&mut body).expect("the body");
            kept.lock().expect("seen").push(head);
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\nfixture-ok")
                .expect("the reply");
        }
    });
    (address, seen)
}

#[cfg(target_os = "macos")]
const CODEX: &str = r#"#!/bin/sh
all="$*"
token=$(cat "$HOME/.key-relay-token")
base=$(printf %s "$all" | sed -n 's/.*base_url="\([^"]*\)".*/\1/p')
env
echo "args=$all"
echo "good=$(curl -s -m 20 -o /dev/null -w '%{http_code}' -X POST -H "Authorization: Bearer $token" --data hello "$base/responses")."
echo done-asking
while read -r line; do :; done
"#;

#[cfg(target_os = "macos")]
fn said(case: &Case, agent: &Agent) -> String {
    case.printed(agent, "done-asking");
    let out = case
        .caps
        .output(PLUGIN, agent.id.clone(), 0)
        .expect("output");
    String::from_utf8_lossy(&out.data).into_owned()
}

#[cfg(target_os = "macos")]
/// The status line a request without the token gets from a relay, asked by this process.
fn from_the_host(base: &str) -> String {
    let address = base.trim_start_matches("http://");
    let mut stream = std::net::TcpStream::connect(address).expect("the relay listens");
    stream
        .write_all(b"POST /v1/messages HTTP/1.1\r\nContent-Length: 0\r\n\r\n")
        .expect("a request");
    let mut status = String::new();
    BufReader::new(stream)
        .read_line(&mut status)
        .expect("a reply");
    status.trim_end().to_owned()
}

#[cfg(target_os = "macos")]
fn holds_key(folder: &Path) -> bool {
    std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .any(|entry| match entry.file_type() {
            Ok(kind) if kind.is_dir() => holds_key(&entry.path()),
            Ok(kind) if kind.is_file() => std::fs::read(entry.path())
                .is_ok_and(|bytes| bytes.windows(KEY.len()).any(|part| part == KEY.as_bytes())),
            _ => false,
        })
}

#[cfg(target_os = "macos")]
#[test]
fn a_keyed_agent_reaches_its_provider_without_ever_holding_the_key() {
    for network in [AgentNetwork::Open, AgentNetwork::Https, AgentNetwork::None] {
        proven(network);
    }
}

#[cfg(target_os = "macos")]
fn proven(network: AgentNetwork) {
    let (address, seen) = upstream();
    let (mut case, _) = under(AgentPolicy {
        network,
        ..AgentPolicy::default()
    });
    case.caps.accounts = Arc::new(Saved(address));
    case.fake("claude", HARNESS);
    let first = case.start().expect("started");
    let printed = said(&case, &first);
    assert!(printed.contains("good=200."), "{printed}");
    assert!(printed.contains("reply=fixture-ok."), "{printed}");
    assert!(printed.contains("bad=401."), "{printed}");
    assert!(!printed.contains(KEY), "{printed}");
    let heads = seen.lock().expect("seen").clone();
    assert_eq!(heads.len(), 1, "{heads:?}");
    assert!(
        heads[0].contains(&format!("x-api-key: {KEY}\r\n")),
        "{heads:?}"
    );

    let base = printed
        .split_once("base=")
        .and_then(|(_, rest)| rest.split_once(".\r\n").or_else(|| rest.split_once(".\n")))
        .map(|(base, _)| base.to_owned())
        .expect("the relay address");
    let task = format!("probe {base}");
    let second = case
        .caps
        .start(PLUGIN, "p1".into(), "claude-code".into(), task)
        .expect("started");
    let other = said(&case, &second);
    assert!(other.contains("good=200."), "{other}");
    assert!(other.contains("other=000."), "{other}");
    assert_eq!(from_the_host(&base), "HTTP/1.1 401 Relay");

    assert!(!holds_key(&case.project));
    for home in case.agent_homes() {
        assert!(!holds_key(&home), "{home:?}");
    }
}

#[cfg(target_os = "macos")]
#[test]
fn a_keyed_codex_session_reaches_its_provider_under_the_address_path() {
    let (address, seen) = upstream();
    let mut case = Case::new();
    let saved = Saved(format!("{address}/v1"));
    case.caps = provider(&case.env, &case.bin, &case.project, &saved);
    case.fake("codex", CODEX);
    let opened = case.caps.terminal(Action::Session {
        project: "p1".into(),
        harness: "codex".into(),
        cols: 200,
        rows: 50,
    });
    let Ok(Answer::Opened(id)) = opened else {
        panic!("{opened:?}");
    };
    let mut printed = String::new();
    let finished = poll_until(
        std::time::Instant::now() + std::time::Duration::from_secs(60),
        || {
            let read = case.caps.terminal(Action::Read {
                id: id.clone(),
                from: 0,
            });
            let Ok(Answer::Output { data, .. }) = read else {
                panic!("{read:?}");
            };
            printed = String::from_utf8_lossy(&data).into_owned();
            printed.contains("done-asking")
        },
    );
    assert!(finished, "{printed}");
    assert!(printed.contains("good=200."), "{printed}");
    assert!(!printed.contains(KEY), "{printed}");
    let heads = seen.lock().expect("seen").clone();
    assert!(
        heads[0].starts_with("POST /v1/responses ")
            && heads[0].contains(&format!("Bearer {KEY}\r\n")),
        "{heads:?}"
    );
}

struct Asked(Arc<Mutex<Vec<String>>>);

impl crate::agents::Keys for Asked {
    fn key(&self, _: u64, host: &str) -> Result<SecretString, &'static str> {
        self.0.lock().expect("asked").push(host.to_owned());
        Ok(SecretString::new(KEY.into()).expect("a key"))
    }
}

#[test]
fn a_saved_key_is_asked_for_the_host_of_its_own_address() {
    let asked = Arc::new(Mutex::new(Vec::new()));
    let accounts = HostAccounts("/nowhere".into(), Box::new(Asked(Arc::clone(&asked))));
    let served = |harness, provider, url| {
        accounts
            .saved_key(harness, 1, provider, url)
            .map(|saved| saved.upstream)
    };
    assert_eq!(
        served(
            "claude-code",
            "anthropic_api",
            Some("https://api.anthropic.com/v1/")
        ),
        Ok("https://api.anthropic.com".to_owned())
    );
    assert_eq!(
        served(
            "codex",
            "openai_api",
            Some("https://api.openai.com:8443/v1")
        ),
        Ok("https://api.openai.com:8443/v1".to_owned())
    );
    assert_eq!(
        *asked.lock().expect("asked"),
        ["api.anthropic.com", "api.openai.com:8443"]
    );
    assert_eq!(
        served(
            "codex",
            "anthropic_api",
            Some("https://api.anthropic.com/v1")
        ),
        Err("agents_account_key_unserved")
    );
    assert_eq!(
        served("claude-code", "claude", None),
        Err("agents_account_key_unserved")
    );
    assert_eq!(
        served(
            "claude-code",
            "anthropic_api",
            Some("http://api.anthropic.com/v1")
        ),
        Err("agents_endpoint_refused")
    );
    assert_eq!(asked.lock().expect("asked").len(), 2);
}

#[cfg(target_os = "macos")]
#[test]
fn as_many_keyed_agents_as_the_app_runs_can_be_restarted_past_the_relay_ports() {
    let (address, seen) = upstream();
    let mut case = Case::new();
    case.caps.accounts = Arc::new(Saved(address));
    case.fake("claude", ONE_ASK);
    let limit = RUNNING_MAX;
    let agents: Vec<Agent> = (0..limit).map(|_| case.start().expect("started")).collect();
    let rounds = 1 + kernel_sandbox::ports::RELAY_PORTS.len() / limit;
    for round in 1..=rounds {
        for agent in &agents {
            case.printed(agent, "asked=200.");
            case.caps.stop(PLUGIN, agent.id.clone()).expect("stopped");
        }
        assert_eq!(seen.lock().expect("seen").len(), round * limit);
        if round < rounds {
            for agent in &agents {
                case.caps
                    .restart(PLUGIN, agent.id.clone())
                    .unwrap_or_else(|refused| panic!("round {round}: {refused:?}"));
            }
        }
    }
    assert!(rounds * limit > kernel_sandbox::ports::RELAY_PORTS.len());
}

#[cfg(target_os = "macos")]
const ONE_ASK: &str = r#"#!/bin/sh
read -r task
token=$(cat "$HOME/.key-relay-token")
echo "asked=$(curl -s -m 20 -o /dev/null -w '%{http_code}' -X POST -H "x-api-key: $token" --data hello "$ANTHROPIC_BASE_URL/v1/messages")."
while read -r line; do :; done
"#;

#[cfg(target_os = "macos")]
#[derive(Clone)]
struct Addressed(String);

#[cfg(target_os = "macos")]
impl Accounts for Addressed {
    fn pick(&self, _: &str, _: &str, _: &str) -> Result<Picked, &'static str> {
        Ok(Picked {
            id: 7,
            account: Account::Endpoint {
                base_url: self.0.clone(),
                key_file: None,
            },
            model: None,
            key: None,
        })
    }

    fn release(&self, _: u64) {}

    fn subscription(&self, _: &str, _: u64) -> Result<(), &'static str> {
        Err("agents_account_harness")
    }

    fn record_sign_in(&self, _: u64, _: bool) {}
}

#[cfg(target_os = "macos")]
const DIRECT: &str = r#"#!/bin/sh
base=$(printf %s "$*" | sed -n 's/.*base_url="\([^"]*\)".*/\1/p')
echo "good=$(curl -s -m 20 -o /dev/null -w '%{http_code}' --noproxy '*' -X POST --data hello "$base/responses")."
echo done-asking
while read -r line; do :; done
"#;

#[cfg(target_os = "macos")]
#[test]
fn a_codex_session_reaches_a_model_address_on_this_computer_without_a_key() {
    let (address, seen) = upstream();
    let mut case = Case::new();
    case.caps.accounts = Arc::new(Addressed(format!("{address}/v1")));
    case.fake("codex", DIRECT);
    let opened = case.caps.terminal(Action::Session {
        project: "p1".into(),
        harness: "codex".into(),
        cols: 200,
        rows: 50,
    });
    let Ok(Answer::Opened(id)) = opened else {
        panic!("{opened:?}");
    };
    let mut printed = String::new();
    let finished = poll_until(
        std::time::Instant::now() + std::time::Duration::from_secs(60),
        || {
            let read = case.caps.terminal(Action::Read {
                id: id.clone(),
                from: 0,
            });
            let Ok(Answer::Output { data, .. }) = read else {
                panic!("{read:?}");
            };
            printed = String::from_utf8_lossy(&data).into_owned();
            printed.contains("done-asking")
        },
    );
    assert!(finished, "{printed}");
    assert!(printed.contains("good=200."), "{printed}");
    assert!(seen.lock().expect("seen")[0].starts_with("POST /v1/responses "));
}
