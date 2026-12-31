use super::agent_windows::{Agent, user_folder};
use super::{
    Error, FAILING, FIRST, HANDLE, OwnedHandle, SECURITY_ATTRIBUTES, created, exit_within, inside,
    null, null_mut, printed, show, wide,
};
use crazyagent_win_sandbox::elevated;
use crazyagent_win_sandbox::request::BROKEN_EXIT;
use std::collections::BTreeSet;
use std::ffi::c_void;
use std::io::{BufRead, BufReader, Write};
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use windows_sys::Wdk::Foundation::OBJECT_ATTRIBUTES;
use windows_sys::Win32::Foundation::{INVALID_HANDLE_VALUE, LocalFree, NTSTATUS, UNICODE_STRING};
use windows_sys::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows_sys::Win32::Storage::FileSystem::{
    DDD_NO_BROADCAST_SYSTEM, DDD_RAW_TARGET_PATH, DDD_REMOVE_DEFINITION, DefineDosDeviceW,
    PIPE_ACCESS_DUPLEX, QueryDosDeviceW,
};
use windows_sys::Win32::System::Pipes::CreateNamedPipeW;
use windows_sys::Win32::System::Threading::GetCurrentProcess;

const EVERYWHERE: &str = r"\Device\NamedPipe";
const OF_A_BOX: &str = r"\Device\NamedPipe\LOCAL";
/// The highest process number whose pipe name is taken.
const HIGHEST: u32 = 65_536;
/// The access list a program in the box gives a process it starts.
const LIST: &str = "CRAZYAGENT_TEST_LIST";
const TABLE_LIST: &str = "D:(A;;GA;;;OW)(A;;0x20003;;;AC)";
const DIRECTORY_ALL: u32 = 0x000F_000F;
const PROCESS_DEVICE_MAP: i32 = 23;
const IGNORE_CASE: u32 = 0x40;
const LINK_ALL: u32 = 0x000F_0001;

#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtCreateDirectoryObject(
        made: *mut HANDLE,
        access: u32,
        of: *const OBJECT_ATTRIBUTES,
    ) -> NTSTATUS;
    fn NtCreateSymbolicLinkObject(
        made: *mut HANDLE,
        access: u32,
        of: *const OBJECT_ATTRIBUTES,
        target: *const UNICODE_STRING,
    ) -> NTSTATUS;
    fn NtSetInformationProcess(
        process: HANDLE,
        class: i32,
        value: *const c_void,
        size: u32,
    ) -> NTSTATUS;
    fn NtOpenDirectoryObject(
        opened: *mut HANDLE,
        access: u32,
        of: *const OBJECT_ATTRIBUTES,
    ) -> NTSTATUS;
    fn NtOpenSymbolicLinkObject(
        opened: *mut HANDLE,
        access: u32,
        of: *const OBJECT_ATTRIBUTES,
    ) -> NTSTATUS;
}

/// A text as the kernel takes it, which must not outlive `units`.
fn counted_text(units: &[u16]) -> UNICODE_STRING {
    let bytes = size_of_val(units) as u16;
    UNICODE_STRING {
        Length: bytes,
        MaximumLength: bytes,
        Buffer: units.as_ptr().cast_mut(),
    }
}

/// This row's own table of names, in which `pipe` leads to `target`. Output: the table and its
/// entry, or the status Windows gave.
fn own_table(target: &str) -> Result<(OwnedHandle, OwnedHandle), NTSTATUS> {
    let mut list: *mut c_void = null_mut();
    // SAFETY: the text ends in a zero and the answer outlives the call.
    let read = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            wide(TABLE_LIST).as_ptr(),
            SDDL_REVISION_1,
            &mut list,
            null_mut(),
        )
    };
    assert_ne!(read, 0, "{}", std::io::Error::last_os_error());
    let [name, target] = ["pipe", target].map(|text| text.encode_utf16().collect::<Vec<u16>>());
    let (name, target) = (counted_text(&name), counted_text(&target));
    let mut of = OBJECT_ATTRIBUTES {
        Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
        SecurityDescriptor: list.cast(),
        Attributes: IGNORE_CASE,
        ..Default::default()
    };
    let (mut table, mut link): (HANDLE, HANDLE) = (null_mut(), null_mut());
    // SAFETY: every structure, text and answer outlives both calls; each new handle is owned here
    // alone, and the list is freed once.
    unsafe {
        let first = NtCreateDirectoryObject(&mut table, DIRECTORY_ALL, &of);
        if first < 0 {
            LocalFree(list);
            return Err(first);
        }
        let table = OwnedHandle::from_raw_handle(table);
        of.RootDirectory = table.as_raw_handle();
        of.ObjectName = &raw const name;
        let second = NtCreateSymbolicLinkObject(&mut link, LINK_ALL, &of, &target);
        LocalFree(list);
        if second < 0 {
            return Err(second);
        }
        Ok((table, OwnedHandle::from_raw_handle(link)))
    }
}

