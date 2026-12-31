use super::agent_windows::user_folder;
use super::starts::{Busy, Cell, RUNTIMES, command, counted};
use super::{FAILING, PATIENCE, printed, show};
use std::time::Instant;

const COUNT: usize = 200;
const FEW: usize = 20;
/// The most processes the helper may still hold open after a cell.
const HELD_MOST: usize = 100;

/// How many processes the helper still held open when its watch ended.
fn held(errors: &str) -> usize {
    let held = errors.lines().find_map(|line| line.strip_prefix("HELD "));
    held.expect("the helper was built with test-watch")
        .trim_end()
        .parse()
        .unwrap()
}

/// When Windows tells the helper of no new program, every program still gets its pipe names as soon
/// as the helper compares its programs with the job's list: a program that goes on asking gets its
/// pipe, none hangs and none is ended, quiet and with every core busy, and Node goes on by itself.
/// Without the comparison none gets a pipe. What Python and Deno do in that time is only shown.
#[test]
fn a_program_windows_did_not_tell_of_gets_its_pipe_names_all_the_same() {
    let top = user_folder();
    let agent = super::agent("unheard", top.path());
    let run = |failing: &str, program: &'static str, count: usize, busy: bool| {
        let _load = busy.then(Busy::every_core);
        let cell = Cell {
            program,
            way: "plain",
            depth: 0,
            count,
            at_once: if busy { 8 } else { 1 },
        };
        let mut line = command(&agent, &cell);
        line.env(FAILING, failing);
        if failing == "blind" {
            line.env(PATIENCE, "500");
        }
        let began = Instant::now();
        let done = line.output().unwrap();
        let took = began.elapsed().as_millis();
        let errors = String::from_utf8_lossy(&done.stderr).into_owned();
        let name = format!("{failing} {program}, busy {busy}");
        let counts = counted(&name, &printed(&done), &errors, took);
        show(&format!("STARTS {name}: still held {}", held(&errors)));
        assert!(!errors.contains("ended"), "{errors}");
        assert!(held(&errors) <= HELD_MOST);
        counts
    };
    let without = run("blind", "first", FEW, false);
    assert_eq!((without.first, without.refused), (FEW, FEW));
    assert_eq!(without.late, 0, "no comparison, no pipe");
    for busy in [false, true] {
        let counts = run("deaf", "first", COUNT, busy);
        assert_eq!((counts.first, counts.hung), (COUNT, 0));
        assert!(counts.refused > 0, "Windows told of every program");
        assert_eq!(counts.late, counts.refused, "each got its pipe in the end");
    }
    for (program, path, _) in RUNTIMES {
        if std::env::var_os(path).is_none() {
            show(&format!("STARTS {program} is not here"));
            continue;
        }
        let counts = run("deaf", program, FEW, false);
        if program == "node" {
            assert_eq!((counts.runtimes, counts.failed, counts.hung), (FEW, 0, 0));
        }
    }
}
