use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};
use subtle::ConstantTimeEq;

/// The longest a challenge waits for the owner to answer the prompt in the client.
pub const PROOF_WAIT: Duration = Duration::from_secs(120);

/// What the prompt says the proof is for, after the app's name.
pub const REASON: &str = "turn on Advanced features, which let added plugins run code";

/// The length of the engine's single-use challenge.
pub const NONCE_BYTES: usize = 32;

/// The version and purpose every signed answer starts with, so a signature made for
/// anything else never passes here.
const PURPOSE: &[u8] = b"crazyagent-advanced-v1";

/// The client process asking: its user, its pid and the pid's start, which differs for a
/// later process that reuses the pid. The start is the process start time on Linux and
/// Windows, and the audit token's pid version on macOS.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Peer {
    uid: u32,
    pid: u32,
    start: u64,
}

impl Peer {
    /// A peer read from the operating system. Inputs: the uid, pid and start. Output: the
    /// peer.
    pub fn new(uid: u32, pid: u32, start: u64) -> Self {
        Self { uid, pid, start }
    }
}

/// The engine's single-use challenge: the nonce the answer must carry and when it lapses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Challenge {
    pub nonce: [u8; NONCE_BYTES],
    pub expires: Instant,
}

/// That the device owner answered the system's own owner check for this engine's challenge
/// just now. Only [`verify`] builds one, so a request that carries it has passed.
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
/// this computer cannot ask, another proof is still out, or the client is not the signed
/// release app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    Refused,
    Timeout,
    Unavailable,
    Busy,
    UnsignedClient,
}

impl Refusal {
    /// The problem code the engine shows for this refusal. Output: the code.
    pub fn code(self) -> &'static str {
        match self {
            Self::Refused => "plugin_owner_proof_refused",
            Self::Timeout => "plugin_owner_proof_timeout",
            Self::Unavailable => "plugin_owner_proof_unavailable",
            Self::Busy => "plugin_owner_proof_busy",
            Self::UnsignedClient => "plugin_owner_proof_unsigned_client",
        }
    }
}

/// What a client sends back after its own prompt: a signature by the enrolled key on
/// macOS, the packed credentials the owner typed on Windows, or, on Linux, nothing, since
/// polkit asks the owner itself.
pub enum Response<'a> {
    Signature { key: &'a [u8], signature: &'a [u8] },
    Credentials(&'a mut [u8]),
    Polkit,
}

/// What the system's check answered. Only polkit on Linux can time out, and macOS never
/// reports its check unavailable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
enum Answer {
    Yes,
    No,
    Unavailable,
    Timeout,
}

/// The one proof slot: free, a challenge out, or an answer being checked.
#[derive(Debug)]
enum Slot {
    Idle,
    Out {
        peer: Peer,
        nonce: [u8; NONCE_BYTES],
        expires: Instant,
    },
    Checking,
}

/// The engine's proof slot. One challenge at a time; an answer takes its nonce once.
#[derive(Debug)]
struct Flights(Mutex<Slot>);

impl Default for Flights {
    fn default() -> Self {
        Self::new()
    }
}

impl Flights {
    const fn new() -> Self {
        Self(Mutex::new(Slot::Idle))
    }

    fn slot(&self) -> MutexGuard<'_, Slot> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Hands out a challenge unless one is still out or being checked; an expired one is
    /// replaced. Inputs: the peer, the nonce and now. Output: the challenge, or busy.
    fn open(
        &self,
        peer: Peer,
        nonce: [u8; NONCE_BYTES],
        now: Instant,
    ) -> Result<Challenge, Refusal> {
        let mut slot = self.slot();
        let free = match &*slot {
            Slot::Idle => true,
            Slot::Out { expires, .. } => now >= *expires,
            Slot::Checking => false,
        };
        if !free {
            return Err(Refusal::Busy);
        }
        let expires = now + PROOF_WAIT;
        *slot = Slot::Out {
            peer,
            nonce,
            expires,
        };
        Ok(Challenge { nonce, expires })
    }

    /// Whether the slot holds this peer's challenge with this nonce, compared in constant
    /// time. Inputs: the slot, the peer and the nonce. Output: the answer.
    fn holds(slot: &Slot, peer: Peer, nonce: &[u8; NONCE_BYTES]) -> bool {
        match slot {
            Slot::Out {
                peer: asked,
                nonce: out,
                ..
            } => *asked == peer && bool::from(out.ct_eq(nonce)),
            Slot::Idle | Slot::Checking => false,
        }
    }