fn give(process: HANDLE, table: &OwnedHandle) -> NTSTATUS {
    let table = table.as_raw_handle();
    // SAFETY: both handles are live and the value is one handle, as the class asks.
    unsafe {
        NtSetInformationProcess(
            process,
            PROCESS_DEVICE_MAP,
            (&raw const table).cast(),
            size_of::<HANDLE>() as u32,
        )
    }
}

/// What `pipe` leads to for this process, or the Windows error code.
fn leads_to() -> String {
    let mut target = [0_u16; 512];
    // SAFETY: the name ends in a zero and the buffer holds the length passed.
    let read = unsafe {
        QueryDosDeviceW(
            wide("pipe").as_ptr(),
            target.as_mut_ptr(),
            target.len() as u32,
        )
    };
    if read == 0 {
        return format!("error {}", Error::last_os_error());
    }
    let newest = target.split(|unit| *unit == 0).next().unwrap();
    String::from_utf16_lossy(newest)
}

/// Makes a pipe by a plain name and keeps it. Output: the pipe, or the Windows error.
fn pipe(name: &str) -> Result<OwnedHandle, Error> {
    let name = wide(&format!(r"\\.\pipe\{name}"));
    // SAFETY: the name ends in a zero and outlives the call; no security means Windows' own.
    let pipe =
        unsafe { CreateNamedPipeW(name.as_ptr(), PIPE_ACCESS_DUPLEX, 0, 1, 0, 0, 0, null()) };
    if pipe == INVALID_HANDLE_VALUE {
        return Err(Error::last_os_error());
    }
    // SAFETY: the pipe is new and owned here alone.
    Ok(unsafe { OwnedHandle::from_raw_handle(pipe) })
}

/// Asks the kernel for one object by its whole name.
fn asked(
    name: &str,
    call: impl FnOnce(*mut HANDLE, *const OBJECT_ATTRIBUTES) -> NTSTATUS,
) -> NTSTATUS {
    let units: Vec<u16> = name.encode_utf16().collect();
    let name: UNICODE_STRING = counted_text(&units);
    let of = OBJECT_ATTRIBUTES {
        Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
        ObjectName: &raw const name,
        Attributes: IGNORE_CASE,
        ..Default::default()
    };
    let mut object = null_mut();
    let status = call(&mut object, &of);
    if status >= 0 {
        // SAFETY: the handle is new and owned here alone.
        drop(unsafe { OwnedHandle::from_raw_handle(object) });
    }
    status
}

/// In the box: tries to change its table and the entry in every way, and says what each gave.
pub fn change() {
    let tell = |what: &str, status: NTSTATUS| println!("TABLE {what}|{status:08X}");
    println!("LEADS {}", leads_to());
    for (what, access) in [("add to the table", 0x4), ("change who may", 0x4_0000)] {
        // SAFETY: the answer and the attributes outlive the call.
        let open = |object, of| unsafe { NtOpenDirectoryObject(object, access, of) };
        tell(what, asked(r"\??", open));
    }
    for (what, access) in [
        ("set the entry", 0x2),
        ("delete the entry", 0x1_0000),
        ("change who may set it", 0x4_0000),
        ("own the entry", 0x8_0000),
    ] {
        // SAFETY: the answer and the attributes outlive the call.
        let open = |object, of| unsafe { NtOpenSymbolicLinkObject(object, access, of) };
        tell(what, asked(r"\??\pipe", open));
    }
    for name in [r"\??\pipe", r"\??\crazyagent-row"] {
        let units: Vec<u16> = EVERYWHERE.encode_utf16().collect();
        let target = counted_text(&units);
        // SAFETY: the answer, the attributes and the target outlive the call.
        let make =
            |object, of| unsafe { NtCreateSymbolicLinkObject(object, LINK_ALL, of, &target) };
        tell(&format!("make {name}"), asked(name, make));
    }
    for (what, how) in [
        ("define pipe", DDD_RAW_TARGET_PATH),
        ("take pipe away", DDD_REMOVE_DEFINITION),
    ] {
        let (name, target) = (wide("pipe"), wide(EVERYWHERE));
        let how = how | DDD_NO_BROADCAST_SYSTEM;
        // SAFETY: both texts end in a zero and outlive the call.
        let done = unsafe { DefineDosDeviceW(how, name.as_ptr(), target.as_ptr()) };
        tell(what, if done == 0 { -1 } else { 0 });
    }
    let own = own_table(EVERYWHERE);
    println!("OWN {:X?}", own.as_ref().map(|_| "made"));
    if let Ok((table, _entry)) = &own {
        // SAFETY: the handle stands for this process.
        tell(
            "take another table",
            give(unsafe { GetCurrentProcess() }, table),
        );
    }
    println!("LEADS {}", leads_to());
    println!("PIPE {:?}", pipe("crazyagent-after").map(|_| "made"));
}

