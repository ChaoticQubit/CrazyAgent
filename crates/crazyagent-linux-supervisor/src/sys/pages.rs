use super::checked;

/// Pages of this process for the rows that read a program's memory: two with what a row puts there,
/// one with more of it that no read is allowed of, and then an address where nothing is.
pub(crate) struct Pages {
    at: *mut libc::c_void,
    pub(crate) size: usize,
}

impl Pages {
    /// Input: what the first three pages hold, by the size of one.
    pub(crate) fn holding(what: impl Fn(usize) -> Vec<u8>) -> Self {
        // SAFETY: the call only tells a number.
        let size = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
        let size = usize::try_from(size).unwrap();
        let what = what(size);
        assert_eq!(what.len(), 3 * size);
        let (open, own) = (
            libc::PROT_READ | libc::PROT_WRITE,
            libc::MAP_PRIVATE | libc::MAP_ANONYMOUS,
        );
        // SAFETY: a new mapping at an address the kernel picks touches no memory in use.
        let at = unsafe { libc::mmap(std::ptr::null_mut(), 4 * size, open, own, -1, 0) };
        assert_ne!(at, libc::MAP_FAILED);
        // SAFETY: the mapping is four pages long, writable and known to nothing else yet, and no
        // reference leads into it, so three pages are filled, one closed and one given back.
        let told = unsafe {
            std::ptr::copy_nonoverlapping(what.as_ptr(), at.cast::<u8>(), what.len());
            let closed = libc::mprotect(at.byte_add(2 * size), size, libc::PROT_NONE);
            closed + libc::munmap(at.byte_add(3 * size), size)
        };
        checked(libc::c_long::from(told)).unwrap();
        Self { at, size }
    }

    /// The address of a byte of the pages or past them.
    pub(crate) fn address(&self, byte: usize) -> u64 {
        (self.at as usize + byte) as u64
    }
}

impl Drop for Pages {
    fn drop(&mut self) {
        // SAFETY: the three pages are this value's own, and no reference leads into them.
        unsafe { libc::munmap(self.at, 3 * self.size) };
    }
}
