use super::*;
use crate::grant_words;
use crate::linux::places::{Places, fixed_place, granted_place, held_roots};
use crate::tool_tree::{self, ENTRIES_MAX, Found, READING};
use ::landlock::{
    ABI, Access, AccessFs, AccessNet, BitFlags, NetPort, PathBeneath, PathFd, RestrictionStatus,
    Ruleset, RulesetAttr, RulesetCreated, RulesetCreatedAttr, RulesetError, Scope, make_bitflags,
};
use crazyagent_linux_supervisor::filter::{self, Calls, Insn, Rule};
use crazyagent_linux_supervisor::rules::{GitOwn, Held, Node, Reach};
use crazyagent_linux_supervisor::serve::Supervised;
use crazyagent_linux_supervisor::writes::Writes;
use rustix::fs::{FileType, Mode, OFlags};
use seccompiler::{
    BpfProgram, SeccompAction, SeccompCmpArgLen, SeccompCmpOp, SeccompCondition, SeccompFilter,
    SeccompRule, TargetArch, sock_filter,
};
use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

/// The socket family of SMC, whose listener holds a TCP port and takes plain TCP clients.
const AF_SMC: u64 = 43;

pub(super) const FS_ABI: ABI = ABI::V3;

#[cfg(target_arch = "x86_64")]
const X32_SYSCALL_BIT: i64 = 0x4000_0000;

const NET_ABI: ABI = ABI::V4;

const SOCKET_TYPE_MASK: u64 = 0xf;

const SCOPE_ABI: ABI = ABI::V6;

/// The rules the Landlock helper applies to itself before it starts the harness: read and
/// execute beneath `read`, full access beneath `write`, and, when `limit_network` is set,
/// outbound TCP only to the `connect` ports, no TCP bind and no socket but TCP, unless
/// `open_sockets` keeps the other socket kinds open ([`LinuxSockets::TcpPorts`]). A listen
/// with no bind still takes a port Linux picks, on either network, so both name
/// `keep_free`: the helper starts no agent while Linux could hand one of them out by
/// itself, and an open-network agent binds any TCP port but those. `die_with` names the
/// process the helper and the program it becomes are killed with (an engine git step).
/// `nested` tells the helper it runs inside bubblewrap's namespaces ([`NEST_ARGS`]).
/// `guard` names what the helper's call supervisor holds ([`Guard`]). `git_write` names
/// the git folders a confined agent writes with [`git_folder_rights`] only. The
/// engine renders it as helper arguments and the helper parses it back.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LandlockPolicy {
    pub read: Vec<PathBuf>,
    pub write: Vec<PathBuf>,
    pub git_write: Vec<PathBuf>,
    /// The folders whose files it reads and starts one by one, but those credentials are kept in
    /// ([`crate::tool_tree::each`]).
    pub files: Vec<PathBuf>,
    /// The folders `files` passes over, as they have grants of their own.
    pub files_not: Vec<PathBuf>,
    pub connect: Vec<u16>,
    pub limit_network: bool,
    pub open_sockets: bool,
    pub keep_free: Vec<u16>,
    pub die_with: Option<u32>,
    pub nested: bool,
    pub guard: Guard,
    /// With `nested` or a probe: asks the helper for a mount tree of its own that no later mount
    /// on this computer reaches, and names the covers it proves locked there first ([`cut`]).
    pub cut: Option<Vec<PathBuf>>,
}

/// What the helper's call supervisor holds for an agent on a host with no namespaces to nest it in:
/// `loopback` names the connect ports it reaches on this machine only, `git` its own git folders,
/// the only `.git` entries it may make, and `signals` keeps its signals inside the programs it
/// started, and `held` names the entries it may not write, move, link or remove. With none of them
/// the helper becomes the harness; with any it stays as the harness's parent and answers its
/// guarded calls.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Guard {
    pub loopback: Vec<u16>,
    pub git: Option<GitOwn>,
    pub signals: bool,
    pub held: Option<Held>,
}

