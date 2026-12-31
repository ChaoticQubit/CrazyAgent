#![cfg(windows)]

#[expect(dead_code, reason = "these rows need only a part of it")]
mod agent_windows;
#[path = "names_windows/by_cmd.rs"]
mod by_cmd;
#[cfg(feature = "test-watch")]
#[path = "names_windows/checks.rs"]
mod checks;
#[cfg(feature = "test-watch")]
#[path = "names_windows/errors.rs"]
mod errors;
#[path = "names_windows/rights.rs"]
mod rights;
#[path = "names_windows/sign_ins.rs"]
mod sign_ins;
#[path = "names_windows/starts.rs"]
mod starts;
#[path = "names_windows/table.rs"]
mod table;
#[cfg(feature = "test-watch")]
#[path = "names_windows/unheard.rs"]
mod unheard;
#[path = "names_windows/words.rs"]
mod words;

use agent_windows::Agent;
use crazyagent_win_sandbox::profile::Capability;
use std::fs;
use std::io::{Error, Write};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::{
    HANDLE, HANDLE_FLAG_INHERIT, SetHandleInformation, WAIT_OBJECT_0,
};
use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
use windows_sys::Win32::System::Threading::{
    CreateProcessW, GetExitCodeProcess, PROCESS_INFORMATION, STARTF_USESTDHANDLES, STARTUPINFOW,
    WaitForSingleObject,
};

const ROLE: &str = "CRAZYAGENT_TEST_ROLE";
/// The full path of the program whose first act is a pipe, for the programs in the box.
const FIRST: &str = "CRAZYAGENT_TEST_FIRST";
const FIRST_NAME: &str = "first-pipe.exe";
/// Has a helper built with `test-watch` fail in one way: `deaf`, it hears of no new program;
/// `blind`, it does not compare the job's list either; `nameless`, no program is given its pipe
/// names; `refused`, the first-pipe program is not and is ended; `lost`, the whole box is ended for it;
/// `stuck`, the program that checks the pipes does not end.
const FAILING: &str = "CRAZYAGENT_TEST_FAILING";
/// How long the first program asks again for its pipe, in milliseconds.
#[cfg(feature = "test-watch")]
const PATIENCE: &str = "CRAZYAGENT_TEST_PATIENCE";

fn container(name: &str) -> String {
    format!("crazyagent.test.names.{name}")
}

/// An agent that may use the network, with this test program and the one whose first act is a pipe
/// in its home. Inputs: its name and the folder for all it has. Output: the agent.
fn agent(name: &str, top: &Path) -> Agent {
    let both = vec![Capability::AgentPlaces, Capability::InternetClient];
    agent_with(name, both, top)
}

/// The same with capabilities of its own.
fn agent_with(name: &str, capabilities: Vec<Capability>, top: &Path) -> Agent {
    let agent = Agent::below(
        &container(name),
        capabilities,
        &top.join("shop"),
        &top.join("grants"),
        &[],
    );
    fs::copy(std::env::current_exe().unwrap(), own(&agent)).unwrap();
    fs::copy(first_program(), first(&agent)).unwrap();
    agent
}

fn own(agent: &Agent) -> PathBuf {
    agent.home.join("inside.exe")
}

fn first(agent: &Agent) -> PathBuf {
    agent.home.join(FIRST_NAME)
}

/// The built program, beside this one or where cargo puts it.
fn first_program() -> PathBuf {
    let own = std::env::current_exe().unwrap();
    let folder = own.parent().unwrap();
    let places = [
        folder.join(FIRST_NAME),
        folder.join("../examples").join(FIRST_NAME),
    ];
    let found = places.iter().find(|path| path.is_file());
    found
        .expect("cargo build --example first-pipe was run")
        .clone()
}

