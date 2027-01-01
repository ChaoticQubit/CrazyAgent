#![forbid(unsafe_code)]

pub const ARCH_X86_64: u32 = 0xc000_003e;
pub const ARCH_AARCH64: u32 = 0xc000_00b7;
pub const ALLOW: u32 = 0x7fff_0000;
pub const NOTIFY: u32 = 0x7fc0_0000;
pub const KILL_PROCESS: u32 = 0x8000_0000;
pub const ERRNO: u32 = 0x0005_0000;
pub const X32_BIT: u32 = 0x4000_0000;
pub const ENOSYS: u32 = 38;
pub const EOPNOTSUPP: u32 = 95;
pub const EPERM: u32 = 1;
pub const EACCES: u32 = 13;
pub const ENOTTY: u32 = 25;
pub const O_CREAT: u32 = 0o100;
pub const O_WRITES: u32 = 0o1103;
pub const MSG_FASTOPEN: u32 = 0x2000_0000;
pub const F_SETOWN: u32 = 8;
pub const F_SETOWN_EX: u32 = 15;
pub const FIOSETOWN: u32 = 0x8901;
pub const SIOCSPGRP: u32 = 0x8902;
pub const CLONE_NEWNS: u32 = 0x0002_0000;
/// The bit of a socket type that a datagram socket (2) and a raw one (3), which a Unix-domain pair
/// takes as a datagram one, have and a stream (1), a sequenced packet socket (5) and the flags
/// beside the type have not.
pub const SOCK_DATAGRAM: u32 = 2;
pub const PROGRAM_MAX: usize = 4096;

const LOAD: u16 = 0x20;
const JUMP_EQUAL: u16 = 0x15;
const JUMP_AT_LEAST: u16 = 0x35;
const JUMP_ANY_SET: u16 = 0x45;
const AND: u16 = 0x54;
const RETURN: u16 = 0x06;
const NR_AT: u32 = 0;
const ARCH_AT: u32 = 4;
const ARGS_AT: u32 = 16;

/// One classic BPF instruction as seccomp reads it: the operation, the two relative jumps
/// and the operand. The same layout as the kernel's `sock_filter`, kept apart from it so
/// the program is built and checked on every system.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Insn {
    pub code: u16,
    pub jt: u8,
    pub jf: u8,
    pub k: u32,
}

/// A system call the supervisor's filter names, whichever number an architecture gives it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Call {
    Connect,
    Sendto,
    Sendmsg,
    Sendmmsg,
    Open,
    Openat,
    Openat2,
    Creat,
    Mkdir,
    Mkdirat,
    Mknod,
    Mknodat,
    Symlink,
    Symlinkat,
    Link,
    Linkat,
    Rename,
    Renameat,
    Renameat2,
    Unlink,
    Unlinkat,
    Rmdir,
    Truncate,
    OpenByHandleAt,
    Chmod,
    Fchmod,
    Fchmodat,
    Fchmodat2,
    Chown,
    Fchown,
    Lchown,
    Fchownat,
    Utime,
    Utimes,
    Futimesat,
    Utimensat,
    Setxattr,
    Lsetxattr,
    Fsetxattr,
    Removexattr,
    Lremovexattr,
    Fremovexattr,
    Setxattrat,
    Removexattrat,
    Kill,
    Tkill,
    Tgkill,
    RtSigqueueinfo,
    RtTgsigqueueinfo,
    PidfdSendSignal,
    Fcntl,
    Ioctl,
    Mount,
    Umount2,
    PivotRoot,
    OpenTree,
    MoveMount,
    Fsopen,
    Fsconfig,
    Fsmount,
    Fspick,
    MountSetattr,
    OpenTreeAttr,
    Unshare,
    Setns,
    Clone,
    Clone3,
    Prlimit64,
    SchedSetparam,
    SchedSetscheduler,
    SchedSetaffinity,
    SchedSetattr,
    Setpriority,
    IoprioSet,
    AddKey,
    RequestKey,
    Keyctl,
    Semget,
    Semop,
    Semtimedop,
    Semctl,
    Msgget,
    Msgsnd,
    Msgrcv,
    Msgctl,
    MqOpen,
    MqUnlink,
    Socketpair,
}

/// The calls that make a new name in a folder whatever their arguments say.
pub const CREATING: [Call; 12] = [
    Call::Creat,
    Call::Mkdir,
    Call::Mkdirat,
    Call::Mknod,
    Call::Mknodat,
    Call::Symlink,
    Call::Symlinkat,
    Call::Link,
    Call::Linkat,
    Call::Rename,
    Call::Renameat,
    Call::Renameat2,
];

/// The calls that remove an entry or cut a file by its name, which a held entry never
/// allows (DEC-185 S2).
pub const REMOVING: [Call; 4] = [Call::Unlink, Call::Unlinkat, Call::Rmdir, Call::Truncate];

/// The calls that change a file's mode, owner or times, which the supervisor makes itself
/// on a file it judged (DEC-185 S2a, S2b). `fchmodat2` is refused instead, so the C
/// library falls back to these.
pub const CHANGING: [Call; 11] = [
    Call::Chmod,
    Call::Fchmod,
    Call::Fchmodat,
    Call::Chown,
    Call::Fchown,
    Call::Lchown,
    Call::Fchownat,
    Call::Utime,
    Call::Utimes,
    Call::Futimesat,
    Call::Utimensat,
];

/// The calls that set or remove an extended attribute, refused whole under the held guard and
/// the change guard with the answer a filesystem without extended attributes gives (DEC-185 S2a).
pub const MARKING: [Call; 8] = [
    Call::Setxattr,
    Call::Lsetxattr,
    Call::Fsetxattr,
    Call::Removexattr,
    Call::Lremovexattr,
    Call::Fremovexattr,
    Call::Setxattrat,
    Call::Removexattrat,
];

/// The calls that send a signal to a process, a thread or a process group.
pub const SIGNALLING: [Call; 6] = [
    Call::Kill,
    Call::Tkill,
    Call::Tgkill,
    Call::RtSigqueueinfo,
    Call::RtTgsigqueueinfo,
    Call::PidfdSendSignal,
];

/// The calls that make, change or place a mount.
pub const MOUNTING: [Call; 11] = [
    Call::Mount,
    Call::Umount2,
    Call::PivotRoot,
    Call::OpenTree,
    Call::OpenTreeAttr,
    Call::MoveMount,
    Call::Fsopen,
    Call::Fsconfig,
    Call::Fsmount,
    Call::Fspick,
    Call::MountSetattr,
];