impl Guard {
    /// The helper arguments for this guard, in the order the helper reads them back.
    pub(crate) fn args(&self) -> Vec<OsString> {
        let mut args: Vec<OsString> = Vec::new();
        for port in &self.loopback {
            args.push(GUARD_LOOPBACK.into());
            args.push(port.to_string().into());
        }
        if let Some(git) = &self.git {
            args.push(GUARD_GIT.into());
            let own = [
                (OWN_TREE, &git.trees),
                (OWN_KIDS, &git.kids),
                (OWN_GIT, &git.exact),
            ];
            for (flag, paths) in own {
                for path in paths {
                    args.push(flag.into());
                    args.push(path.into());
                }
            }
            if git.whole {
                args.push(GUARD_GIT_WHOLE.into());
            }
        }
        if self.signals {
            args.push(GUARD_SIGNALS.into());
        }
        if let Some(held) = &self.held {
            for (flag, paths) in [
                (GUARD_HELD, &held.entries),
                (GUARD_HELD_TREE, &held.trees),
                (GUARD_HELD_STORE, &held.stores),
                (GUARD_HELD_OPENING, &held.openings),
                (GUARD_HELD_BEGUN, &held.begun),
                (GUARD_HELD_FREED, &held.freed),
                (GUARD_HELD_FIXED, &held.fixed),
                (GUARD_HELD_FIXED_IN, &held.fixed_in),
            ] {
                for path in paths {
                    args.push(flag.into());
                    args.push(path.into());
                }
            }
        }
        args
    }

    /// What the supervisor holds for this guard. Input: the policy's connect ports.
    /// Output: the guarded ports reached on this machine only and the others anywhere, with no
    /// writable places, which only the applied rules name ([`enforce`]).
    pub(crate) fn supervised(&self, connect: &[u16]) -> Supervised {
        assert!(self.loopback.iter().all(|port| connect.contains(port)));
        let any = connect
            .iter()
            .copied()
            .filter(|port| !self.loopback.contains(port))
            .collect();
        let reach = Reach {
            any,
            loopback: self.loopback.clone(),
        };
        Supervised {
            reach: (!self.loopback.is_empty()).then_some(reach),
            git: self.git.clone(),
            signals: self.signals,
            held: self.held.clone(),
            writes: None,
        }
    }
}

impl LandlockPolicy {
    /// The helper arguments for this policy, without the `--` and the harness command.
    pub fn args(&self) -> Vec<OsString> {
        let mut args = Vec::new();
        for path in &self.read {
            args.push(READ.into());
            args.push(path.into());
        }
        args.extend(grant_words::words(&self.write, WRITE, WRITE_IN));
        for path in &self.git_write {
            args.push(GIT_WRITE.into());
            args.push(path.into());
        }
        for path in &self.files {
            args.push(READ_FILES.into());
            args.push(path.into());
        }
        for path in &self.files_not {
            args.push(READ_FILES_NOT.into());
            args.push(path.into());
        }
        if self.limit_network {
            args.push(LIMIT_NETWORK.into());
        }
        if self.open_sockets {
            args.push(OPEN_SOCKETS.into());
        }
        for port in &self.connect {
            args.push(CONNECT.into());
            args.push(port.to_string().into());
        }
        for port in &self.keep_free {
            args.push(KEEP_FREE.into());
            args.push(port.to_string().into());
        }
        if let Some(parent) = self.die_with {
            args.push(DIE_WITH.into());
            args.push(parent.to_string().into());
        }
        if self.nested {
            args.push(NESTED.into());
        }
        args.extend(cut_args(self.cut.as_deref()));
        args.extend(self.guard.args());
        args
    }
}

