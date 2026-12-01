use std::ffi::c_void;

/// A Core Foundation object reference.
pub(crate) type CfRef = *const c_void;

/// An opaque C structure the system exports by address only.
#[repr(C)]
pub(crate) struct Opaque {
    _bytes: [u8; 0],
}

const UTF8: u32 = 0x0800_0100;

#[link(name = "CoreFoundation", kind = "framework")]
#[allow(unsafe_code)]
unsafe extern "C" {
    static kCFTypeDictionaryKeyCallBacks: Opaque;
    static kCFTypeDictionaryValueCallBacks: Opaque;
    static kCFAllocatorNull: CfRef;
    fn CFRelease(object: CfRef);
    fn CFGetRetainCount(object: CfRef) -> isize;
    fn CFDataCreate(allocator: CfRef, bytes: *const u8, length: isize) -> CfRef;
    fn CFStringCreateWithBytes(
        allocator: CfRef,
        bytes: *const u8,
        length: isize,
        encoding: u32,
        external: u8,
    ) -> CfRef;
    fn CFStringCreateWithBytesNoCopy(
        allocator: CfRef,
        bytes: *const u8,
        length: isize,
        encoding: u32,
        external: u8,
        deallocator: CfRef,
    ) -> CfRef;
    fn CFDictionaryCreate(
        allocator: CfRef,
        keys: *const CfRef,
        values: *const CfRef,
        count: isize,
        key_callbacks: *const Opaque,
        value_callbacks: *const Opaque,
    ) -> CfRef;
}

/// One Core Foundation object this crate created or copied, released exactly once on drop.
pub(crate) struct Owned(CfRef);

impl Owned {
    /// Takes ownership of an object a create or copy call returned. Input: the reference.
    /// Output: the owner, none for a null reference.
    pub(crate) fn new(object: CfRef) -> Option<Self> {
        (!object.is_null()).then(|| Self(object))
    }

    /// The reference, valid while this owner lives. Output: the reference.
    pub(crate) fn get(&self) -> CfRef {
        self.0
    }
}

impl Drop for Owned {
    /// Releases the one reference this owner holds. Safety contract of its unsafe call: the
    /// reference is non-null, asserted here, and owned by this value alone, so it is
    /// released once.
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        assert!(!self.0.is_null(), "an owner never holds a null reference");
        unsafe { CFRelease(self.0) };
    }
}

/// A `CFData` with a copy of the bytes. Safety contract of its unsafe call: the slice is
/// valid for its length during the call, which copies it. Input: the bytes. Output: the
/// object, none when it could not be made.
#[allow(unsafe_code)]
pub(crate) fn data(bytes: &[u8]) -> Option<Owned> {
    let length = isize::try_from(bytes.len()).ok()?;
    Owned::new(unsafe { CFDataCreate(std::ptr::null(), bytes.as_ptr(), length) })
}

/// A `CFString` with a copy of the UTF-8 text. Safety contract of its unsafe call: the
/// text is valid for its length during the call, which copies it. Input: the text. Output:
/// the object, none when it could not be made.
#[allow(unsafe_code)]
pub(crate) fn string(text: &str) -> Option<Owned> {
    let length = isize::try_from(text.len()).ok()?;
    Owned::new(unsafe { CFStringCreateWithBytes(std::ptr::null(), text.as_ptr(), length, UTF8, 0) })
}

/// A `CFDictionary` of the given pairs, retaining each key and value. Safety contract of its
/// unsafe call: both arrays are locals of the same length that outlive the call, and every
/// entry is a live Core Foundation object; the callbacks are the system's own statics.
/// Input: the pairs. Output: the object, none when it could not be made.
#[allow(unsafe_code)]
pub(crate) fn dictionary(pairs: &[(CfRef, CfRef)]) -> Option<Owned> {
    let keys: Vec<CfRef> = pairs.iter().map(|pair| pair.0).collect();
    let values: Vec<CfRef> = pairs.iter().map(|pair| pair.1).collect();
    assert!(
        pairs
            .iter()
            .all(|(key, value)| !key.is_null() && !value.is_null())
    );
    let count = isize::try_from(pairs.len()).ok()?;
    Owned::new(unsafe {
        CFDictionaryCreate(
            std::ptr::null(),
            keys.as_ptr(),
            values.as_ptr(),
            count,
            &raw const kCFTypeDictionaryKeyCallBacks,
            &raw const kCFTypeDictionaryValueCallBacks,
        )
    })
}

/// A `CFString` that reads the caller's UTF-8 bytes in place instead of copying them, so a
/// secret has one copy the caller zeroes. It cannot outlive the borrowed text, and it must
/// be the only reference to the string when it is released.
pub(crate) struct Borrowed<'a> {
    object: CfRef,
    text: std::marker::PhantomData<&'a str>,
}

impl Borrowed<'_> {
    /// Takes ownership of a string a no-copy create call returned over borrowed text.
    /// Input: the reference. Output: the owner, none for a null reference.
    pub(crate) fn new(object: CfRef) -> Option<Self> {
        (!object.is_null()).then(|| Self {
            object,
            text: std::marker::PhantomData,
        })
    }

    /// The reference, valid while this value lives. Output: the reference.
    pub(crate) fn get(&self) -> CfRef {
        self.object
    }

    /// How many references the string has; one while only this value holds it. Safety
    /// contract of its unsafe call: the reference is live while this value lives. Output:
    /// the count.
    #[allow(unsafe_code)]
    pub(crate) fn retain_count(&self) -> isize {
        unsafe { CFGetRetainCount(self.object) }
    }
}

impl Drop for Borrowed<'_> {
    /// Releases the string before its text can be zeroed, after asserting nobody else
    /// still holds it, so no reference reads the text once it is gone. Safety contract of
    /// its unsafe call: the reference is non-null, asserted here, and owned by this value
    /// alone.
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        assert!(
            !self.object.is_null(),
            "a borrowed string never holds a null reference"
        );
        assert_eq!(
            self.retain_count(),
            1,
            "a borrowed string is released only when nobody else holds it"
        );
        unsafe { CFRelease(self.object) };
    }
}

/// A `CFString` over the text in place, with no deallocator, so the text stays the
/// caller's to zero after the string is released. Safety contract of its unsafe calls: the
/// text is valid for its length for the borrow `'a`, which the result cannot outlive; the
/// null deallocator is the system's static, so the string never frees the text. Input: the
/// text. Output: the string, none when it could not be made.
#[allow(unsafe_code)]
pub(crate) fn borrowed_string(text: &str) -> Option<Borrowed<'_>> {
    let length = isize::try_from(text.len()).ok()?;
    let object = unsafe {
        CFStringCreateWithBytesNoCopy(
            std::ptr::null(),
            text.as_ptr(),
            length,
            UTF8,
            0,
            kCFAllocatorNull,
        )
    };
    Borrowed::new(object)
}
