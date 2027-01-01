use super::*;

/// Requests no launch makes, each with what a file system does for one: subvolumes and snapshots
/// of btrfs in both forms and the other number their removal has, its received marks and its
/// defragmentation, subvolumes of bcachefs, a named clone of ocfs2, the exchanges of xfs, ext4 and
/// f2fs, the flags, project, version, verity and encryption of a file, a shared range, the marks
/// of fat, and a whole file system frozen, grown or trimmed.
const REFUSED: [u32; 34] = [
    0x5000_9401,
    0x5000_940e,
    0x5000_940f,
    0x5000_9417,
    0x5000_9418,
    0x5000_943f,
    0x4008_941a,
    0xc0c8_9425,
    0x5000_9402,
    0x4030_9410,
    0x5000_9403,
    0x4020_bc10,
    0x4020_bc11,
    0x4018_6f04,
    0x4028_5881,
    0xc028_660f,
    0xc020_f509,
    0xf501,
    0x4008_6602,
    0x4004_6602,
    0x401c_5820,
    0x4008_7602,
    0x4008_6604,
    0x4080_6685,
    0x800c_6613,
    0xc050_6617,
    0xc018_9436,
    0x4004_7211,
    0xc004_5877,
    0xc018_5879,
    0x4008_6610,
    0x6609,
    1,
    0x4010_e501,
];

/// Requests programs make all day: of a terminal, of any open descriptor, of a socket and a
/// process, and the reading ones and the clones of a file.
const FREE: [u32; 34] = [
    0x5401,
    0x5402,
    0x5404,
    0x540e,
    0x540f,
    0x5410,
    0x5413,
    0x5414,
    0x541b,
    0x5421,
    0x5441,
    0x5450,
    0x5451,
    0x802c_542a,
    0x8004_5430,
    0x4004_5431,
    0x8901,
    0x8903,
    0x8906,
    0x8912,
    0xb702,
    0xff01,
    0x2400,
    0x4008_2102,
    0x8008_8a02,
    0x8010_aa02,
    2,
    0x8008_6601,
    0x8008_7601,
    0x801c_581f,
    0xc020_660b,
    0x4004_9409,
    0x4020_940d,
    0x8004_5200,
];

/// The kernel reads the low word of the register alone, and so does the rule, whatever a caller
/// puts in the high one.
#[test]
fn a_launch_asks_a_file_only_for_what_makes_and_changes_no_name() {
    let high = [0, 0xffff_ffff_0000_0000, 1 << 32];
    for calls in [Calls::X86_64, Calls::AARCH64] {
        for alone in [true, false] {
            let told = |request: u32, high: u64| {
                let args = [3, high | u64::from(request), 0x5401, 0x5401, 0, 0];
                stands(&calls, alone, Call::Ioctl, args)
            };
            for above in high {
                for request in REFUSED {
                    assert_eq!(told(request, above), ERRNO | ENOTTY, "{request:#x}");
                }
                for request in FREE {
                    assert_eq!(told(request, above), ALLOW, "{request:#x}");
                }
            }
        }
    }
}