/// Reads one call-supervisor flag into a guard. Inputs: the guard, the flag and the
/// arguments after it. Output: whether the flag was one of them, or the reason its value
/// is refused; an own git place is one only after `--guard-git`, which comes once, and a
/// held place is an absolute path.
pub(super) fn guard_flag(
    guard: &mut Guard,
    flag: &OsStr,
    rest: &mut impl Iterator<Item = OsString>,
) -> Result<bool, String> {
    let place = match flag.to_str() {
        Some(GUARD_LOOPBACK) => {
            guard.loopback.push(port(rest.next())?);
            return Ok(true);
        }
        Some(GUARD_SIGNALS) => {
            guard.signals = true;
            return Ok(true);
        }
        Some(GUARD_GIT) if guard.git.is_none() => {
            guard.git = Some(GitOwn::default());
            return Ok(true);
        }
        Some(GUARD_GIT_WHOLE) if let Some(git) = &mut guard.git => {
            git.whole = true;
            return Ok(true);
        }
        Some(flag) if flag.starts_with(GUARD_HELD) => {
            let Some(list) = held_list(flag) else {
                return Ok(false);
            };
            Some(list(guard.held.get_or_insert_with(Held::default)))
        }
        Some(OWN_TREE) => guard.git.as_mut().map(|git| &mut git.trees),
        Some(OWN_KIDS) => guard.git.as_mut().map(|git| &mut git.kids),
        Some(OWN_GIT) => guard.git.as_mut().map(|git| &mut git.exact),
        _ => return Ok(false),
    };
    let place = place.ok_or_else(|| format!("an own git place needs {GUARD_GIT} before it"))?;
    place.push(absolute(rest.next())?);
    Ok(true)
}

/// The list of held places a flag adds to. Input: the flag. Output: the list, or none for a flag
/// that names no held place.
fn held_list(flag: &str) -> Option<fn(&mut Held) -> &mut Vec<PathBuf>> {
    Some(match flag {
        GUARD_HELD => |held| &mut held.entries,
        GUARD_HELD_TREE => |held| &mut held.trees,
        GUARD_HELD_STORE => |held| &mut held.stores,
        GUARD_HELD_OPENING => |held| &mut held.openings,
        GUARD_HELD_BEGUN => |held| &mut held.begun,
        GUARD_HELD_FREED => |held| &mut held.freed,
        GUARD_HELD_FIXED => |held| &mut held.fixed,
        GUARD_HELD_FIXED_IN => |held| &mut held.fixed_in,
        _ => return None,
    })
}

/// Refuses a guard that does not fit its policy. A guarded port is one the agent may
/// connect to, under the network limit with TCP sockets alone, where every connect is one
/// the supervisor can judge; no guard goes with `--die-with`; the own git places and the held
/// ones are bounded, and an opening lies directly in a held tree. Input: the parsed policy. Output: Ok, or the reason.
pub(crate) fn guard_fits(policy: &LandlockPolicy) -> Result<(), String> {
    let guard = &policy.guard;
    if *guard == Guard::default() {
        return Ok(());
    }
    if policy.die_with.is_some() {
        return Err(format!("{DIE_WITH} takes no call supervisor"));
    }
    let tcp_only = policy.limit_network && !policy.open_sockets;
    if !guard.loopback.is_empty() && !tcp_only {
        return Err(format!(
            "{GUARD_LOOPBACK} needs {LIMIT_NETWORK} without {OPEN_SOCKETS}"
        ));
    }
    if !guard
        .loopback
        .iter()
        .all(|port| policy.connect.contains(port))
    {
        return Err(format!("{GUARD_LOOPBACK} names a port with no {CONNECT}"));
    }
    let own = |git: &GitOwn| git.trees.len() + git.kids.len() + git.exact.len();
    if guard.git.as_ref().map_or(0, own) > GRANTS_MAX {
        return Err("too many own git places".into());
    }
    let held = |held: &Held| {
        let known = held.entries.len() + held.trees.len() + held.stores.len();
        let shaped = held.begun.len() + held.freed.len() + held.fixed.len() + held.fixed_in.len();
        known + held.openings.len() + shaped
    };
    if guard.held.as_ref().map_or(0, held) > HELD_MAX {
        return Err("too many held places".into());
    }
    let astray = |held: &Held| {
        let within = |opening: &PathBuf| {
            let tree = opening.parent();
            held.trees.iter().any(|held| Some(held.as_path()) == tree)
        };
        !held.openings.iter().all(within)
    };
    if guard.held.as_ref().is_some_and(astray) {
        return Err(format!(
            "{GUARD_HELD_OPENING} names no entry of a held tree"
        ));
    }
    Ok(())
}

