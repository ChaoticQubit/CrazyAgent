#[cfg(target_os = "macos")]
use crate::daemon::dispatch::Picking;
#[cfg(target_os = "macos")]
use crate::git_remote::Setup;
#[cfg(target_os = "macos")]
use kernel_processes::spawn_gate;
use std::collections::{BTreeMap, VecDeque};
#[cfg(target_os = "macos")]
use std::io::{Read as _, Write as _};
use std::net::IpAddr;
#[cfg(target_os = "macos")]
use std::net::TcpListener;
use std::path::Path;
#[cfg(target_os = "macos")]
use std::path::PathBuf;
#[cfg(target_os = "macos")]
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use kernel_plugin_host::generated::permissions::BUNDLED_HOSTS;
use kernel_sandbox::egress::Curl;
use kernel_security::error::StoreError;
use kernel_security::net::request::{Egress, RawReply, Sealed};
use kernel_security::secret::SecretString;
use kernel_security::secrets::OwnerEntry;
use kernel_security::store::{SecretRef, Store, reference};
use rusqlite::TransactionBehavior;
use serde_json::Value;

use super::{Worker, githubs_own, spawn, start};
use crate::daemon::dispatch::{Dispatch, Phase, Security};
use crate::gateway::bundled_grants;
#[cfg(not(target_os = "linux"))]
use crate::projects_served_tests::owner_confirmed;
use crate::serving::Serving;
use crate::session::{SessionStore, system_fill};
use crate::store;
use crate::switches::HostSwitches;
#[cfg(not(target_os = "linux"))]
use crazyagent_plugin_github::GITHUB;
#[cfg(not(target_os = "linux"))]
use sdk::generated::github::{self, Serve as _};

#[cfg(target_os = "macos")]
mod publish;

const DEVICE_STARTED: &str = r#"{"device_code":"3584d83530557fdd1f46af8289938c8ef79f9dc5","user_code":"WDJB-MJHT","verification_uri":"https://github.com/login/device","expires_in":900,"interval":5}"#;
const PENDING: &str = r#"{"error":"authorization_pending"}"#;
const SLOW_DOWN: &str = r#"{"error":"slow_down","interval":12}"#;
const GRANTED: &str = r#"{"access_token":"gho_Sekr3tT0kenValue","token_type":"bearer"}"#;
const USER: &str = r#"{"login":"octocat","id":583231}"#;
const PASTED: &str = "gho_PastedCanary4711";
/// What the fake store gives git in place of the host's own helper program.
const HELPER: &str = "!f() { test \"$1\" = get && echo username=x-access-token && \
    echo password=gho_Sekr3tT0kenValue; }; f";
#[cfg(not(target_os = "linux"))]
const LISTED: &str = r#"[{"full_name":"octocat/hello","private":true,"size":12}]"#;
#[cfg(not(target_os = "linux"))]
const FOUND: &str = r#"{"size":12}"#;
const NEWER: &str = "gho_NewerCanary0815";
const WAIT: Duration = Duration::from_secs(20);
/// The bundled settings page, whose own manifest grants its calls.
const PAGE: &str = "github-ui";

fn page_only(id: &str) -> Option<&'static str> {
    (id == PAGE).then_some(PAGE)
}

