use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::Duration;

/// The longest the engine waits for the owner to answer the system's prompt.
pub const PROOF_WAIT: Duration = Duration::from_secs(120);

/// How much longer than the system's own wait the caller waits, so a prompt that the
/// system closed at its wait has freed the one proof slot before the caller answers.
const PROOF_GRACE: Duration = Duration::from_secs(5);

/// What the system's prompt says the proof is for, after the app's name.
pub const REASON: &str = "turn on Advanced features, which let added plugins run code";

/// Whose session the system asks in: the engine's own, or, where the system decides by
/// the asking process's login session, the owner client connected to the engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Subject {
    Engine,
    Client { pid: u32 },
}

/// That the device owner answered the system's own owner check just now. Only [`prove`]
/// builds one, so a request that carries it has passed the check.
///
/// ```compile_fail
/// let _ = kernel_security::owner_proof::Proof::for_rows();
/// ```
#[derive(Debug)]
pub struct Proof(());

impl Proof {
    /// A proof for rows that test what follows a passed check. It exists only in this
    /// crate's tests and behind the `test-support` feature, which only dev builds enable.
    /// Output: the proof.
    #[cfg(any(test, feature = "test-support"))]
    pub fn for_rows() -> Self {
        Self(())
    }
}

/// Why no proof came: the owner said no or failed the check, nobody answered in time,
/// this computer cannot ask, or another proof is still being asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    Refused,
    Timeout,
    Unavailable,
    Busy,
}

impl Refusal {
    /// The problem code the engine shows for this refusal. Output: the code.
    pub fn code(self) -> &'static str {
        match self {
            Self::Refused => "plugin_owner_proof_refused",
            Self::Timeout => "plugin_owner_proof_timeout",
            Self::Unavailable => "plugin_owner_proof_unavailable",
            Self::Busy => "plugin_owner_proof_busy",
        }
    }
}

/// What the system's prompt answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Answer {
    Yes,
    No,
    Unavailable,
    Timeout,
}

/// Whether a proof is being asked for in this engine.
static PENDING: AtomicBool = AtomicBool::new(false);