/// The rights a git folder grant ([`LandlockPolicy::git_write`]) adds: read, write, truncate, make
/// and remove files and folders, and no symlink, no move from or to another folder, no device, fifo
/// or socket and no execute. Landlock unions a folder's rights with its ancestors', so a read grant
/// above the folder still gives execute. No input. Output: the rights.
pub fn git_folder_rights() -> BitFlags<AccessFs> {
    make_bitflags!(AccessFs::{
        ReadFile | ReadDir | WriteFile | Truncate | MakeReg | MakeDir | RemoveFile | RemoveDir
    })
}

/// The rights a write grant ([`LandlockPolicy::write`]) adds: every one but making a socket file,
/// which `bind(2)` could leave at a held name for one end of a socket pair, the only Unix-domain
/// sockets an agent has ([`refuse_sockets`]). No input. Output: the rights.
pub(super) fn write_rights() -> BitFlags<AccessFs> {
    AccessFs::from_all(FS_ABI) & !BitFlags::from(AccessFs::MakeSock)
}

/// Adds the rules for one list of policy paths, each from its open place, which is closed again once
/// the kernel holds it, so they may be more than this process may hold open: a fixed place opens as the crate opens it, a
/// granted place through [`granted_place`]; a place that does not open gets no rule, and
/// one that is not a folder gets only the file rights of `access`. Inputs: the ruleset, the paths
/// and the rights. Output: the node of each place with a rule, read from the very descriptor its
/// rule is made from, or the refusal of a granted place that became a link.
pub(super) fn add_places(
    created: &mut RulesetCreated,
    paths: &[PathBuf],
    access: BitFlags<AccessFs>,
) -> Result<Vec<Node>, String> {
    let flags = OFlags::PATH | OFlags::CLOEXEC;
    let mut places = Places::default();
    let mut nodes = Vec::with_capacity(paths.len());
    for path in paths {
        let opened = if fixed_place(path) {
            rustix::fs::open(path.as_path(), flags, Mode::empty()).ok()
        } else {
            places.open(path)?
        };
        let Some(place) = opened else {
            continue;
        };
        let stat = rustix::fs::fstat(&place).map_err(|error| error.to_string())?;
        let folder = FileType::from_raw_mode(stat.st_mode) == FileType::Directory;
        let rights = if folder {
            access
        } else {
            access & AccessFs::from_file(FS_ABI)
        };
        (&mut *created)
            .add_rule(PathBeneath::new(place, rights))
            .map_err(|error| error.to_string())?;
        nodes.push((stat.st_dev, stat.st_ino));
    }
    assert!(nodes.len() <= paths.len());
    Ok(nodes)
}

/// Applies the policy's Landlock rules to this process. A limited network handles every
/// network right and allows only its `connect` ports. An open network with kept ports
/// handles TCP bind alone and, with `rules`, allows every [`bindable`] port; without `rules`,
/// as in a probe, it only proves this kernel handles the right. A granted folder that became
/// a link is refused ([`granted_place`]). Inputs: the policy, and whether to add the bind
/// rules. Output: what the kernel enforced and the places its rules let this process write, whose
/// numbers no other file takes while the rules hold them; or the refusal or ruleset error as text.
pub(super) fn enforce(
    policy: &LandlockPolicy,
    rules: bool,
) -> Result<(RestrictionStatus, Writes), String> {
    let text = |error: RulesetError| error.to_string();
    let mut created = created(policy).map_err(text)?;
    add_places(&mut created, &policy.read, AccessFs::from_read(FS_ABI))?;
    let whole = add_places(&mut created, &policy.write, write_rights())?;
    let git = add_places(&mut created, &policy.git_write, git_folder_rights())?;
    for path in &policy.files {
        add_files(&mut created, path, &policy.files_not)?;
    }
    let writes = Writes::new(whole.into_iter().chain(git));
    let status = restricted(policy, rules, created).map_err(text)?;
    Ok((status, writes))
}

