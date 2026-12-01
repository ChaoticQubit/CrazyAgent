use std::ffi::c_void;

/// A Core Foundation object reference.
pub(crate) type CfRef = *const c_void;

/// An opaque C structure the system exports by address only.
#[repr(C)]
pub(crate) struct Opaque {
    _bytes: [u8; 0],
}

const UTF8: u32 = 0x0800_0100;
const SINT32: isize = 3;

#[link(name = "CoreFoundation", kind = "framework")]
#[allow(unsafe_code)]
unsafe extern "C" {
    static kCFTypeDictionaryKeyCallBacks: Opaque;
    static kCFTypeDictionaryValueCallBacks: Opaque;
    fn CFRelease(object: CfRef);
    fn CFDataCreate(allocator: CfRef, bytes: *const u8, length: isize) -> CfRef;
    fn CFStringCreateWithBytes(
        allocator: CfRef,
        bytes: *const u8,
        length: isize,
        encoding: u32,
        external: u8,
    ) -> CfRef;
    fn CFNumberCreate(allocator: CfRef, kind: isize, value: *const c_void) -> CfRef;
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
        (!object.is_null()).then_some(Self(object))
    }

    /// The reference, valid while this owner lives. Output: the reference.
    pub(crate) fn get(&self) -> CfRef {
        self.0
    }
}

impl Drop for Owned {
    /// Releases the one reference this owner holds. Safety contract of its unsafe call: the
    /// reference is non-null and owned by this value alone, so it is released once.
    #[allow(unsafe_code)]
    fn drop(&mut self) {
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

/// A `CFNumber` holding a 32-bit integer. Safety contract of its unsafe call: the value is
/// a local that outlives the call, which copies it. Input: the value. Output: the object,
/// none when it could not be made.
#[allow(unsafe_code)]
pub(crate) fn number(value: i32) -> Option<Owned> {
    Owned::new(unsafe { CFNumberCreate(std::ptr::null(), SINT32, (&raw const value).cast()) })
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