    /// Takes the challenge for an answer: only the peer it was given to, with its nonce,
    /// once. A live one moves the slot to checking; an expired one frees it. A wrong peer
    /// or nonce leaves the slot as it was. Inputs: the peer, the nonce and now. Output: Ok,
    /// refused, or timeout for an expired challenge.
    fn close(&self, peer: Peer, nonce: &[u8; NONCE_BYTES], now: Instant) -> Result<(), Refusal> {
        let mut slot = self.slot();
        if !Self::holds(&slot, peer, nonce) {
            return Err(Refusal::Refused);
        }
        let Slot::Out { expires, .. } = *slot else {
            unreachable!("a held challenge is out");
        };
        if now >= expires {
            *slot = Slot::Idle;
            return Err(Refusal::Timeout);
        }
        *slot = Slot::Checking;
        Ok(())
    }

    /// Withdraws the peer's challenge when the owner cancelled the prompt. Inputs: the peer
    /// and the nonce. Output: Ok, or refused when the slot holds no such challenge.
    fn cancel(&self, peer: Peer, nonce: &[u8; NONCE_BYTES]) -> Result<(), Refusal> {
        let mut slot = self.slot();
        if !Self::holds(&slot, peer, nonce) {
            return Err(Refusal::Refused);
        }
        *slot = Slot::Idle;
        Ok(())
    }

    /// Frees the slot once an answer's check returned.
    fn checked(&self) {
        let mut slot = self.slot();
        assert!(
            matches!(*slot, Slot::Checking),
            "only a check in flight ends"
        );
        *slot = Slot::Idle;
    }
}

/// The engine's one proof slot.
static FLIGHTS: Flights = Flights::new();