/// Holds the one proof in flight until the system's prompt itself returns, which may be
/// after the engine stopped waiting.
struct Flight(&'static AtomicBool);

impl Drop for Flight {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

/// Asks the device owner to pass the system's own owner check: Touch ID or the account
/// password on macOS, polkit for the owner client's session on Linux, the account password
/// through the credential prompt on Windows. One proof at a time; it never falls back.
/// Input: whose session to ask in. Output: the proof, or why there is none.
pub fn prove(subject: Subject) -> Result<Proof, Refusal> {
    prove_within(&PENDING, caller_wait(PROOF_WAIT), move || os::ask(subject))
}

/// How long the caller waits for a system prompt bounded by `os_wait`: past it by the
/// grace, so the bounded prompt has returned first. Input: the system's wait. Output: the
/// caller's.
fn caller_wait(os_wait: Duration) -> Duration {
    os_wait.saturating_add(PROOF_GRACE)
}

/// Runs one ask on its own thread and waits at most `wait` for it. A second call while an
/// ask is still out is refused as busy. An answer after the wait is dropped with the
/// thread, so no proof is made once this returned. Inputs: the in-flight flag, the wait and
/// the ask. Output: as [`prove`].
fn prove_within(
    pending: &'static AtomicBool,
    wait: Duration,
    ask: impl FnOnce() -> Answer + Send + 'static,
) -> Result<Proof, Refusal> {
    if pending
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return Err(Refusal::Busy);
    }
    let flight = Flight(pending);
    let (send, receive) = mpsc::sync_channel(1);
    std::thread::Builder::new()
        .name("owner-proof".into())
        .spawn(move || {
            let answer = ask();
            drop(flight);
            let _ = send.send(answer);
        })
        .map_err(|_| Refusal::Unavailable)?;
    match receive.recv_timeout(wait) {
        Ok(Answer::Yes) => Ok(Proof(())),
        Ok(Answer::No) => Err(Refusal::Refused),
        Ok(Answer::Timeout) => Err(Refusal::Timeout),
        Ok(Answer::Unavailable) | Err(mpsc::RecvTimeoutError::Disconnected) => {
            Err(Refusal::Unavailable)
        }
        Err(mpsc::RecvTimeoutError::Timeout) => Err(Refusal::Timeout),
    }
}

#[cfg(target_os = "linux")]
mod os {
    use super::{Answer, PROOF_WAIT, Subject};
    use std::os::unix::fs::MetadataExt;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    /// The polkit action the system package installs; without it nothing can prove.
    pub(super) const POLICY: &str = "/usr/share/polkit-1/actions/dev.crazyagent.advanced.policy";
    const PKCHECK: &str = "/usr/bin/pkcheck";
    const ACTION: &str = "dev.crazyagent.advanced";
    const POLL: Duration = Duration::from_millis(100);

    /// Asks polkit whether the owner client's session may take the Advanced action,
    /// letting polkit's agent prompt in that session. The engine is a user service with
    /// no session, so only a client of the same user can be the subject. Input: the
    /// subject. Output: the answer.
    pub(super) fn ask(subject: Subject) -> Answer {
        ask_with(subject, std::path::Path::new(POLICY))
    }

    /// As [`ask`], with the action's policy file at `policy`: without that file installed
    /// by the system package, polkit has no such action and the answer is unavailable.
    /// Inputs: the subject and the policy path. Output: the answer.
    pub(super) fn ask_with(subject: Subject, policy: &std::path::Path) -> Answer {
        let Subject::Client { pid } = subject else {
            return Answer::Unavailable;
        };
        if !policy.is_file() {
            return Answer::Unavailable;
        }
        let Some((start, uid)) = process(pid) else {
            return Answer::No;
        };
        let Ok(own) = std::fs::metadata("/proc/self").map(|metadata| metadata.uid()) else {
            return Answer::Unavailable;
        };
        if uid != own {
            return Answer::No;
        }
        let spawned = Command::new(PKCHECK)
            .env_clear()
            .args(["--action-id", ACTION, "--process"])
            .arg(format!("{pid},{start},{uid}"))
            .arg("--allow-user-interaction")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        let Ok(mut child) = spawned else {
            return Answer::Unavailable;
        };
        let started = Instant::now();
        loop {
            match child.try_wait() {
                Ok(Some(status)) => {
                    return match status.code() {
                        Some(0) => Answer::Yes,
                        Some(127) | None => Answer::Unavailable,
                        Some(_) => Answer::No,
                    };
                }
                Ok(None) if started.elapsed() < PROOF_WAIT => std::thread::sleep(POLL),
                waited => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return match waited {
                        Ok(_) => Answer::Timeout,
                        Err(_) => Answer::Unavailable,
                    };
                }
            }
        }
    }

    /// A process's start time in clock ticks, field 22 of its stat line, and its owner.
    /// Input: the pid. Output: both, none when the process is gone or the line is unread.
    pub(super) fn process(pid: u32) -> Option<(u64, u32)> {
        let path = format!("/proc/{pid}");
        let uid = std::fs::metadata(&path).ok()?.uid();
        let stat = std::fs::read_to_string(format!("{path}/stat")).ok()?;
        let (_, after) = stat.rsplit_once(')')?;
        let start = after.split_whitespace().nth(19)?.parse().ok()?;
        Some((start, uid))
    }
}

#[cfg(target_os = "macos")]
mod os {
    use super::{Answer, PROOF_WAIT, REASON, Subject};
    use crazyagent_macos_fs::OwnerCheck;

    /// Shows the system's device owner prompt, Touch ID or the account password. Input:
    /// the subject, unused here. Output: the answer.
    pub(super) fn ask(_: Subject) -> Answer {
        match crazyagent_macos_fs::owner_check(REASON, PROOF_WAIT) {
            OwnerCheck::Passed => Answer::Yes,
            OwnerCheck::Failed => Answer::No,
            OwnerCheck::TimedOut => Answer::Timeout,
            OwnerCheck::Unavailable => Answer::Unavailable,
        }
    }
}

#[cfg(target_os = "windows")]
mod os {
    use super::{Answer, REASON, Subject};
    use crazyagent_win_sandbox::OwnerCheck;

