use std::fs::File;
use std::io;
use std::os::windows::io::AsRawHandle;
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, FILE_ID_INFO, FileIdInfo, GetFileInformationByHandle,
    GetFileInformationByHandleEx,
};

/// The identity of an open file, in the role a device and inode pair plays on unix: its
/// volume's serial number and its file index on that volume, read from the handle, so it
/// names what was opened whatever the path does afterwards. Relies on `file` staying open
/// for the call and on the out pointer naming a live, zeroed struct of the size Windows
/// writes. Input: the open file. Output: (volume serial, file index), or the I/O error.
pub fn file_id(file: &File) -> io::Result<(u64, u64)> {
    let mut information = BY_HANDLE_FILE_INFORMATION::default();
    let read = unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut information) };
    if read == 0 {
        return Err(io::Error::last_os_error());
    }
    let index =
        (u64::from(information.nFileIndexHigh) << 32) | u64::from(information.nFileIndexLow);
    Ok((u64::from(information.dwVolumeSerialNumber), index))
}

/// Says whether two open handles name the same file, by volume serial number and 128-bit
/// file id, the twin of comparing `dev` and `ino` on Unix. Inputs: both handles. Output:
/// the answer, or the Windows error.
pub fn same(one: &File, other: &File) -> io::Result<bool> {
    Ok(id(one)? == id(other)?)
}

/// Reads an open object's volume serial number and 128-bit file id. Relies on the handle
/// staying open for the call and on the buffer being one whole `FILE_ID_INFO`. Input: the
/// handle. Output: both, or the Windows error.
pub(super) fn id(object: &File) -> io::Result<(u64, [u8; 16])> {
    let mut information = FILE_ID_INFO::default();
    // SAFETY: the handle stays open for the call, which writes one whole record to `information`.
    let read = unsafe {
        GetFileInformationByHandleEx(
            object.as_raw_handle(),
            FileIdInfo,
            (&raw mut information).cast(),
            size_of::<FILE_ID_INFO>() as u32,
        )
    };
    if read == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((
        information.VolumeSerialNumber,
        information.FileId.Identifier,
    ))
}