/// Frees the slot when the check it guards returns, whatever it answered.
struct Checking(&'static Flights);

impl Drop for Checking {
    fn drop(&mut self) {
        self.0.checked();
    }
}

/// The bytes a client's enrolled key signs: the version and purpose, the nonce, and the
/// owner's uid as 4 big-endian bytes. Inputs: the nonce and the uid. Output: the message.
pub fn signed_message(nonce: &[u8; NONCE_BYTES], uid: u32) -> Vec<u8> {
    let mut message = Vec::with_capacity(PURPOSE.len() + NONCE_BYTES + 4);
    message.extend_from_slice(PURPOSE);
    message.extend_from_slice(nonce);
    message.extend_from_slice(&uid.to_be_bytes());
    assert_eq!(message.len(), PURPOSE.len() + NONCE_BYTES + 4);
    message
}

/// Gives a client the engine's challenge for turning Advanced on: a fresh random nonce
/// bound to that client, valid for [`PROOF_WAIT`]. Input: the client. Output: the
/// challenge, busy while another is out, or unavailable without randomness.
pub fn challenge(peer: Peer) -> Result<Challenge, Refusal> {
    let mut nonce = [0u8; NONCE_BYTES];
    getrandom::fill(&mut nonce).map_err(|_| Refusal::Unavailable)?;
    FLIGHTS.open(peer, nonce, Instant::now())
}

/// Withdraws a client's challenge after the owner cancelled the prompt, freeing the slot.
/// Inputs: the client and the nonce. Output: Ok, or refused for no such challenge.
pub fn cancel(peer: Peer, nonce: &[u8; NONCE_BYTES]) -> Result<(), Refusal> {
    FLIGHTS.cancel(peer, nonce)
}

/// Checks a client's answer to its own challenge and makes the proof only when the system
/// says the owner passed: the enrolled key's signature on macOS, a logon with the typed
/// password on Windows, polkit for the client's session on Linux. The nonce is spent first,
/// so an answer counts once. Inputs: the client, the nonce and the response. Output: the
/// proof, or why there is none.
pub fn verify(
    peer: Peer,
    nonce: &[u8; NONCE_BYTES],
    response: Response<'_>,
) -> Result<Proof, Refusal> {
    if let Err(refusal) = FLIGHTS.close(peer, nonce, Instant::now()) {
        os::discard(response);
        return Err(refusal);
    }
    let _checking = Checking(&FLIGHTS);
    match os::check(peer, nonce, response) {
        Answer::Yes => Ok(Proof(())),
        Answer::No => Err(Refusal::Refused),
        Answer::Timeout => Err(Refusal::Timeout),
        Answer::Unavailable => Err(Refusal::Unavailable),
    }
}

/// A Linux process's start time in clock ticks, which the proof slot binds a client to.
/// Input: the pid. Output: the start, none when the process is gone.
#[cfg(target_os = "linux")]
pub fn process_start(pid: u32) -> Option<u64> {
    os::process(pid).map(|(start, _)| start)
}

#[cfg(target_os = "linux")]
mod os {
    use super::{Answer, NONCE_BYTES, PROOF_WAIT, Peer, Response};
    use std::os::unix::fs::MetadataExt;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    /// The polkit action the system package installs; without it nothing can prove.
    pub(super) const POLICY: &str = "/usr/share/polkit-1/actions/dev.crazyagent.advanced.policy";
    const PKCHECK: &str = "/usr/bin/pkcheck";
    const ACTION: &str = "dev.crazyagent.advanced";
    const POLL: Duration = Duration::from_millis(100);

    /// Asks polkit for a polkit answer; any other response is not one Linux takes. Inputs:
    /// the client, the nonce and the response. Output: the answer.
    pub(super) fn check(peer: Peer, _: &[u8; NONCE_BYTES], response: Response<'_>) -> Answer {
        match response {
            Response::Polkit => ask_with(peer, std::path::Path::new(POLICY)),
            other => {
                discard(other);
                Answer::No
            }
        }
    }

    /// Zeroes any credential bytes a refused response carried. Input: the response.
    pub(super) fn discard(response: Response<'_>) {
        if let Response::Credentials(bytes) = response {
            zeroize::Zeroize::zeroize(bytes);
        }
    }

    /// Asks polkit whether the client's session may take the Advanced action, letting
    /// polkit's agent prompt in that session, with the action's policy file at `policy`.
    /// The client must still be the same process, of the engine's own user. Inputs: the
    /// client and the policy path. Output: the answer.
    pub(super) fn ask_with(peer: Peer, policy: &std::path::Path) -> Answer {
        if !policy.is_file() {
            return Answer::Unavailable;
        }
        let Some((start, uid)) = process(peer.pid) else {
            return Answer::No;
        };
        if start != peer.start || uid != peer.uid {
            return Answer::No;
        }
        let Ok(own) = std::fs::metadata("/proc/self").map(|metadata| metadata.uid()) else {
            return Answer::Unavailable;
        };
        if uid != own {
            return Answer::No;
        }
        let spawned = Command::new(PKCHECK)
            .env_clear()
            .args(["--action-id", ACTION, "--process"])
            .arg(format!("{},{start},{uid}", peer.pid))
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
    use super::{Answer, NONCE_BYTES, Peer, Response, signed_message};

    /// Checks the signature over this challenge for this user by the enrolled key; any
    /// other response is not one macOS takes. Inputs: the client, the nonce and the
    /// response. Output: the answer.
    pub(super) fn check(peer: Peer, nonce: &[u8; NONCE_BYTES], response: Response<'_>) -> Answer {
        match response {
            Response::Signature { key, signature } => {
                let message = signed_message(nonce, peer.uid);
                if crazyagent_macos_fs::owner_key::verify(key, &message, signature) {
                    Answer::Yes
                } else {
                    Answer::No
                }
            }
            other => {
                discard(other);
                Answer::No
            }
        }
    }

    /// Zeroes any credential bytes a refused response carried. Input: the response.
    pub(super) fn discard(response: Response<'_>) {
        if let Response::Credentials(bytes) = response {
            zeroize::Zeroize::zeroize(bytes);
        }
    }
}

#[cfg(target_os = "windows")]
mod os {
    use super::{Answer, NONCE_BYTES, Peer, Response};
    use crazyagent_win_sandbox::OwnerCheck;

    /// Logs the typed account on and passes only for the engine's own user; any other
    /// response is not one Windows takes. Inputs: the client, the nonce and the response.
    /// Output: the answer.
    pub(super) fn check(_: Peer, _: &[u8; NONCE_BYTES], response: Response<'_>) -> Answer {
        match response {
            Response::Credentials(packed) => match crazyagent_win_sandbox::check_packed(packed) {
                OwnerCheck::Passed => Answer::Yes,
                OwnerCheck::Failed => Answer::No,
                OwnerCheck::Unavailable => Answer::Unavailable,
            },
            Response::Signature { .. } | Response::Polkit => Answer::No,
        }
    }

    /// Zeroes any credential bytes a refused response carried. Input: the response.
    pub(super) fn discard(response: Response<'_>) {
        if let Response::Credentials(bytes) = response {
            zeroize::Zeroize::zeroize(bytes);
        }
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
mod os {
    use super::{Answer, NONCE_BYTES, Peer, Response};

    /// No owner check on this system. Output: unavailable.
    pub(super) fn check(_: Peer, _: &[u8; NONCE_BYTES], response: Response<'_>) -> Answer {
        discard(response);
        Answer::Unavailable
    }

    /// Zeroes any credential bytes a refused response carried. Input: the response.
    pub(super) fn discard(response: Response<'_>) {
        if let Response::Credentials(bytes) = response {
            zeroize::Zeroize::zeroize(bytes);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_refusal_has_its_code() {
        let codes: Vec<&str> = [
            Refusal::Refused,
            Refusal::Timeout,
            Refusal::Unavailable,
            Refusal::Busy,
            Refusal::UnsignedClient,
            Refusal::Backoff,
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
                "plugin_owner_proof_unsigned_client",
                "plugin_owner_proof_backoff"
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

    /// Answers one challenge with a password whose check gave `answer`. Inputs: the slot,
    /// the answer and when the check returned.
    fn answered(flights: &Flights, answer: Option<Answer>, password: bool, now: Instant) {
        flights.open(owner(), NONCE, now).unwrap();
        flights.close(owner(), &NONCE, now).unwrap();
        flights.checked(answer, password, now);
    }

    #[test]
    fn the_backoff_waits_from_the_third_wrong_password_doubling_to_a_cap() {
        let cases = [
            (0, None),
            (1, None),
            (2, None),
            (3, Some(30)),
            (4, Some(60)),
            (5, Some(120)),
            (7, Some(480)),
            (8, Some(900)),
            (40, Some(900)),
            (u32::MAX, Some(900)),
        ];
        for (failures, secs) in cases {
            assert_eq!(
                backoff_after(failures),
                secs.map(Duration::from_secs),
                "{failures}"
            );
        }
    }

    #[test]
    fn two_wrong_passwords_do_not_wait() {
        let flights = Flights::default();
        let now = Instant::now();
        answered(&flights, Some(Answer::No), true, now);
        answered(&flights, Some(Answer::No), true, now);
        assert!(flights.open(owner(), NONCE, now).is_ok());
    }

    #[test]
    fn a_wait_refuses_a_new_challenge_with_backoff() {
        let flights = Flights::default();
        let now = Instant::now();
        for _ in 0..3 {
            answered(&flights, Some(Answer::No), true, now);
        }
        assert_eq!(
            flights.open(owner(), NONCE, now).unwrap_err(),
            Refusal::Backoff
        );
        assert_eq!(
            flights
                .open(owner(), NONCE, now + Duration::from_secs(29))
                .unwrap_err(),
            Refusal::Backoff
        );
        assert!(
            flights
                .open(owner(), NONCE, now + Duration::from_secs(30))
                .is_ok()
        );
    }

    #[test]
    fn each_further_wrong_password_doubles_the_wait() {
        let flights = Flights::default();
        let now = Instant::now();
        for _ in 0..3 {
            answered(&flights, Some(Answer::No), true, now);
        }
        let after = now + Duration::from_secs(30);
        answered(&flights, Some(Answer::No), true, after);
        assert_eq!(
            flights
                .open(owner(), NONCE, after + Duration::from_secs(59))
                .unwrap_err(),
            Refusal::Backoff
        );
        assert!(
            flights
                .open(owner(), NONCE, after + Duration::from_secs(60))
                .is_ok()
        );
    }

    #[test]
    fn success_resets_the_count() {
        let flights = Flights::default();
        let now = Instant::now();
        answered(&flights, Some(Answer::No), true, now);
        answered(&flights, Some(Answer::No), true, now);
        answered(&flights, Some(Answer::Yes), true, now);
        answered(&flights, Some(Answer::No), true, now);
        answered(&flights, Some(Answer::No), true, now);
        assert!(flights.open(owner(), NONCE, now).is_ok());
    }

    #[test]
    fn a_timeout_does_not_count_toward_backoff() {
        let flights = Flights::default();
        let now = Instant::now();
        for answer in [
            Some(Answer::Timeout),
            Some(Answer::Unavailable),
            None,
            Some(Answer::Timeout),
            Some(Answer::Unavailable),
            None,
        ] {
            answered(&flights, answer, true, now);
        }
        assert!(
            flights.open(owner(), NONCE, now).is_ok(),
            "only a wrong password counts; a timeout, an unavailable check or a panic does not"
        );
    }

    #[test]
    fn a_polkit_refusal_does_not_count_toward_backoff() {
        let flights = Flights::default();
        let now = Instant::now();
        for _ in 0..5 {
            answered(&flights, Some(Answer::No), false, now);
        }
        assert!(flights.open(owner(), NONCE, now).is_ok());
    }

    #[cfg(target_os = "linux")]
    fn own_peer() -> Peer {
        let (start, uid) = os::process(std::process::id()).expect("this process reads");
        Peer::new(uid, std::process::id(), start)
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_without_the_policy_file_is_refused() {
        let missing = std::env::temp_dir().join(format!(
            "owner-proof-no-policy-{}.policy",
            std::process::id()
        ));
        assert!(!missing.exists());
        assert_eq!(os::ask_with(own_peer(), &missing), Answer::Unavailable);
        assert_eq!(
            Refusal::Unavailable.code(),
            "plugin_owner_proof_unavailable"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_refuses_a_peer_whose_process_start_changed() {
        let peer = own_peer();
        let reused = Peer::new(peer.uid, peer.pid, peer.start + 1);
        let policy =
            std::env::temp_dir().join(format!("owner-proof-policy-{}.policy", std::process::id()));
        std::fs::write(&policy, b"").unwrap();
        let answer = os::ask_with(reused, &policy);
        std::fs::remove_file(&policy).unwrap();
        assert_eq!(answer, Answer::No);
    }
}
