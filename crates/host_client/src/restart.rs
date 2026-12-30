//! Starting a client's host again, after stopping the one that runs or after it ended.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use bus_gateway::listener;
use serde_json::Value;

use crate::block_on;
use crate::host_version::{self, LOOK, WAIT};
use crate::sidecar::{Link, Sidecar};

#[cfg(test)]
#[path = "restart_tests.rs"]
mod tests;

/// The host could not confirm that what its agents started has ended. A second stop finishes.
const UNCONFIRMED: &str = "agents_stop_unconfirmed";
/// The host's capability file cannot be read, so nothing can prove who asks.
const UNREADABLE: &str = "engine_key_unreadable";
/// The host still serves and does not answer a stop.
const UNANSWERED: &str = "engine_not_answering";
/// The host answered a stop too late to act on it, so it is asked again.
const LAPSED: &str = "host_stop_lapsed";
const UNNAMED: &str = "engine_stop_refused";
/// The started host ended before it served.
const DIED: &str = "host_ended_at_start";
/// Another process holds the host's place, serves nothing and never said it stops.
const HELD: &str = "Another background service holds the engine's place and does not answer. \
    End that process or restart the computer, then start the engine.";
const CODE_BYTES_MAX: usize = 64;

/// Stops asked of a host that cannot confirm its work has ended.
const STOPS_MAX: u32 = 4;
const STEP: Duration = Duration::from_millis(250);
/// How long a host that said it stops may still answer before it is asked again.
const ASK_AGAIN: Duration = Duration::from_secs(5);
/// How long the old host may take before the client says so.
const SLOW: Duration = Duration::from_secs(20);
/// How long a host that serves on may leave a stop unanswered.
const UNANSWERED_MAX: Duration = Duration::from_secs(60);
/// How long starts may fail before the client says that no host runs.
const FAILING_MAX: Duration = Duration::from_secs(20);

/// How a restart ended.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome<H> {
    /// Another host serves.
    Serving(H),
    /// The old host serves on. Holds the code of why it did not stop.
    Kept(String),
    /// No host serves. Holds why none started.
    Down(String),
}

/// What a stop asked of the old host came to.
#[derive(Clone, Debug)]
enum Asked {
    Stopping,
    Refused(String),
    Unanswered,
    /// The request could not be made.
    Unsent,
}

/// What a look at the endpoint finds.
#[derive(Clone, Copy, Debug)]
enum Seen {
    Gone,
    /// A host answers, with its process where it names one.
    Answers(Option<u64>),
    Mute,
}

/// What one start came to.
#[derive(Debug)]
enum Started<H> {
    /// The started host serves.
    Here(H),
    /// Another process holds the host's place, the old host until it has left.
    Elsewhere(H),
    Failed(String),
}

/// What a restart does to the world, so its order is tried without a host.
trait World {
    type Host;
    fn ask(&mut self) -> Asked;
    fn look(&mut self) -> Seen;
    fn start(&mut self) -> Started<Self::Host>;
    fn rest(&mut self, step: Duration);
    /// The time since the restart began.
    fn spent(&self) -> Duration;
    /// Tells that the old host takes long to leave.
    fn slow(&mut self);
}

/// Stops the old host and starts another once its place is free, so there are never two. It
/// waits for a host that said it stops for as long as that host lives. A holder of the place
/// that never said so and does not answer for [`UNANSWERED_MAX`] ends the restart as down.
fn run<W: World>(world: &mut W) -> Outcome<W::Host> {
    let mut old: Option<Option<u64>> = None;
    let mut left = false;
    let mut told = false;
    let mut asked_at: Option<Duration> = None;
    let mut unanswered_since: Option<Duration> = None;
    let mut failing_since: Option<Duration> = None;
    let mut held_since: Option<Duration> = None;
    let mut stopping = false;
    let mut refusals = 0;
    loop {
        let seen = world.look();
        let now = world.spent();
        if !told && now >= SLOW && failing_since.is_none() && (stopping || !left) {
            told = true;
            world.slow();
        }
        let failed = match seen {
            Seen::Gone => {
                left = true;
                match world.start() {
                    Started::Failed(why) => Some(why),
                    Started::Here(host) => match world.look() {
                        Seen::Answers(_) => return Outcome::Serving(host),
                        Seen::Gone | Seen::Mute => Some(DIED.to_owned()),
                    },
                    Started::Elsewhere(host) => match world.look() {
                        Seen::Answers(running) if running.is_none() || old != Some(running) => {
                            return Outcome::Serving(host);
                        }
                        Seen::Answers(_) => {
                            left = false;
                            None
                        }
                        Seen::Gone | Seen::Mute => None,
                    },
                }
            }
            Seen::Answers(running) if !left && *old.get_or_insert(running) == running => None,
            Seen::Answers(_) => match world.start() {
                Started::Here(host) | Started::Elsewhere(host) => return Outcome::Serving(host),
                Started::Failed(why) => Some(why),
            },
            Seen::Mute => None,
        };
        if !left {
            held_since = None;
        } else if !stopping && failed.is_none() {
            let since = *held_since.get_or_insert(now);
            if now.saturating_sub(since) >= UNANSWERED_MAX {
                return Outcome::Down(HELD.to_owned());
            }
        }
        if let Some(why) = failed {
            let since = *failing_since.get_or_insert(now);
            if now.saturating_sub(since) >= FAILING_MAX {
                return Outcome::Down(why);
            }
        } else if !left && asked_at.is_none_or(|at| now.saturating_sub(at) >= ASK_AGAIN) {
            asked_at = Some(now);
            match world.ask() {
                Asked::Stopping => stopping = true,
                Asked::Refused(code) => {
                    refusals += 1;
                    if code != UNCONFIRMED || refusals >= STOPS_MAX {
                        return Outcome::Kept(code);
                    }
                    asked_at = Some(now.saturating_sub(ASK_AGAIN));
                }
                Asked::Unsent => return Outcome::Kept(UNREADABLE.to_owned()),
                Asked::Unanswered if stopping => {}
                Asked::Unanswered => {
                    let since = *unanswered_since.get_or_insert(now);
                    if now.saturating_sub(since) >= UNANSWERED_MAX {
                        return Outcome::Kept(UNANSWERED.to_owned());
                    }
                }
            }
        }
        world.rest(STEP);
    }
}

