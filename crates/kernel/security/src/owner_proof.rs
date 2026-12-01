use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};
use subtle::ConstantTimeEq;

/// The longest a challenge waits for the owner to answer the prompt in the client.
pub const PROOF_WAIT: Duration = Duration::from_secs(120);

/// What the prompt says the proof is for, after the app's name.
pub const REASON: &str = "turn on Advanced features, which let added plugins run code";

/// The length of the engine's single-use challenge.
pub const NONCE_BYTES: usize = 32;

/// Wrong passwords answered before the engine makes the owner wait.
const FREE_FAILURES: u32 = 2;

/// The first wait, after the third wrong password; each further one doubles it.
const BACKOFF_FIRST: Duration = Duration::from_secs(30);

/// The longest wait between password answers.
const BACKOFF_CAP: Duration = Duration::from_secs(15 * 60);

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
/// this computer cannot ask, another proof is still out, the client is not the signed
/// release app, or too many wrong passwords came in a row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    Refused,
    Timeout,
    Unavailable,
    Busy,
    UnsignedClient,
    Backoff,
    AccountRefused,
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
            Self::Backoff => "plugin_owner_proof_backoff",
            Self::AccountRefused => "plugin_owner_proof_account_refused",
        }
    }
}

/// What a client sends back after its own prompt: the password the owner typed on macOS,
/// the packed credentials the owner typed on Windows, or, on Linux, nothing, since polkit
/// asks the owner itself.
pub enum Response<'a> {
    Credentials(&'a mut [u8]),
    Polkit,
}

