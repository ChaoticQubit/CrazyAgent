/// The mode of a plain file and of a link, as a zip made on Unix tells them.
pub const PLAIN: u32 = 0o100_644;
pub const LINK: u32 = 0o120_777;

/// A zip archive of entries stored as they are, with no name checked, so that it can hold what
/// no archive program writes. Input: each entry's name, mode and bytes, a link's bytes being
/// what it leads to. Output: the archive.
pub fn zip(entries: &[(&str, u32, &[u8])]) -> Vec<u8> {
    let (mut files, mut listed) = (Vec::new(), Vec::new());
    for (name, mode, bytes) in entries {
        let at = word(files.len());
        let size = word(bytes.len());
        let mut facts = vec![20, 0, 0, 8, 0, 0, 0, 0, 0x21, 0x50];
        facts.extend(crc32(bytes).to_le_bytes());
        facts.extend([size, size].concat());
        facts.extend(&word(name.len())[..2]);
        facts.extend([0, 0]);
        files.extend(b"PK\x03\x04");
        files.extend(&facts);
        files.extend(name.as_bytes());
        files.extend(*bytes);
        listed.extend(b"PK\x01\x02\x14\x03");
        listed.extend(&facts);
        listed.extend([0; 6]);
        listed.extend((mode << 16).to_le_bytes());
        listed.extend(at);
        listed.extend(name.as_bytes());
    }
    let count = &word(entries.len())[..2];
    let (size, at) = (word(listed.len()), word(files.len()));
    files.extend(listed);
    files.extend(b"PK\x05\x06\0\0\0\0");
    files.extend([count, count, &size, &at, &[0, 0]].concat());
    files
}

fn word(length: usize) -> [u8; 4] {
    u32::try_from(length)
        .expect("a small archive")
        .to_le_bytes()
}

fn crc32(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(u32::MAX, |sum, byte| {
        (0..8).fold(sum ^ u32::from(*byte), |sum, _| {
            (sum >> 1) ^ (0xEDB8_8320 & (sum & 1).wrapping_neg())
        })
    })
}