/// Adds the rules for the files of a folder that is read file by file, and for the folders in it that
/// may be listed. Inputs: the ruleset, the folder and the folders with grants of their own. Output:
/// done, also for a folder that is gone, or the reason.
fn add_files(created: &mut RulesetCreated, path: &Path, others: &[PathBuf]) -> Result<(), String> {
    let Some(place) = granted_place(path)? else {
        return Ok(());
    };
    let Ok(folder) = rustix::fs::openat(&place, ".", READING, Mode::empty()) else {
        return Ok(());
    };
    let reads = AccessFs::ReadFile | AccessFs::Execute;
    let mut add = |place: BorrowedFd<'_>, rights: BitFlags<AccessFs>| {
        (&mut *created)
            .add_rule(PathBeneath::new(place, rights))
            .map(drop)
            .map_err(|error| error.to_string())
    };
    let most = 2 * ENTRIES_MAX;
    let gone_through = tool_tree::each(folder, path, others, most, &mut |found| match found {
        Found::Listed(folder) => add(folder, AccessFs::ReadDir.into()),
        Found::File(folder, name) => {
            let flags = OFlags::PATH | OFlags::NOFOLLOW | OFlags::CLOEXEC;
            let Ok(file) = rustix::fs::openat(folder, name, flags, Mode::empty()) else {
                return Ok(());
            };
            let plain = rustix::fs::fstat(&file)
                .is_ok_and(|stat| FileType::from_raw_mode(stat.st_mode) == FileType::RegularFile);
            if plain {
                add(file.as_fd(), reads)
            } else {
                Ok(())
            }
        }
    });
    gone_through.map(drop).map_err(|reason| reason.to_string())
}

/// Makes the empty ruleset of a policy. Input: the policy. Output: the ruleset, which refuses every
/// file right and the network rights the policy holds, or the error.
pub(super) fn created(policy: &LandlockPolicy) -> Result<RulesetCreated, RulesetError> {
    let mut ruleset = Ruleset::default().handle_access(AccessFs::from_all(FS_ABI))?;
    if policy.limit_network {
        ruleset = ruleset.handle_access(AccessNet::from_all(NET_ABI))?;
    } else if !policy.keep_free.is_empty() {
        ruleset = ruleset.handle_access(AccessNet::BindTcp)?;
    }
    ruleset.create()
}

/// Adds the port rules of a policy and applies its ruleset to this process. Inputs: the policy,
/// whether to add the bind rules and the ruleset. Output: what the kernel enforced, or the error.
fn restricted(
    policy: &LandlockPolicy,
    rules: bool,
    mut created: RulesetCreated,
) -> Result<RestrictionStatus, RulesetError> {
    let keeps = !policy.limit_network && !policy.keep_free.is_empty();
    for port in &policy.connect {
        created = created.add_rule(NetPort::new(*port, AccessNet::ConnectTcp))?;
    }
    if keeps && rules {
        for port in bindable(&policy.keep_free) {
            created = created.add_rule(NetPort::new(port, AccessNet::BindTcp))?;
        }
    }
    created.restrict_self()
}

/// Adds a second Landlock layer that keeps signals and abstract Unix sockets inside the
/// agent's domain, so the agent cannot signal the engine, its tmux server or other agents.
/// Every layer refuses a link or a rename between two folders unless one of its own rules
/// allows it, so this one allows it everywhere and leaves the judgement to the first layer.
/// Linux before 6.12 has no scopes: there the first layer's boundary stands alone. No input.
/// Output: the status, full only where the kernel has scopes, or the reason the layer
/// could not be made.
pub(super) fn scope_signals() -> Result<RestrictionStatus, String> {
    let text = |error: RulesetError| error.to_string();
    let everywhere = PathFd::new("/").map_err(|error| error.to_string())?;
    Ruleset::default()
        .handle_access(AccessFs::Refer)
        .and_then(|layer| layer.scope(Scope::from_all(SCOPE_ABI)))
        .and_then(Ruleset::create)
        .and_then(|layer| layer.add_rule(PathBeneath::new(everywhere, AccessFs::Refer)))
        .and_then(RulesetCreated::restrict_self)
        .map_err(text)
}

