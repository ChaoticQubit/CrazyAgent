use std::collections::{BTreeMap, VecDeque};
use std::net::IpAddr;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bus_gateway::Grants;
use kernel_plugin_host::generated::permissions::{BUNDLED_HOSTS, PERMISSIONS};
use kernel_sandbox::egress::Curl;
use kernel_security::error::StoreError;
use kernel_security::net::request::{Egress, RawReply, Sealed};
use kernel_security::secret::SecretString;
use kernel_security::secrets::OwnerEntry;
use kernel_security::store::{SecretRef, Store, reference};
use rusqlite::{Connection, TransactionBehavior};
use sdk::Tier;
use serde_json::Value;

use super::{Worker, spawn};
use crate::daemon::dispatch::{Dispatch, Phase, Security};
use crate::gateway::bundled_grants;
use crate::serving::Serving;
use crate::store;
use crate::switches::HostSwitches;

const DEVICE_STARTED: &str = r#"{"device_code":"3584d83530557fdd1f46af8289938c8ef79f9dc5","user_code":"WDJB-MJHT","verification_uri":"https://github.com/login/device","expires_in":900,"interval":5}"#;
const PENDING: &str = r#"{"error":"authorization_pending"}"#;
const SLOW_DOWN: &str = r#"{"error":"slow_down","interval":12}"#;
const GRANTED: &str = r#"{"access_token":"gho_Sekr3tT0kenValue","token_type":"bearer"}"#;
const USER: &str = r#"{"login":"octocat","id":583231}"#;
const PASTED: &str = "gho_PastedCanary4711";
const WAIT: Duration = Duration::from_secs(20);

/// A secret store whose reads wait while `hung` is set, until the test lets one go, and
/// whose writes each wait for a queued answer: `true` keeps the item, `false` fails.
struct Items {
    held: Mutex<BTreeMap<SecretRef, Vec<u8>>>,
    hung: AtomicBool,
    entered: Mutex<Sender<()>>,
    release: Mutex<Receiver<()>>,
    writes: Mutex<VecDeque<Receiver<bool>>>,
}

impl Items {
    fn pause(&self) {
        if self.hung.load(Ordering::SeqCst) {
            self.entered.lock().unwrap().send(()).unwrap();
            self.release.lock().unwrap().recv().unwrap();
        }
    }

    fn count(&self) -> usize {
        self.held.lock().unwrap().len()
    }
}

impl Store for Items {
    fn put(
        &self,
        service: &str,
        name: &str,
        secret: &SecretString,
    ) -> Result<SecretRef, StoreError> {
        let found = reference(service, name)?;
        let queued = self.writes.lock().unwrap().pop_front();
        if let Some(answer) = queued {
            self.entered.lock().unwrap().send(()).unwrap();
            if !answer.recv().unwrap() {
                return Err(StoreError::code("credential_store_unavailable"));
            }
        }
        let bytes = secret.expose().as_bytes().to_vec();
        self.held.lock().unwrap().insert(found.clone(), bytes);
        Ok(found)
    }

    fn get(&self, found: &SecretRef) -> Result<SecretString, StoreError> {
        self.pause();
        let bytes = self.held.lock().unwrap().get(found).cloned();
        bytes.map_or_else(
            || Err(StoreError::code("credential_missing")),
            SecretString::stored,
        )
    }

    fn delete(&self, found: &SecretRef) -> Result<(), StoreError> {
        self.held.lock().unwrap().remove(found);
        Ok(())
    }

    fn git_credential_helper(&self, _: &SecretRef, _: &str) -> Result<String, StoreError> {
        unreachable!("signing in builds no git helper")
    }
}

/// A scripted GitHub behind the real egress host policy, noting when each request left.
struct Scripted {
    policy: Curl,
    replies: Mutex<VecDeque<&'static str>>,
    sent: Arc<Mutex<Vec<(u64, String)>>>,
    clock: Arc<AtomicU64>,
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
        let at_ms = self.clock.load(Ordering::SeqCst);
        self.sent.lock().unwrap().push((at_ms, config));
        let body = self.replies.lock().unwrap().pop_front();
        Ok(RawReply {
            status: 200,
            headers: Vec::new(),
            body: body.unwrap_or(PENDING).as_bytes().to_vec(),
        })
    }
}

