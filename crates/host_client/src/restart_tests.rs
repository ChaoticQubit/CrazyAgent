use super::*;

/// When each thing happens to a scripted host, in milliseconds since the restart began.
#[derive(Default)]
struct Script {
    /// What each stop is answered with, the last one again for every later stop.
    asked: Vec<Asked>,
    /// How long after a stop it agreed to the old host answers, and holds its place.
    answers_for: u64,
    lives_for: u64,
    /// What each start of the client's own host does before one serves.
    broken: usize,
    never_starts: bool,
}

struct Scripted {
    script: Script,
    now: u64,
    stopped_at: Option<u64>,
    old_ended: bool,
    own: Option<u64>,
    asks: usize,
    starts: usize,
    slow: Vec<u64>,
}

const OLD: u64 = 11;
const NEW: u64 = 22;

impl Scripted {
    fn new(script: Script) -> Self {
        Self {
            script,
            now: 0,
            stopped_at: None,
            old_ended: false,
            own: None,
            asks: 0,
            starts: 0,
            slow: Vec::new(),
        }
    }

    fn since_stop(&self) -> Option<u64> {
        self.stopped_at.map(|at| self.now - at)
    }

    fn old_holds_its_place(&self) -> bool {
        !self.old_ended
            && self
                .since_stop()
                .is_none_or(|ms| ms < self.script.lives_for)
    }

    fn old_answers(&self) -> bool {
        !self.old_ended
            && self
                .since_stop()
                .is_none_or(|ms| ms < self.script.answers_for)
    }
}

impl World for Scripted {
    type Host = u64;

    fn ask(&mut self) -> Asked {
        assert!(self.old_answers(), "a host that has gone is asked nothing");
        let at = self.asks.min(self.script.asked.len() - 1);
        self.asks += 1;
        let asked = self.script.asked[at].clone();
        if matches!(asked, Asked::Stopping) {
            self.stopped_at.get_or_insert(self.now);
        }
        asked
    }

    fn look(&mut self) -> Seen {
        match self.own {
            Some(own) => Seen::Answers(Some(own)),
            None if self.old_answers() => Seen::Answers(Some(OLD)),
            None => Seen::Gone,
        }
    }

    fn start(&mut self) -> Started<u64> {
        self.starts += 1;
        if self.old_holds_its_place() {
            return Started::Elsewhere(OLD);
        }
        if self.script.never_starts {
            return Started::Failed("host_spawn_failed".to_owned());
        }
        if self.script.broken > 0 {
            self.script.broken -= 1;
            return Started::Here(NEW);
        }
        assert_eq!(self.own.replace(NEW), None, "never two hosts");
        Started::Here(NEW)
    }

    fn rest(&mut self, step: Duration) {
        self.now += u64::try_from(step.as_millis()).unwrap();
        assert!(self.now < 3_600_000, "the restart never ends");
    }

    fn spent(&self) -> Duration {
        Duration::from_millis(self.now)
    }

    fn slow(&mut self) {
        self.slow.push(self.now);
    }
}

fn stopping(answers_for: u64, lives_for: u64) -> Script {
    Script {
        asked: vec![Asked::Stopping],
        answers_for,
        lives_for,
        ..Script::default()
    }
}

fn refused(code: &str) -> Asked {
    Asked::Refused(code.to_owned())
}

#[test]
fn the_next_host_starts_once_the_old_one_has_left_however_long_that_takes() {
    for (lives_for, slow) in [(200, vec![]), (15_000, vec![]), (600_000, vec![20_000])] {
        let mut world = Scripted::new(stopping(200, lives_for));
        assert_eq!(run(&mut world), Outcome::Serving(NEW));
        assert!(world.now >= lives_for, "{lives_for}");
        assert_eq!(world.slow, slow, "{lives_for}");
        assert_eq!(world.asks, 1, "{lives_for}");
    }
}

#[test]
fn a_host_that_refuses_the_stop_is_kept_and_the_code_is_told() {
    let mut world = Scripted::new(Script {
        asked: vec![refused("hello_refused")],
        ..Script::default()
    });
    assert_eq!(run(&mut world), Outcome::Kept("hello_refused".to_owned()));
    assert_eq!((world.asks, world.starts), (1, 0));
}

#[test]
fn a_host_that_could_not_confirm_every_end_is_asked_again_and_then_kept() {
    let mut world = Scripted::new(Script {
        asked: vec![refused(UNCONFIRMED), Asked::Stopping],
        answers_for: 200,
        lives_for: 200,
        ..Script::default()
    });
    assert_eq!(run(&mut world), Outcome::Serving(NEW));
    assert_eq!(world.asks, 2);
    let mut world = Scripted::new(Script {
        asked: vec![refused(UNCONFIRMED)],
        ..Script::default()
    });
    assert_eq!(run(&mut world), Outcome::Kept(UNCONFIRMED.to_owned()));
    assert_eq!((world.asks, world.starts), (4, 0));
}