/// Installs the seccomp filter that agents, slirp4netns ([`egress::confine_slirp`]) and their
/// children keep: a Unix-domain `socket(2)` and `io_uring_setup` fail with `EACCES`, with
/// `tcp_only` so does every socket but TCP and routing netlink, and with `plain_tcp` so does
/// a stream socket that holds a TCP port without being plain TCP. Inputs: the two switches.
/// Output: the installed filter, or the reason this kernel or architecture cannot hold it.
pub(super) fn refuse_sockets(tcp_only: bool, plain_tcp: bool) -> Result<(), String> {
    let mut rules: BTreeMap<i64, Vec<SeccompRule>> = BTreeMap::new();
    rules.insert(libc::SYS_socket, refused_sockets(tcp_only, plain_tcp)?);
    rules.insert(libc::SYS_io_uring_setup, Vec::new());
    #[cfg(target_arch = "x86_64")]
    {
        rules.insert(
            X32_SYSCALL_BIT | libc::SYS_socket,
            refused_sockets(tcp_only, plain_tcp)?,
        );
        rules.insert(X32_SYSCALL_BIT | libc::SYS_io_uring_setup, Vec::new());
    }
    let arch: TargetArch = std::env::consts::ARCH
        .try_into()
        .map_err(|error| format!("seccomp: {error}"))?;
    let filter = SeccompFilter::new(
        rules,
        SeccompAction::Allow,
        SeccompAction::Errno(libc::EACCES as u32),
        arch,
    )
    .map_err(|error| format!("seccomp: {error}"))?;
    let program: BpfProgram = filter
        .try_into()
        .map_err(|error| format!("seccomp: {error}"))?;
    assert!(!program.is_empty());
    seccompiler::apply_filter(&program).map_err(|error| format!("seccomp: {error}"))
}

/// Installs the seccomp filter every launch under the helper's Landlock rules keeps
/// ([`filter::standing`]): no mount and no mount namespace, and no `clone3`, so programs start
/// processes and threads by `clone`, which cannot name another control group for the child. Inputs:
/// whether the launch runs without the call supervisor, and whether it shares this computer's IPC
/// namespace. Output: the installed filter, or the reason this kernel or architecture cannot hold
/// it.
pub(super) fn refuse_standing(alone: bool, shared: bool) -> Result<(), String> {
    refuse(&filter::standing(alone, shared))
}

/// Installs the seccomp filter of some rules, which this process and its children keep. Input: the
/// rules. Output: the installed filter, or the reason this kernel or architecture cannot hold it.
fn refuse(rules: &[Rule]) -> Result<(), String> {
    let calls = Calls::host().ok_or("seccomp: no call numbers for this architecture")?;
    let kernel = |insn: Insn| sock_filter {
        code: insn.code,
        jt: insn.jt,
        jf: insn.jf,
        k: insn.k,
    };
    let program = filter::assembled(&calls, rules);
    let program: BpfProgram = program.into_iter().map(kernel).collect();
    seccompiler::apply_filter(&program).map_err(|error| format!("seccomp: {error}"))
}