/// The calls that change how a process named by its id runs: its limits, its processors, its
/// scheduling and its priorities. The kernel lets one process of a user do so to every other.
pub const STEERING: [Call; 7] = [
    Call::Prlimit64,
    Call::SchedSetaffinity,
    Call::SchedSetscheduler,
    Call::SchedSetparam,
    Call::SchedSetattr,
    Call::Setpriority,
    Call::IoprioSet,
];

/// The calls that reach the kernel's keyrings, which hold what other programs of the user put there.
pub const KEYS: [Call; 3] = [Call::AddKey, Call::RequestKey, Call::Keyctl];

/// The calls that reach a System V semaphore or message queue, whose numbers a program may guess, and
/// those that open or remove a POSIX message queue by name. All programs of a user in one IPC
/// namespace share them. System V shared memory is not among them.
pub const QUEUES: [Call; 10] = [
    Call::Semget,
    Call::Semop,
    Call::Semtimedop,
    Call::Semctl,
    Call::Msgget,
    Call::Msgsnd,
    Call::Msgrcv,
    Call::Msgctl,
    Call::MqOpen,
    Call::MqUnlink,
];

/// The kinds of `ioctl` request, the second byte of a number, that no file system answers: of a
/// terminal and of any open descriptor (`T`), a socket, an event poll, a performance counter, a
/// seccomp listener, a page fault handler, a namespace and a process.
pub const ASKING: [u32; 8] = [0x54, 0x89, 0x8a, 0x24, 0x21, 0xaa, 0xb7, 0xff];

/// The requests a launch makes of a file or a folder: its block size, its flags, version, project and
/// extents, all for reading, the two that clone another file's bytes into one opened for writing, and
/// how much randomness there is.
pub const ASKED: [u32; 8] = [
    2,
    0x8008_6601,
    0x8008_7601,
    0x801c_581f,
    0xc020_660b,
    0x4004_9409,
    0x4020_940d,
    0x8004_5200,
];

/// One architecture's system call numbers: its audit id, whether it has the x32 number
/// space beside its own, and the number of each [`Call`] it has. An architecture without
/// the calls that take no folder descriptor leaves them out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Calls {
    pub arch: u32,
    pub x32: bool,
    pub numbers: &'static [(Call, u32)],
}

impl Calls {
    pub const X86_64: Self = Self {
        arch: ARCH_X86_64,
        x32: true,
        numbers: &[
            (Call::Open, 2),
            (Call::Ioctl, 16),
            (Call::Connect, 42),
            (Call::Sendto, 44),
            (Call::Sendmsg, 46),
            (Call::Socketpair, 53),
            (Call::Clone, 56),
            (Call::Kill, 62),
            (Call::Semget, 64),
            (Call::Semop, 65),
            (Call::Semctl, 66),
            (Call::Msgget, 68),
            (Call::Msgsnd, 69),
            (Call::Msgrcv, 70),
            (Call::Msgctl, 71),
            (Call::Fcntl, 72),
            (Call::Truncate, 76),
            (Call::Rename, 82),
            (Call::Mkdir, 83),
            (Call::Rmdir, 84),
            (Call::Creat, 85),
            (Call::Link, 86),
            (Call::Unlink, 87),
            (Call::Symlink, 88),
            (Call::Chmod, 90),
            (Call::Fchmod, 91),
            (Call::Chown, 92),
            (Call::Fchown, 93),
            (Call::Lchown, 94),
            (Call::RtSigqueueinfo, 129),
            (Call::Utime, 132),
            (Call::Mknod, 133),
            (Call::Setpriority, 141),
            (Call::SchedSetparam, 142),
            (Call::SchedSetscheduler, 144),
            (Call::PivotRoot, 155),
            (Call::Mount, 165),
            (Call::Umount2, 166),
            (Call::Setxattr, 188),
            (Call::Lsetxattr, 189),
            (Call::Fsetxattr, 190),
            (Call::Removexattr, 197),
            (Call::Lremovexattr, 198),
            (Call::Fremovexattr, 199),
            (Call::Tkill, 200),
            (Call::SchedSetaffinity, 203),
            (Call::Semtimedop, 220),
            (Call::Tgkill, 234),
            (Call::Utimes, 235),
            (Call::MqOpen, 240),
            (Call::MqUnlink, 241),
            (Call::AddKey, 248),
            (Call::RequestKey, 249),
            (Call::Keyctl, 250),
            (Call::IoprioSet, 251),
            (Call::Openat, 257),
            (Call::Mkdirat, 258),
            (Call::Mknodat, 259),
            (Call::Fchownat, 260),
            (Call::Futimesat, 261),
            (Call::Unlinkat, 263),
            (Call::Renameat, 264),
            (Call::Linkat, 265),
            (Call::Symlinkat, 266),
            (Call::Fchmodat, 268),
            (Call::Unshare, 272),
            (Call::Utimensat, 280),
            (Call::RtTgsigqueueinfo, 297),
            (Call::Prlimit64, 302),
            (Call::OpenByHandleAt, 304),
            (Call::Sendmmsg, 307),
            (Call::Setns, 308),
            (Call::SchedSetattr, 314),
            (Call::Renameat2, 316),
            (Call::PidfdSendSignal, 424),
            (Call::OpenTree, 428),
            (Call::MoveMount, 429),
            (Call::Fsopen, 430),
            (Call::Fsconfig, 431),
            (Call::Fsmount, 432),
            (Call::Fspick, 433),
            (Call::Clone3, 435),
            (Call::Openat2, 437),
            (Call::MountSetattr, 442),
            (Call::Fchmodat2, 452),
            (Call::Setxattrat, 463),
            (Call::Removexattrat, 466),
            (Call::OpenTreeAttr, 467),
        ],
    };

