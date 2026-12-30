#![deny(unsafe_op_in_unsafe_fn)]

//! Questions leaf W0 asks a real Windows computer, one command each. Every answer is a line
//! `PROBE <number> <answer>`; a command ends with success whatever the answer is.

#[cfg(windows)]
mod capable;
#[cfg(windows)]
mod case;
#[cfg(windows)]
mod console;
#[cfg(windows)]
mod entries;
#[cfg(windows)]
mod names;
#[cfg(windows)]
mod programs;
#[cfg(windows)]
mod sys;

#[cfg(windows)]
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    match words.as_slice() {
        ["console", helper] => console::all(helper),
        ["programs", helper, tools] => programs::all(helper, tools),
        ["capable", helper] => capable::all(helper),
        ["console-run", rest @ ..] => console::run_one(rest),
        ["console-hold", rest @ ..] => console::hold_one(rest),
        ["child-console", report] => console::child(report),
        ["child-idle"] => std::thread::sleep(std::time::Duration::from_secs(90)),
        ["boxed-run", rest @ ..] => programs::run_one(rest),
        ["child-output"] => programs::child_output(),
        _ => {
            eprintln!("usage: win-probes console|programs|capable <helper> [folder of the tools]");
            std::process::exit(2);
        }
    }
}

#[cfg(not(windows))]
fn main() {
    eprintln!("the probes run only on Windows");
}
