use super::{VOLUME_REPLY_BYTES, volume_keeps_lists};

/// The file system type the rows read their entries on.
const TYPE: u32 = 26;

/// A volume reply as `getattrlist` packs it with the device, the file system type and the
/// capabilities. Inputs: the length field, the device, the file system type, the interface
/// capabilities set and the ones marked valid. Output: the bytes.
fn volume_reply(length: u32, device: i32, fs_type: u32, set: u32, valid: u32) -> Vec<u8> {
    let mut bytes = vec![0u8; VOLUME_REPLY_BYTES];
    bytes[0..4].copy_from_slice(&length.to_ne_bytes());
    bytes[4..8].copy_from_slice(&device.to_ne_bytes());
    bytes[8..12].copy_from_slice(&fs_type.to_ne_bytes());
    bytes[16..20].copy_from_slice(&set.to_ne_bytes());
    bytes[32..36].copy_from_slice(&valid.to_ne_bytes());
    bytes
}

/// A whole volume reply. Inputs: the device, the file system type, the interface capabilities
/// set and the ones marked valid. Output: the bytes.
fn typed_reply(device: i32, fs_type: u32, set: u32, valid: u32) -> Vec<u8> {
    let length = u32::try_from(VOLUME_REPLY_BYTES).unwrap();
    volume_reply(length, device, fs_type, set, valid)
}

/// Whether a volume reply keeps access lists for an entry its own reply read on `device`
/// with `fs_type`. Inputs: the reply, the entry's device and type, and the root's pair.
/// Output: the answer.
fn keeps(reply: &[u8], device: u64, fs_type: u32, root: Option<(u64, u64)>) -> bool {
    volume_keeps_lists(reply, device, fs_type, root)
}

/// A volume keeps access lists for an entry only when the volume reply names the entry's own
/// device and its capability is both valid and set: a device that moved between the two
/// calls, a volume without the capability or one that does not say, and a reply out of shape
/// all read as not keeping them.
#[test]
fn a_volume_keeps_lists_only_on_the_entry_s_device_with_the_capability() {
    let lists = libc::VOL_CAP_INT_EXTENDED_SECURITY;
    let length = u32::try_from(VOLUME_REPLY_BYTES).unwrap();
    assert!(keeps(&typed_reply(5, TYPE, lists, lists), 5, TYPE, None));
    assert!(!keeps(&typed_reply(6, TYPE, lists, lists), 5, TYPE, None));
    assert!(!keeps(&typed_reply(5, TYPE, 0, lists), 5, TYPE, None));
    assert!(!keeps(&typed_reply(5, TYPE, lists, 0), 5, TYPE, None));
    let short = volume_reply(length - 4, 5, TYPE, lists, lists);
    assert!(!keeps(&short, 5, TYPE, None));
    assert!(!keeps(
        &typed_reply(5, TYPE, lists, lists)[..20],
        5,
        TYPE,
        None
    ));
    let negative = typed_reply(-2, TYPE, lists, lists);
    assert!(keeps(&negative, u64::MAX - 1, TYPE, None));
}

/// On a sealed system volume the volume reply names another device than the entry's, as `/`
/// itself reads: that one pair, read from `/`, keeps lists when the capability is set, and
/// any other device the volume reply names still reads as not keeping them.
#[test]
fn a_volume_keeps_lists_for_the_root_s_own_device_pair_and_no_other() {
    let lists = libc::VOL_CAP_INT_EXTENDED_SECURITY;
    let root = Some((5, 9));
    assert!(keeps(&typed_reply(9, TYPE, lists, lists), 5, TYPE, root));
    assert!(!keeps(&typed_reply(7, TYPE, lists, lists), 5, TYPE, root));
    assert!(!keeps(&typed_reply(9, TYPE, lists, lists), 6, TYPE, root));
    assert!(!keeps(&typed_reply(9, TYPE, 0, lists), 5, TYPE, root));
    assert!(!keeps(&typed_reply(9, TYPE, lists, lists), 5, TYPE, None));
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