#[test]
fn a_lost_answer_is_asked_for_again_and_a_host_that_never_answers_is_kept() {
    let mut world = Scripted::new(Script {
        asked: vec![Asked::Unanswered, Asked::Unanswered, Asked::Stopping],
        answers_for: 200,
        lives_for: 200,
        ..Script::default()
    });
    assert_eq!(run(&mut world), Outcome::Serving(NEW));
    assert_eq!(world.asks, 3);
    let mut world = Scripted::new(Script {
        asked: vec![Asked::Unanswered],
        ..Script::default()
    });
    assert_eq!(run(&mut world), Outcome::Kept(UNANSWERED.to_owned()));
    assert_eq!(world.slow, [20_000]);
    let mut world = Scripted::new(Script {
        asked: vec![Asked::Unsent],
        ..Script::default()
    });
    assert_eq!(run(&mut world), Outcome::Kept(UNREADABLE.to_owned()));
}

#[test]
fn a_host_that_dies_at_its_start_is_started_again_and_one_that_cannot_start_is_said_to_be_down() {
    let mut world = Scripted::new(Script {
        broken: 3,
        ..stopping(0, 0)
    });
    assert_eq!(run(&mut world), Outcome::Serving(NEW));
    assert_eq!(world.starts, 4);
    let mut world = Scripted::new(Script {
        never_starts: true,
        ..stopping(0, 0)
    });
    assert_eq!(
        run(&mut world),
        Outcome::Down("host_spawn_failed".to_owned())
    );
    let mut world = Scripted::new(Script {
        broken: usize::MAX,
        ..stopping(0, 0)
    });
    assert_eq!(run(&mut world), Outcome::Down(DIED.to_owned()));
}

#[test]
fn a_host_that_has_already_ended_is_asked_nothing_and_another_starts() {
    let mut world = Scripted::new(Script {
        asked: vec![Asked::Unsent],
        ..Script::default()
    });
    world.old_ended = true;
    assert_eq!(run(&mut world), Outcome::Serving(NEW));
    assert_eq!((world.asks, world.starts), (0, 1));
}