/// What the system's check answered. Only polkit on Linux can time out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
enum Answer {
    Yes,
    No,
    #[cfg_attr(not(windows), allow(dead_code))]
    AccountRefused,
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

/// The slot and the run of wrong passwords: how many came in a row and until when the
/// engine refuses a new challenge.
#[derive(Debug)]
struct State {
    slot: Slot,
    failures: u32,
    wait_until: Option<Instant>,
}

/// The engine's proof slot. One challenge at a time; an answer takes its nonce once; after
/// [`FREE_FAILURES`] wrong passwords in a row each further one makes the owner wait.
#[derive(Debug)]
struct Flights(Mutex<State>);

impl Default for Flights {
    fn default() -> Self {
        Self::new()
    }
}

impl Flights {
    const fn new() -> Self {
        Self(Mutex::new(State {
            slot: Slot::Idle,
            failures: 0,
            wait_until: None,
        }))
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Hands out a challenge unless the owner must wait after wrong passwords, or one is
    /// still out or being checked; an expired one is replaced. Inputs: the peer, the nonce
    /// and now. Output: the challenge, backoff or busy.
    fn open(
        &self,
        peer: Peer,
        nonce: [u8; NONCE_BYTES],
        now: Instant,
    ) -> Result<Challenge, Refusal> {
        let mut state = self.state();
        if state.wait_until.is_some_and(|until| now < until) {
            return Err(Refusal::Backoff);
        }
        let free = match &state.slot {
            Slot::Idle => true,
            Slot::Out { expires, .. } => now >= *expires,
            Slot::Checking => false,
        };
        if !free {
            return Err(Refusal::Busy);
        }
        let expires = now + PROOF_WAIT;
        state.slot = Slot::Out {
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
        let mut state = self.state();
        if !Self::holds(&state.slot, peer, nonce) {
            return Err(Refusal::Refused);
        }
        let Slot::Out { expires, .. } = state.slot else {
            unreachable!("a held challenge is out");
        };
        if now >= expires {
            state.slot = Slot::Idle;
            return Err(Refusal::Timeout);
        }
        state.slot = Slot::Checking;
        Ok(())
    }

    /// Withdraws the peer's challenge when the owner cancelled the prompt. Inputs: the peer
    /// and the nonce. Output: Ok, or refused when the slot holds no such challenge.
    fn cancel(&self, peer: Peer, nonce: &[u8; NONCE_BYTES]) -> Result<(), Refusal> {
        let mut state = self.state();
        if !Self::holds(&state.slot, peer, nonce) {
            return Err(Refusal::Refused);
        }
        state.slot = Slot::Idle;
        Ok(())
    }

    /// Frees the slot once an answer's check returned and counts the outcome: a wrong
    /// password or an account refused adds to the run and may start a wait, a pass ends
    /// the run, and a timeout, an unavailable check, a panic or any polkit answer leave it
    /// as it was. Inputs: the answer, none after a panic, whether a password was checked,
    /// and now.
    fn checked(&self, answer: Option<Answer>, password: bool, now: Instant) {
        let mut state = self.state();
        assert!(
            matches!(state.slot, Slot::Checking),
            "only a check in flight ends"
        );
        state.slot = Slot::Idle;
        match answer {
            Some(Answer::Yes) => {
                state.failures = 0;
                state.wait_until = None;
            }
            Some(Answer::No | Answer::AccountRefused) if password => {
                state.failures = state.failures.saturating_add(1);
                state.wait_until = backoff_after(state.failures).map(|wait| now + wait);
            }
            Some(Answer::No | Answer::AccountRefused | Answer::Timeout | Answer::Unavailable)
            | None => {}
        }
    }
}

/// The engine's one proof slot.
static FLIGHTS: Flights = Flights::new();

/// Frees the slot when the check it guards returns, whatever it answered, and counts the
/// answer it was given; a check that panicked leaves none.
struct Checking {
    flights: &'static Flights,
    password: bool,
    answer: Option<Answer>,
}

impl Drop for Checking {
    fn drop(&mut self) {
        self.flights
            .checked(self.answer, self.password, Instant::now());
    }
}

/// How long the owner waits before a new challenge after a run of wrong passwords: none
/// for the first [`FREE_FAILURES`], then [`BACKOFF_FIRST`] doubling per further one, at
/// most [`BACKOFF_CAP`]. Input: the wrong passwords in a row. Output: the wait, if any.
pub fn backoff_after(failures: u32) -> Option<Duration> {
    let doublings = failures.checked_sub(FREE_FAILURES + 1)?;
    let factor = 1u32.checked_shl(doublings).unwrap_or(u32::MAX);
    let wait = BACKOFF_FIRST
        .checked_mul(factor)
        .map_or(BACKOFF_CAP, |wait| wait.min(BACKOFF_CAP));
    assert!(wait >= BACKOFF_FIRST && wait <= BACKOFF_CAP);
    Some(wait)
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
/// says the owner passed: the typed password of the engine's own user, checked with
/// OpenDirectory on macOS, a logon with the typed password on Windows, polkit for the
/// client's session on Linux. The nonce is spent first, so an answer counts once; a wrong
/// password counts toward the backoff. Inputs: the client, the nonce and the response.
/// Output: the proof, or why not.
pub fn verify(
    peer: Peer,
    nonce: &[u8; NONCE_BYTES],
    response: Response<'_>,
) -> Result<Proof, Refusal> {
    if let Err(refusal) = FLIGHTS.close(peer, nonce, Instant::now()) {
        os::discard(response);
        return Err(refusal);
    }
    let mut checking = Checking {
        flights: &FLIGHTS,
        password: matches!(response, Response::Credentials(_)),
        answer: None,
    };
    let answer = os::check(peer, nonce, response);
    checking.answer = Some(answer);
    drop(checking);
    match answer {
        Answer::Yes => Ok(Proof(())),
        Answer::No => Err(Refusal::Refused),
        Answer::AccountRefused => Err(Refusal::AccountRefused),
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
    use super::{Answer, NONCE_BYTES, Peer, Response};
    use crazyagent_macos_fs::od_password::{self, OdAnswer};

    /// Checks the typed password of the engine's own user with OpenDirectory, only for a
    /// client of that user; the password is zeroed whatever the answer. Any other response
    /// is not one macOS takes. Inputs: the client, the nonce and the response. Output: the
    /// answer.
    pub(super) fn check(peer: Peer, _: &[u8; NONCE_BYTES], response: Response<'_>) -> Answer {
        match response {
            Response::Credentials(password) => {
                let answer = od_password::verify_own(peer.uid, password);
                zeroize::Zeroize::zeroize(password);
                match answer {
                    OdAnswer::Yes => Answer::Yes,
                    OdAnswer::No | OdAnswer::NotOwner => Answer::No,
                    OdAnswer::Unavailable => Answer::Unavailable,
                }
            }
            Response::Polkit => Answer::No,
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
                OwnerCheck::AccountRefused => Answer::AccountRefused,
                OwnerCheck::Unavailable => Answer::Unavailable,
            },
            Response::Polkit => Answer::No,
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
            Refusal::AccountRefused,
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
                "plugin_owner_proof_backoff",
                "plugin_owner_proof_account_refused"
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
    fn an_account_that_cannot_sign_in_counts_toward_backoff() {
        let flights = Flights::default();
        let now = Instant::now();
        for _ in 0..3 {
            answered(&flights, Some(Answer::AccountRefused), true, now);
        }
        assert_eq!(
            flights.open(owner(), NONCE, now).unwrap_err(),
            Refusal::Backoff
        );
    }

    #[test]
    fn wrong_passwords_and_refused_accounts_count_in_one_run() {
        let flights = Flights::default();
        let now = Instant::now();
        answered(&flights, Some(Answer::No), true, now);
        answered(&flights, Some(Answer::No), true, now);
        answered(&flights, Some(Answer::AccountRefused), true, now);
        assert_eq!(
            flights.open(owner(), NONCE, now).unwrap_err(),
            Refusal::Backoff
        );
    }

    #[test]
    fn success_after_a_refused_account_resets_the_count() {
        let flights = Flights::default();
        let now = Instant::now();
        answered(&flights, Some(Answer::AccountRefused), true, now);
        answered(&flights, Some(Answer::AccountRefused), true, now);
        answered(&flights, Some(Answer::Yes), true, now);
        answered(&flights, Some(Answer::AccountRefused), true, now);
        answered(&flights, Some(Answer::AccountRefused), true, now);
        assert!(flights.open(owner(), NONCE, now).is_ok());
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