/// In the box: says what `pipe` leads to and waits until its input ends.
pub fn wait() {
    println!("LEADS {}", leads_to());
    std::io::stdin().read_line(&mut String::new()).unwrap();
}

/// In the box: makes a pipe by every name the check of a start could have if it were named after its
/// process, says how many it has, and keeps them until its input ends.
pub fn take() {
    let made: Vec<_> = (4..=HIGHEST)
        .step_by(4)
        .filter_map(|number| pipe(&format!("crazyagent-check-{number}")).ok())
        .collect();
    println!("TAKEN {}", made.len());
    std::io::stdin().read_line(&mut String::new()).unwrap();
}

/// In the box: starts a program with an access list of its own and says how it ended.
pub fn shut_out() {
    let list = std::env::var(LIST).unwrap();
    let mut descriptor = null_mut();
    // SAFETY: the text ends in a zero and the answer outlives the call.
    let read = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            wide(&list).as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            null_mut(),
        )
    };
    assert_ne!(read, 0, "{}", Error::last_os_error());
    let security = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor,
        bInheritHandle: 0,
    };
    let line = format!("{} stays", std::env::var(FIRST).unwrap());
    let made = created(&line, 0, Some(&security));
    // SAFETY: Windows allocated the list for this function alone.
    unsafe { LocalFree(descriptor) };
    let (process, _thread, pid) = match made {
        Ok(made) => made,
        Err(code) => return println!("NOT-MADE {code}"),
    };
    println!("SHUT {pid}");
    println!("ENDED {:?}", exit_within(&process, 20_000));
}

/// A second agent in the same box starts although a program of the first has taken every pipe name
/// that goes by a process number.
#[test]
fn a_program_that_takes_pipe_names_does_not_stop_the_next_start() {
    let top = user_folder();
    let agent = super::agent("takes", top.path());
    let mut holder = playing(&agent, "takes").spawn().unwrap();
    let mut lines = BufReader::new(holder.stdout.take().unwrap()).lines();
    let taken = lines
        .find_map(|line| line.unwrap().strip_prefix("TAKEN ").map(str::to_owned))
        .expect("the box runs");
    let program = super::first(&agent);
    let done = agent.command(program.to_str().unwrap(), &[]).output();
    holder.stdin.take().unwrap().write_all(b"\n").unwrap();
    assert!(holder.wait().unwrap().success());
    let done = done.unwrap();
    show(&format!(
        "TAKEN {taken} names; the next start: {:?} {} {}",
        done.status,
        String::from_utf8_lossy(&done.stdout),
        String::from_utf8_lossy(&done.stderr)
    ));
    assert_eq!(taken.trim_end(), (HIGHEST / 4).to_string());
    assert!(done.status.success());
}

fn playing(agent: &Agent, role: &str) -> Command {
    let mut command = inside(agent, role);
    command.stdin(Stdio::piped()).stdout(Stdio::piped());
    command
}

/// A program in the box can neither change the entry nor its table nor take another table, and its
/// pipes lead into the box before and after it tried.
#[test]
fn a_box_cannot_change_its_pipe_names() {
    let top = user_folder();
    let agent = super::agent("changes", top.path());
    let done = inside(&agent, "changes").output().unwrap();
    let said = printed(&done);
    show(&said);
    assert!(done.status.success());
    let tried: Vec<(&str, &str)> = said
        .lines()
        .filter_map(|line| line.strip_prefix("TABLE ")?.trim_end().split_once('|'))
        .collect();
    assert!(tried.len() >= 10, "{tried:?}");
    let leads: Vec<&str> = said
        .lines()
        .filter_map(|line| line.strip_prefix("LEADS "))
        .map(str::trim_end)
        .collect();
    assert_eq!(leads, [OF_A_BOX; 2]);
    assert!(said.contains("PIPE Ok(\"made\")"));
    let given: Vec<_> = tried
        .iter()
        .filter(|(_, status)| !status.starts_with(['8', '9', 'A', 'B', 'C', 'D', 'E', 'F']))
        .collect();
    assert!(given.is_empty(), "the box was given {given:?}");
}

