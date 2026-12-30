/// The name of the one capability every agent's container carries and no other program's does.
/// It never changes: entries that name it stay on a computer until CrazyAgent is removed.
pub const CAPABILITY_NAME: &str = "crazyagent.agents";
/// The SID Windows derives from [`CAPABILITY_NAME`], the one an access entry names:
/// `S-1-15-3-1024-` and the SHA-256 of the name in capitals as eight numbers.
pub const CAPABILITY: [u8; 48] = [
    1, 10, 0, 0, 0, 0, 0, 15, 3, 0, 0, 0, 0, 4, 0, 0, 241, 45, 34, 4, 125, 146, 107, 161, 64, 233,
    54, 116, 90, 192, 186, 31, 52, 248, 87, 122, 23, 61, 104, 94, 102, 121, 137, 67, 245, 158, 174,
    137,
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dacl::package;
    use sha2::{Digest, Sha256};

    #[test]
    fn the_capabilitys_identifier_is_the_one_windows_derives_from_its_name() {
        let name: Vec<u8> = CAPABILITY_NAME
            .to_uppercase()
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        assert_eq!(CAPABILITY[16..], Sha256::digest(name)[..]);
        assert_eq!(
            CAPABILITY[..16],
            [1, 10, 0, 0, 0, 0, 0, 15, 3, 0, 0, 0, 0, 4, 0, 0]
        );
        assert!(package(&CAPABILITY));
    }
}