/// This test program in the agent's box, where it plays one of the roles of [`plays_a_role`].
fn inside(agent: &Agent, role: &str) -> Command {
    let args = ["plays_a_role", "--exact", "--nocapture"];
    let mut command = agent.command(own(agent).to_str().unwrap(), &args);
    command.env(ROLE, role).env(FIRST, first(agent));
    command
}

/// The program the rows start in the box; without its variable it does nothing.
#[test]
fn plays_a_role() {
    let Ok(role) = std::env::var(ROLE) else {
        return;
    };
    println!();
    match role.as_str() {
        "starts" => starts::play(),
        "by-cmd" => by_cmd::play(),
        "signs-in" => sign_ins::play(),
        "keeps" => words::keep(),
        "reads" => words::read_again(),
        "decrypts" => words::decrypt(),
        "opens" => words::open_places(),
        "changes" => table::change(),
        "waits" => table::wait(),
        "shuts-out" => table::shut_out(),
        "takes" => table::take(),
        #[cfg(feature = "test-watch")]
        "floods" => errors::flood(),
        #[cfg(feature = "test-watch")]
        "starts-two" => errors::start_two(),
        role => panic!("unknown role {role}"),
    }
}

#[test]
fn asked_from_inside() {
    agent_windows::answer();
}

/// What a program printed, and on the row's own output whatever it said about a failure.
fn printed(done: &Output) -> String {
    let said = String::from_utf8_lossy(&done.stdout).into_owned();
    if !done.status.success() {
        println!(
            "{:?} {said} {}",
            done.status,
            String::from_utf8_lossy(&done.stderr)
        );
    }
    said
}

/// Shows a line at once, also where the output is a file somebody reads along.
fn show(line: &str) {
    println!("{line}");
    std::io::stdout().flush().unwrap();
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn last_code() -> i32 {
    Error::last_os_error().raw_os_error().unwrap()
}

/// Waits for a process. Inputs: the process and the longest wait in milliseconds. Output: its exit
/// code, or none when it still runs.
fn exit_within(process: &impl AsRawHandle, limit: u32) -> Option<u32> {
    // SAFETY: the handle is live and was opened for waiting.
    if unsafe { WaitForSingleObject(process.as_raw_handle(), limit) } != WAIT_OBJECT_0 {
        return None;
    }
    let mut code = 0;
    // SAFETY: the handle is live and the answer outlives the call.
    assert_ne!(
        unsafe { GetExitCodeProcess(process.as_raw_handle(), &mut code) },
        0
    );
    Some(code)
}

/// Starts a program that shares this one's output. Inputs: its line, the flags, and its access list
/// or none for Windows' own. Output: the process, its first thread and its number, or the Windows
/// error code.
fn created(
    line: &str,
    flags: u32,
    list: Option<&SECURITY_ATTRIBUTES>,
) -> Result<(OwnedHandle, OwnedHandle, u32), i32> {
    let output: HANDLE = std::io::stdout().as_raw_handle();
    // SAFETY: the handle is this process's own output.
    unsafe { SetHandleInformation(output, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) };
    let startup = STARTUPINFOW {
        cb: size_of::<STARTUPINFOW>() as u32,
        dwFlags: STARTF_USESTDHANDLES,
        hStdOutput: output,
        ..Default::default()
    };
    let mut made = PROCESS_INFORMATION::default();
    // SAFETY: the line is writable and ends in a zero, and every structure outlives the call.
    let started = unsafe {
        CreateProcessW(
            null(),
            wide(line).as_mut_ptr(),
            list.map_or(null(), |list| list),
            null(),
            1,
            flags,
            null(),
            null(),
            &startup,
            &mut made,
        )
    };
    if started == 0 {
        return Err(last_code());
    }
    assert_ne!(made.hThread, null_mut());
    // SAFETY: both handles are new and owned here alone.
    unsafe {
        Ok((
            OwnedHandle::from_raw_handle(made.hProcess),
            OwnedHandle::from_raw_handle(made.hThread),
            made.dwProcessId,
        ))
    }
}
