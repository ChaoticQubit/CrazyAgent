use std::collections::{BTreeMap, VecDeque};
use std::net::IpAddr;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use bus_gateway::{Gateway, Refusals};
use crazyagent_plugin_github::Github;
use kernel_sandbox::egress::Curl;
use kernel_security::error::StoreError;
use kernel_security::net::capture::CaptureRules;
use kernel_security::net::request::{Egress, RawReply, Requests, Sealed};
use kernel_security::secret::SecretString;
use kernel_security::secrets::{Handles, Scopes, Secrets};
use kernel_security::store::{SecretRef, Store, reference};
use kernel_storage::state_log::Clock;
use rusqlite::TransactionBehavior;
use sdk::Capability;
use sdk::generated::github::{self, Ended, Serve as _, SignInState, Status};
use sdk_host::{Bound, Providers};

use super::{NetCaps, SecretsCaps};
use crate::gateway::bundled_grants;
use crate::sdk_emit::HostEmits;
use crate::sdk_storage::{HostLog, StorageCaps};
use crate::serving::{self, Serving};
use crate::store;
use crate::switches::HostSwitches;
use kernel_plugin_host::generated::permissions::{
    BUNDLED_CAPTURES, BUNDLED_GRANTS, BUNDLED_HOSTS, BUNDLED_SENDS,
};

const NAMESPACE: &str = "dev.crazyagent.e0123456789ab";
const TOKEN: &str = "gho_Sekr3tT0kenValue";
const DEVICE: &str = "3584d83530557fdd1f46af8289938c8ef79f9dc5";

/// The secret store double.
#[derive(Default)]
struct Items(Mutex<BTreeMap<SecretRef, Vec<u8>>>, AtomicBool);

impl Items {
    /// Fails a call made while a write holds the store's lock.
    fn reached(&self) {
        assert!(
            !self.1.load(Ordering::SeqCst),
            "the secret store under the write lock"
        );
    }
}

impl Store for Items {
    fn put(
        &self,
        service: &str,
        name: &str,
        secret: &SecretString,
    ) -> Result<SecretRef, StoreError> {
        self.reached();
        let found = reference(service, name)?;
        let bytes = secret.expose().as_bytes().to_vec();
        self.0.lock().unwrap().insert(found.clone(), bytes);
        Ok(found)
    }

    fn get(&self, found: &SecretRef) -> Result<SecretString, StoreError> {
        self.reached();
        let bytes = self.0.lock().unwrap().get(found).cloned();
        bytes.map_or_else(
            || Err(StoreError::code("credential_missing")),
            SecretString::stored,
        )
    }

    fn delete(&self, found: &SecretRef) -> Result<(), StoreError> {
        self.reached();
        self.0.lock().unwrap().remove(found);
        Ok(())
    }

    fn git_credential_helper(&self, _: &SecretRef, _: &str) -> Result<String, StoreError> {
        unreachable!("signing in builds no git helper")
    }
}

impl Items {
    fn holds(&self, secret: &str) -> usize {
        let items = self.0.lock().unwrap();
        items
            .values()
            .filter(|value| String::from_utf8_lossy(value).contains(secret))
            .count()
    }
}

/// Everything the gateway hands its refusal log.
#[derive(Default)]
struct Logged(Mutex<Vec<String>>);

impl Refusals for Logged {
    fn refused(&self, plugin: &'static str, capability: &Capability, refusal: &sdk::Refusal) {
        let line = format!("{plugin} {} {refusal:?}", capability.name);
        self.0.lock().unwrap().push(line);
    }
}

/// A scripted GitHub behind the real egress host policy. Nothing leaves the process.
struct Scripted {
    policy: Curl,
    replies: Mutex<VecDeque<&'static str>>,
    sent: Mutex<Vec<String>>,
}

impl Egress for Scripted {
    fn allows(
        &self,
        caller: &'static str,
        scheme: &str,
        host: &str,
        port: u16,
    ) -> Result<(), StoreError> {
        self.policy.allows(caller, scheme, host, port)
    }

    fn resolve(&self, _: &str, _: u16) -> Result<Vec<IpAddr>, StoreError> {
        Ok(vec![IpAddr::from([140, 82, 112, 3])])
    }

    fn send(&self, sealed: Sealed) -> Result<RawReply, StoreError> {
        let config = String::from_utf8_lossy(sealed.config()).into_owned();
        self.sent.lock().unwrap().push(config);
        let body = self.replies.lock().unwrap().pop_front();
        Ok(RawReply {
            status: 200,
            headers: vec![("x-oauth-scopes".to_owned(), "repo, workflow".to_owned())],
            body: body.expect("a scripted reply").as_bytes().to_vec(),
        })
    }
}

