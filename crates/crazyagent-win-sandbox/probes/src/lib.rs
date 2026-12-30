#![deny(unsafe_op_in_unsafe_fn)]

//! A library a Node program loads into itself before its own code runs. Node's child pipes get
//! the name Windows allows a container; every other name and every other call stay as they are.
//! It changes only the calling process, which is already in the box.

#[cfg(windows)]
mod pipes {
    use std::ffi::{CStr, c_void};
    use windows_sys::Win32::Foundation::HANDLE;
    use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
    use windows_sys::Win32::Storage::FileSystem::CreateFileA;
    use windows_sys::Win32::System::Diagnostics::Debug::{
        IMAGE_DIRECTORY_ENTRY_IMPORT, IMAGE_NT_HEADERS64,
    };
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::System::Memory::{PAGE_READWRITE, VirtualProtect};
    use windows_sys::Win32::System::Pipes::CreateNamedPipeA;
    use windows_sys::Win32::System::SystemServices::{IMAGE_DOS_HEADER, IMAGE_IMPORT_DESCRIPTOR};

    const NODES: &[u8] = br"\\?\pipe\uv\";
    const ALLOWED: &[u8] = br"\\?\pipe\LOCAL\uv\";
    const BY_NUMBER: u64 = 1 << 63;

    /// The allowed form of one of Node's own pipe names; none for any other name.
    fn allowed(name: *const u8) -> Option<Vec<u8>> {
        if name.is_null() {
            return None;
        }
        // SAFETY: the callers are Windows calls whose contract is a zero-terminated name.
        let name = unsafe { CStr::from_ptr(name.cast()) }.to_bytes_with_nul();
        let rest = name.strip_prefix(NODES)?;
        Some([ALLOWED, rest].concat())
    }

    unsafe extern "system" fn create_named_pipe(
        name: *const u8,
        open: u32,
        mode: u32,
        most: u32,
        out: u32,
        into: u32,
        wait: u32,
        security: *const SECURITY_ATTRIBUTES,
    ) -> HANDLE {
        let own = allowed(name);
        let name = own.as_ref().map_or(name, |own| own.as_ptr());
        // SAFETY: every value is the caller's own, and the changed name outlives the call.
        unsafe { CreateNamedPipeA(name, open, mode, most, out, into, wait, security) }
    }

    unsafe extern "system" fn create_file(
        name: *const u8,
        access: u32,
        share: u32,
        security: *const SECURITY_ATTRIBUTES,
        how: u32,
        flags: u32,
        template: HANDLE,
    ) -> HANDLE {
        let own = allowed(name);
        let name = own.as_ref().map_or(name, |own| own.as_ptr());
        // SAFETY: every value is the caller's own, and the changed name outlives the call.
        unsafe { CreateFileA(name, access, share, security, how, flags, template) }
    }

    /// Points one import of the running program at `ours`. Output: whether it was found.
    ///
    /// # Safety
    /// `ours` takes and gives what the named import does.
    unsafe fn point(import: &CStr, ours: *const c_void) -> bool {
        // SAFETY: Windows keeps the program's image mapped and its headers whole while it runs;
        // every offset below comes from those headers, and only one import slot is written.
        unsafe {
            let base = GetModuleHandleW(std::ptr::null()).cast::<u8>().cast_const();
            let dos = base.cast::<IMAGE_DOS_HEADER>();
            let new = base
                .add((*dos).e_lfanew as usize)
                .cast::<IMAGE_NT_HEADERS64>();
            let table = (*new).OptionalHeader.DataDirectory[IMAGE_DIRECTORY_ENTRY_IMPORT as usize];
            let mut library = base
                .add(table.VirtualAddress as usize)
                .cast::<IMAGE_IMPORT_DESCRIPTOR>();
            while (*library).Name != 0 {
                let names = (*library).Anonymous.OriginalFirstThunk as usize;
                let mut name = base.add(names).cast::<u64>();
                let mut slot = base.add((*library).FirstThunk as usize).cast::<u64>();
                while names != 0 && *name != 0 {
                    let here = *name & BY_NUMBER == 0
                        && CStr::from_ptr(base.add(*name as usize + 2).cast()) == import;
                    if here {
                        let mut old = 0;
                        let place = slot.cast::<c_void>();
                        if VirtualProtect(place, 8, PAGE_READWRITE, &mut old) == 0 {
                            return false;
                        }
                        slot.cast_mut().write(ours as u64);
                        VirtualProtect(place, 8, old, &mut old);
                        return true;
                    }
                    name = name.add(1);
                    slot = slot.add(1);
                }
                library = library.add(1);
            }
            false
        }
    }

    /// The entry Node calls when it loads the library. It throws nothing: with an import missing
    /// Node behaves as it did without the library.
    #[unsafe(no_mangle)]
    pub extern "C" fn napi_register_module_v1(_: *mut c_void, exports: *mut c_void) -> *mut c_void {
        // SAFETY: both functions have the signature of the import they stand in for.
        let done = unsafe {
            point(c"CreateFileA", create_file as *const c_void)
                && point(c"CreateNamedPipeA", create_named_pipe as *const c_void)
        };
        if !done {
            eprintln!("pipes: an import was not found");
        }
        exports
    }
}
