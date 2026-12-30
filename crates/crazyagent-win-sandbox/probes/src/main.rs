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
mod grants;
#[cfg(windows)]
mod moved;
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
        ["programs", helper, harness] => programs::all(helper, harness),
        ["capable", helper] => capable::all(helper),
        ["moved", helper] => moved::all(helper),
        ["grants", helper] => grants::all(helper),
        ["filled", helper] => grants::filled(helper),
        ["console-run", rest @ ..] => console::run_one(rest),
        ["console-hold", rest @ ..] => console::hold_one(rest),
        ["capable-run", rest @ ..] => capable::run_one(rest),
        ["child-console", report] => console::child(report),
        ["child-idle"] => std::thread::sleep(std::time::Duration::from_secs(90)),
        ["child-files", steps @ ..] => moved::child(steps),
        _ => {
            eprintln!(
                "usage: win-probes console|programs|capable|moved|grants|filled <helper> [harness folder]"
            );
            std::process::exit(2);
        }
    }
}

#[cfg(not(windows))]
fn main() {
    eprintln!("the probes run only on Windows");
}
