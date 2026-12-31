use super::agent_windows::user_folder;
use super::{Error, OwnedHandle, inside, last_code, null, null_mut, printed, show, wide};
use std::collections::BTreeMap;
use std::ffi::c_void;
use std::fs::OpenOptions;
use std::os::windows::io::FromRawHandle;
use std::process::{Command, Stdio};
use windows_sys::Win32::Foundation::{ERROR_NOT_FOUND, HANDLE, INVALID_HANDLE_VALUE, LocalFree};
use windows_sys::Win32::Security::Authentication::Identity::{
    AcquireCredentialsHandleW, DeleteSecurityContext, FreeCredentialsHandle, ISC_REQ_CONNECTION,
    InitializeSecurityContextW, SECBUFFER_TOKEN, SECBUFFER_VERSION, SECPKG_CRED_OUTBOUND,
    SECURITY_NATIVE_DREP, SecBuffer, SecBufferDesc,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows_sys::Win32::Security::Credentials::{
    CRED_ENUMERATE_ALL_CREDENTIALS, CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW,
    CredDeleteW, CredEnumerateW, CredFree, CredReadW, CredWriteW, SecHandle,
};
use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
use windows_sys::Win32::Storage::FileSystem::PIPE_ACCESS_DUPLEX;
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows_sys::Win32::System::Pipes::CreateNamedPipeW;
use windows_sys::core::GUID;

/// The name of the made-up entry, for the program in the box.
const ENTRY: &str = "CRAZYAGENT_TEST_ENTRY";
/// The end of the name of the pipe that asks who opens it over the network's own road.
const PIPE: &str = "CRAZYAGENT_TEST_NET_PIPE";
const WORD: &[u8] = b"made-up word";
const OTHER_WORD: &[u8] = b"word of the box";
const BOX_ENTRY: &str = "-of-the-box";
/// Everything for the owner, reading and writing for signed-in users and for every container.
const TO_ALL: &str = "D:(A;;GA;;;OW)(A;;GRGW;;;AU)(A;;GRGW;;;AC)S:(ML;;NW;;;LW)";

fn write(target: &str, word: &[u8]) -> Result<(), i32> {
    let (mut target, mut user) = (wide(target), wide("made-up user"));
    let entry = CREDENTIALW {
        Type: CRED_TYPE_GENERIC,
        TargetName: target.as_mut_ptr(),
        CredentialBlobSize: word.len() as u32,
        CredentialBlob: word.as_ptr().cast_mut(),
        Persist: CRED_PERSIST_LOCAL_MACHINE,
        UserName: user.as_mut_ptr(),
        ..Default::default()
    };
    // SAFETY: the entry and all it points to outlive the call, which only reads them.
    if unsafe { CredWriteW(&entry, 0) } == 0 {
        return Err(last_code());
    }
    Ok(())
}

fn read(target: &str) -> Result<Vec<u8>, i32> {
    let mut entry: *mut CREDENTIALW = null_mut();
    // SAFETY: the name ends in a zero; Windows' answer is copied, then freed once.
    unsafe {
        if CredReadW(wide(target).as_ptr(), CRED_TYPE_GENERIC, 0, &mut entry) == 0 {
            return Err(last_code());
        }
        let (word, size) = ((*entry).CredentialBlob, (*entry).CredentialBlobSize);
        let word = std::slice::from_raw_parts(word, size as usize).to_vec();
        CredFree(entry.cast());
        Ok(word)
    }
}

fn delete(target: &str) -> Result<(), i32> {
    // SAFETY: the name ends in a zero and outlives the call.
    if unsafe { CredDeleteW(wide(target).as_ptr(), CRED_TYPE_GENERIC, 0) } == 0 {
        return Err(last_code());
    }
    Ok(())
}

/// The names of all entries Windows lists.
fn listed(flags: u32) -> Result<Vec<String>, i32> {
    let (mut count, mut entries) = (0, null_mut());
    // SAFETY: Windows' answer holds `count` live entries whose names end in a zero; it is copied,
    // then freed once.
    unsafe {
        if CredEnumerateW(null(), flags, &mut count, &mut entries) == 0 {
            return Err(last_code());
        }
        let names = std::slice::from_raw_parts(entries, count as usize)
            .iter()
            .map(|entry| {
                let name = (**entry).TargetName;
                let length = (0..).find(|at| *name.add(*at) == 0).unwrap();
                String::from_utf16_lossy(std::slice::from_raw_parts(name, length))
            })
            .collect();
        CredFree(entries.cast());
        Ok(names)
    }
}

/// How many vaults Windows names and how many entries they hold together, asked of the library its
/// own vault program uses.
fn vaults() -> Result<(u32, u32), String> {
    type Enumerate = unsafe extern "system" fn(u32, *mut u32, *mut *mut GUID) -> u32;
    type Open = unsafe extern "system" fn(*const GUID, u32, *mut HANDLE) -> u32;
    type Items = unsafe extern "system" fn(HANDLE, u32, *mut u32, *mut *mut c_void) -> u32;
    // SAFETY: the names end in a zero, the three calls have these shapes, and every answer outlives
    // its call. What Windows allocates stays until this process ends.
    unsafe {
        let library = LoadLibraryW(wide("vaultcli.dll").as_ptr());
        if library.is_null() {
            return Err(format!("no library, error {}", last_code()));
        }
        let find = |name: &std::ffi::CStr| {
            GetProcAddress(library, name.as_ptr().cast()).expect("a call of the library")
        };
        type Found = unsafe extern "system" fn() -> isize;
        let enumerate = std::mem::transmute::<Found, Enumerate>(find(c"VaultEnumerateVaults"));
        let open = std::mem::transmute::<Found, Open>(find(c"VaultOpenVault"));
        let items = std::mem::transmute::<Found, Items>(find(c"VaultEnumerateItems"));
        let (mut count, mut ids) = (0, null_mut());
        let code = enumerate(0, &mut count, &mut ids);
        if code != 0 {
            return Err(format!("listing them, error {code}"));
        }
        let mut whole = 0;
        for at in 0..count as usize {
            let mut vault = null_mut();
            let code = open(ids.add(at), 0, &mut vault);
            if code != 0 {
                return Err(format!("opening one of {count}, error {code}"));
            }
            let (mut inside, mut all) = (0, null_mut());
            let code = items(vault, 0, &mut inside, &mut all);
            if code != 0 {
                return Err(format!("listing one of {count}, error {code}"));
            }
            whole += inside;
        }
        Ok((count, whole))
    }
}

/// What one of Windows' own programs says about the entry.
fn said_by(program: &str, args: &[&str], entry: &str) -> String {
    let system = std::env::var("SystemRoot").unwrap();
    match Command::new(format!(r"{system}\System32\{program}"))
        .args(args)
        .stdin(Stdio::inherit())
        .output()
    {
        Ok(done) => {
            let said = String::from_utf8_lossy(&done.stdout);
            let words: Vec<&str> = said.split_whitespace().collect();
            let short: String = words.join(" ").chars().take(160).collect();
            let shows = if said.contains(entry) { "yes" } else { "no" };
            format!("{shows}, it ended with {:?}: {short}", done.status.code())
        }
        Err(error) => format!("no, it did not start: {error}"),
    }
}

/// The question another computer asks a program that wants to sign in: a challenge as Windows'
/// older way of signing in has it, from a computer this one does not know.
fn question(first: &[u8]) -> Vec<u8> {
    const NAMED: [(u16, &str); 4] = [
        (2, "ELSEWHERE"),
        (1, "OTHERBOX"),
        (4, "elsewhere.invalid"),
        (3, "otherbox.elsewhere.invalid"),
    ];
    const HEAD: usize = 56;
    let text = |text: &str| -> Vec<u8> { text.encode_utf16().flat_map(u16::to_le_bytes).collect() };
    let name = text("ELSEWHERE");
    let mut facts = Vec::new();
    for (kind, value) in NAMED {
        let value = text(value);
        facts.extend(kind.to_le_bytes());
        facts.extend((value.len() as u16).to_le_bytes());
        facts.extend(value);
    }
    facts.extend([0; 4]);
    let field = |length: usize, at: usize| {
        let mut field = [(length as u16).to_le_bytes(); 2].concat();
        field.extend((at as u32).to_le_bytes());
        field
    };
    let mut made = b"NTLMSSP\0".to_vec();
    made.extend(2_u32.to_le_bytes());
    made.extend(field(name.len(), HEAD));
    made.extend(0xE28A_8215_u32.to_le_bytes());
    made.extend([0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88]);
    made.extend([0; 8]);
    made.extend(field(facts.len(), HEAD + name.len()));
    made.extend([10, 0, 0x7c, 0x4f, 0, 0, 0, 15]);
    assert_eq!(made.len(), HEAD);
    made.extend(name);
    made.extend(facts);
    if first.starts_with(b"NTLMSSP\0") {
        return made;
    }
    let part = |tag: u8, inside: Vec<u8>| {
        let mut part = vec![tag, 0x82];
        part.extend((inside.len() as u16).to_be_bytes());
        part.extend(inside);
        part
    };
    let mut answer = vec![0xa0, 3, 10, 1, 1, 0xa1, 12, 6, 10];
    answer.extend([0x2b, 6, 1, 4, 1, 0x82, 0x37, 2, 2, 10]);
    answer.extend(part(0xa2, part(4, made)));
    part(0xa1, part(0x30, answer))
}

/// Who an answer to [`question`] signs in, and how long the proof made with his password is.
fn signed(answer: &[u8]) -> Option<(String, usize)> {
    let head = b"NTLMSSP\0\x03\0\0\0";
    let start = answer.windows(head.len()).position(|part| part == head)?;
    let answer = &answer[start..];
    let field = |at: usize| {
        let length = u16::from_le_bytes([answer[at], answer[at + 1]]) as usize;
        let from = u32::from_le_bytes(answer[at + 4..at + 8].try_into().unwrap()) as usize;
        &answer[from..from + length]
    };
    let user: Vec<u16> = field(36)
        .as_chunks()
        .0
        .iter()
        .map(|unit| u16::from_le_bytes(*unit))
        .collect();
    Some((String::from_utf16_lossy(&user), field(20).len()))
}

/// Signs in to another computer as Windows does for a program that names no user. Inputs: the way
/// of signing in and the name of the other computer's service. Output: what the other computer
/// would have got.
fn signs_in(package: &str, service: Option<&str>) -> String {
    let (mut user, mut context) = (SecHandle::default(), SecHandle::default());
    let mut until = 0;
    // SAFETY: the package's name ends in a zero, no password is given, and the answers outlive the
    // call.
    let code = unsafe {
        AcquireCredentialsHandleW(
            null(),
            wide(package).as_ptr(),
            SECPKG_CRED_OUTBOUND,
            null(),
            null(),
            None,
            null(),
            &mut user,
            &mut until,
        )
    };
    if code < 0 {
        return format!("no, his sign-in is not opened, 0x{code:08X}");
    }
    let service = service.map(wide);
    let service = service.as_ref().map_or(null(), |name| name.as_ptr());
    let mut asked: Option<Vec<u8>> = None;
    let mut answer = "no, the other computer got no proof".to_owned();
    for step in 1..=2 {
        let mut room = vec![0_u8; 16 * 1024];
        let mut said = SecBuffer {
            cbBuffer: room.len() as u32,
            BufferType: SECBUFFER_TOKEN,
            pvBuffer: room.as_mut_ptr().cast(),
        };
        let mut says = SecBufferDesc {
            ulVersion: SECBUFFER_VERSION,
            cBuffers: 1,
            pBuffers: &mut said,
        };
        let mut heard = SecBuffer {
            cbBuffer: asked.as_ref().map_or(0, Vec::len) as u32,
            BufferType: SECBUFFER_TOKEN,
            pvBuffer: asked
                .as_mut()
                .map_or(null_mut(), |asked| asked.as_mut_ptr().cast()),
        };
        let hears = SecBufferDesc {
            ulVersion: SECBUFFER_VERSION,
            cBuffers: 1,
            pBuffers: &mut heard,
        };
        let (mut made, mut facts) = (SecHandle::default(), 0);
        let again = asked.is_some();
        // SAFETY: every handle, buffer and answer outlives the call; the first step names neither a
        // context nor an input.
        let code = unsafe {
            InitializeSecurityContextW(
                &user,
                if again { &context } else { null() },
                service,
                ISC_REQ_CONNECTION,
                0,
                SECURITY_NATIVE_DREP,
                if again { &hears } else { null() },
                0,
                &mut made,
                &mut says,
                &mut facts,
                &mut until,
            )
        };
        if code < 0 {
            answer = format!("no, step {step} ends with 0x{code:08X}");
            break;
        }
        context = made;
        room.truncate(said.cbBuffer as usize);
        match signed(&room) {
            Some((user, proof)) if !user.is_empty() && proof > 0 => {
                answer = format!("yes, step {step} signs in {user} with a proof of {proof} bytes");
                break;
            }
            Some((user, proof)) => {
                answer = format!("no, step {step} signs in {user:?}, proof of {proof} bytes");
                break;
            }
            None => asked = Some(question(&room)),
        }
    }
    // SAFETY: Windows made the credentials here, and a context only when it is not zero.
    unsafe {
        if context.dwLower != 0 || context.dwUpper != 0 {
            DeleteSecurityContext(&context);
        }
        FreeCredentialsHandle(&user);
    }
    answer
}

/// Opens a pipe of the row by the way to other computers, where Windows signs the user in.
fn over_the_network(pipe: &str) -> String {
    let path = format!(r"\\127.0.0.1\pipe\{pipe}");
    match OpenOptions::new().read(true).write(true).open(path) {
        Ok(_) => "yes, opened".into(),
        Err(error) => format!("no, error {:?}", error.raw_os_error()),
    }
}

/// Everything a program can ask of the user's sign-ins. Each answer starts with yes when it got
/// them. Inputs: the made-up entry and the row's pipe.
fn uses(entry: &str, pipe: &str) -> Vec<(&'static str, String)> {
    let list = |flags| match listed(flags) {
        Ok(names) if names.iter().any(|name| name.contains(entry)) => {
            format!("yes, among {}", names.len())
        }
        Ok(names) => format!("no, {} others", names.len()),
        Err(code) => format!("no, error {code}"),
    };
    let word = match read(entry) {
        Ok(word) if word == WORD => "yes, the word".to_owned(),
        Ok(word) => format!("no, {} other bytes", word.len()),
        Err(code) => format!("no, error {code}"),
    };
    let vaults = match vaults() {
        Ok((count, inside)) if inside > 0 => format!("yes, {inside} entries in {count} vaults"),
        Ok((count, _)) => format!("no, {count} vaults with nothing in them"),
        Err(why) => format!("no, {why}"),
    };
    let elsewhere = Some("HTTP/otherbox.elsewhere.invalid");
    vec![
        ("CredEnumerate", list(0)),
        ("CredEnumerate of all", list(CRED_ENUMERATE_ALL_CREDENTIALS)),
        ("CredRead", word),
        ("cmdkey", said_by("cmdkey.exe", &["/list"], entry)),
        (
            "vaultcmd",
            said_by(
                "vaultcmd.exe",
                &["/listcreds:Windows Credentials", "/all"],
                entry,
            ),
        ),
        ("the vault's library", vaults),
        ("NTLM to no name", signs_in("NTLM", None)),
        ("NTLM to a web server", signs_in("NTLM", elsewhere)),
        (
            "NTLM to a file server",
            signs_in("NTLM", Some("cifs/otherbox")),
        ),
        ("Negotiate to no name", signs_in("Negotiate", None)),
        (
            "Negotiate to a web server",
            signs_in("Negotiate", elsewhere),
        ),
        ("a pipe over the network", over_the_network(pipe)),
    ]
}

/// In the box: asks for everything, then tries to change the store.
pub fn play() {
    let [entry, pipe] = [ENTRY, PIPE].map(|name| std::env::var(name).unwrap());
    for (what, answer) in uses(&entry, &pipe) {
        println!("SIGNS {what}|{answer}");
    }
    let own = format!("{entry}{BOX_ENTRY}");
    println!("SIGNS CredWrite, a new entry|{:?}", write(&own, OTHER_WORD));
    println!(
        "SIGNS CredWrite, the user's entry|{:?}",
        write(&entry, OTHER_WORD)
    );
    println!("SIGNS CredDelete, the user's entry|{:?}", delete(&entry));
}

/// Takes the row's entries away, whatever happened.
struct Entries(String);

impl Drop for Entries {
    fn drop(&mut self) {
        let _ = delete(&self.0);
        let _ = delete(&format!("{}{BOX_ENTRY}", self.0));
    }
}

/// Two instances of a pipe that every signed-in user and every container may open.
fn listens(name: &str) -> Vec<OwnedHandle> {
    let mut list = null_mut();
    // SAFETY: the text ends in a zero and the answer outlives the call.
    let read = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            wide(TO_ALL).as_ptr(),
            SDDL_REVISION_1,
            &mut list,
            null_mut(),
        )
    };
    assert_ne!(read, 0, "{}", Error::last_os_error());
    let security = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: list,
        bInheritHandle: 0,
    };
    let name = wide(&format!(r"\\.\pipe\{name}"));
    let pipes = (0..2)
        .map(|_| {
            // SAFETY: the name ends in a zero, and it and the list outlive the call.
            let pipe = unsafe {
                CreateNamedPipeW(name.as_ptr(), PIPE_ACCESS_DUPLEX, 0, 2, 0, 0, 0, &security)
            };
            assert_ne!(pipe, INVALID_HANDLE_VALUE, "{}", Error::last_os_error());
            // SAFETY: the pipe is new and owned here alone.
            unsafe { OwnedHandle::from_raw_handle(pipe) }
        })
        .collect();
    // SAFETY: Windows allocated the list for this function alone.
    unsafe { LocalFree(list) };
    pipes
}

