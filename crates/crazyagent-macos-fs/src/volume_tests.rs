use super::volume_keeps_lists;

/// The bytes of a volume reply that carries the file system type: the length, the device, the
/// type and the capabilities.
const TYPED_BYTES: usize = 4 + 4 + 4 + 32;

/// A volume reply as `getattrlist` packs it when the type is asked with the device and the
/// capabilities. Inputs: the device, the file system type, the interface capabilities set and
/// the ones marked valid. Output: the bytes.
fn typed_reply(device: i32, fs_type: u32, set: u32, valid: u32) -> Vec<u8> {
    let mut bytes = vec![0u8; TYPED_BYTES];
    let length = u32::try_from(TYPED_BYTES).unwrap();
    bytes[0..4].copy_from_slice(&length.to_ne_bytes());
    bytes[4..8].copy_from_slice(&device.to_ne_bytes());
    bytes[8..12].copy_from_slice(&fs_type.to_ne_bytes());
    bytes[16..20].copy_from_slice(&set.to_ne_bytes());
    bytes[32..36].copy_from_slice(&valid.to_ne_bytes());
    bytes
}

/// Whether a typed volume reply keeps access lists for an entry its own reply read on
/// `device` with `fs_type`. Inputs: the reply, the entry's device and type, and the root's
/// pair. Output: the answer.
fn keeps(reply: &[u8], device: u64, fs_type: u32, root: Option<(u64, u64)>) -> bool {
    assert_eq!(reply.len(), TYPED_BYTES);
    let _ = fs_type;
    let mut untyped = reply[..8].to_vec();
    untyped.extend_from_slice(&reply[12..]);
    let length = u32::try_from(untyped.len()).unwrap();
    untyped[0..4].copy_from_slice(&length.to_ne_bytes());
    volume_keeps_lists(&untyped, device, root)
}

/// A volume keeps access lists for an entry only when the volume reply names the entry's own
/// file system type as well as its device: a volume swapped for one of another type that
/// reuses the device, in either direction, reads as not keeping them, on the entry's own
/// device and on the root's pair alike.
#[test]
fn a_volume_keeps_lists_only_for_the_entry_s_own_file_system_type() {
    let lists = libc::VOL_CAP_INT_EXTENDED_SECURITY;
    assert!(keeps(&typed_reply(5, 26, lists, lists), 5, 26, None));
    assert!(!keeps(&typed_reply(5, 29, lists, lists), 5, 26, None));
    assert!(!keeps(&typed_reply(5, 26, lists, lists), 5, 29, None));
    assert!(keeps(
        &typed_reply(9, 26, lists, lists),
        5,
        26,
        Some((5, 9))
    ));
    assert!(!keeps(
        &typed_reply(9, 29, lists, lists),
        5,
        26,
        Some((5, 9))
    ));
}

/// An entry reply that does not return the file system id is refused, as one missing its
/// device is: the volume answer for the entry is judged against that id, so a reply without
/// it is never read as an entry.
#[test]
fn an_entry_reply_without_its_file_system_id_is_refused() {
    let fixed = 4 + 20 + 4 + 8 + 16 + 8 + 8;
    let returned = libc::ATTR_CMN_RETURNED_ATTRS
        | libc::ATTR_CMN_DEVID
        | libc::ATTR_CMN_CHGTIME
        | libc::ATTR_CMN_FILEID;
    let mut bytes = vec![0u8; fixed];
    bytes[0..4].copy_from_slice(&u32::try_from(fixed).unwrap().to_ne_bytes());
    bytes[4..8].copy_from_slice(&returned.to_ne_bytes());
    bytes[24..28].copy_from_slice(&5i32.to_ne_bytes());
    assert!(super::entry_reply(&bytes).is_err());
}