/// The `socket(2)` calls the filter refuses, any one rule refusing a call: a Unix-domain
/// socket, and with `tcp_only` a family other than IPv4, IPv6 and netlink, a netlink socket
/// other than routing (glibc's `getaddrinfo` reads interface addresses through it), an IPv4
/// or IPv6 socket of a type other than stream, and one naming a protocol other than TCP.
/// With `plain_tcp` and without `tcp_only`, which covers them already: an SMC socket, and an
/// IPv4 or IPv6 stream socket naming a protocol other than TCP, such as Multipath TCP or
/// SMC, whose listeners take plain TCP clients on a port no bind rule checked. Inputs: whether only TCP sockets may open, and whether Landlock keeps TCP ports
/// free of this agent. Output: the rules, or the reason seccomp cannot express one.
pub(super) fn refused_sockets(tcp_only: bool, plain_tcp: bool) -> Result<Vec<SeccompRule>, String> {
    let seccomp = |error: seccompiler::BackendError| format!("seccomp: {error}");
    let rule = |conditions: &[(u8, SeccompCmpOp, u64)]| {
        let conditions = conditions
            .iter()
            .map(|(arg, op, value)| {
                SeccompCondition::new(*arg, SeccompCmpArgLen::Dword, op.clone(), *value)
            })
            .collect::<Result<Vec<_>, _>>()
            .map_err(seccomp)?;
        SeccompRule::new(conditions).map_err(seccomp)
    };
    let mut rules = vec![rule(&[(0, SeccompCmpOp::Eq, libc::AF_UNIX as u64)])?];
    if tcp_only {
        rules.push(rule(&[
            (0, SeccompCmpOp::Ne, libc::AF_INET as u64),
            (0, SeccompCmpOp::Ne, libc::AF_INET6 as u64),
            (0, SeccompCmpOp::Ne, libc::AF_NETLINK as u64),
        ])?);
        rules.push(rule(&[
            (0, SeccompCmpOp::Eq, libc::AF_NETLINK as u64),
            (2, SeccompCmpOp::Ne, libc::NETLINK_ROUTE as u64),
        ])?);
        for family in [libc::AF_INET as u64, libc::AF_INET6 as u64] {
            for kind in (0..=SOCKET_TYPE_MASK).filter(|kind| *kind != libc::SOCK_STREAM as u64) {
                rules.push(rule(&[
                    (0, SeccompCmpOp::Eq, family),
                    (1, SeccompCmpOp::MaskedEq(SOCKET_TYPE_MASK), kind),
                ])?);
            }
            rules.push(rule(&[
                (0, SeccompCmpOp::Eq, family),
                (2, SeccompCmpOp::Ne, 0),
                (2, SeccompCmpOp::Ne, libc::IPPROTO_TCP as u64),
            ])?);
        }
    } else if plain_tcp {
        rules.push(rule(&[(0, SeccompCmpOp::Eq, AF_SMC)])?);
        for family in [libc::AF_INET as u64, libc::AF_INET6 as u64] {
            rules.push(rule(&[
                (0, SeccompCmpOp::Eq, family),
                (
                    1,
                    SeccompCmpOp::MaskedEq(SOCKET_TYPE_MASK),
                    libc::SOCK_STREAM as u64,
                ),
                (2, SeccompCmpOp::Ne, 0),
                (2, SeccompCmpOp::Ne, libc::IPPROTO_TCP as u64),
            ])?);
        }
    }
    assert!(!rules.is_empty());
    Ok(rules)
}

/// Starts a harness bubblewrap launched, after a private mount tree if it hides folders ([`cut`]),
/// behind the socket filter a Landlock agent with a network limit gets ([`refuse_sockets`] with
/// `tcp_only`): no Unix-domain socket, no io_uring ring, no family but TCP and routing netlink, so
/// no AF_VSOCK leaves the closed network; and behind the rules of every launch
/// ([`filter::everywhere`]). Each bound grant root is checked first to be the place
/// the engine opened at wrap ([`held_roots`]). Inputs: the harness, the covers and the bound
/// roots. Output: 3 when the cut, the check or a filter fails, 126 when the harness cannot
/// start.
pub(super) fn filtered(
    program: &Path,
    args: Vec<OsString>,
    covers: Option<&[PathBuf]>,
    bound: &[Bound],
) -> ExitCode {
    if let Some(covers) = covers
        && let Err(reason) = cut(covers)
    {
        eprintln!("crazyagent-landlock: {HIDDEN_MOUNTS_NOT_PRIVATE}: {reason}");
        return ExitCode::from(3);
    }
    if let Err(reason) = held_roots(bound) {
        eprintln!("crazyagent-landlock: {reason}");
        return ExitCode::from(3);
    }
    if let Err(reason) = refuse_sockets(true, false).and_then(|()| refuse(&filter::everywhere())) {
        eprintln!("crazyagent-landlock: {reason}");
        return ExitCode::from(3);
    }
    let error = Command::new(program).args(args).exec();
    eprintln!(
        "crazyagent-landlock: cannot start {}: {error}",
        program.display()
    );
    ExitCode::from(126)
}
