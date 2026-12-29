use alloc::collections::{BTreeMap, VecDeque};
use alloc::string::ToString;

use super::*;

const TOKEN_VALUE: &str = "gho_Sekr3tT0kenValue";
const DEVICE_VALUE: &str = "3584d83530557fdd1f46af8289938c8ef79f9dc5";

const STARTED: &str = r#"{"device_code":"3584d83530557fdd1f46af8289938c8ef79f9dc5","user_code":"WDJB-MJHT","verification_uri":"https://github.com/login/device","expires_in":900,"interval":7}"#;
const PENDING: &str = r#"{"error":"authorization_pending"}"#;
const SLOW_DOWN: &str = r#"{"error":"slow_down","interval":12}"#;
const GRANTED: &str = r#"{"access_token":"gho_Sekr3tT0kenValue","token_type":"bearer"}"#;
const USER: &str = r#"{"login":"octocat","id":583231}"#;

struct Answer {
    status: u16,
    body: &'static str,
    scopes: Option<&'static str>,
}

fn ok(body: &'static str) -> Result<Answer, &'static str> {
    Ok(Answer {
        status: 200,
        body,
        scopes: None,
    })
}

/// A scripted kernel that cuts captured fields out of a reply as `net.request` does.
#[derive(Default)]
struct Fake {
    rows: BTreeMap<String, Vec<u8>>,
    secrets: BTreeMap<String, String>,
    handles: Vec<String>,
    script: VecDeque<Result<Answer, &'static str>>,
    sent: Vec<net::Request>,
    redraws: usize,
}

impl Fake {
    fn scripted(script: impl IntoIterator<Item = Result<Answer, &'static str>>) -> Fake {
        let mut fake = Fake::default();
        fake.script.extend(script);
        fake
    }

    fn handle(&mut self, name: &str) -> Secret {
        self.handles.push(name.to_string());
        Secret::from_kernel(self.handles.len() as u64 - 1)
    }

    fn named(&self, secret: Secret) -> String {
        self.handles[secret.kernel_id() as usize].clone()
    }

    fn requests(&self) -> usize {
        self.sent.len()
    }

    /// Every byte a plugin stored or sent in the clear.
    fn seen(&self) -> String {
        let mut seen = String::new();
        for (key, value) in self.rows.iter() {
            seen += key;
            seen += &String::from_utf8_lossy(value);
        }
        for sent in self.sent.iter() {
            seen += &format!(
                "{} {:?} {:?} {:?}",
                sent.url, sent.headers, sent.form, sent.json
            );
        }
        seen
    }
}

impl Kernel for Fake {
    fn get(&self, key: &str) -> Result<Option<Vec<u8>>, Refusal> {
        Ok(self.rows.get(key).cloned())
    }

    fn put(&mut self, key: &str, value: Vec<u8>) -> Result<(), Refusal> {
        self.rows.insert(key.to_string(), value);
        Ok(())
    }

    fn remove(&mut self, key: &str) -> Result<(), Refusal> {
        self.rows.remove(key);
        Ok(())
    }

    fn find(&mut self, name: &str) -> Result<Option<Secret>, Refusal> {
        let kept = self.secrets.contains_key(name);
        Ok(kept.then(|| self.handle(name)))
    }

    fn forget(&mut self, secret: Secret) -> Result<(), Refusal> {
        self.secrets.remove(&self.named(secret));
        Ok(())
    }

    fn request(&mut self, request: net::Request) -> Result<net::Reply, Refusal> {
        self.sent.push(request.clone());
        let next = self.script.pop_front();
        let answer = next
            .expect("a request the script does not expect")
            .map_err(|code| Refusal::Failed { code: code.into() })?;
        let body = json::read(answer.body.as_bytes()).ok();
        let mut left = answer.body.to_string();
        let mut captured = Vec::new();
        for wanted in &request.capture {
            let Some(value) = body
                .as_ref()
                .and_then(|body| body.field(&wanted.field))
                .and_then(Json::as_text)
            else {
                continue;
            };
            let name = wanted.keep_as.clone().expect("every capture is kept");
            self.secrets.insert(name.clone(), value.to_string());
            left = left.replacen(&format!("\"{value}\""), "\"\"", 1);
            captured.push(net::Captured {
                field: wanted.field.clone(),
                secret: self.handle(&name),
            });
        }
        Ok(net::Reply {
            status: answer.status,
            body: left.into_bytes(),
            headers: answer
                .scopes
                .map(|value| field("x-oauth-scopes", value))
                .into_iter()
                .collect(),
            captured,
        })
    }

    fn changed(&mut self) -> Result<(), Refusal> {
        self.redraws += 1;
        Ok(())
    }
}

/// One job as the host drives it: taken at `now_ms`, run, and finished 100 ms later.
fn step(fake: &mut Fake, now_ms: u64) -> Option<Ended> {
    let work = take(fake, true, now_ms).unwrap()?;
    let mut ended = run(fake, work).unwrap();
    ended.ended_ms = now_ms + 100;
    finish(fake, ended.clone()).unwrap();
    Some(ended)
}

fn shown(fake: &Fake) -> Status {
    status(fake, true).unwrap()
}

fn keeps_no_secret(fake: &Fake, replies: &[String]) {
    for secret in [TOKEN_VALUE, DEVICE_VALUE] {
        assert!(!fake.seen().contains(secret), "stored or sent in the clear");
        for reply in replies {
            assert!(!reply.contains(secret), "answered: {reply}");
        }
    }
}

fn waiting(fake: &mut Fake) {
    sign_in(fake, true).unwrap();
    step(fake, 1_000).unwrap();
    assert_eq!(shown(fake).state, SignInState::Waiting);
}

#[test]
fn a_sign_in_waits_slows_down_and_ends_signed_in_with_no_secret_anywhere() {
    let user = Ok(Answer {
        status: 200,
        body: USER,
        scopes: Some("repo, read:org, workflow"),
    });
    let mut fake = Fake::scripted([ok(STARTED), ok(PENDING), ok(SLOW_DOWN), ok(GRANTED), user]);
    let mut replies = Vec::new();

    sign_in(&mut fake, true).unwrap();
    assert_eq!(shown(&fake).state, SignInState::Starting);
    replies.push(format!("{:?}", step(&mut fake, 1_000).unwrap()));
    let status = shown(&fake);
    assert_eq!(status.state, SignInState::Waiting);
    assert_eq!(status.user_code.as_deref(), Some("WDJB-MJHT"));
    assert_eq!(
        status.url.as_deref(),
        Some("https://github.com/login/device")
    );
    assert_eq!(status.expires_ms, Some(901_000));
    replies.push(format!("{status:?}"));

    assert_eq!(
        step(&mut fake, 8_099),
        None,
        "one interval after the answer"
    );
    replies.push(format!("{:?}", step(&mut fake, 8_100).unwrap()));
    assert_eq!(step(&mut fake, 15_199), None);
    replies.push(format!("{:?}", step(&mut fake, 15_200).unwrap()));
    assert_eq!(step(&mut fake, 27_299), None, "slow_down raised it to 12 s");
    replies.push(format!("{:?}", step(&mut fake, 27_300).unwrap()));
    assert_eq!(shown(&fake).state, SignInState::Checking);
    replies.push(format!("{:?}", step(&mut fake, 27_401).unwrap()));

    let status = shown(&fake);
    assert_eq!(status.state, SignInState::SignedIn);
    assert_eq!(status.login.as_deref(), Some("octocat"));
    assert_eq!(status.method, Some(SignInMethod::Device));
    assert_eq!(status.user_code, None);
    replies.push(format!("{status:?}"));
    let account = String::from_utf8_lossy(&fake.rows["account"]).into_owned();
    assert!(account.contains("583231") && account.contains("read:org"));
    assert_eq!(
        fake.secrets.keys().collect::<Vec<_>>(),
        ["token"],
        "the device code is forgotten"
    );
    assert_eq!(step(&mut fake, 999_999), None);
    assert_eq!(fake.redraws, 4, "queued, code shown, checking, signed in");
    keeps_no_secret(&fake, &replies);

    let sent = &fake.sent;
    assert_eq!(sent[0].url, "https://github.com/login/device/code");
    assert_eq!(sent[1].url, "https://github.com/login/oauth/access_token");
    assert_eq!(sent[1].secret_form[0].name, "device_code");
    assert_eq!(fake.named(sent[1].secret_form[0].secret), "device");
    assert_eq!(sent[4].url, "https://api.github.com/user");
    assert_eq!(fake.named(sent[4].bearer.unwrap()), "token");
}

#[test]
fn a_run_that_stops_before_it_is_recorded_does_not_ask_again_early() {
    let mut fake = Fake::scripted([ok(STARTED), ok(PENDING)]);
    waiting(&mut fake);
    let work = take(&mut fake, true, 9_000).unwrap().unwrap();
    run(&mut fake, work).unwrap();
    assert_eq!(take(&mut fake, true, 15_999).unwrap(), None);
    assert!(take(&mut fake, true, 16_000).unwrap().is_some());
}

#[test]
fn a_token_kept_by_a_run_that_stopped_is_used_without_asking_again() {
    let mut fake = Fake::scripted([ok(STARTED), ok(GRANTED), ok(USER)]);
    waiting(&mut fake);
    let work = take(&mut fake, true, 9_000).unwrap().unwrap();
    run(&mut fake, work).unwrap();
    step(&mut fake, 20_000).unwrap();
    step(&mut fake, 20_200).unwrap();
    assert_eq!(shown(&fake).state, SignInState::SignedIn);
    assert_eq!(fake.requests(), 3);
}

#[test]
fn an_expired_code_ends_the_sign_in_without_a_request() {
    let mut fake = Fake::scripted([ok(STARTED)]);
    waiting(&mut fake);
    let ended = step(&mut fake, 901_000).unwrap();
    assert_eq!(ended.code.as_deref(), Some("github_sign_in_expired"));
    let status = shown(&fake);
    assert_eq!(status.state, SignInState::SignedOut);
    assert_eq!(status.problem.as_deref(), Some("github_sign_in_expired"));
    assert!(fake.secrets.is_empty());
    assert_eq!(fake.requests(), 1);
}

#[test]
fn a_refusal_from_github_ends_the_sign_in_with_a_fixed_code() {
    for (body, problem) in [
        (r#"{"error":"access_denied"}"#, "github_sign_in_denied"),
        (r#"{"error":"expired_token"}"#, "github_sign_in_expired"),
        (
            r#"{"error":"gho_Sekr3tT0kenValue","error_description":"gho_Sekr3tT0kenValue"}"#,
            "github_reply_invalid",
        ),
    ] {
        let mut fake = Fake::scripted([ok(STARTED), ok(body)]);
        waiting(&mut fake);
        let ended = step(&mut fake, 9_000).unwrap();
        let status = shown(&fake);
        assert_eq!(status.problem.as_deref(), Some(problem));
        assert_eq!(status.state, SignInState::SignedOut);
        assert!(fake.secrets.is_empty());
        assert_eq!(step(&mut fake, 99_000), None);
        keeps_no_secret(&fake, &[format!("{ended:?}{status:?}")]);
    }
}

#[test]
fn a_reply_that_is_not_what_github_sends_is_refused() {
    for body in [
        r#"{"device_code":"d","user_code":"WDJB-MJHT","verification_uri":"https://github.com.evil.example/x","expires_in":900}"#,
        r#"{"device_code":"d","user_code":"gho_Sekr3tT0kenValue","verification_uri":"https://github.com/login/device","expires_in":900}"#,
        r#"{"user_code":"WDJB-MJHT","verification_uri":"https://github.com/login/device","expires_in":900}"#,
        r#"{"device_code":"3584d83530557fdd1f46af8289938c8ef79f9dc5","user_code":"WDJB-MJHT","verification_uri":"https://github.com/3584d83530557fdd1f46af8289938c8ef79f9dc5","expires_in":900}"#,
        r#"{"device_code":"d","user_code":"WDJB-MJHT","verification_uri":"https://github.com/login/device","expires_in":0}"#,
    ] {
        let mut fake = Fake::scripted([ok(body)]);
        sign_in(&mut fake, true).unwrap();
        step(&mut fake, 1_000).unwrap();
        let status = shown(&fake);
        assert_eq!(
            status.problem.as_deref(),
            Some("github_reply_invalid"),
            "{body}"
        );
        assert!(fake.secrets.is_empty());
        keeps_no_secret(&fake, &[format!("{status:?}")]);
    }
}

#[test]
fn an_account_reply_that_echoes_the_token_keeps_none_of_it() {
    let echo = Ok(Answer {
        status: 200,
        body: r#"{"login":"gho_Sekr3tT0kenValue","id":1}"#,
        scopes: None,
    });
    let mut fake = Fake::scripted([ok(STARTED), ok(GRANTED), echo]);
    waiting(&mut fake);
    step(&mut fake, 9_000).unwrap();
    let ended = step(&mut fake, 9_200).unwrap();
    assert_eq!(ended.code.as_deref(), Some("github_reply_invalid"));
    assert!(fake.secrets.is_empty());
    keeps_no_secret(&fake, &[format!("{ended:?}{:?}", shown(&fake))]);

    let scopes = Ok(Answer {
        status: 200,
        body: USER,
        scopes: Some("gho_Sekr3tT0kenValue, repo"),
    });
    let mut fake = Fake::scripted([ok(STARTED), ok(GRANTED), scopes]);
    waiting(&mut fake);
    step(&mut fake, 9_000).unwrap();
    let ended = step(&mut fake, 9_200).unwrap();
    assert_eq!(shown(&fake).state, SignInState::SignedIn);
    keeps_no_secret(&fake, &[format!("{ended:?}{:?}", shown(&fake))]);
}

#[test]
fn a_github_that_cannot_be_reached_is_tried_five_times() {
    let mut fake = Fake::scripted([
        ok(STARTED),
        Err("net_timeout"),
        Err("net_timeout"),
        Err("net_timeout"),
        Err("net_timeout"),
        Err("net_timeout"),
    ]);
    waiting(&mut fake);
    for turn in 1..=4 {
        step(&mut fake, turn * 10_000).unwrap();
        assert_eq!(shown(&fake).state, SignInState::Waiting, "{turn}");
    }
    step(&mut fake, 50_000).unwrap();
    assert_eq!(shown(&fake).problem.as_deref(), Some("net_timeout"));
    assert!(fake.secrets.is_empty());
}

#[test]
fn a_job_that_ends_after_a_cancel_or_sign_out_leaves_nothing_behind() {
    for stop in [cancel, sign_out] {
        let mut fake = Fake::scripted([ok(STARTED), ok(GRANTED)]);
        waiting(&mut fake);
        let work = take(&mut fake, true, 9_000).unwrap().unwrap();
        let ended = run(&mut fake, work.clone()).unwrap();
        stop(&mut fake).unwrap();
        finish(&mut fake, ended).unwrap();
        assert!(fake.secrets.is_empty());
        assert_eq!(shown(&fake).state, SignInState::SignedOut);

        let stale = run(&mut fake, work).unwrap();
        assert_eq!(stale.code.as_deref(), Some("github_job_stale"));
        assert_eq!(fake.requests(), 2);
    }
}

#[test]
fn a_second_sign_in_outlives_the_job_of_the_one_it_replaced() {
    let mut fake = Fake::scripted([ok(STARTED), ok(GRANTED), ok(STARTED)]);
    waiting(&mut fake);
    let work = take(&mut fake, true, 9_000).unwrap().unwrap();
    let ended = run(&mut fake, work).unwrap();
    cancel(&mut fake).unwrap();
    sign_in(&mut fake, true).unwrap();
    finish(&mut fake, ended).unwrap();
    assert!(fake.secrets.is_empty());
    assert_eq!(shown(&fake).state, SignInState::Starting);
    step(&mut fake, 20_000).unwrap();
    assert_eq!(shown(&fake).state, SignInState::Waiting);
}

#[test]
fn signing_in_twice_changes_nothing_and_signing_out_forgets_everything() {
    let mut fake = Fake::scripted([ok(STARTED), ok(GRANTED), ok(USER)]);
    waiting(&mut fake);
    sign_in(&mut fake, true).unwrap();
    assert_eq!(shown(&fake).state, SignInState::Waiting);
    step(&mut fake, 9_000).unwrap();
    step(&mut fake, 9_200).unwrap();
    assert_eq!(
        sign_in(&mut fake, true),
        Err(Refusal::Rejected {
            code: "github_already_signed_in".into()
        })
    );
    cancel(&mut fake).unwrap();
    assert_eq!(shown(&fake).state, SignInState::SignedIn);
    sign_out(&mut fake).unwrap();
    assert_eq!(shown(&fake).state, SignInState::SignedOut);
    assert!(fake.secrets.is_empty());
    assert!(!fake.rows.contains_key("account"));
}

#[test]
fn where_sign_in_is_off_nothing_is_queued_or_asked() {
    let mut fake = Fake::default();
    assert_eq!(
        sign_in(&mut fake, false),
        Err(Refusal::Failed {
            code: "github_sign_in_unavailable".into()
        })
    );
    sign_in(&mut fake, true).unwrap();
    assert_eq!(take(&mut fake, false, 1_000).unwrap(), None);
    let status = status(&fake, false).unwrap();
    assert_eq!(status.state, SignInState::SignedOut);
    assert_eq!(
        status.problem.as_deref(),
        Some("github_sign_in_unavailable")
    );
    assert_eq!(fake.requests(), 0);
}