#[test]
fn only_a_plain_code_of_the_host_is_told() {
    let code = |reply: &[u8]| match answer(reply) {
        Asked::Refused(code) => code,
        other => panic!("{other:?}"),
    };
    assert!(matches!(answer(br#"{"stopping":true}"#), Asked::Stopping));
    let lapsed = br#"{"refused":"host_stop_lapsed"}"#;
    assert!(matches!(answer(lapsed), Asked::Unanswered), "asked again");
    assert_eq!(code(br#"{"refused":"agents_running"}"#), "agents_running");
    for reply in [&b""[..], b"{}", br#"{"refused":"<b>No</b>"}"#] {
        assert_eq!(code(reply), UNNAMED);
    }
}

/// When a process that holds the host's place lets go of it, in every row.
const LET_GO: u64 = 600_000;

/// One way a restart meets the host or whatever holds its place.
struct Row {
    name: &'static str,
    first: Seen,
    then: Seen,
    asked: Vec<Asked>,
    end: Outcome<u64>,
    at: u64,
    slow: bool,
}

struct Placed<'a> {
    row: &'a Row,
    now: u64,
    looks: usize,
    asks: usize,
    own: bool,
    slow: bool,
}

impl World for Placed<'_> {
    type Host = u64;

    fn ask(&mut self) -> Asked {
        let at = self.asks.min(self.row.asked.len() - 1);
        self.asks += 1;
        self.row.asked[at].clone()
    }

    fn look(&mut self) -> Seen {
        let opening = self.looks == 0;
        self.looks += 1;
        let unmoved = self.asks == 0 && !matches!(self.row.first, Seen::Gone);
        match () {
            () if self.own => Seen::Answers(Some(NEW)),
            () if self.now >= LET_GO => Seen::Gone,
            () if opening || unmoved => self.row.first,
            () => self.row.then,
        }
    }

    fn start(&mut self) -> Started<u64> {
        if self.now < LET_GO {
            return Started::Elsewhere(OLD);
        }
        assert!(!self.own, "never two hosts");
        self.own = true;
        Started::Here(NEW)
    }

    fn rest(&mut self, step: Duration) {
        self.now += u64::try_from(step.as_millis()).unwrap();
    }

    fn spent(&self) -> Duration {
        Duration::from_millis(self.now)
    }

    fn slow(&mut self) {
        self.slow = true;
    }
}

#[test]
fn every_wait_has_an_end_except_for_a_host_that_said_it_stops() {
    let old = Seen::Answers(Some(OLD));
    let row = |name, first, then, asked: &[Asked], end, at, slow| Row {
        name,
        first,
        then,
        asked: asked.to_vec(),
        end,
        at,
        slow,
    };
    let held = || Outcome::Down(HELD.to_owned());
    let kept = |code: &str| Outcome::Kept(code.to_owned());
    let next = || Outcome::Serving(NEW);
    let (gone, mute) = (Seen::Gone, Seen::Mute);
    let stops = [Asked::Stopping];
    let stops_then_silent = [Asked::Stopping, Asked::Unanswered];
    let lost = [Asked::Unanswered];
    let no = [refused("agents_running")];
    let unsure = [refused(UNCONFIRMED)];
    let unsent = [Asked::Unsent];
    let rows = [
        row(
            "none, holder unheard",
            gone,
            gone,
            &[],
            held(),
            60_000,
            false,
        ),
        row("none, holder mute", gone, mute, &[], held(), 60_000, false),
        row(
            "none, holder answers",
            gone,
            old,
            &[],
            Outcome::Serving(OLD),
            0,
            false,
        ),
        row(
            "mute, stop lost",
            mute,
            mute,
            &lost,
            kept(UNANSWERED),
            60_000,
            true,
        ),
        row(
            "mute, refused",
            mute,
            mute,
            &no,
            kept("agents_running"),
            0,
            false,
        ),
        row(
            "mute, unsent",
            mute,
            mute,
            &unsent,
            kept(UNREADABLE),
            0,
            false,
        ),
        row(
            "answers, stop lost",
            old,
            old,
            &lost,
            kept(UNANSWERED),
            60_000,
            true,
        ),
        row(
            "answers, refused",
            old,
            old,
            &no,
            kept("agents_running"),
            0,
            false,
        ),
        row(
            "answers, unsent",
            old,
            old,
            &unsent,
            kept(UNREADABLE),
            0,
            false,
        ),
        row("stops, leaves", old, gone, &stops, next(), LET_GO, true),
        row(
            "stops, turns mute",
            old,
            mute,
            &stops_then_silent,
            next(),
            LET_GO,
            true,
        ),
        row("stops, answers on", old, old, &stops, next(), LET_GO, true),
        row(
            "stops, answers no stop",
            old,
            old,
            &stops_then_silent,
            next(),
            LET_GO,
            true,
        ),
        row("stop lost, leaves", old, gone, &lost, held(), 60_250, false),
        row(
            "stop lost, mute",
            old,
            mute,
            &lost,
            kept(UNANSWERED),
            60_000,
            true,
        ),
        row(
            "unconfirmed, leaves",
            old,
            gone,
            &unsure,
            held(),
            60_250,
            false,
        ),
    ];
    for row in &rows {
        let mut world = Placed {
            row,
            now: 0,
            looks: 0,
            asks: 0,
            own: false,
            slow: false,
        };
        assert_eq!(run(&mut world), row.end, "{}", row.name);
        assert_eq!((world.now, world.slow), (row.at, row.slow), "{}", row.name);
    }
}

#[cfg(unix)]
mod real {
    use super::super::*;
    use crate::host_version::tests::start_in;
    use crate::session::DESKTOP_SLOT;
    use crate::sidecar::tests::host_binary;

    fn pid(endpoint: &Path) -> Option<u64> {
        match seen(endpoint) {
            Seen::Answers(pid) => pid,
            _ => None,
        }
    }

    fn stopped(endpoint: &Path) {
        let body = host_version::stop_body(endpoint, DESKTOP_SLOT, true).unwrap();
        block_on(listener::exchange(endpoint, body.as_bytes(), WAIT)).unwrap();
    }

    #[test]
    fn a_real_host_leaves_before_the_next_one_serves_and_an_ended_one_is_replaced() {
        let home = tempfile::tempdir().unwrap();
        let home = home.path().canonicalize().unwrap();
        let (_old, link) = start_in(host_binary(), &home);
        let Link::Serving(endpoint) = link else {
            panic!("the host serves");
        };
        let first = pid(&endpoint).expect("a host names its process");
        let restarted = || {
            let again = restart(
                &endpoint,
                DESKTOP_SLOT,
                || start_in(host_binary(), &home),
                || panic!("an idle host leaves at once"),
            );
            let Outcome::Serving((sidecar, now)) = again else {
                panic!("the next host serves");
            };
            assert_eq!(now, endpoint);
            sidecar
        };
        let _second = restarted();
        let second = pid(&endpoint).unwrap();
        assert_ne!(second, first);
        stopped(&endpoint);
        let _third = restarted();
        assert_ne!(pid(&endpoint).unwrap(), second);
        let (_, link) = start_again(|| start_in(host_binary(), &home));
        assert!(matches!(link, Link::Serving(_)));
        stopped(&endpoint);
    }
}