/// The running hosts of one client, reached over their endpoint.
struct Hosts<'a, S, T> {
    endpoint: &'a Path,
    slot: u8,
    start: S,
    slow: T,
    began: Instant,
}

fn seen(endpoint: &Path) -> Seen {
    match block_on(listener::exchange(endpoint, LOOK, WAIT)) {
        Ok(reply) => {
            let reply: Value = serde_json::from_slice(&reply).unwrap_or_default();
            Seen::Answers(reply["pid"].as_u64())
        }
        Err(error) if host_version::is_gone(&error) => Seen::Gone,
        Err(_) => Seen::Mute,
    }
}

/// The host's answer to a stop. Input: its reply. Output: that it stops, that the stop came to
/// nothing in time, or a refusal whose code is one word of the host's.
fn answer(reply: &[u8]) -> Asked {
    let reply: Value = serde_json::from_slice(reply).unwrap_or_default();
    if reply["stopping"] == true {
        return Asked::Stopping;
    }
    let word = |code: &&str| {
        (1..=CODE_BYTES_MAX).contains(&code.len())
            && code
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte == b'_')
    };
    let code = reply["refused"].as_str().filter(word).unwrap_or(UNNAMED);
    if code == LAPSED {
        return Asked::Unanswered;
    }
    Asked::Refused(code.to_owned())
}

impl<S, T> World for Hosts<'_, S, T>
where
    S: Fn() -> (Option<Sidecar>, Link),
    T: FnMut(),
{
    type Host = (Option<Sidecar>, PathBuf);

    fn ask(&mut self) -> Asked {
        let Some(body) = host_version::stop_body(self.endpoint, self.slot, true) else {
            return Asked::Unsent;
        };
        let reply = block_on(listener::exchange(self.endpoint, body.as_bytes(), WAIT));
        reply.map_or(Asked::Unanswered, |reply| answer(&reply))
    }

    fn look(&mut self) -> Seen {
        seen(self.endpoint)
    }

    fn start(&mut self) -> Started<Self::Host> {
        match (self.start)() {
            (Some(sidecar), Link::Serving(endpoint)) if sidecar.is_ours() => {
                Started::Here((Some(sidecar), endpoint))
            }
            (sidecar, Link::Serving(endpoint)) => Started::Elsewhere((sidecar, endpoint)),
            (_, Link::Failed(why)) => Started::Failed(why),
        }
    }

    fn rest(&mut self, step: Duration) {
        std::thread::sleep(step);
    }

    fn spent(&self) -> Duration {
        self.began.elapsed()
    }

    fn slow(&mut self) {
        (self.slow)();
    }
}

/// Stops the client's host, its running work with it, and starts this client's own once the
/// old one has left.
///
/// Inputs: the endpoint, the client's owner slot, how to start this client's host and what to
/// do once the old host takes long to leave. Output: the host now in use, or why the old one
/// serves on, or why none runs.
///
/// # Panics
///
/// When called from inside a runtime.
pub fn restart(
    endpoint: &Path,
    slot: u8,
    start: impl Fn() -> (Option<Sidecar>, Link),
    slow: impl FnMut(),
) -> Outcome<(Option<Sidecar>, PathBuf)> {
    run(&mut Hosts {
        endpoint,
        slot,
        start,
        slow,
        began: Instant::now(),
    })
}

/// Starts this client's host when none serves, again while an old one is still leaving, and
/// stops nothing. Input: how to start it. Output: the last start's sidecar and link.
///
/// # Panics
///
/// When called from inside a runtime.
pub fn start_again(start: impl Fn() -> (Option<Sidecar>, Link)) -> (Option<Sidecar>, Link) {
    let began = Instant::now();
    loop {
        let (sidecar, link) = start();
        let ready = match &link {
            Link::Serving(endpoint) => matches!(seen(endpoint), Seen::Answers(_)),
            Link::Failed(_) => false,
        };
        if ready || began.elapsed() >= FAILING_MAX {
            return (sidecar, link);
        }
        std::thread::sleep(STEP);
    }
}
