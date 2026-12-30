#![deny(unsafe_op_in_unsafe_fn)]

//! Questions leaf W0 asks a real Windows computer, one command each. Every answer is a line
//! `PROBE <number> <answer>`; a command ends with success whatever the answer is.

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
        ["hold-open", ready, done] => programs::hold_open(ready, done),
        ["try-logon", name] => programs::try_logon(name),
        ["wait-in-own-logon", rest @ ..] => programs::wait_in_own_logon(rest),
        ["console-run", rest @ ..] => console::run_one(rest),
        ["console-hold", rest @ ..] => console::hold_one(rest),
        ["child-console", report] => console::child(report),
        ["child-idle"] => std::thread::sleep(std::time::Duration::from_secs(90)),
        ["boxed-run", rest @ ..] => programs::run_one(rest),
        ["child-facts", rest @ ..] => programs::facts(rest),
        ["child-listen"] => programs::listen_on(),
        ["child-nothing"] => {}
        ["child-now"] => programs::pipe_now(),
        ["child-many", count] => programs::many(count),
        ["define-pipe"] => println!("{:?}", names::define("pipe", names::OWN_PIPES)),
        ["admin-names"] => programs::admin_names(),
        _ => {
            eprintln!("usage: win-probes console|programs <helper> [folder of the tools]");
            std::process::exit(2);
        }
    }
}

#[cfg(not(windows))]
fn main() {
    eprintln!("the probes run only on Windows");
}