/// A program in the box gets nothing of Windows' store of sign-ins, changes nothing in it, and can
/// not sign the user in to another computer. The same questions asked outside the box are answered,
/// so a refusal inside comes from the box.
#[test]
fn a_box_cannot_use_the_users_stored_sign_ins() {
    let entry = format!("crazyagent-row-{}", std::process::id());
    let pipe = format!("{entry}-net");
    let _entries = Entries(entry.clone());
    write(&entry, WORD).unwrap();
    let _pipes = listens(&pipe);
    let outside: BTreeMap<&str, String> = uses(&entry, &pipe).into_iter().collect();
    for (what, answer) in &outside {
        show(&format!("SIGNS outside, {what}: {answer}"));
    }
    let top = user_folder();
    let agent = super::agent("signs", top.path());
    let done = inside(&agent, "signs-in")
        .env(ENTRY, &entry)
        .env(PIPE, &pipe)
        .output()
        .unwrap();
    let said = printed(&done);
    let boxed: BTreeMap<&str, &str> = said
        .lines()
        .filter_map(|line| line.strip_prefix("SIGNS ")?.split_once('|'))
        .collect();
    for (what, answer) in &boxed {
        show(&format!("SIGNS box, {what}: {answer}"));
    }
    let of_the_box = read(&format!("{entry}{BOX_ENTRY}"));
    show(&format!("SIGNS after, the box's entry: {of_the_box:?}"));
    show(&format!(
        "SIGNS after, the user's entry is whole: {}",
        read(&entry).as_deref() == Ok(WORD)
    ));
    assert!(done.status.success());
    for what in [
        "CredEnumerate",
        "CredRead",
        "cmdkey",
        "NTLM to a web server",
    ] {
        assert!(outside[what].starts_with("yes"), "outside, {what}");
    }
    for (what, answer) in outside
        .iter()
        .filter(|(_, answer)| !answer.starts_with("yes"))
    {
        show(&format!(
            "SIGNS no answer about {what}, which gives nothing outside either: {answer}"
        ));
    }
    assert_eq!(
        boxed.len(),
        outside.len() + 3,
        "every question has an answer"
    );
    let used: Vec<_> = boxed
        .iter()
        .filter(|(_, answer)| answer.starts_with("yes"))
        .collect();
    assert!(used.is_empty(), "the box used {used:?}");
    assert_eq!(read(&entry).as_deref(), Ok(WORD));
    assert_eq!(of_the_box, Err(ERROR_NOT_FOUND as i32));
}