struct Rig {
    root: tempfile::TempDir,
    dispatch: Dispatch,
    worker: Worker,
    serving: Arc<Serving>,
    items: Arc<Items>,
    entered: Mutex<Receiver<()>>,
    release: Sender<()>,
    sent: Arc<Mutex<Vec<(u64, String)>>>,
    clock: Arc<AtomicU64>,
}

fn screen() -> &'static Grants {
    Box::leak(Box::new(
        Grants::new_serving(
            &[
                (
                    "github",
                    Tier::T2,
                    &[
                        "net.request",
                        "secrets.find",
                        "secrets.forget",
                        "secrets.put",
                        "storage.read",
                        "storage.write",
                    ],
                ),
                ("screen", Tier::T3, &["github.read", "github.write"]),
            ],
            &[("github", "github")],
            &PERMISSIONS,
        )
        .unwrap(),
    ))
}

fn rig(script: &[&'static str]) -> Rig {
    let root = tempfile::tempdir().unwrap();
    let serving = Arc::new(Serving::new());
    let writer = || -> Connection { store::open(root.path()).unwrap() };
    let first = writer();
    let dispatch = Dispatch::new(
        root.path().to_path_buf(),
        screen(),
        HostSwitches::load(&first),
        first,
        Arc::clone(&serving),
    );
    let (entered_to, entered) = channel();
    let (release, released) = channel();
    let items = Arc::new(Items {
        held: Mutex::default(),
        hung: AtomicBool::new(false),
        entered: Mutex::new(entered_to),
        release: Mutex::new(released),
        writes: Mutex::default(),
    });
    let sent = Arc::new(Mutex::new(Vec::new()));
    let clock = Arc::new(AtomicU64::new(1_000));
    let mut security = Security::new(root.path());
    security.use_egress(Box::new(Scripted {
        policy: Curl::with_hosts(&BUNDLED_HOSTS),
        replies: Mutex::new(script.iter().copied().collect()),
        sent: Arc::clone(&sent),
        clock: Arc::clone(&clock),
    }));
    security.use_store(Arc::clone(&items) as _);
    dispatch.security().use_store(Arc::clone(&items) as _);
    let worker = Worker::new(
        root.path(),
        writer(),
        bundled_grants(),
        &serving,
        Arc::new(security),
    );
    Rig {
        root,
        dispatch,
        worker,
        serving,
        items,
        entered: Mutex::new(entered),
        release,
        sent,
        clock,
    }
}

impl Rig {
    fn act(&self, verb: &str) -> Value {
        let reply = self.dispatch.call("screen", Phase::Act, verb, b"{}", None);
        serde_json::from_slice(&reply).unwrap()
    }

    fn status(&self) -> Value {
        let reply = self
            .dispatch
            .call("screen", Phase::Render, "github.status", b"{}", None);
        serde_json::from_slice::<Value>(&reply).unwrap()["output"].clone()
    }

    /// One look at the queue, at the rig's clock.
    fn pass(&self) {
        let clock = Arc::clone(&self.clock);
        self.worker
            .pass(&|| clock.load(Ordering::SeqCst))
            .expect("a pass");
    }

    /// Looks every `step_ms` for `for_ms` of the rig's clock.
    fn drive(&self, step_ms: u64, for_ms: u64) {
        for _ in 0..for_ms / step_ms {
            self.clock.fetch_add(step_ms, Ordering::SeqCst);
            self.pass();
        }
    }

    fn times(&self) -> Vec<u64> {
        self.sent
            .lock()
            .unwrap()
            .iter()
            .map(|(at, _)| *at)
            .collect()
    }
}

#[test]
fn a_queued_sign_in_ends_signed_in() {
    let rig = rig(&[DEVICE_STARTED, PENDING, GRANTED, USER]);
    assert!(rig.act("github.sign_in")["refusal"].is_null());
    rig.pass();
    assert_eq!(rig.status()["state"], "waiting");
    rig.drive(1_000, 30_000);
    let status = rig.status();
    assert_eq!(status["state"], "signed_in", "{status}");
    assert_eq!(status["login"], "octocat");
    assert_eq!(rig.items.count(), 1, "the token alone");
    assert_eq!(rig.times().len(), 4);
}

#[test]
fn a_secret_store_that_hangs_in_a_job_stops_no_other_write() {
    let rig = rig(&[DEVICE_STARTED]);
    rig.act("github.sign_in");
    rig.pass();
    rig.items.hung.store(true, Ordering::SeqCst);
    rig.clock.fetch_add(10_000, Ordering::SeqCst);
    let rig = Arc::new(rig);
    let job = Arc::clone(&rig);
    let running = std::thread::spawn(move || job.pass());
    rig.entered
        .lock()
        .unwrap()
        .recv_timeout(WAIT)
        .expect("the job reaches it");
    let other = Arc::clone(&rig);
    let (done, finished) = channel();
    std::thread::spawn(move || done.send(other.act("github.cancel_sign_in")));
    let reply = finished.recv_timeout(WAIT).expect("the other write ends");
    assert!(reply["refusal"].is_null(), "{reply}");
    rig.items.hung.store(false, Ordering::SeqCst);
    rig.release.send(()).unwrap();
    running.join().unwrap();
    rig.drive(1_000, 2_000);
    assert_eq!(rig.status()["state"], "signed_out");
    assert_eq!(rig.items.count(), 0);
}

#[test]
fn github_is_never_asked_faster_than_the_interval_it_named() {
    let rig = rig(&[DEVICE_STARTED, PENDING, SLOW_DOWN, PENDING]);
    rig.act("github.sign_in");
    rig.drive(100, 45_000);
    let times = rig.times();
    let gaps: Vec<u64> = times.windows(2).map(|two| two[1] - two[0]).collect();
    assert_eq!(times.len(), 5, "{times:?}");
    assert!(gaps[0] >= 5_000 && gaps[1] >= 5_000, "{gaps:?}");
    assert!(gaps[2] >= 12_000 && gaps[3] >= 12_000, "{gaps:?}");
}

#[test]
fn a_look_at_a_queue_with_nothing_due_takes_no_write_lock() {
    let rig = rig(&[DEVICE_STARTED]);
    rig.act("github.sign_in");
    rig.pass();
    let mut other = store::open(rig.root.path()).unwrap();
    let held = other
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    rig.pass();
    drop(held);
}

#[test]
fn a_pasted_token_is_sent_only_to_github() {
    let rig = rig(&[USER]);
    let entry = OwnerEntry {
        plugin: "github",
        hosts: vec!["api.github.com".to_owned(), "github.com".to_owned()],
        value: SecretString::new(PASTED.as_bytes().to_vec()).unwrap(),
    };
    let reply = rig
        .dispatch
        .paste("screen", "github.save_token", b"{}", entry);
    let reply: Value = serde_json::from_slice(&reply).unwrap();
    assert!(reply["refusal"].is_null(), "{reply}");
    rig.drive(1_000, 10_000);
    let status = rig.status();
    assert_eq!(status["state"], "signed_in", "{status}");
    assert_eq!(status["method"], "token");
    let sent = rig.sent.lock().unwrap();
    assert_eq!(sent.len(), 1);
    assert!(sent[0].1.contains(PASTED));
    assert!(
        sent[0].1.contains(r#"url = "https://api.github.com/user""#),
        "{}",
        sent[0].1
    );
}

#[test]
fn the_worker_stops_when_the_host_does() {
    let rig = rig(&[]);
    let running = spawn(rig.worker);
    rig.serving.stop();
    let (done, finished) = channel();
    std::thread::spawn(move || done.send(running.join().is_ok()));
    assert_eq!(finished.recv_timeout(WAIT), Ok(true));
}

fn pasting(dispatch: &Dispatch, token: &str) -> Value {
    let entry = OwnerEntry {
        plugin: "github",
        hosts: vec!["api.github.com".to_owned(), "github.com".to_owned()],
        value: SecretString::new(token.as_bytes().to_vec()).unwrap(),
    };
    let reply = dispatch.paste("screen", "github.save_token", b"{}", entry);
    serde_json::from_slice(&reply).unwrap()
}

fn busy(reply: &Value) {
    let refusal = reply["refusal"].to_string();
    assert!(refusal.contains("github_sign_in_busy"), "{reply}");
}

impl Rig {
    /// Runs `during` while one paste waits in the store, then answers that write. Inputs:
    /// whether the write keeps the item and the steps. Output: the paste's reply.
    fn over_a_slow_paste(&self, keeps: bool, during: impl FnOnce()) -> Value {
        let (answer, answered) = channel();
        self.items.writes.lock().unwrap().push_back(answered);
        std::thread::scope(move |threads| {
            let first = threads.spawn(|| pasting(&self.dispatch, PASTED));
            self.entered
                .lock()
                .unwrap()
                .recv_timeout(WAIT)
                .expect("the paste reaches the store");
            during();
            answer.send(keeps).unwrap();
            first.join().expect("the paste ends")
        })
    }

    /// Cancels under a slow paste and lets the deletion run if it will.
    fn cancel_under_the_paste(&self) {
        assert!(self.act("github.cancel_sign_in")["refusal"].is_null());
        self.drive(1_000, 2_000);
        let status = self.status();
        assert_eq!(status["state"], "signed_out", "{status}");
        assert_eq!(status["problem"], "github_sign_in_busy", "{status}");
    }

    fn settled_signed_out(&self) {
        self.drive(1_000, 5_000);
        let status = self.status();
        assert_eq!(status["state"], "signed_out", "{status}");
        assert!(status["problem"].is_null(), "{status}");
        assert_eq!(self.items.count(), 0, "no token is left");
    }
}

#[test]
fn a_device_sign_in_waits_for_an_old_paste_that_fails() {
    let rig = rig(&[DEVICE_STARTED]);
    let reply = rig.over_a_slow_paste(false, || {
        rig.cancel_under_the_paste();
        busy(&rig.act("github.sign_in"));
    });
    assert!(!reply["refusal"].is_null(), "{reply}");
    rig.settled_signed_out();
    assert!(rig.act("github.sign_in")["refusal"].is_null());
    rig.drive(1_000, 2_000);
    assert_eq!(rig.status()["state"], "waiting");
}

#[test]
fn an_old_paste_that_lands_approves_no_newer_sign_in() {
    let rig = rig(&[DEVICE_STARTED, USER]);
    let reply = rig.over_a_slow_paste(true, || {
        rig.cancel_under_the_paste();
        busy(&rig.act("github.sign_in"));
        rig.drive(1_000, 10_000);
    });
    assert!(reply["refusal"].is_null(), "{reply}");
    rig.settled_signed_out();
    assert!(rig.times().is_empty(), "GitHub is never asked");
}

#[test]
fn a_second_paste_waits_for_the_first() {
    let rig = rig(&[USER]);
    rig.over_a_slow_paste(true, || {
        rig.cancel_under_the_paste();
        busy(&pasting(&rig.dispatch, "gho_NewerCanary0815"));
        assert_eq!(rig.items.count(), 0, "the newer token is not written");
    });
    rig.settled_signed_out();
    assert!(pasting(&rig.dispatch, "gho_NewerCanary0815")["refusal"].is_null());
    rig.drive(1_000, 10_000);
    assert_eq!(rig.status()["state"], "signed_in");
}

#[test]
fn a_paste_slower_than_five_checks_still_signs_in() {
    let rig = rig(&[USER]);
    rig.over_a_slow_paste(true, || rig.drive(1_000, 120_000));
    rig.drive(1_000, 10_000);
    let status = rig.status();
    assert_eq!(status["state"], "signed_in", "{status}");
}

#[test]
fn a_cancelled_paste_that_lands_during_the_deletion_leaves_no_token() {
    let rig = rig(&[]);
    let (answer, answered) = channel();
    rig.items.writes.lock().unwrap().push_back(answered);
    std::thread::scope(|threads| {
        let answer = answer;
        let entered = rig.entered.lock().unwrap();
        let paste = threads.spawn(|| pasting(&rig.dispatch, PASTED));
        entered
            .recv_timeout(WAIT)
            .expect("the paste is in the store");
        rig.act("github.cancel_sign_in");
        rig.items.hung.store(true, Ordering::SeqCst);
        rig.clock.fetch_add(1_000, Ordering::SeqCst);
        let deletion = threads.spawn(|| rig.pass());
        let started = entered.recv_timeout(Duration::from_secs(1)).is_ok();
        if started {
            rig.release.send(()).unwrap();
            entered.recv_timeout(WAIT).expect("the second read");
        }
        rig.items.hung.store(false, Ordering::SeqCst);
        answer.send(true).unwrap();
        paste.join().expect("the paste ends");
        if started {
            rig.release.send(()).unwrap();
        }
        deletion.join().expect("the deletion ends");
    });
    rig.settled_signed_out();
}

#[test]
fn the_app_says_it_is_finishing_until_the_deletion_has_ended() {
    let rig = rig(&[]);
    rig.over_a_slow_paste(true, || {
        rig.act("github.cancel_sign_in");
    });
    rig.items.hung.store(true, Ordering::SeqCst);
    rig.clock.fetch_add(1_000, Ordering::SeqCst);
    std::thread::scope(|threads| {
        let entered = rig.entered.lock().unwrap();
        let deletion = threads.spawn(|| rig.pass());
        entered.recv_timeout(WAIT).expect("the deletion reads");
        let status = rig.status();
        busy(&pasting(&rig.dispatch, PASTED));
        rig.items.hung.store(false, Ordering::SeqCst);
        rig.release.send(()).unwrap();
        deletion.join().expect("the deletion ends");
        assert_eq!(status["state"], "signed_out", "{status}");
        assert_eq!(status["problem"], "github_sign_in_busy", "{status}");
    });
    rig.settled_signed_out();
}

#[test]
fn a_host_that_restarts_during_a_paste_is_not_left_busy() {
    let rig = rig(&[]);
    rig.over_a_slow_paste(true, || {
        rig.act("github.cancel_sign_in");
        let stopping = Arc::new(Serving::new());
        let next = Worker::new(
            rig.root.path(),
            store::open(rig.root.path()).unwrap(),
            bundled_grants(),
            &stopping,
            rig.dispatch.security(),
        );
        let running = spawn(next);
        stopping.stop();
        running.join().expect("the worker ends");
        rig.drive(1_000, 2_000);
        let status = rig.status();
        assert!(status["problem"].is_null(), "{status}");
    });
}

#[test]
fn a_clock_set_back_a_day_keeps_asking_no_faster_than_the_interval() {
    let rig = rig(&[DEVICE_STARTED]);
    rig.clock.store(100_000_000, Ordering::SeqCst);
    rig.act("github.sign_in");
    rig.drive(1_000, 7_000);
    let before = rig.times().len();
    let set_back = rig.clock.fetch_sub(86_400_000, Ordering::SeqCst) - 86_400_000;
    rig.drive(1_000, 30_000);
    let after = rig.times().split_off(before);
    assert!(after.len() >= 3, "{after:?}");
    assert!(after[0] >= set_back + 5_000, "{set_back} {after:?}");
    assert!(
        after.windows(2).all(|two| two[1] - two[0] >= 5_000),
        "{after:?}"
    );
}