const LOCKED: Duration = Duration::from_millis(1_500);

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

    fn values(&self) -> Vec<String> {
        let held = self.held.lock().unwrap();
        let token = |bytes: &Vec<u8>| {
            let text = String::from_utf8_lossy(bytes);
            text.rsplit('|').next().unwrap_or_default().to_owned()
        };
        held.values().map(token).collect()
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
        Ok(HELPER.to_owned())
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

fn rig(script: &[&'static str]) -> Rig {
    let root = tempfile::tempdir().unwrap();
    let serving = Arc::new(Serving::new());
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
    let dispatch = host(root.path(), &serving, &items);
    let security = scripted(root.path(), script, &items, &sent, &clock);
    let worker = Worker::new(
        root.path(),
        store::open(root.path()).unwrap(),
        bundled_grants(),
        &serving,
        security,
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

fn host(root: &Path, serving: &Arc<Serving>, items: &Arc<Items>) -> Dispatch {
    let first = store::open(root).unwrap();
    let dispatch = Dispatch::new(
        root.to_path_buf(),
        bundled_grants(),
        HostSwitches::load(&first),
        first,
        Arc::clone(serving),
    );
    dispatch.security().use_store(Arc::clone(items) as _);
    dispatch
}

fn scripted(
    root: &Path,
    script: &[&'static str],
    items: &Arc<Items>,
    sent: &Arc<Mutex<Vec<(u64, String)>>>,
    clock: &Arc<AtomicU64>,
) -> Arc<Security> {
    let mut security = Security::new(root);
    security.use_egress(Box::new(Scripted {
        policy: Curl::with_hosts(&BUNDLED_HOSTS),
        replies: Mutex::new(script.iter().copied().collect()),
        sent: Arc::clone(sent),
        clock: Arc::clone(clock),
    }));
    security.use_store(Arc::clone(items) as _);
    Arc::new(security)
}

impl Rig {
    fn act(&self, verb: &str) -> Value {
        let reply = self.dispatch.call(PAGE, Phase::Act, verb, b"{}", None);
        serde_json::from_slice(&reply).unwrap()
    }

    fn status(&self) -> Value {
        let reply = self
            .dispatch
            .call(PAGE, Phase::Render, "github.status", b"{}", None);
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

/// Whether this system keeps GitHub sign-in off, as Linux does, once the rig's host has
/// refused a sign-in and a pasted token with the reason, saved nothing and asked GitHub
/// nothing. Input: the rig. Output: the answer; a row that needs a sign-in ends on true.
fn sign_in_is_off(rig: &Rig) -> bool {
    if !cfg!(target_os = "linux") {
        return false;
    }
    for reply in [rig.act("github.sign_in"), pasting(&rig.dispatch, PASTED)] {
        assert_eq!(
            reply["refusal"]["code"], "github_sign_in_unavailable",
            "{reply}"
        );
    }
    let status = rig.status();
    assert_eq!(status["state"], "signed_out", "{status}");
    assert_eq!(status["problem"], "github_sign_in_unavailable", "{status}");
    rig.pass();
    assert_eq!(rig.items.count(), 0, "no token is kept");
    assert!(rig.times().is_empty(), "GitHub is never asked");
    true
}

#[test]
fn a_queued_sign_in_ends_signed_in() {
    let rig = rig(&[DEVICE_STARTED, PENDING, GRANTED, USER]);
    if sign_in_is_off(&rig) {
        return;
    }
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
fn an_open_page_hears_the_sign_in_the_worker_finishes() {
    let rig = Arc::new(rig(&[DEVICE_STARTED, GRANTED, USER]));
    if sign_in_is_off(&rig) {
        return;
    }
    assert!(rig.act("github.sign_in")["refusal"].is_null());
    rig.pass();
    let reader = store::reader(rig.root.path()).unwrap();
    let client = SessionStore::new(reader, bundled_grants(), page_only, system_fill);
    let token = client.mint(PAGE, 0, 0).unwrap();
    let id = client.open(&token, 0).unwrap();
    let follow = |after| {
        client
            .after(&id, "github", &["GithubChanged"], after, 0)
            .unwrap()
    };
    rig.clock.fetch_add(10_000, Ordering::SeqCst);
    rig.pass();
    assert_eq!(rig.status()["state"], "checking");
    rig.items.hung.store(true, Ordering::SeqCst);
    rig.clock.fetch_add(10_000, Ordering::SeqCst);
    let job = Arc::clone(&rig);
    let running = std::thread::spawn(move || job.pass());
    rig.entered
        .lock()
        .unwrap()
        .recv_timeout(WAIT)
        .expect("the last job reaches the store");
    let seen = follow(0);
    assert!(!seen.more);
    assert!(follow(seen.next).events.is_empty());
    rig.items.hung.store(false, Ordering::SeqCst);
    rig.release.send(()).unwrap();
    running.join().unwrap();
    let heard = follow(seen.next);
    assert_eq!(rig.status()["state"], "signed_in");
    assert!(!heard.events.is_empty(), "the finished job is not heard");
}

#[test]
fn the_page_signs_in_and_out_and_calls_no_other_write() {
    let rig = rig(&[]);
    for verb in [
        "github.sign_in",
        "github.cancel_sign_in",
        "github.save_token",
        "github.sign_out",
    ] {
        let refusal = rig.act(verb)["refusal"].clone();
        assert_ne!(refusal["kind"], "not_granted", "{verb}: {refusal}");
    }
    let refusal = rig.act("github.use_cli")["refusal"].clone();
    assert_eq!(refusal["kind"], "not_granted", "{refusal}");
}

#[test]
fn a_secret_store_that_hangs_in_a_job_stops_no_other_write() {
    let rig = rig(&[DEVICE_STARTED]);
    if sign_in_is_off(&rig) {
        return;
    }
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
    if sign_in_is_off(&rig) {
        return;
    }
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
    if sign_in_is_off(&rig) {
        return;
    }
    let entry = OwnerEntry {
        plugin: "github",
        hosts: vec!["api.github.com".to_owned(), "github.com".to_owned()],
        value: SecretString::new(PASTED.as_bytes().to_vec()).unwrap(),
    };
    let reply = rig.dispatch.paste(PAGE, "github.save_token", b"{}", entry);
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

#[test]
fn github_s_page_opens_once_when_a_sign_in_has_its_code() {
    let mut rig = rig(&[DEVICE_STARTED, PENDING, GRANTED, USER]);
    if sign_in_is_off(&rig) {
        return;
    }
    let opened = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&opened);
    rig.worker.browser = Arc::new(move |url| seen.lock().unwrap().push(url.to_owned()));
    rig.act("github.sign_in");
    rig.pass();
    assert_eq!(*opened.lock().unwrap(), ["https://github.com/login/device"]);
    rig.drive(1_000, 30_000);
    assert_eq!(rig.status()["state"], "signed_in");
    assert_eq!(opened.lock().unwrap().len(), 1);
}

#[test]
fn only_a_page_of_github_s_own_is_ever_opened() {
    assert!(githubs_own("https://github.com/login/device"));
    for other in [
        "http://github.com/login/device",
        "https://github.com.evil.example/login",
        "https://evil.example/https://github.com/",
        "https://user@github.com/login/device",
        "https://github.com:8443/login/device",
        "file:///etc/passwd",
        "-a Calculator",
        "",
    ] {
        assert!(!githubs_own(other), "{other}");
    }
}

fn pasting(dispatch: &Dispatch, token: &str) -> Value {
    let entry = OwnerEntry {
        plugin: "github",
        hosts: vec!["api.github.com".to_owned(), "github.com".to_owned()],
        value: SecretString::new(token.as_bytes().to_vec()).unwrap(),
    };
    let reply = dispatch.paste(PAGE, "github.save_token", b"{}", entry);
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
    if sign_in_is_off(&rig) {
        return;
    }
    let reply = rig.over_a_slow_paste(false, || {
        rig.cancel_under_the_paste();
        busy(&rig.act("github.sign_in"));
    });
    assert!(!reply["refusal"].is_null(), "{reply}");
    rig.settled_signed_out();
    assert!(rig.act("github.sign_in")["refusal"].is_null());
    rig.drive(1_000, 30_000);
    let status = rig.status();
    assert_eq!(status["state"], "waiting", "{status}");
    assert_eq!(status["user_code"], "WDJB-MJHT", "{status}");
    assert!(status["problem"].is_null(), "{status}");
    assert!(rig.times().len() > 2, "GitHub is still asked");
}

#[test]
fn an_old_paste_that_lands_approves_no_newer_sign_in() {
    let rig = rig(&[DEVICE_STARTED, USER]);
    if sign_in_is_off(&rig) {
        return;
    }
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
    if sign_in_is_off(&rig) {
        return;
    }
    rig.over_a_slow_paste(true, || {
        rig.cancel_under_the_paste();
        busy(&pasting(&rig.dispatch, NEWER));
        assert_eq!(rig.items.count(), 0, "the newer token is not written");
    });
    rig.settled_signed_out();
    assert!(pasting(&rig.dispatch, NEWER)["refusal"].is_null());
    rig.drive(1_000, 10_000);
    assert_eq!(rig.status()["state"], "signed_in");
    assert_eq!(rig.items.values(), [NEWER]);
    let sent = rig.sent.lock().unwrap();
    assert!(!sent.is_empty(), "the newer token is checked");
    for (_, request) in sent.iter() {
        assert!(request.contains(NEWER), "another token was sent");
        assert!(!request.contains(PASTED), "the older token was sent");
    }
}

#[test]
fn a_paste_slower_than_five_checks_still_signs_in() {
    let rig = rig(&[USER]);
    if sign_in_is_off(&rig) {
        return;
    }
    rig.over_a_slow_paste(true, || rig.drive(1_000, 120_000));
    rig.drive(1_000, 10_000);
    let status = rig.status();
    assert_eq!(status["state"], "signed_in", "{status}");
}

#[test]
fn a_cancelled_paste_that_lands_during_the_deletion_leaves_no_token() {
    let rig = rig(&[]);
    if sign_in_is_off(&rig) {
        return;
    }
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
    if sign_in_is_off(&rig) {
        return;
    }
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
    if sign_in_is_off(&rig) {
        return;
    }
    rig.over_a_slow_paste(true, || {
        rig.act("github.cancel_sign_in");
        let stopping = Arc::new(Serving::new());
        let next = Worker::new(
            rig.root.path(),
            store::open(rig.root.path()).unwrap(),
            bundled_grants(),
            &stopping,
            rig.next_security(),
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
    if sign_in_is_off(&rig) {
        return;
    }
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

impl Rig {
    /// Ends a paste that keeps its token while another connection holds the store's lock and
    /// stops the host before the lock is free, so the paste's row is left behind. Then puts
    /// the next host of the same state folder in its place.
    fn die_before_settling_and_restart(&mut self) {
        let mut other = store::open(self.root.path()).unwrap();
        let mut held = None;
        self.over_a_slow_paste(true, || {
            held = Some(
                other
                    .transaction_with_behavior(TransactionBehavior::Immediate)
                    .unwrap(),
            );
            self.serving.stop();
        });
        drop(held);
        self.serving = Arc::new(Serving::new());
        self.dispatch = host(self.root.path(), &self.serving, &self.items);
    }

    fn next_security(&self) -> Arc<Security> {
        scripted(
            self.root.path(),
            &[USER],
            &self.items,
            &self.sent,
            &self.clock,
        )
    }

    fn next_worker(&self) -> Worker {
        Worker::new(
            self.root.path(),
            store::open(self.root.path()).unwrap(),
            bundled_grants(),
            &self.serving,
            self.next_security(),
        )
    }

    fn comes_to(&self, state: &str) {
        let deadline = Instant::now() + WAIT;
        while self.status()["state"] != state {
            assert!(Instant::now() < deadline, "{}", self.status());
            self.serving.wait(Duration::from_millis(20));
        }
    }
}

#[test]
fn a_paste_that_ends_while_the_store_is_locked_still_settles() {
    let rig = rig(&[]);
    if sign_in_is_off(&rig) {
        return;
    }
    let mut other = store::open(rig.root.path()).unwrap();
    let (answer, answered) = channel();
    rig.items.writes.lock().unwrap().push_back(answered);
    std::thread::scope(|threads| {
        let answer = answer;
        let (done, ended) = channel();
        let dispatch = &rig.dispatch;
        threads.spawn(move || done.send(pasting(dispatch, PASTED)));
        rig.entered.lock().unwrap().recv_timeout(WAIT).unwrap();
        rig.act("github.cancel_sign_in");
        let held = other
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        answer.send(true).unwrap();
        let early = ended.recv_timeout(LOCKED);
        drop(held);
        assert!(early.is_err(), "the paste waits to settle: {early:?}");
        let reply = ended.recv_timeout(WAIT).expect("the paste ends");
        assert!(reply["refusal"].is_null(), "{reply}");
    });
    rig.settled_signed_out();
}

#[test]
fn a_stop_ends_a_paste_that_cannot_settle() {
    let rig = rig(&[]);
    if sign_in_is_off(&rig) {
        return;
    }
    let mut other = store::open(rig.root.path()).unwrap();
    let (answer, answered) = channel();
    rig.items.writes.lock().unwrap().push_back(answered);
    std::thread::scope(|threads| {
        let answer = answer;
        let (done, ended) = channel();
        let dispatch = &rig.dispatch;
        threads.spawn(move || done.send(pasting(dispatch, PASTED)));
        rig.entered.lock().unwrap().recv_timeout(WAIT).unwrap();
        let held = other
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        answer.send(true).unwrap();
        rig.serving.stop();
        let reply = ended.recv_timeout(WAIT);
        drop(held);
        assert!(reply.is_ok(), "the stop ends the paste");
    });
}

#[test]
fn a_store_locked_as_the_worker_starts_is_settled_once_it_is_free() {
    let mut rig = rig(&[]);
    if sign_in_is_off(&rig) {
        return;
    }
    rig.die_before_settling_and_restart();
    let worker = rig.next_worker();
    let mut other = store::open(rig.root.path()).unwrap();
    let held = other
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    let running = spawn(worker);
    busy(&pasting(&rig.dispatch, NEWER));
    drop(held);
    rig.comes_to("signed_in");
    assert_eq!(rig.items.values(), [PASTED]);
    let reply = pasting(&rig.dispatch, NEWER);
    let refusal = reply["refusal"].to_string();
    assert!(!refusal.contains("github_sign_in_busy"), "{reply}");
    rig.serving.stop();
    running.join().expect("the worker ends");
}

#[test]
fn a_store_locked_as_the_host_starts_is_settled_once_it_is_free() {
    let mut rig = rig(&[]);
    if sign_in_is_off(&rig) {
        return;
    }
    rig.die_before_settling_and_restart();
    let security = rig.next_security();
    let mut other = store::open(rig.root.path()).unwrap();
    let switches = HostSwitches::load(&other);
    let held = other
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    let installs = Arc::default();
    start(rig.root.path(), &rig.serving, security, installs, switches);
    busy(&pasting(&rig.dispatch, NEWER));
    drop(held);
    rig.comes_to("signed_in");
    assert_eq!(rig.items.values(), [PASTED]);
    let reply = pasting(&rig.dispatch, NEWER);
    let refusal = reply["refusal"].to_string();
    assert!(!refusal.contains("github_sign_in_busy"), "{reply}");
    rig.serving.stop();
}

#[test]
fn a_stop_ends_a_settle_at_start_that_cannot_commit() {
    let rig = rig(&[]);
    let mut other = store::open(rig.root.path()).unwrap();
    let held = other
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    let running = spawn(rig.worker);
    rig.serving.stop();
    let (done, finished) = channel();
    std::thread::spawn(move || done.send(running.join().is_ok()));
    assert_eq!(finished.recv_timeout(WAIT), Ok(true));
    drop(held);
}

#[test]
fn a_running_job_holds_no_read_of_the_store() {
    let rig = rig(&[DEVICE_STARTED]);
    if sign_in_is_off(&rig) {
        return;
    }
    rig.act("github.sign_in");
    rig.items.hung.store(true, Ordering::SeqCst);
    std::thread::scope(|scope| {
        let running = scope.spawn(|| rig.pass());
        rig.entered.lock().unwrap().recv().unwrap();
        let other = store::open(rig.root.path()).unwrap();
        other
            .execute_batch("CREATE TABLE written_during_the_job(x)")
            .unwrap();
        let busy: i64 = other
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| row.get(0))
            .unwrap();
        rig.items.hung.store(false, Ordering::SeqCst);
        rig.release.send(()).unwrap();
        running.join().unwrap();
        assert_eq!(busy, 0, "the job kept the store's log from being emptied");
    });
}

#[test]
fn how_a_job_ended_is_written_once_the_store_lets_it() {
    let rig = rig(&[DEVICE_STARTED]);
    if sign_in_is_off(&rig) {
        return;
    }
    rig.act("github.sign_in");
    rig.items.hung.store(true, Ordering::SeqCst);
    std::thread::scope(|scope| {
        let running = scope.spawn(|| rig.pass());
        rig.entered.lock().unwrap().recv().unwrap();
        let other = store::open(rig.root.path()).unwrap();
        other.execute_batch("BEGIN IMMEDIATE").unwrap();
        rig.items.hung.store(false, Ordering::SeqCst);
        rig.release.send(()).unwrap();
        assert!(rig.serving.wait(Duration::from_millis(800)));
        other.execute_batch("COMMIT").unwrap();
        running.join().unwrap();
    });
    assert_eq!(rig.status()["state"], "waiting", "{}", rig.status());
}

#[cfg(not(target_os = "linux"))]
#[test]
fn a_page_lists_repositories_and_a_clone_over_a_folder_or_left_running_says_so() {
    let rig = rig(&[DEVICE_STARTED, GRANTED, USER, LISTED, FOUND]);
    rig.act("github.sign_in");
    rig.drive(5_000, 30_000);
    assert_eq!(rig.status()["state"], "signed_in");
    let home = rig.root.path().join("home");
    std::fs::create_dir_all(home.join("hello")).unwrap();
    let mut db = store::open(rig.root.path()).unwrap();
    let tx = db.transaction().unwrap();
    kernel_storage::fs_home::home::set_home(&tx, &home).unwrap();
    tx.commit().unwrap();
    let call = |phase, verb: &str, input: &str, confirmed| {
        let reply = rig
            .dispatch
            .call(PAGE, phase, verb, input.as_bytes(), confirmed);
        assert!(!String::from_utf8_lossy(&reply).contains("gho_"));
        serde_json::from_slice::<Value>(&reply).unwrap()
    };
    let clone = || {
        let confirmed = Some(owner_confirmed("github.clone"));
        let input = r#"{"full_name":"octocat/hello"}"#;
        call(Phase::Act, "github.clone", input, confirmed)
    };
    let cloned = || call(Phase::Render, "github.clone_status", "{}", None)["output"].clone();

    call(Phase::Act, "github.repos_load", r#"{"page":1}"#, None);
    rig.pass();
    let page = call(Phase::Render, "github.repos", r#"{"page":1}"#, None);
    assert_eq!(
        page["output"]["items"][0]["full_name"], "octocat/hello",
        "{page}"
    );
    clone();
    rig.pass();
    assert_eq!(cloned()["code"], "clone_destination_exists", "{}", cloned());

    clone();
    let taken = super::write(&rig.worker.parts(), &github::TAKE, |host| {
        GITHUB.take(host, super::HOST_CALLER, 60_000)
    });
    assert!(taken.expect("a take").is_some());
    assert_eq!(cloned()["state"], "running");
    let sent = rig.times().len();
    rig.pass();
    assert_eq!(cloned()["code"], "github_clone_stopped");
    assert_eq!(rig.times().len(), sent, "a stopped clone is not run again");
}

#[cfg(target_os = "macos")]
#[test]
fn a_clone_and_a_move_of_the_projects_folder_refuse_each_other() {
    let mut rig = rig(&[DEVICE_STARTED, GRANTED, USER, FOUND]);
    let agents = crate::agents::tests::Case::new();
    rig.dispatch = rig.dispatch.with_agents(Arc::new(agents.restarted()));
    rig.worker = rig.worker.cloning_with(Box::new(|state_root, home| {
        let mut setup = Setup::github(state_root, home);
        setup.git = Box::new(|| Err("github_git_missing"));
        setup
    }));
    let root = rig.root.path().canonicalize().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    let next = elsewhere.path().canonicalize().unwrap();
    std::fs::create_dir(root.join("home")).unwrap();
    rig.act("github.sign_in");
    rig.drive(5_000, 30_000);
    assert_eq!(rig.status()["state"], "signed_in");
    let mut db = store::open(rig.root.path()).unwrap();
    let tx = db.transaction().unwrap();
    kernel_storage::fs_home::home::set_home(&tx, &root.join("home")).unwrap();
    tx.commit().unwrap();
    let pick = |rig: &Rig, to: &Path| {
        let reply = rig.dispatch.pick(Picking::MoveHome, to.to_str().unwrap());
        serde_json::from_slice::<Value>(&reply).unwrap()
    };
    let planned = pick(&rig, &next);
    let input = serde_json::json!({ "target": planned["pick"] }).to_string();
    let moved = |rig: &Rig| {
        let confirmed = Some(owner_confirmed("projects.move_home"));
        let reply = rig.dispatch.call(
            "settings-ui",
            Phase::Act,
            "projects.move_home",
            input.as_bytes(),
            confirmed,
        );
        String::from_utf8(reply).unwrap()
    };
    let input_to_clone = br#"{"full_name":"octocat/hello"}"#;
    let confirmed = Some(owner_confirmed("github.clone"));
    rig.dispatch
        .call(PAGE, Phase::Act, "github.clone", input_to_clone, confirmed);

    let refused = moved(&rig);
    assert!(refused.contains("home_clone_running"), "{refused}");
    rig.pass();
    assert_eq!(clone_status(&rig)["code"], "home_move_in_progress");
    let done = moved(&rig);
    assert!(!done.contains("refus"), "{done}");

    let confirmed = Some(owner_confirmed("github.clone"));
    rig.dispatch
        .call(PAGE, Phase::Act, "github.clone", input_to_clone, confirmed);
    let last = tempfile::tempdir().unwrap();
    assert_eq!(pick(&rig, last.path())["refused"], "home_clone_running");
}

#[cfg(target_os = "macos")]
const GIT: &str = "/Library/Developer/CommandLineTools/usr/bin/git";

#[cfg(target_os = "macos")]
fn fixture_git(folder: &Path, args: &[&str]) {
    let ran = spawn_gate::output(
        Command::new(GIT)
            .args(args)
            .current_dir(folder)
            .env_clear()
            .env("HOME", folder)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_AUTHOR_NAME", "Test")
            .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
            .env("GIT_COMMITTER_NAME", "Test")
            .env("GIT_COMMITTER_EMAIL", "test@example.invalid"),
    )
    .unwrap();
    assert!(ran.status.success(), "git {args:?}");
}

/// Serves the files under `root` on this computer to a request that carries a password,
/// noting each such header.
#[cfg(target_os = "macos")]
fn serve_repositories(root: PathBuf) -> (url::Url, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let passwords = Arc::new(Mutex::new(Vec::new()));
    let noted = Arc::clone(&passwords);
    std::thread::spawn(move || {
        while let Ok((mut stream, _)) = spawn_gate::accept_tcp_std(&listener) {
            let mut head = Vec::new();
            let mut byte = [0_u8; 1];
            while !head.ends_with(b"\r\n\r\n") && stream.read(&mut byte).unwrap_or(0) == 1 {
                head.push(byte[0]);
            }
            let head = String::from_utf8_lossy(&head).into_owned();
            let path = head.split([' ', '?']).nth(1).unwrap_or_default();
            let password = head.lines().find(|line| {
                line.to_ascii_lowercase()
                    .starts_with("authorization: basic ")
            });
            let (status, body) = match password {
                None => ("401 Unauthorized", Vec::new()),
                Some(password) => {
                    noted.lock().unwrap().push(password.to_owned());
                    match std::fs::read(root.join(path.trim_start_matches('/'))) {
                        Ok(body) => ("200 OK", body),
                        Err(_) => ("404 Not Found", Vec::new()),
                    }
                }
            };
            let reply = format!(
                "HTTP/1.1 {status}\r\nWWW-Authenticate: Basic realm=\"test\"\r\n\
                 Content-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(reply.as_bytes());
            let _ = stream.write_all(&body);
        }
    });
    let web = url::Url::parse(&format!("http://127.0.0.1:{port}/")).unwrap();
    (web, passwords)
}

/// A signed-in rig whose projects folder is `home`, cloning `octocat/hello` from a server on
/// this computer, with one clone queued. Output: the rig, its folder and the passwords the
/// server was given.
#[cfg(target_os = "macos")]
fn queued_clone() -> (Rig, PathBuf, Arc<Mutex<Vec<String>>>) {
    let mut rig = rig(&[DEVICE_STARTED, GRANTED, USER, FOUND]);
    let root = rig.root.path().canonicalize().unwrap();
    let (work, bare) = (root.join("work"), root.join("served/octocat/hello.git"));
    std::fs::create_dir_all(&work).unwrap();
    std::fs::create_dir_all(root.join("served/octocat")).unwrap();
    std::fs::create_dir(root.join("home")).unwrap();
    fixture_git(&work, &["init", "-q", "-b", "main"]);
    std::fs::write(work.join("note.txt"), "hello\n").unwrap();
    fixture_git(&work, &["add", "."]);
    fixture_git(&work, &["commit", "-q", "-m", "one"]);
    let shown = bare.to_str().unwrap();
    fixture_git(&work, &["clone", "-q", "--bare", ".", shown]);
    fixture_git(&bare, &["update-server-info"]);
    let (web, passwords) = serve_repositories(root.join("served"));
    let host = format!("127.0.0.1:{}", web.port().unwrap());
    rig.worker = rig.worker.cloning_with(Box::new(move |state_root, home| {
        let mut setup = Setup::github(state_root, home);
        setup.web = web.clone();
        setup.git = Box::new(|| Ok(vec![GIT.into()]));
        setup
    }));
    rig.act("github.sign_in");
    rig.drive(5_000, 30_000);
    assert_eq!(rig.status()["state"], "signed_in");
    for stored in rig.items.held.lock().unwrap().values_mut() {
        let text = String::from_utf8(stored.clone()).unwrap();
        *stored = text
            .replacen("github.com|", &format!("github.com,{host}|"), 1)
            .into_bytes();
    }
    let mut db = store::open(rig.root.path()).unwrap();
    let tx = db.transaction().unwrap();
    kernel_storage::fs_home::home::set_home(&tx, &root.join("home")).unwrap();
    tx.commit().unwrap();

    let input = br#"{"full_name":"octocat/hello"}"#;
    let confirmed = Some(owner_confirmed("github.clone"));
    rig.dispatch
        .call(PAGE, Phase::Act, "github.clone", input, confirmed);
    (rig, root, passwords)
}

#[cfg(target_os = "macos")]
fn clone_status(rig: &Rig) -> Value {
    let reply = rig
        .dispatch
        .call(PAGE, Phase::Render, "github.clone_status", b"{}", None);
    serde_json::from_slice::<Value>(&reply).unwrap()["output"].clone()
}

#[cfg(target_os = "macos")]
#[test]
fn a_page_clones_a_repository_through_the_worker_with_the_kept_token() {
    let (rig, root, passwords) = queued_clone();
    rig.pass();

    let status = clone_status(&rig);
    assert_eq!(status["state"], "done", "{status}");
    let cloned = root.join("home/hello");
    assert_eq!(status["folder"], cloned.to_str().unwrap());
    let note = std::fs::read_to_string(cloned.join("note.txt")).unwrap();
    assert_eq!(note, "hello\n");
    let config = std::fs::read_to_string(cloned.join(".git/config")).unwrap();
    assert!(!config.contains("gho_") && !config.contains("credential"));
    assert!(!passwords.lock().unwrap().is_empty());
}

#[cfg(target_os = "macos")]
#[test]
fn a_clone_put_in_place_by_a_host_that_stopped_before_recording_it_is_done() {
    let (rig, root, _) = queued_clone();
    let work = super::write(&rig.worker.parts(), &github::TAKE, |host| {
        GITHUB.take(host, super::HOST_CALLER, 60_000)
    });
    let work = work.expect("a take").expect("a clone");
    rig.worker.run(work).expect("the clone runs");
    assert_eq!(clone_status(&rig)["state"], "running");
    crate::git_remote::sweep_at_start(rig.root.path());

    rig.pass();

    let status = clone_status(&rig);
    assert_eq!(status["state"], "done", "{status}");
    assert_eq!(status["folder"], root.join("home/hello").to_str().unwrap());
}