    /// Shows the credential prompt and checks the typed password is the engine user's.
    /// Input: the subject, unused here. Output: the answer.
    pub(super) fn ask(_: Subject) -> Answer {
        match crazyagent_win_sandbox::owner_check(REASON) {
            OwnerCheck::Passed => Answer::Yes,
            OwnerCheck::Failed => Answer::No,
            OwnerCheck::Unavailable => Answer::Unavailable,
        }
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
mod os {
    use super::{Answer, Subject};

    /// No owner check on this system. Input: the subject. Output: unavailable.
    pub(super) fn ask(_: Subject) -> Answer {
        Answer::Unavailable
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::Barrier;
    use std::time::Instant;

    #[test]
    fn a_yes_proves_and_a_no_refuses() {
        static FLAG: AtomicBool = AtomicBool::new(false);
        assert!(prove_within(&FLAG, PROOF_WAIT, || Answer::Yes).is_ok());
        assert_eq!(
            prove_within(&FLAG, PROOF_WAIT, || Answer::No).unwrap_err(),
            Refusal::Refused
        );
        assert_eq!(
            prove_within(&FLAG, PROOF_WAIT, || Answer::Unavailable).unwrap_err(),
            Refusal::Unavailable
        );
        assert!(!FLAG.load(Ordering::Acquire));
    }

    #[test]
    fn second_proof_while_pending_is_busy() {
        static FLAG: AtomicBool = AtomicBool::new(false);
        let gate = Arc::new(Barrier::new(2));
        let held = Arc::clone(&gate);
        let first = std::thread::spawn(move || {
            prove_within(&FLAG, PROOF_WAIT, move || {
                held.wait();
                Answer::Yes
            })
        });
        while !FLAG.load(Ordering::Acquire) {
            std::thread::yield_now();
        }
        assert_eq!(
            prove_within(&FLAG, PROOF_WAIT, || Answer::Yes).unwrap_err(),
            Refusal::Busy
        );
        gate.wait();
        assert!(first.join().unwrap().is_ok());
        assert!(prove_within(&FLAG, PROOF_WAIT, || Answer::Yes).is_ok());
    }

    #[test]
    fn a_timed_out_prompt_frees_the_slot_before_the_caller_answers() {
        static FLAG: AtomicBool = AtomicBool::new(false);
        let os_wait = Duration::from_millis(30);
        let first = prove_within(&FLAG, caller_wait(os_wait), move || {
            std::thread::sleep(os_wait + Duration::from_millis(5));
            Answer::Timeout
        });
        assert_eq!(first.unwrap_err(), Refusal::Timeout);
        assert!(
            prove_within(&FLAG, PROOF_WAIT, || Answer::Yes).is_ok(),
            "a prompt the system closed at its wait is not busy"
        );
    }

    #[test]
    fn late_answer_after_timeout_is_dropped() {
        static FLAG: AtomicBool = AtomicBool::new(false);
        let (answered, seen) = mpsc::channel();
        let late = prove_within(&FLAG, Duration::from_millis(20), move || {
            std::thread::sleep(Duration::from_millis(300));
            let _ = answered.send(());
            Answer::Yes
        });
        assert_eq!(late.unwrap_err(), Refusal::Timeout);
        assert_eq!(
            prove_within(&FLAG, PROOF_WAIT, || Answer::Yes).unwrap_err(),
            Refusal::Busy,
            "the prompt still out keeps the flight"
        );
        seen.recv().unwrap();
        let started = Instant::now();
        while FLAG.load(Ordering::Acquire) {
            assert!(started.elapsed() < PROOF_WAIT);
            std::thread::yield_now();
        }
        assert!(prove_within(&FLAG, PROOF_WAIT, || Answer::Yes).is_ok());
    }

    #[test]
    fn every_refusal_has_its_code() {
        let codes: Vec<&str> = [
            Refusal::Refused,
            Refusal::Timeout,
            Refusal::Unavailable,
            Refusal::Busy,
            Refusal::UnsignedClient,
        ]
        .map(Refusal::code)
        .to_vec();
        assert_eq!(
            codes,
            [
                "plugin_owner_proof_refused",
                "plugin_owner_proof_timeout",
                "plugin_owner_proof_unavailable",
                "plugin_owner_proof_busy",
                "plugin_owner_proof_unsigned_client"
            ]
        );
    }

    const NONCE: [u8; 32] = [0x11; 32];

    fn owner() -> Peer {
        Peer::new(501, 4242, 7)
    }

    fn later(now: Instant) -> Instant {
        now + PROOF_WAIT + Duration::from_millis(1)
    }

    #[test]
    fn a_challenge_takes_the_slot_and_a_second_is_busy() {
        let flights = Flights::default();
        let now = Instant::now();
        let challenge = flights.open(owner(), NONCE, now).unwrap();
        assert_eq!(challenge.nonce, NONCE);
        assert_eq!(challenge.expires, now + PROOF_WAIT);
        assert_eq!(
            flights
                .open(Peer::new(501, 4243, 9), [0x22; 32], now)
                .unwrap_err(),
            Refusal::Busy
        );
        assert_eq!(
            flights.open(owner(), [0x22; 32], now).unwrap_err(),
            Refusal::Busy
        );
    }

    #[test]
    fn an_answer_uses_its_nonce_once() {
        let flights = Flights::default();
        let now = Instant::now();
        flights.open(owner(), NONCE, now).unwrap();
        assert_eq!(flights.close(owner(), &NONCE, now), Ok(()));
        assert_eq!(
            flights.close(owner(), &NONCE, now),
            Err(Refusal::Refused),
            "a replayed answer finds no challenge"
        );
    }

    #[test]
    fn an_answer_after_expiry_is_timeout() {
        let flights = Flights::default();
        let now = Instant::now();
        flights.open(owner(), NONCE, now).unwrap();
        assert_eq!(
            flights.close(owner(), &NONCE, later(now)),
            Err(Refusal::Timeout)
        );
        assert!(
            flights.open(owner(), [0x22; 32], later(now)).is_ok(),
            "the expired challenge freed the slot"
        );
    }

    #[test]
    fn a_second_challenge_after_expiry_is_granted() {
        let flights = Flights::default();
        let now = Instant::now();
        flights.open(owner(), NONCE, now).unwrap();
        let other = Peer::new(501, 4243, 9);
        let granted = flights.open(other, [0x22; 32], later(now)).unwrap();
        assert_eq!(granted.nonce, [0x22; 32]);
        assert_eq!(
            flights.close(owner(), &NONCE, later(now)),
            Err(Refusal::Refused),
            "the expired nonce is gone"
        );
    }

    #[test]
    fn an_answer_from_another_peer_is_refused() {
        let flights = Flights::default();
        let now = Instant::now();
        flights.open(owner(), NONCE, now).unwrap();
        assert_eq!(
            flights.close(Peer::new(502, 4242, 7), &NONCE, now),
            Err(Refusal::Refused)
        );
        assert_eq!(
            flights.close(Peer::new(501, 4243, 7), &NONCE, now),
            Err(Refusal::Refused)
        );
        assert_eq!(
            flights.close(owner(), &NONCE, now),
            Ok(()),
            "a stranger's answer does not spend the owner's challenge"
        );
    }

    #[test]
    fn an_answer_from_a_reused_pid_is_refused() {
        let flights = Flights::default();
        let now = Instant::now();
        flights.open(owner(), NONCE, now).unwrap();
        assert_eq!(
            flights.close(Peer::new(501, 4242, 8), &NONCE, now),
            Err(Refusal::Refused),
            "same uid and pid, another process start"
        );
        assert_eq!(flights.close(owner(), &NONCE, now), Ok(()));
    }

    #[test]
    fn an_answer_with_another_nonce_is_refused() {
        let flights = Flights::default();
        let now = Instant::now();
        flights.open(owner(), NONCE, now).unwrap();
        assert_eq!(
            flights.close(owner(), &[0x22; 32], now),
            Err(Refusal::Refused)
        );
        assert_eq!(flights.close(owner(), &NONCE, now), Ok(()));
    }

    #[test]
    fn a_cancelled_answer_frees_the_slot() {
        let flights = Flights::default();
        let now = Instant::now();
        flights.open(owner(), NONCE, now).unwrap();
        assert_eq!(flights.cancel(owner(), &NONCE), Ok(()));
        assert_eq!(
            flights.close(owner(), &NONCE, now),
            Err(Refusal::Refused),
            "a cancelled challenge cannot be answered"
        );
        assert!(
            flights
                .open(Peer::new(501, 4243, 9), [0x22; 32], now)
                .is_ok()
        );
    }

    #[test]
    fn a_cancel_from_another_peer_keeps_the_slot() {
        let flights = Flights::default();
        let now = Instant::now();
        flights.open(owner(), NONCE, now).unwrap();
        assert_eq!(
            flights.cancel(Peer::new(502, 4242, 7), &NONCE),
            Err(Refusal::Refused)
        );
        assert_eq!(flights.close(owner(), &NONCE, now), Ok(()));
    }

    #[test]
    fn the_signed_message_is_versioned_and_bound_to_the_user() {
        let mut expected = b"crazyagent-advanced-v1".to_vec();
        expected.extend_from_slice(&NONCE);
        expected.extend_from_slice(&501_u32.to_be_bytes());
        assert_eq!(signed_message(&NONCE, 501), expected);
        assert_ne!(signed_message(&NONCE, 502), expected);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_without_the_policy_file_is_refused() {
        static FLAG: AtomicBool = AtomicBool::new(false);
        let missing = std::env::temp_dir().join(format!(
            "owner-proof-no-policy-{}.policy",
            std::process::id()
        ));
        assert!(!missing.exists());
        let pid = std::process::id();
        let refused = prove_within(&FLAG, PROOF_WAIT, move || {
            os::ask_with(Subject::Client { pid }, &missing)
        });
        assert_eq!(refused.unwrap_err(), Refusal::Unavailable);
        assert_eq!(
            Refusal::Unavailable.code(),
            "plugin_owner_proof_unavailable"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_cannot_prove_for_the_engine() {
        assert_eq!(os::ask(Subject::Engine), Answer::Unavailable);
        let (start, uid) = os::process(std::process::id()).expect("this process reads");
        assert!(start > 0);
        assert_eq!(
            uid,
            std::os::unix::fs::MetadataExt::uid(&std::fs::metadata("/proc/self").unwrap())
        );
    }
}
