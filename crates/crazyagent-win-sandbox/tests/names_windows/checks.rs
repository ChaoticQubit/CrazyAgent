use super::agent_windows::user_folder;
use super::starts::spread;
use super::{FAILING, PATIENCE, first, show};
use crazyagent_win_sandbox::request::{PIPES_FLAG, REFUSED_EXIT};
use std::process::Output;
use std::time::Instant;

const TIMED: usize = 20;

fn both(done: &Output) -> (String, String) {
    let [said, errors] =
        [&done.stdout, &done.stderr].map(|bytes| String::from_utf8_lossy(bytes).into_owned());
    (said, errors)
}

/// The code of the first program's last try to make a pipe, or none when it never ran.
fn last_try(said: &str) -> Option<&str> {
    let first = said.lines().find_map(|line| line.strip_prefix("FIRST "))?;
    first.split(' ').nth(3)
}

/// Before the agent runs, a program of ours makes a pipe in the box. When it can not, or not within
/// 10 seconds, the agent does not start and its owner reads why. A host that says pipes were checked
/// skips this, and then the agent's own first pipe fails.
#[test]
fn an_agent_starts_only_when_programs_in_its_box_can_make_a_pipe() {
    let top = user_folder();
    let agent = super::agent("checks", top.path());
    let program = first(&agent);
    let program = program.to_str().unwrap();
    let start = |failing: &str, flags: &[&str]| {
        let mut line = agent.command_with(flags, program, &[]);
        line.env(FAILING, failing).env(PATIENCE, "300");
        let began = Instant::now();
        let done = line.output().unwrap();
        let took = began.elapsed().as_secs_f64() * 1000.0;
        let (said, errors) = both(&done);
        show(&format!(
            "CHECK {failing:?} {flags:?}: {:?} in {took:.0} ms {said} {errors}",
            done.status.code()
        ));
        (done.status.code(), said, errors, took)
    };
    for flags in [&[][..], &[PIPES_FLAG]] {
        let (code, said, ..) = start("", flags);
        assert_eq!((code, last_try(&said)), (Some(0), Some("0")));
    }
    let (code, said, ..) = start("nameless", &[PIPES_FLAG]);
    assert_eq!((code, last_try(&said)), (Some(0), Some("5")));
    let refused = Some(i32::from(REFUSED_EXIT));
    let (code, said, errors, _) = start("nameless", &[]);
    assert_eq!((code, last_try(&said)), (refused, None));
    assert!(errors.contains(
        "agent not started: programs in the agent's box cannot make a pipe on this computer"
    ));
    let (code, said, errors, took) = start("stuck", &[]);
    assert_eq!((code, last_try(&said)), (refused, None));
    assert!(errors.contains("did not make a pipe within 10 seconds"));
    assert!((10_000.0..20_000.0).contains(&took), "{took}");
    for flags in [&[][..], &[PIPES_FLAG]] {
        let times = (0..TIMED).map(|_| {
            let began = Instant::now();
            let done = agent.command_with(flags, program, &[]).output().unwrap();
            assert!(done.status.success());
            began.elapsed().as_secs_f64() * 1000.0
        });
        let times = spread(times.collect());
        show(&format!(
            "CHECK {TIMED} starts with {flags:?}, milliseconds: {times}"
        ));
    }
}
