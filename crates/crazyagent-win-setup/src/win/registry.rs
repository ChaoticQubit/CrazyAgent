use super::sys::{Security, wide};
use crate::request::is_account;
use crate::steps::{Drive, Record};
use crate::text::{from_line, from_units, to_line, to_units};
use crazyagent_win_sandbox::places::is_volume_root;
use std::io;
use windows_sys::Win32::Foundation::{
    ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_SUCCESS, WIN32_ERROR,
};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_SET_VALUE, REG_MULTI_SZ, REG_OPTION_NON_VOLATILE,
    RRF_RT_REG_MULTI_SZ, RegCloseKey, RegCreateKeyExW, RegDeleteTreeW, RegGetValueW,
    RegSetValueExW,
};

const KEY: &str = r"SOFTWARE\CrazyAgent Agent Access";
const ACCOUNTS: &str = "Accounts";
const DRIVES: &str = "Drives";
/// SYSTEM and administrators own and change the key; users may read it.
const KEY_SECURITY: &str = "O:BAG:BAD:P(A;CI;KA;;;SY)(A;CI;KA;;;BA)(A;CI;KR;;;BU)";
const VALUE_BYTES_MAX: u32 = 256 * 1024;
const READ_TRIES: usize = 4;

struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: the key is open and owned by this value alone.
        unsafe { RegCloseKey(self.0) };
    }
}

fn checked(code: WIN32_ERROR) -> io::Result<()> {
    if code == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(code.cast_signed()))
    }
}

/// Reads the record from the part of the registry only administrators can change. Output: the
/// record, empty when there is none, or the error.
pub fn read() -> io::Result<Record> {
    let accounts = names(ACCOUNTS)?;
    let drives: Vec<Drive> = names(DRIVES)?
        .iter()
        .map(|line| from_line(line).filter(|drive| is_volume_root(&drive.volume)))
        .collect::<Option<_>>()
        .ok_or(io::ErrorKind::InvalidData)?;
    if !accounts.iter().all(|name| is_account(name)) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(Record { accounts, drives })
}

/// Reads one list of names. Relies on the buffer holding the size passed in bytes. Input: the
/// value's name. Output: the names, none when it is not there, or the error.
fn names(value: &str) -> io::Result<Vec<String>> {
    let (key, value) = (wide(KEY), wide(value));
    let mut units: Vec<u16> = vec![0; 1024];
    for _ in 0..READ_TRIES {
        let mut bytes = (units.len() * 2) as u32;
        // SAFETY: both names are zero-terminated, and the buffer is writable for the size passed.
        let code = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                key.as_ptr(),
                value.as_ptr(),
                RRF_RT_REG_MULTI_SZ,
                std::ptr::null_mut(),
                units.as_mut_ptr().cast(),
                &mut bytes,
            )
        };
        match code {
            ERROR_FILE_NOT_FOUND => return Ok(Vec::new()),
            ERROR_MORE_DATA if bytes <= VALUE_BYTES_MAX => {
                units = vec![0; (bytes as usize).div_ceil(2) + 2];
            }
            code => {
                checked(code)?;
                units.truncate(bytes as usize / 2);
                return from_units(&units).ok_or_else(|| io::ErrorKind::InvalidData.into());
            }
        }
    }
    Err(io::ErrorKind::InvalidData.into())
}

/// Writes the record. Input: the record. Output: nothing, or the error.
pub fn write(record: &Record) -> io::Result<()> {
    let security = Security::new(KEY_SECURITY)?;
    let attributes = security.attributes();
    let mut key: HKEY = std::ptr::null_mut();
    // SAFETY: the name is zero-terminated, and it, the attributes and the answer outlive the call.
    checked(unsafe {
        RegCreateKeyExW(
            HKEY_LOCAL_MACHINE,
            wide(KEY).as_ptr(),
            0,
            std::ptr::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            &attributes,
            &mut key,
            std::ptr::null_mut(),
        )
    })?;
    let key = Key(key);
    let drives = record.drives.iter().map(to_line).collect();
    for (value, names) in [(DRIVES, &drives), (ACCOUNTS, &record.accounts)] {
        let units = to_units(names);
        // SAFETY: the key is open, the name is zero-terminated, and the units are readable for
        // the size passed.
        checked(unsafe {
            RegSetValueExW(
                key.0,
                wide(value).as_ptr(),
                0,
                REG_MULTI_SZ,
                units.as_ptr().cast(),
                (units.len() * 2) as u32,
            )
        })?;
    }
    Ok(())
}

/// Removes the record. Output: nothing, also when there was none, or the error.
pub fn remove() -> io::Result<()> {
    // SAFETY: the name is zero-terminated and outlives the call.
    match unsafe { RegDeleteTreeW(HKEY_LOCAL_MACHINE, wide(KEY).as_ptr()) } {
        ERROR_FILE_NOT_FOUND => Ok(()),
        code => checked(code),
    }
}