    pub const AARCH64: Self = Self {
        arch: ARCH_AARCH64,
        x32: false,
        numbers: &[
            (Call::Setxattr, 5),
            (Call::Lsetxattr, 6),
            (Call::Fsetxattr, 7),
            (Call::Removexattr, 14),
            (Call::Lremovexattr, 15),
            (Call::Fremovexattr, 16),
            (Call::Fcntl, 25),
            (Call::Ioctl, 29),
            (Call::IoprioSet, 30),
            (Call::Mknodat, 33),
            (Call::Mkdirat, 34),
            (Call::Unlinkat, 35),
            (Call::Symlinkat, 36),
            (Call::Linkat, 37),
            (Call::Renameat, 38),
            (Call::Umount2, 39),
            (Call::Mount, 40),
            (Call::PivotRoot, 41),
            (Call::Truncate, 45),
            (Call::Fchmod, 52),
            (Call::Fchmodat, 53),
            (Call::Fchownat, 54),
            (Call::Fchown, 55),
            (Call::Openat, 56),
            (Call::Utimensat, 88),
            (Call::Unshare, 97),
            (Call::SchedSetparam, 118),
            (Call::SchedSetscheduler, 119),
            (Call::SchedSetaffinity, 122),
            (Call::Kill, 129),
            (Call::Tkill, 130),
            (Call::Tgkill, 131),
            (Call::RtSigqueueinfo, 138),
            (Call::Setpriority, 140),
            (Call::MqOpen, 180),
            (Call::MqUnlink, 181),
            (Call::Msgget, 186),
            (Call::Msgctl, 187),
            (Call::Msgrcv, 188),
            (Call::Msgsnd, 189),
            (Call::Semget, 190),
            (Call::Semctl, 191),
            (Call::Semtimedop, 192),
            (Call::Semop, 193),
            (Call::Socketpair, 199),
            (Call::Connect, 203),
            (Call::Sendto, 206),
            (Call::Sendmsg, 211),
            (Call::AddKey, 217),
            (Call::RequestKey, 218),
            (Call::Keyctl, 219),
            (Call::Clone, 220),
            (Call::RtTgsigqueueinfo, 240),
            (Call::Prlimit64, 261),
            (Call::OpenByHandleAt, 265),
            (Call::Setns, 268),
            (Call::Sendmmsg, 269),
            (Call::SchedSetattr, 274),
            (Call::Renameat2, 276),
            (Call::PidfdSendSignal, 424),
            (Call::OpenTree, 428),
            (Call::MoveMount, 429),
            (Call::Fsopen, 430),
            (Call::Fsconfig, 431),
            (Call::Fsmount, 432),
            (Call::Fspick, 433),
            (Call::Clone3, 435),
            (Call::Openat2, 437),
            (Call::MountSetattr, 442),
            (Call::Fchmodat2, 452),
            (Call::Setxattrat, 463),
            (Call::Removexattrat, 466),
            (Call::OpenTreeAttr, 467),
        ],
    };

    /// The table of the architecture this program was built for. Output: the table, or
    /// none on an architecture the supervisor does not know, where no agent is supervised.
    pub fn host() -> Option<Self> {
        match std::env::consts::ARCH {
            "x86_64" => Some(Self::X86_64),
            "aarch64" => Some(Self::AARCH64),
            _ => None,
        }
    }

    /// The number this architecture gives a call. Input: the call. Output: its number, or
    /// none where the architecture has no such call.
    pub fn number(&self, call: Call) -> Option<u32> {
        let found = self.numbers.iter().find(|(named, _)| *named == call);
        found.map(|(_, number)| *number)
    }

    /// The call a number names here. Input: the number a notification carries. Output:
    /// the call, or none for a number the filter never traps.
    pub fn call(&self, number: u32) -> Option<Call> {
        let found = self.numbers.iter().find(|(_, own)| *own == number);
        found.map(|(call, _)| *call)
    }
}

/// Which guards an agent's filter carries: the connect guard (a port on this computer is
/// reached on loopback only), the create guard (no new `.git` entry), the signal guard
/// (signals stay inside the agent), the held guard (no write, move, link or removal of
/// a held entry, DEC-185 S2), the steer guard (the limits and priorities of no process
/// outside the agent change, [`STEERING`]) and the change guard (the mode, owner, times and
/// extended attributes of no file outside the agent's writable places change).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Guards {
    pub connect: bool,
    pub create: bool,
    pub signal: bool,
    pub held: bool,
    pub steer: bool,
    pub change: bool,
}

/// What a rule asks of a call's arguments, read from the registers only: nothing, any bit
/// of a mask set in the low word of an argument, that word equal to a value, or that word a request
/// neither among `values` nor of one of `kinds`, its second byte.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Test {
    Always,
    AnySet {
        arg: u8,
        mask: u32,
    },
    Equals {
        arg: u8,
        value: u32,
    },
    Unlisted {
        arg: u8,
        values: &'static [u32],
        kinds: &'static [u32],
    },
}

/// One line of the filter: a call, what its registers must show, and what seccomp then
/// returns for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rule {
    pub call: Call,
    pub test: Test,
    pub action: u32,
}

/// The rules the chosen guards need. A call whose deciding argument lies behind a pointer
/// is never tested here: it is trapped whole, or refused whole where a trap could not be
/// served (`openat2`, `open_by_handle_at`, `fchmodat2`, the extended attribute calls, a
/// send that opens a connection). Under the held guard every open that may write is
/// trapped, not only one that may create; the change guard traps the calls of [`CHANGING`]
/// alone. Input: the guards. Output: the rules.
pub fn rules(guards: Guards) -> Vec<Rule> {
    let mut rules = Vec::new();
    let mut add = |call, test, action| rules.push(Rule { call, test, action });
    if guards.connect {
        let opens = |arg| Test::AnySet {
            arg,
            mask: MSG_FASTOPEN,
        };
        add(Call::Connect, Test::Always, NOTIFY);
        add(Call::Sendto, opens(3), ERRNO | EOPNOTSUPP);
        add(Call::Sendmsg, opens(2), ERRNO | EOPNOTSUPP);
        add(Call::Sendmmsg, opens(3), ERRNO | EOPNOTSUPP);
    }
    if guards.create || guards.held {
        let mask = if guards.held { O_WRITES } else { O_CREAT };
        let opens = |arg| Test::AnySet { arg, mask };
        for call in CREATING {
            add(call, Test::Always, NOTIFY);
        }
        add(Call::Open, opens(1), NOTIFY);
        add(Call::Openat, opens(2), NOTIFY);
        add(Call::Openat2, Test::Always, ERRNO | ENOSYS);
    }
    if guards.held {
        for call in REMOVING {
            add(call, Test::Always, NOTIFY);
        }
        add(Call::OpenByHandleAt, Test::Always, ERRNO | EPERM);
    }
    if guards.held || guards.change {
        for call in CHANGING {
            add(call, Test::Always, NOTIFY);
        }
        for call in MARKING {
            add(call, Test::Always, ERRNO | EOPNOTSUPP);
        }
        add(Call::Fchmodat2, Test::Always, ERRNO | ENOSYS);
    }
    if guards.signal {
        for call in SIGNALLING {
            add(call, Test::Always, NOTIFY);
        }
        for value in [F_SETOWN, F_SETOWN_EX] {
            add(Call::Fcntl, Test::Equals { arg: 1, value }, NOTIFY);
        }
        for value in [FIOSETOWN, SIOCSPGRP] {
            add(Call::Ioctl, Test::Equals { arg: 1, value }, NOTIFY);
        }
    }
    if guards.steer {
        rules.extend(steering(NOTIFY));
    }
    rules
}