struct Rig {
    root: tempfile::TempDir,
    items: Items,
    scopes: Scopes,
    handles: Mutex<Handles>,
    rules: CaptureRules,
    egress: Scripted,
    serving: Arc<Serving>,
    plugin: Github,
    replies: Vec<String>,
    logged: Logged,
}

impl Rig {
    fn new(script: &[&'static str]) -> Rig {
        let scopes: Vec<_> = BUNDLED_GRANTS
            .iter()
            .map(|grant| (grant.plugin, grant.plugin))
            .collect();
        Rig {
            root: tempfile::tempdir().expect("a temp folder"),
            items: Items::default(),
            scopes: Scopes::new(&scopes).expect("the scopes build"),
            handles: Mutex::new(Handles::new()),
            rules: CaptureRules::new(&BUNDLED_CAPTURES)
                .and_then(|rules| rules.with_sends(&BUNDLED_SENDS))
                .expect("the bundled capture rows"),
            egress: Scripted {
                policy: Curl::with_hosts(&BUNDLED_HOSTS),
                replies: Mutex::new(script.iter().copied().collect()),
                sent: Mutex::new(Vec::new()),
            },
            serving: Arc::new(Serving::new()),
            plugin: Github::new(true),
            replies: Vec::new(),
            logged: Logged::default(),
        }
    }

    /// Calls one verb that must answer. Output: the answer.
    fn call<T: std::fmt::Debug>(
        &mut self,
        capability: &'static Capability,
        commit: bool,
        call: impl FnOnce(&Github, &dyn sdk::Host) -> Result<T, sdk::Refusal>,
    ) -> T {
        self.attempt(capability, commit, call)
            .unwrap_or_else(|refusal| panic!("{}: {refusal:?}", capability.name))
    }

    /// Calls one verb as the host does: a write in a committed transaction, or a run in
    /// one that is never committed. Keeps what it answered. Output: the answer or refusal.
    fn attempt<T: std::fmt::Debug>(
        &mut self,
        capability: &'static Capability,
        commit: bool,
        call: impl FnOnce(&Github, &dyn sdk::Host) -> Result<T, sdk::Refusal>,
    ) -> Result<T, sdk::Refusal> {
        let mut db = store::open(self.root.path()).expect("the store");
        let switches = HostSwitches::load(&db);
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .expect("a transaction");
        let at_ms = Clock::System.now_ms();
        self.items.1.store(commit, Ordering::SeqCst);
        let log = match commit {
            true => serving::writing(&tx, &self.serving),
            false => HostLog::reading(&tx),
        };
        let storage = StorageCaps::new(&log, at_ms);
        let emits = HostEmits::bundled(&log, at_ms);
        let secrets = SecretsCaps(Secrets::for_request(
            &self.items,
            NAMESPACE,
            &self.scopes,
            &self.handles,
            None,
        ));
        let net = NetCaps(Requests::new(&secrets.0, &self.egress, &self.rules));
        let providers = Providers {
            storage: &storage,
            secrets: &secrets,
            net: &net,
            ..Providers::NONE
        };
        let answered = Gateway::new(bundled_grants(), &self.logged, &switches)
            .with_emits(&emits)
            .bind_for("github", capability, |caller| {
                call(&self.plugin, &Bound::new(caller, &providers))
            });
        self.items.1.store(false, Ordering::SeqCst);
        log.healthy().expect("a healthy log");
        drop(log);
        if commit && answered.is_ok() {
            tx.commit().expect("committed");
        }
        self.replies.push(format!("{answered:?}"));
        answered
    }

    fn job(&mut self, now_ms: u64) -> Ended {
        let work = self
            .call(&github::TAKE, true, |plugin, host| {
                plugin.take(host, "host", now_ms)
            })
            .expect("a job is due");
        let mut ended = self.call(&github::RUN, false, |plugin, host| {
            plugin.run(host, "host", work)
        });
        ended.ended_ms = now_ms;
        let recorded = ended.clone();
        self.call(&github::FINISH, true, |plugin, host| {
            plugin.finish(host, "host", recorded)
        });
        ended
    }

    fn status(&mut self) -> Status {
        self.call(&github::STATUS, false, |plugin, host| {
            plugin.status(host, "host")
        })
    }
}

/// Every byte of every file under the state folder: rows, events and logs.
fn written(folder: &Path) -> String {
    let mut all = String::new();
    for entry in std::fs::read_dir(folder).expect("the state folder") {
        let path = entry.expect("an entry").path();
        if path.is_dir() {
            all += &written(&path);
        } else {
            all += &String::from_utf8_lossy(&std::fs::read(path).expect("readable"));
        }
    }
    all
}

#[test]
fn signing_in_and_out_leaves_the_secrets_in_the_secret_store_alone() {
    let mut rig = Rig::new(&[
        r#"{"device_code":"3584d83530557fdd1f46af8289938c8ef79f9dc5","user_code":"WDJB-MJHT","verification_uri":"https://github.com/login/device","expires_in":900,"interval":5}"#,
        r#"{"error":"authorization_pending"}"#,
        r#"{"access_token":"gho_Sekr3tT0kenValue","token_type":"bearer"}"#,
        r#"{"login":"octocat","id":583231}"#,
    ]);
    rig.call(&github::SIGN_IN, true, |plugin, host| {
        plugin.sign_in(host, "host")
    });
    rig.job(1_000);
    assert_eq!(rig.status().state, SignInState::Waiting);
    assert_eq!(rig.items.holds(DEVICE), 1);
    rig.job(6_000);
    rig.job(11_000);
    rig.job(11_001);
    let status = rig.status();
    assert_eq!(status.state, SignInState::SignedIn);
    assert_eq!(status.login.as_deref(), Some("octocat"));
    assert_eq!((rig.items.holds(TOKEN), rig.items.holds(DEVICE)), (1, 0));

    let sent = rig.egress.sent.lock().unwrap().join("\n");
    assert!(
        sent.contains(DEVICE) && sent.contains(TOKEN),
        "both were used"
    );
    let on_disk = written(rig.root.path());
    assert!(on_disk.contains("octocat"), "the search reads the rows");
    assert!(on_disk.contains("GithubChanged"), "and the events");

    rig.call(&github::SIGN_OUT, true, |plugin, host| {
        plugin.sign_out(host, "host")
    });
    assert_eq!(rig.status().state, SignInState::SignedOut);
    rig.job(12_000);
    assert_eq!(rig.items.holds(TOKEN), 0);

    for secret in [TOKEN, DEVICE] {
        assert!(!on_disk.contains(secret), "on disk");
        assert!(!written(rig.root.path()).contains(secret), "on disk after");
        for reply in &rig.replies {
            assert!(!reply.contains(secret), "answered: {reply}");
        }
    }
}

#[test]
fn a_hostile_github_and_a_refused_call_put_no_secret_in_a_log_row_or_reply() {
    const STARTED: &str = r#"{"device_code":"3584d83530557fdd1f46af8289938c8ef79f9dc5","user_code":"WDJB-MJHT","verification_uri":"https://github.com/login/device","expires_in":900}"#;
    let hostile: [&[&str]; 4] = [
        &[
            r#"{"device_code":"3584d83530557fdd1f46af8289938c8ef79f9dc5","user_code":"WDJB-MJHT","verification_uri":"https://github.com/3584d83530557fdd1f46af8289938c8ef79f9dc5","expires_in":900}"#,
        ],
        &[STARTED, r#"{"error":"gho_Sekr3tT0kenValue"}"#],
        &[
            STARTED,
            r#"{"access_token":"gho_Sekr3tT0kenValue"}"#,
            r#"{"login":"gho_Sekr3tT0kenValue","id":1}"#,
        ],
        &[STARTED, "gho_Sekr3tT0kenValue is not JSON"],
    ];
    for script in hostile {
        let mut rig = Rig::new(script);
        rig.call(&github::SIGN_IN, true, |plugin, host| {
            plugin.sign_in(host, "host")
        });
        for turn in 0..script.len() {
            rig.job(1_000 + 10_000 * turn as u64);
        }
        let status = rig.status();
        assert_ne!(status.state, SignInState::SignedIn);
        let refused = rig.attempt(&github::CLONE_STATUS, false, |plugin, host| {
            plugin.clone_status(host, "host")
        });
        let on_disk = written(rig.root.path());
        let logged = rig.logged.0.lock().unwrap().join("\n");
        for secret in [TOKEN, DEVICE] {
            let everything = format!("{on_disk}{logged}{refused:?}{}", rig.replies.join(""));
            assert!(!everything.contains(secret), "{script:?}");
        }
    }
}

#[test]
fn the_github_plugin_holds_only_what_signing_in_cloning_and_publishing_use() {
    let grant = BUNDLED_GRANTS
        .iter()
        .find(|grant| grant.plugin == "github")
        .expect("github is bundled");
    assert_eq!(
        grant.permissions,
        [
            "git_publish.read",
            "git_publish.write",
            "git_remote.write",
            "net.request",
            "secrets.find",
            "secrets.forget",
            "secrets.put",
            "storage.read",
            "storage.write"
        ]
    );
}