/// From before a box starts until after it ended, `pipe` leads the user's other programs where it
/// did, asked again and again without a pause, and a pipe one of them makes is where everybody finds
/// it.
#[test]
fn the_name_pipe_is_unchanged_outside_the_box() {
    let top = user_folder();
    let agent = super::agent("outside", top.path());
    let before = leads_to();
    let over = Arc::new(AtomicBool::new(false));
    let watched = over.clone();
    let watch = std::thread::spawn(move || {
        let (mut asked, mut others) = (0_u64, BTreeSet::new());
        while !watched.load(Ordering::Relaxed) {
            let target = leads_to();
            asked += 1;
            if target != EVERYWHERE {
                others.insert(target);
            }
        }
        (asked, others)
    });
    let mut helper = playing(&agent, "waits").spawn().unwrap();
    let mut lines = BufReader::new(helper.stdout.take().unwrap()).lines();
    let inside = lines
        .find_map(|line| line.unwrap().strip_prefix("LEADS ").map(str::to_owned))
        .expect("the box runs");
    let during = leads_to();
    let name = format!("crazyagent-outside-{}", std::process::id());
    let _pipe = pipe(&name).unwrap();
    let whole = format!(r"\\.\GLOBALROOT{EVERYWHERE}\{name}");
    let found = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(whole);
    helper.stdin.take().unwrap().write_all(b"\n").unwrap();
    let rest: Vec<String> = lines.map(Result::unwrap).collect();
    let ended = helper.wait().unwrap();
    let after = leads_to();
    over.store(true, Ordering::Relaxed);
    let (asked, others) = watch.join().unwrap();
    show(&format!(
        "TABLE pipe leads outside to {before} before, {during} during, {after} after; in the box to \
         {inside}; asked {asked} times meanwhile, other answers {others:?}"
    ));
    assert!(ended.success(), "{ended:?} {rest:?}");
    assert!(asked > 1000 && others.is_empty());
    assert_eq!(inside, OF_A_BOX);
    assert_eq!([&before, &during, &after], [EVERYWHERE; 3]);
    found.unwrap();
}

/// A program in the box that shuts the helper out, so that it can not be given its pipe names, is
/// ended by itself and named when it may be ended. When it may not, the whole box is ended and the
/// refusal names the program, also when the program does not even say what it is. With `test-watch`
/// it is asked again for programs Windows did not tell of. It never runs on without the names: a helper with an
/// administrator's rights may open it all the same, and then it has them.
#[test]
fn a_process_that_cannot_be_given_its_names_is_ended_and_named() {
    let top = user_folder();
    let agent = super::agent("shuts", top.path());
    for (failing, rights, alone) in [
        ("", "0x101000", false),
        ("", "0x100000", false),
        ("", "0x101001", true),
        ("deaf", "0x101000", false),
        ("deaf", "0x100000", false),
        ("deaf", "0x101001", true),
    ] {
        if failing == "deaf" && !cfg!(feature = "test-watch") {
            continue;
        }
        let done = inside(&agent, "shuts-out")
            .env(FAILING, failing)
            .env(LIST, format!("D:(A;;{rights};;;OW)(A;;GA;;;AC)"))
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&done.stdout).into_owned();
        let errors = String::from_utf8_lossy(&done.stderr).into_owned();
        show(&format!(
            "SHUT {failing} {rights}: {:?} {said} {errors}",
            done.status
        ));
        let named =
            |line: &str, how: &str| line.contains(how) && line.contains("first-pipe.exe (process ");
        let first = said.lines().find_map(|line| line.strip_prefix("FIRST "));
        if first.is_some_and(|first| first.split(' ').nth(3) == Some("0")) {
            show(&format!(
                "SHUT {failing} {rights}: the helper opened it and gave it its names"
            ));
            assert!(elevated().unwrap(), "only an administrator's helper may");
            assert!(done.status.success());
        } else if alone {
            assert!(done.status.success());
            assert!(errors.lines().any(|line| named(line, ": ended ")));
            assert!(said.contains("ENDED Some(1)") || said.contains("NOT-MADE "));
        } else {
            assert_eq!(done.status.code(), Some(i32::from(BROKEN_EXIT)));
            assert!(errors.lines().any(|line| named(line, ": agent ended: ")));
        }
    }
}
