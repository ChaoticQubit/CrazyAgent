use super::sys::{wide, wide_path};
use crate::request::Ended;
use crazyagent_win_sandbox::{private, system_folder};
use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::io;
use std::os::windows::ffi::OsStringExt;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use windows_sys::Win32::Foundation::{ERROR_CANCELLED, WAIT_OBJECT_0};
use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;
use windows_sys::Win32::System::ProcessStatus::K32GetMappedFileNameW;
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetExitCodeProcess, WaitForSingleObject,
};
use windows_sys::Win32::UI::Shell::{
    SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
    ShellExecuteExW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

const NAME_UNITS_MAX: usize = 32768;
/// The longest the approved run may take.
const RUN_MS_MAX: u32 = 5 * 60 * 1000;

/// This process's own program, held so that nobody can write, rename or remove it.
pub struct Held {
    path: PathBuf,
    _file: File,
}

impl Held {
    /// The program's real path, which leads to the held file while this value lives. Output: the
    /// path.
    pub fn path(&self) -> &Path {
        &self.path
    }
}

/// Holds the file this process runs from. A file that was put in its place since the start is
/// refused: the one held must be the one Windows runs. Output: the held program, or why it is
/// not certain.
pub fn own_program() -> io::Result<Held> {
    let file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(std::env::current_exe()?)?;
    let running = OpenOptions::new().read(true).open(mapped()?)?;
    if !private::same(&file, &running)? {
        return Err(io::Error::other("another file took this program's place"));
    }
    let place = String::from_utf16(&private::place(&file)?)
        .map_err(|_| io::Error::from(io::ErrorKind::InvalidData))?;
    let path = place
        .strip_prefix(r"\\?\")
        .filter(|path| path.as_bytes().get(1) == Some(&b':'))
        .ok_or_else(|| io::Error::other("this program is not on a drive of this computer"))?;
    Ok(Held {
        path: path.into(),
        _file: file,
    })
}

/// The file Windows runs this process from, by the name it has now. Output: a path that opens
/// it, or the error.
fn mapped() -> io::Result<PathBuf> {
    let mut units = vec![0_u16; NAME_UNITS_MAX];
    // SAFETY: the address lies in this process's own program, and the buffer is writable for the
    // size passed.
    let length = unsafe {
        K32GetMappedFileNameW(
            GetCurrentProcess(),
            (mapped as fn() -> io::Result<PathBuf>) as *const core::ffi::c_void,
            units.as_mut_ptr(),
            units.len() as u32,
        )
    } as usize;
    if length == 0 || length >= units.len() {
        return Err(io::Error::last_os_error());
    }
    let mut path = OsString::from(r"\\?\GLOBALROOT");
    path.push(OsString::from_wide(&units[..length]));
    Ok(path.into())
}

/// Asks Windows for an administrator's approval and runs a program with it, then waits for its
/// end. Windows shows its own question, once. The caller answers for the file: nobody but an
/// administrator can change it, or it is held. Inputs: the program, the word for what to do and
/// the account it is for, both plain. Output: how the run ended, or the error.
pub fn run(program: &Path, word: &str, account: &str) -> io::Result<Ended> {
    assert!(crate::request::is_account(account));
    assert!(word.bytes().all(|byte| byte.is_ascii_lowercase()));
    let program = wide_path(program)?;
    let folder = wide_path(&system_folder()?)?;
    let (verb, words) = (wide("runas"), wide(&format!("{word} {account}")));
    // SAFETY: the call takes nothing.
    let window = unsafe { GetForegroundWindow() };
    let mut asked = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        hwnd: window,
        lpVerb: verb.as_ptr(),
        lpFile: program.as_ptr(),
        lpParameters: words.as_ptr(),
        lpDirectory: folder.as_ptr(),
        nShow: 0,
        ..Default::default()
    };
    // SAFETY: every text is zero-terminated and outlives the call, and the structure names its
    // own size.
    if unsafe { ShellExecuteExW(&mut asked) } == 0 {
        let error = io::Error::last_os_error();
        return if error.raw_os_error() == Some(ERROR_CANCELLED.cast_signed()) {
            Ok(Ended::Declined)
        } else {
            Err(error)
        };
    }
    if asked.hProcess.is_null() {
        return Err(io::Error::other("Windows gave no process to wait for"));
    }
    // SAFETY: the call above gave this handle, and nothing else owns it.
    let process = unsafe { OwnedHandle::from_raw_handle(asked.hProcess) };
    // SAFETY: the handle is live for the call.
    if unsafe { WaitForSingleObject(process.as_raw_handle(), RUN_MS_MAX) } != WAIT_OBJECT_0 {
        return Err(io::ErrorKind::TimedOut.into());
    }
    let mut code = 0_u32;
    // SAFETY: the handle is live and the answer outlives the call.
    if unsafe { GetExitCodeProcess(process.as_raw_handle(), &mut code) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(match code {
        code if code == Ended::Done as u32 => Ended::Done,
        code if code == Ended::Partly as u32 => Ended::Partly,
        _ => Ended::Failed,
    })
}