/// The rules for a call of [`STEERING`] that names anyone but the calling process or thread: any
/// id but zero, a process group or a whole user. Input: what the filter then answers. Output: the
/// rules.
fn steering(action: u32) -> Vec<Rule> {
    let named = |arg| Test::AnySet {
        arg,
        mask: u32::MAX,
    };
    let kind = |value| Test::Equals { arg: 0, value };
    let mut rules = Vec::new();
    for call in STEERING {
        let tests = match call {
            Call::Setpriority => vec![named(1), named(0)],
            Call::IoprioSet => vec![named(1), kind(2), kind(3)],
            _ => vec![named(0)],
        };
        rules.extend(tests.into_iter().map(|test| Rule { call, test, action }));
    }
    rules
}

/// A rule that answers a call with an error. Inputs: the call, when and the error. Output: the rule.
fn refused(call: Call, test: Test, error: u32) -> Rule {
    Rule {
        call,
        test,
        action: ERRNO | error,
    }
}

/// The rules of every launch on every backend: each call of [`KEYS`] is answered as on a kernel
/// built without keys, which programs that keep a secret elsewhere then do, and no pair of datagram
/// sockets of any family is made, since either end could send to any socket file by its path. No
/// input. Output: the rules.
pub fn everywhere() -> Vec<Rule> {
    let datagram = Test::AnySet {
        arg: 1,
        mask: SOCK_DATAGRAM,
    };
    let keys = KEYS.map(|call| refused(call, Test::Always, ENOSYS));
    let pairs = [refused(Call::Socketpair, datagram, EACCES)];
    keys.into_iter().chain(pairs).collect()
}

/// The rules of every launch under the Landlock helper, with a call supervisor or without: those of
/// [`everywhere`], no call of [`MOUNTING`], no mount namespace made or joined, and `clone3` answered as on a kernel without
/// it, so programs fall back to `clone`, whose flags a filter can read. Other namespaces stay open
/// to a program that shuts itself in one. Inputs: whether no supervisor judges the calls of
/// [`STEERING`], which then name no other process at all, and whether the launch shares this
/// computer's IPC namespace, where each call of [`QUEUES`] is answered as on a kernel built without
/// them. Of a file or a folder a launch asks by `ioctl` only what [`ASKING`] and [`ASKED`] name, and
/// every other request is answered as by a file that knows it not: a file system makes, replaces or
/// moves names for some, through a descriptor open for reading, where no rule of Landlock's and no
/// trapped call sees them. Output: the rules.
pub fn standing(alone: bool, shared: bool) -> Vec<Rule> {
    let mounts = |arg| Test::AnySet {
        arg,
        mask: CLONE_NEWNS,
    };
    let mut rules = everywhere();
    rules.extend(MOUNTING.map(|call| refused(call, Test::Always, EPERM)));
    rules.extend([
        refused(Call::Unshare, mounts(0), EPERM),
        refused(Call::Clone, mounts(0), EPERM),
        refused(Call::Setns, mounts(1), EPERM),
        refused(Call::Setns, Test::Equals { arg: 1, value: 0 }, EPERM),
        refused(Call::Clone3, Test::Always, ENOSYS),
        refused(
            Call::Ioctl,
            Test::Unlisted {
                arg: 1,
                values: &ASKED,
                kinds: &ASKING,
            },
            ENOTTY,
        ),
    ]);
    if alone {
        rules.extend(steering(ERRNO | EPERM));
    }
    if shared {
        rules.extend(QUEUES.map(|call| refused(call, Test::Always, ENOSYS)));
    }
    rules
}

/// The seccomp program of [`rules`] for one architecture. Inputs: the architecture's numbers and
/// the guards. Output: the instructions.
pub fn program(calls: &Calls, guards: Guards) -> Vec<Insn> {
    assembled(calls, &rules(guards))
}

/// The seccomp program of some rules for one architecture: a call from another architecture ends
/// the process, an x32 call is answered as missing, each rule's call is trapped or refused, and
/// every other call runs. Inputs: the architecture's numbers and the rules. Output: the
/// instructions, at most [`PROGRAM_MAX`].
pub fn assembled(calls: &Calls, rules: &[Rule]) -> Vec<Insn> {
    let load = |k| Insn {
        code: LOAD,
        jt: 0,
        jf: 0,
        k,
    };
    let done = |k| Insn {
        code: RETURN,
        jt: 0,
        jf: 0,
        k,
    };
    let jump = |code, k, jt, jf| Insn { code, jt, jf, k };
    let mut program = vec![
        load(ARCH_AT),
        jump(JUMP_EQUAL, calls.arch, 1, 0),
        done(KILL_PROCESS),
        load(NR_AT),
    ];
    if calls.x32 {
        program.push(jump(JUMP_AT_LEAST, X32_BIT, 0, 1));
        program.push(done(ERRNO | ENOSYS));
    }
    for rule in rules {
        let Some(number) = calls.number(rule.call) else {
            continue;
        };
        let (code, arg, operand) = match rule.test {
            Test::Always => {
                program.push(jump(JUMP_EQUAL, number, 0, 1));
                program.push(done(rule.action));
                continue;
            }
            Test::AnySet { arg, mask } => (JUMP_ANY_SET, arg, mask),
            Test::Equals { arg, value } => (JUMP_EQUAL, arg, value),
            Test::Unlisted { arg, values, kinds } => {
                assert!(arg < 6);
                let listed = values.len() + kinds.len();
                let over = |left: usize| u8::try_from(left).expect("a short list");
                program.push(jump(JUMP_EQUAL, number, 0, over(listed + 4)));
                program.push(load(ARGS_AT + 8 * u32::from(arg)));
                for (at, value) in values.iter().enumerate() {
                    program.push(jump(JUMP_EQUAL, *value, over(listed + 1 - at), 0));
                }
                program.push(jump(AND, 0xff00, 0, 0));
                for (at, kind) in kinds.iter().enumerate() {
                    program.push(jump(JUMP_EQUAL, *kind << 8, over(kinds.len() - at), 0));
                }
                program.push(done(rule.action));
                program.push(load(NR_AT));
                continue;
            }
        };
        assert!(arg < 6);
        program.extend([
            jump(JUMP_EQUAL, number, 0, 4),
            load(ARGS_AT + 8 * u32::from(arg)),
            jump(code, operand, 0, 1),
            done(rule.action),
            load(NR_AT),
        ]);
    }
    program.push(done(ALLOW));
    assert!(program.len() <= PROGRAM_MAX);
    program
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Copy)]
    struct Data {
        nr: u32,
        arch: u32,
        args: [u64; 6],
    }

    fn word(data: &Data, at: u32) -> u32 {
        match at {
            0 => data.nr,
            4 => data.arch,
            16..=63 if at.is_multiple_of(4) => {
                let arg = data.args[((at - 16) / 8) as usize];
                if at.is_multiple_of(8) {
                    arg as u32
                } else {
                    (arg >> 32) as u32
                }
            }
            _ => panic!("the filter reads offset {at}"),
        }
    }

    fn run(program: &[Insn], data: &Data) -> u32 {
        let (mut at, mut held) = (0usize, 0u32);
        for _ in 0..program.len() {
            let insn = program[at];
            let taken = match insn.code {
                0x20 => {
                    held = word(data, insn.k);
                    None
                }
                0x54 => {
                    held &= insn.k;
                    None
                }
                0x06 => return insn.k,
                0x15 => Some(held == insn.k),
                0x35 => Some(held >= insn.k),
                0x45 => Some(held & insn.k != 0),
                code => panic!("the filter uses instruction {code:#x}"),
            };
            at += 1 + match taken {
                Some(true) => usize::from(insn.jt),
                Some(false) => usize::from(insn.jf),
                None => 0,
            };
        }
        panic!("the filter never returns");
    }

    const ALL: Guards = Guards {
        connect: true,
        create: true,
        signal: true,
        held: false,
        steer: true,
        change: false,
    };

    const HELD: Guards = Guards { held: true, ..ALL };

    const CHANGE: Guards = Guards {
        change: true,
        ..ALL
    };

    fn every_guard_set() -> Vec<Guards> {
        (0..64u8)
            .map(|bits| Guards {
                connect: bits & 1 != 0,
                create: bits & 2 != 0,
                signal: bits & 4 != 0,
                held: bits & 8 != 0,
                steer: bits & 16 != 0,
                change: bits & 32 != 0,
            })
            .collect()
    }

    fn told(calls: &Calls, guards: Guards, nr: u32, args: [u64; 6]) -> u32 {
        let data = Data {
            nr,
            arch: calls.arch,
            args,
        };
        run(&program(calls, guards), &data)
    }

    fn plain(calls: &Calls, guards: Guards, call: Call) -> u32 {
        told(calls, guards, calls.number(call).unwrap(), [0; 6])
    }

    #[test]
    fn a_call_from_another_architecture_ends_the_process_and_an_x32_call_is_not_there() {
        for guards in every_guard_set() {
            let x86 = program(&Calls::X86_64, guards);
            let other = Data {
                nr: 42,
                arch: ARCH_AARCH64,
                args: [0; 6],
            };
            assert_eq!(run(&x86, &other), KILL_PROCESS, "{guards:?}");
            let compat = Data {
                nr: 42,
                arch: 0x4000_0003,
                args: [0; 6],
            };
            assert_eq!(run(&x86, &compat), KILL_PROCESS, "{guards:?}");
            let x32 = told(&Calls::X86_64, guards, X32_BIT | 42, [0; 6]);
            assert_eq!(x32, ERRNO | ENOSYS, "{guards:?}");
            let arm = program(&Calls::AARCH64, guards);
            let foreign = Data {
                nr: 203,
                arch: ARCH_X86_64,
                args: [0; 6],
            };
            assert_eq!(run(&arm, &foreign), KILL_PROCESS, "{guards:?}");
        }
        let high = told(&Calls::AARCH64, ALL, X32_BIT | 203, [0; 6]);
        assert_eq!(high, ALLOW, "no x32 numbers on aarch64, and no such call");
    }

    #[test]
    fn each_guard_traps_its_calls_and_leaves_every_other_call_alone() {
        for calls in [Calls::X86_64, Calls::AARCH64] {
            for guards in every_guard_set() {
                let on = |held: bool, action| if held { action } else { ALLOW };
                for (call, _) in calls.numbers {
                    let names = guards.create || guards.held;
                    let changes = guards.held || guards.change;
                    let wanted = match call {
                        Call::Connect => on(guards.connect, NOTIFY),
                        Call::Openat2 => on(names, ERRNO | ENOSYS),
                        Call::OpenByHandleAt => on(guards.held, ERRNO | EPERM),
                        call if CREATING.contains(call) => on(names, NOTIFY),
                        call if REMOVING.contains(call) => on(guards.held, NOTIFY),
                        Call::Fchmodat2 => on(changes, ERRNO | ENOSYS),
                        call if CHANGING.contains(call) => on(changes, NOTIFY),
                        call if MARKING.contains(call) => on(changes, ERRNO | EOPNOTSUPP),
                        call if SIGNALLING.contains(call) => on(guards.signal, NOTIFY),
                        _ => ALLOW,
                    };
                    assert_eq!(plain(&calls, guards, *call), wanted, "{call:?} {guards:?}");
                }
                for nr in [0, 1, 3, 41, 59, 221, 435, 500] {
                    if calls.call(nr).is_none() {
                        assert_eq!(told(&calls, guards, nr, [0; 6]), ALLOW, "{nr} {guards:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn an_open_is_trapped_only_when_its_flags_register_asks_for_a_new_file() {
        let x86 = &Calls::X86_64;
        let create = u64::from(O_CREAT);
        let open = |args| told(x86, ALL, 2, args);
        assert_eq!(open([0, create | 1, 0o644, 0, 0, 0]), NOTIFY);
        assert_eq!(
            open([0, 0o2000 | 1, 0, 0, 0, 0]),
            ALLOW,
            "append, no new file"
        );
        assert_eq!(
            open([create, 0, create, 0, 0, 0]),
            ALLOW,
            "not the flags register"
        );
        assert_eq!(
            open([0, create << 32, 0, 0, 0, 0]),
            ALLOW,
            "the high word is not read"
        );
        assert_eq!(
            open([0, 0xdead_0000_0000_0000 | create, 0, 0, 0, 0]),
            NOTIFY
        );
        for calls in [Calls::X86_64, Calls::AARCH64] {
            let nr = calls.number(Call::Openat).unwrap();
            let openat = |args| told(&calls, ALL, nr, args);
            assert_eq!(openat([0, 0, create | 2, 0o600, 0, 0]), NOTIFY);
            assert_eq!(
                openat([0, create, 0, 0, 0, 0]),
                ALLOW,
                "not the flags register"
            );
            assert_eq!(
                openat([0, 0, 0o20200000 | 2, 0o600, 0, 0]),
                ALLOW,
                "no name yet"
            );
            let unguarded = Guards {
                create: false,
                ..ALL
            };
            assert_eq!(told(&calls, unguarded, nr, [0, 0, create, 0, 0, 0]), ALLOW);
        }
    }

    #[test]
    fn a_held_guard_traps_every_open_that_may_write_and_lets_a_read_run() {
        let writes = [0o1, 0o2, 0o1000, u64::from(O_CREAT), 0o2000 | 0o1];
        let reads = [0, 0o2000, 0o200000, 0o4000, 0o10000000];
        for calls in [Calls::X86_64, Calls::AARCH64] {
            let nr = calls.number(Call::Openat).unwrap();
            let openat = |guards, flags| told(&calls, guards, nr, [0, 0, flags, 0, 0, 0]);
            for flags in writes {
                assert_eq!(openat(HELD, flags), NOTIFY, "{flags:#o}");
                assert_eq!(
                    openat(
                        Guards {
                            held: false,
                            ..HELD
                        },
                        flags
                    ),
                    on_create(flags),
                    "{flags:#o}"
                );
            }
            for flags in reads {
                assert_eq!(openat(HELD, flags), ALLOW, "{flags:#o}");
            }
            let handle = calls.number(Call::OpenByHandleAt).unwrap();
            assert_eq!(told(&calls, HELD, handle, [0; 6]), ERRNO | EPERM);
            assert_eq!(told(&calls, ALL, handle, [0; 6]), ALLOW);
            for call in REMOVING {
                if let Some(nr) = calls.number(call) {
                    assert_eq!(told(&calls, HELD, nr, [0; 6]), NOTIFY, "{call:?}");
                    assert_eq!(told(&calls, ALL, nr, [0; 6]), ALLOW, "{call:?}");
                }
            }
        }
        let open = |guards, flags| told(&Calls::X86_64, guards, 2, [0, flags, 0, 0, 0, 0]);
        assert_eq!(
            open(HELD, 0o1),
            NOTIFY,
            "open's flags are its second register"
        );
        assert_eq!(open(HELD, 0), ALLOW);
        let held_only = Guards {
            held: true,
            ..Guards::default()
        };
        for call in CREATING {
            if let Some(nr) = Calls::X86_64.number(call) {
                assert_eq!(
                    told(&Calls::X86_64, held_only, nr, [0; 6]),
                    NOTIFY,
                    "{call:?}"
                );
            }
        }
    }

    /// Each architecture with each guard that judges the calls that change a file.
    fn changing() -> Vec<(Calls, Guards)> {
        let both = [Calls::X86_64, Calls::AARCH64].into_iter();
        both.flat_map(|calls| [(calls, HELD), (calls, CHANGE)])
            .collect()
    }

    fn on_create(flags: u64) -> u32 {
        if flags & u64::from(O_CREAT) != 0 {
            NOTIFY
        } else {
            ALLOW
        }
    }

    #[test]
    fn the_held_calls_carry_the_numbers_the_kernel_gives_them() {
        let pinned = [
            (Call::Unlink, Some(87), None),
            (Call::Unlinkat, Some(263), Some(35)),
            (Call::Rmdir, Some(84), None),
            (Call::Truncate, Some(76), Some(45)),
            (Call::OpenByHandleAt, Some(304), Some(265)),
            (Call::Chmod, Some(90), None),
            (Call::Fchmod, Some(91), Some(52)),
            (Call::Fchmodat, Some(268), Some(53)),
            (Call::Fchmodat2, Some(452), Some(452)),
            (Call::Chown, Some(92), None),
            (Call::Fchown, Some(93), Some(55)),
            (Call::Lchown, Some(94), None),
            (Call::Fchownat, Some(260), Some(54)),
            (Call::Setxattr, Some(188), Some(5)),
            (Call::Lsetxattr, Some(189), Some(6)),
            (Call::Fsetxattr, Some(190), Some(7)),
            (Call::Removexattr, Some(197), Some(14)),
            (Call::Lremovexattr, Some(198), Some(15)),
            (Call::Fremovexattr, Some(199), Some(16)),
            (Call::Setxattrat, Some(463), Some(463)),
            (Call::Removexattrat, Some(466), Some(466)),
            (Call::Utime, Some(132), None),
            (Call::Utimes, Some(235), None),
            (Call::Futimesat, Some(261), None),
            (Call::Utimensat, Some(280), Some(88)),
        ];
        for (call, x86, arm) in pinned {
            assert_eq!(Calls::X86_64.number(call), x86, "{call:?}");
            assert_eq!(Calls::AARCH64.number(call), arm, "{call:?}");
        }
    }

    #[test]
    fn mode_and_owner_changes_are_trapped_and_extended_attributes_refused() {
        for (calls, guards) in changing() {
            for call in CHANGING {
                if let Some(nr) = calls.number(call) {
                    assert_eq!(told(&calls, guards, nr, [0; 6]), NOTIFY, "{call:?}");
                    assert_eq!(told(&calls, ALL, nr, [0; 6]), ALLOW, "{call:?}");
                }
            }
            for call in MARKING {
                let nr = calls.number(call).unwrap();
                assert_eq!(
                    told(&calls, guards, nr, [0; 6]),
                    ERRNO | EOPNOTSUPP,
                    "{call:?}"
                );
                assert_eq!(told(&calls, ALL, nr, [0; 6]), ALLOW, "{call:?}");
            }
            let two = calls.number(Call::Fchmodat2).unwrap();
            assert_eq!(told(&calls, guards, two, [0; 6]), ERRNO | ENOSYS);
            assert_eq!(told(&calls, ALL, two, [0; 6]), ALLOW);
        }
    }

    #[test]
    fn every_call_that_sets_a_files_times_is_trapped() {
        let times = [Call::Utime, Call::Utimes, Call::Futimesat, Call::Utimensat];
        let empty_path = [0, 0, 0, 0x1000, 0, 0];
        for (calls, guards) in changing() {
            let mut trapped = 0;
            for call in times {
                if let Some(nr) = calls.number(call) {
                    for args in [[0; 6], empty_path] {
                        assert_eq!(told(&calls, guards, nr, args), NOTIFY, "{call:?}");
                        assert_eq!(told(&calls, ALL, nr, args), ALLOW, "{call:?}");
                    }
                    trapped += 1;
                }
            }
            let named = if calls.arch == ARCH_X86_64 { 4 } else { 1 };
            assert_eq!(trapped, named, "{:x}", calls.arch);
        }
    }

    #[test]
    fn a_send_that_would_open_a_connection_is_refused_and_a_plain_send_runs() {
        let fast = u64::from(MSG_FASTOPEN);
        for calls in [Calls::X86_64, Calls::AARCH64] {
            for (call, flags) in [(Call::Sendto, 3), (Call::Sendmsg, 2), (Call::Sendmmsg, 3)] {
                let nr = calls.number(call).unwrap();
                let mut args = [0u64; 6];
                args[flags] = fast | 0x4000;
                assert_eq!(told(&calls, ALL, nr, args), ERRNO | EOPNOTSUPP, "{call:?}");
                args[flags] = 0x4000;
                assert_eq!(told(&calls, ALL, nr, args), ALLOW, "{call:?}");
                let mut elsewhere = [fast; 6];
                elsewhere[flags] = 0;
                assert_eq!(told(&calls, ALL, nr, elsewhere), ALLOW, "{call:?}");
                let unguarded = Guards {
                    connect: false,
                    ..ALL
                };
                args[flags] = fast;
                assert_eq!(told(&calls, unguarded, nr, args), ALLOW, "{call:?}");
            }
        }
    }

    fn stands(calls: &Calls, alone: bool, call: Call, args: [u64; 6]) -> u32 {
        let data = Data {
            nr: calls.number(call).unwrap(),
            arch: calls.arch,
            args,
        };
        run(&assembled(calls, &standing(alone, true)), &data)
    }

    #[test]
    fn no_launch_makes_a_mount_or_a_mount_namespace_and_other_namespaces_stay_open() {
        let (mounts, user, child) = (u64::from(CLONE_NEWNS), 0x1000_0000, 17);
        for calls in [Calls::X86_64, Calls::AARCH64] {
            for alone in [true, false] {
                let told = |call, args| stands(&calls, alone, call, args);
                for call in MOUNTING {
                    assert_eq!(told(call, [0; 6]), ERRNO | EPERM, "{call:?}");
                }
                for call in [Call::Unshare, Call::Clone] {
                    for flags in [mounts, mounts | user, mounts | user | child] {
                        let refused = told(call, [flags, 0, 0, 0, 0, 0]);
                        assert_eq!(refused, ERRNO | EPERM, "{call:?} {flags:#x}");
                    }
                    for flags in [0, child, user, user | 0x6000_0000 | child, 0x003d_0f00] {
                        let args = [flags, mounts, mounts, 0, 0, 0];
                        assert_eq!(told(call, args), ALLOW, "{call:?} {flags:#x}");
                    }
                }
                for kind in [0, mounts, mounts | user] {
                    let joined = told(Call::Setns, [3, kind, 0, 0, 0, 0]);
                    assert_eq!(joined, ERRNO | EPERM, "{kind:#x}");
                }
                assert_eq!(told(Call::Setns, [3, 0x4000_0000, 0, 0, 0, 0]), ALLOW);
                assert_eq!(told(Call::Clone3, [0; 6]), ERRNO | ENOSYS);
                assert_eq!(told(Call::Openat, [0; 6]), ALLOW);
            }
        }
    }

    /// What each launch answers a call: one on bubblewrap alone, then one under the Landlock helper
    /// with no call supervisor and one with it, each in an IPC namespace of its own.
    fn launched(calls: &Calls, call: Call, args: [u64; 6]) -> [u32; 3] {
        let data = Data {
            nr: calls.number(call).unwrap(),
            arch: calls.arch,
            args,
        };
        [everywhere(), standing(true, false), standing(false, false)]
            .map(|rules| run(&assembled(calls, &rules), &data))
    }

    #[test]
    fn every_launch_answers_the_kernels_keys_as_missing() {
        let pinned = [
            (Call::AddKey, 248, 217),
            (Call::RequestKey, 249, 218),
            (Call::Keyctl, 250, 219),
        ];
        assert_eq!(pinned.map(|(call, _, _)| call), KEYS);
        for (call, x86, arm) in pinned {
            assert_eq!(Calls::X86_64.number(call), Some(x86), "{call:?}");
            assert_eq!(Calls::AARCH64.number(call), Some(arm), "{call:?}");
            for calls in [Calls::X86_64, Calls::AARCH64] {
                for args in [[0; 6], [u64::MAX; 6]] {
                    let told = launched(&calls, call, args);
                    assert_eq!(told, [ERRNO | ENOSYS; 3], "{call:?}");
                }
            }
        }
        for calls in [Calls::X86_64, Calls::AARCH64] {
            assert_eq!(launched(&calls, Call::Openat, [0; 6]), [ALLOW; 3]);
        }
    }

    #[test]
    fn no_launch_makes_a_pair_of_datagram_sockets_and_every_launch_makes_the_other_pairs() {
        let (stream, datagram, raw, packets) = (1, 2, 3, 5);
        let (nonblock, cloexec) = (0o4000, 0o2000000);
        for (calls, nr) in [(Calls::X86_64, 53), (Calls::AARCH64, 199)] {
            assert_eq!(calls.number(Call::Socketpair), Some(nr));
            for flags in [0, nonblock, cloexec, nonblock | cloexec] {
                let told = |kind| {
                    let args = [1, kind | flags, 0, 0, 0, 0];
                    launched(&calls, Call::Socketpair, args)
                };
                for kind in [datagram, raw] {
                    assert_eq!(told(kind), [ERRNO | EACCES; 3], "{kind} {flags:#o}");
                }
                for kind in [stream, packets] {
                    assert_eq!(told(kind), [ALLOW; 3], "{kind} {flags:#o}");
                }
            }
            let elsewhere = [datagram, stream, datagram, datagram, 0, 0];
            assert_eq!(launched(&calls, Call::Socketpair, elsewhere), [ALLOW; 3]);
        }
    }

    #[test]
    fn a_launch_on_the_shared_ipc_namespace_has_no_semaphores_and_no_message_queues() {
        let pinned = [
            (Call::Semget, 64, 190),
            (Call::Semop, 65, 193),
            (Call::Semtimedop, 220, 192),
            (Call::Semctl, 66, 191),
            (Call::Msgget, 68, 186),
            (Call::Msgsnd, 69, 189),
            (Call::Msgrcv, 70, 188),
            (Call::Msgctl, 71, 187),
            (Call::MqOpen, 240, 180),
            (Call::MqUnlink, 241, 181),
        ];
        assert_eq!(pinned.map(|(call, _, _)| call), QUEUES);
        for (call, x86, arm) in pinned {
            assert_eq!(Calls::X86_64.number(call), Some(x86), "{call:?}");
            assert_eq!(Calls::AARCH64.number(call), Some(arm), "{call:?}");
            for calls in [Calls::X86_64, Calls::AARCH64] {
                for alone in [true, false] {
                    let shared = stands(&calls, alone, call, [0; 6]);
                    assert_eq!(shared, ERRNO | ENOSYS, "{call:?}");
                }
                assert_eq!(launched(&calls, call, [0; 6]), [ALLOW; 3], "{call:?}");
            }
        }
        for (calls, memory) in [
            (Calls::X86_64, [29, 30, 31, 67]),
            (Calls::AARCH64, [194, 195, 196, 197]),
        ] {
            let program = assembled(&calls, &standing(true, true));
            for nr in memory {
                let data = Data {
                    nr,
                    arch: calls.arch,
                    args: [0; 6],
                };
                assert_eq!(run(&program, &data), ALLOW, "{nr}");
            }
        }
    }

    /// Each call of [`STEERING`] with whom it names, once for the caller itself and once for each
    /// way to name someone else.
    fn steered() -> Vec<(Call, [u64; 6], bool)> {
        let one = |call, id| (call, [id, 7, 1, 1, 0, 0], id != 0);
        let mut told = Vec::new();
        for call in &STEERING[..5] {
            told.extend([one(*call, 0), one(*call, 4242)]);
        }
        for (call, first) in [(Call::Setpriority, 0), (Call::IoprioSet, 1)] {
            for (which, who) in [(0, 0), (0, 4242), (1, 0), (1, 4242), (2, 0), (2, 1000)] {
                let other = (which, who) != (0, 0);
                told.push((call, [first + which, who, 5, 0, 0, 0], other));
            }
        }
        told
    }

    #[test]
    fn a_call_that_steers_another_process_is_judged_and_with_no_judge_refused() {
        for calls in [Calls::X86_64, Calls::AARCH64] {
            for (call, args, other) in steered() {
                let nr = calls.number(call).unwrap();
                let on = |action| if other { action } else { ALLOW };
                assert_eq!(told(&calls, ALL, nr, args), on(NOTIFY), "{call:?} {args:?}");
                let alone = stands(&calls, true, call, args);
                assert_eq!(alone, on(ERRNO | EPERM), "{call:?} {args:?}");
                let judged = stands(&calls, false, call, args);
                assert_eq!(judged, ALLOW, "the supervisor's own filter traps it");
            }
        }
    }

    #[test]
    fn naming_who_gets_a_descriptors_signals_is_trapped_and_other_commands_run() {
        for calls in [Calls::X86_64, Calls::AARCH64] {
            let fcntl = calls.number(Call::Fcntl).unwrap();
            let ioctl = calls.number(Call::Ioctl).unwrap();
            let trapped = [(fcntl, 8), (fcntl, 15), (ioctl, 0x8901), (ioctl, 0x8902)];
            for (nr, command) in trapped {
                let args = [3, command, 4242, 0, 0, 0];
                assert_eq!(told(&calls, ALL, nr, args), NOTIFY, "{nr} {command:#x}");
                let unguarded = Guards {
                    signal: false,
                    ..ALL
                };
                assert_eq!(
                    told(&calls, unguarded, nr, args),
                    ALLOW,
                    "{nr} {command:#x}"
                );
            }
            let free = [
                (fcntl, 0),
                (fcntl, 4),
                (fcntl, 9),
                (ioctl, 0x5401),
                (ioctl, 0x8903),
            ];
            for (nr, command) in free {
                let args = [3, command, 8, 15, 0x8901, 0x8902];
                assert_eq!(told(&calls, ALL, nr, args), ALLOW, "{nr} {command:#x}");
            }
        }
    }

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

    #[test]
    fn aarch64_has_only_the_calls_that_take_a_folder_descriptor() {
        let arm = &Calls::AARCH64;
        let absent = [
            Call::Open,
            Call::Creat,
            Call::Mkdir,
            Call::Mknod,
            Call::Symlink,
            Call::Link,
            Call::Rename,
            Call::Unlink,
            Call::Rmdir,
            Call::Chmod,
            Call::Chown,
            Call::Lchown,
            Call::Utime,
            Call::Utimes,
            Call::Futimesat,
        ];
        for call in absent {
            assert_eq!(arm.number(call), None, "{call:?}");
            assert!(Calls::X86_64.number(call).is_some(), "{call:?}");
        }
        assert_eq!(
            arm.numbers.len() + absent.len(),
            Calls::X86_64.numbers.len()
        );
        assert_eq!(told(arm, ALL, 38, [0; 6]), NOTIFY, "renameat");
        assert_eq!(told(arm, ALL, 276, [0; 6]), NOTIFY, "renameat2");
    }

    #[test]
    fn each_table_names_every_call_once_and_finds_it_back() {
        for calls in [Calls::X86_64, Calls::AARCH64] {
            for (at, (call, number)) in calls.numbers.iter().enumerate() {
                assert_eq!(calls.call(*number), Some(*call), "{call:?}");
                assert_eq!(calls.number(*call), Some(*number), "{call:?}");
                for (other, own) in &calls.numbers[at + 1..] {
                    assert!(other != call && own != number, "{call:?} and {other:?}");
                }
                assert!(*number < X32_BIT, "{call:?}");
            }
            assert_eq!(calls.call(0), None, "read is never trapped");
        }
    }

    #[test]
    fn every_jump_lands_inside_the_program_and_the_last_word_lets_a_call_run() {
        for calls in [Calls::X86_64, Calls::AARCH64] {
            for guards in every_guard_set() {
                let program = program(&calls, guards);
                assert!(program.len() <= PROGRAM_MAX);
                let last = program[program.len() - 1];
                assert_eq!((last.code, last.k), (0x06, ALLOW), "{guards:?}");
                for (at, insn) in program.iter().enumerate() {
                    let far = usize::from(insn.jt.max(insn.jf));
                    assert!(at + 1 + far < program.len() || insn.code == 0x06, "{at}");
                }
            }
            let bare = program(&calls, Guards::default());
            assert_eq!(
                bare.len(),
                if calls.x32 { 7 } else { 5 },
                "no rule without a guard"
            );
        }
    }
}
