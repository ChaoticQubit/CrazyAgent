use std::ffi::CStr;
use std::os::fd::{AsFd as _, BorrowedFd, OwnedFd};
use std::path::Path;

use files::Kind;
use rustix::fs::RenameFlags;

/// Folders and files of a copy an agent could write, reached from the unconfined host one
/// open folder at a time, so no step follows a link.
pub(super) mod files;
/// A rebase, cherry-pick or patch series stopped part way: the files git goes on from, kept
/// only while none of them has git start a program.
mod under_way;

/// The copy holds a link, or something else git keeps no work in, where its work is.
pub(super) const UNSAFE: &str = "agents_copy_unsafe";

/// The copy has another repository inside it, whose settings git would read.
const NESTED: &str = "agents_copy_nested_repository";

/// Going on with the work under way in the copy could start a program.
const RUNS_PROGRAMS: &str = "agents_copy_runs_programs";

const GIT: &str = ".git";

/// The start of the name of a folder in an agent's admin folder that a git folder is made
/// in, and that holds the old one afterwards.
const PLACE: &str = "raise-";

/// The deepest folder looked in.
const FOLDERS_MAX: u32 = 128;

/// The files of a git folder that hold only object ids.
const IDS: [&CStr; 8] = [
    c"ORIG_HEAD",
    c"MERGE_HEAD",
    c"MERGE_AUTOSTASH",
    c"CHERRY_PICK_HEAD",
    c"REVERT_HEAD",
    c"REBASE_HEAD",
    c"AUTO_MERGE",
    c"shallow",
];

/// The files of a git folder that are kept as they are: the index and the words of a commit
/// not made yet.
const AS_THEY_ARE: [&CStr; 5] = [
    c"index",
    c"MERGE_MSG",
    c"MERGE_MODE",
    c"SQUASH_MSG",
    c"COMMIT_EDITMSG",
];

/// Where git keeps repositories of its own beside the folder's, and refs in another form.
const OTHERS: [&CStr; 2] = [c"modules", c"worktrees"];
const UNREAD: [&CStr; 4] = [c"commondir", c"gitdir", c"reftable", c"BISECT_LOG"];

/// An agent's copy as the host's record has it.
pub(super) struct Copy<'a> {
    pub(super) root: &'a Path,
    pub(super) id: &'a str,
    pub(super) base: &'a str,
    /// Whether the time for the work is over, asked for each folder and piece of a file of it.
    pub(super) over: &'a dyn Fn() -> bool,
}

/// The failure of a start whose look through the copy was not done in its time.
const TOOK_LONG: &str = "agents_start_took_long";

/// Refuses work whose time is over, with [`TOOK_LONG`].
fn in_time(over: &dyn Fn() -> bool) -> Result<(), &'static str> {
    match over() {
        true => Err(TOOK_LONG),
        false => Ok(()),
    }
}

impl Copy<'_> {
    fn folder(&self) -> Result<OwnedFd, &'static str> {
        let state = kernel_common::names::CRAZYAGENT_DIRECTORY;
        let root = files::folder(self.root)?;
        files::below(root.as_fd(), &[state, "worktrees", self.id])
    }

    fn admin(&self) -> Result<OwnedFd, &'static str> {
        let root = files::folder(self.root)?;
        files::below(root.as_fd(), &[GIT, "worktrees", self.id])
    }

    /// Looks through a copy whose git folder is the project's, which no confined agent can
    /// give a setting, for another repository and for work under way that starts a program.
    ///
    /// # Errors
    ///
    /// The code of what was found, or `agents_start_took_long` when it cannot be told in time.
    pub(super) fn judged(&self) -> Result<(), &'static str> {
        alone(self.folder()?.as_fd(), FOLDERS_MAX, None, self.over)?;
        under_way::keep(self.admin()?.as_fd(), None)
    }

    /// Puts a new git folder in place of the copy's own, with the settings the host gives
    /// every copy and the agent's work: its refs with their logs and stashes, objects, index
    /// and what is under way. The old folder stays in the agent's admin folder, where git
    /// reads none of it, until the next time or until the copy goes. No confined process may
    /// run in the copy meanwhile. Input: what takes a folder of an earlier time, or one made here
    /// in vain, out of the admin folder.
    ///
    /// # Errors
    ///
    /// A fixed code, with the copy as it was, when some of the work cannot be kept safely or in
    /// time.
    pub(super) fn renewed(&self, put_away: &dyn Fn(&Path)) -> Result<(), &'static str> {
        let copy = self.folder()?;
        let old = files::inside(copy.as_fd(), GIT)?.ok_or(UNSAFE)?;
        alone(copy.as_fd(), FOLDERS_MAX, Some(old.as_fd()), self.over)?;
        let admin = self.admin()?;
        let at = self.root.join(GIT).join("worktrees").join(self.id);
        for (name, _) in files::entries(admin.as_fd())? {
            if let Some(earlier) = name.to_str().ok().filter(|name| is_place(name)) {
                put_away(&at.join(earlier));
            }
        }
        let name = format!("{PLACE}{}", random()?);
        let place = files::made(admin.as_fd(), name.as_str())?;
        let new = files::made(place.as_fd(), GIT)?;
        let done = super::own_branch::settings(new.as_fd(), self.root, self.base)
            .and_then(|()| carried(old.as_fd(), new.as_fd(), self.over))
            .and_then(|()| {
                swapped(
                    admin.as_fd(),
                    place.as_fd(),
                    copy.as_fd(),
                    old.as_fd(),
                    new.as_fd(),
                )
            });
        if done.is_err() && holds(place.as_fd(), new.as_fd()) {
            put_away(&at.join(name));
        }
        done
    }
}

/// Whether a name is one a new git folder is made in: [`PLACE`] and what [`random`] gives.
fn is_place(name: &str) -> bool {
    let digit = |byte: u8| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte);
    name.strip_prefix(PLACE)
        .is_some_and(|rest| rest.len() == 16 && rest.bytes().all(digit))
}

fn random() -> Result<String, &'static str> {
    let mut bytes = [0_u8; 8];
    getrandom::fill(&mut bytes).map_err(|_| UNSAFE)?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// Whether the git folder in `at` is the open folder `git`, so a folder that holds the
/// agent's work is never taken for the one the host made.
fn holds(at: BorrowedFd<'_>, git: BorrowedFd<'_>) -> bool {
    files::inside(at, GIT).is_ok_and(|now| now.is_some_and(|now| files::same(now.as_fd(), git)))
}

/// Exchanges the copy's git folder and the new one in one step, so a stop leaves one of them
/// whole in the copy, and gives the old one back when it is not the one the work was read
/// from. The new one is on disk, folders and all, before the exchange, and the exchange and
/// the old one's place before this answers. Inputs: the agent's admin folder, the place in
/// it, the copy and the two git folders.
fn swapped(
    admin: BorrowedFd<'_>,
    place: BorrowedFd<'_>,
    copy: BorrowedFd<'_>,
    old: BorrowedFd<'_>,
    new: BorrowedFd<'_>,
) -> Result<(), &'static str> {
    let exchange = || {
        rustix::fs::renameat_with(place, GIT, copy, GIT, RenameFlags::EXCHANGE).map_err(|_| UNSAFE)
    };
    files::settled_below(new)?;
    files::kept(new)?;
    exchange()?;
    #[cfg(test)]
    files::STEPS.with_borrow_mut(|steps| steps.push(files::Step::Exchanged));
    if !holds(copy, new) || !holds(place, old) {
        let _ = exchange();
        return Err(UNSAFE);
    }
    for changed in [place, copy, admin] {
        files::settled(changed)?;
    }
    files::kept(copy)
}

/// Refuses a folder with another repository anywhere below it, a `.git` of any kind as the
/// volume finds the name. The folder `own`, the copy's own git folder, is not looked in.
fn alone(
    at: BorrowedFd<'_>,
    depth: u32,
    own: Option<BorrowedFd<'_>>,
    over: &dyn Fn() -> bool,
) -> Result<(), &'static str> {
    super::land::steps::did("look through");
    in_time(over)?;
    for (name, kind) in files::entries(at)? {
        if kind != Kind::Folder {
            continue;
        }
        let next = files::inside(at, name.as_c_str())?.ok_or(UNSAFE)?;
        if own.is_some_and(|own| files::same(next.as_fd(), own)) {
            continue;
        }
        if files::exists(next.as_fd(), GIT) {
            return Err(NESTED);
        }
        if depth == 0 {
            return Err(UNSAFE);
        }
        alone(next.as_fd(), depth - 1, None, over)?;
    }
    Ok(())
}

/// Copies the agent's work from one git folder into another that holds the host's settings.
fn carried(
    old: BorrowedFd<'_>,
    new: BorrowedFd<'_>,
    over: &dyn Fn() -> bool,
) -> Result<(), &'static str> {
    for name in OTHERS {
        if let Some(found) = files::inside(old, name)?
            && !files::entries(found.as_fd())?.is_empty()
        {
            return Err(NESTED);
        }
    }
    if UNREAD.iter().any(|name| files::exists(old, *name)) {
        return Err(UNSAFE);
    }
    under_way::keep(old, Some(new))?;
    let head = files::read(old, c"HEAD")?.filter(|text| is_ref(text));
    files::write(new, c"HEAD", &head.ok_or(UNSAFE)?)?;
    checked(old, new, c"packed-refs", packed)?;
    for name in IDS {
        checked(old, new, name, ids)?;
    }
    for name in AS_THEY_ARE {
        files::copy_small(old, new, name, over)?;
    }
    for (name, _) in files::entries(old)? {
        if name
            .to_bytes()
            .strip_prefix(b"sharedindex.")
            .is_some_and(id)
        {
            files::copy_small(old, new, &name, over)?;
        }
    }
    let refs = files::inside(old, "refs")?.ok_or(UNSAFE)?;
    let kept = files::inside(new, "refs")?.ok_or(UNSAFE)?;
    tree(refs.as_fd(), kept.as_fd(), FOLDERS_MAX, reference, over)?;
    if let Some(logs) = files::inside(old, "logs")? {
        let kept = files::made(new, "logs")?;
        tree(
            logs.as_fd(),
            kept.as_fd(),
            FOLDERS_MAX,
            files::copy_small,
            over,
        )?;
    }
    if let Some(large) = files::inside(old, "lfs")? {
        let kept = files::made(new, "lfs")?;
        if let Some(large) = files::inside(large.as_fd(), "objects")? {
            let kept = files::made(kept.as_fd(), "objects")?;
            tree(large.as_fd(), kept.as_fd(), FOLDERS_MAX, large_file, over)?;
        }
    }
    let objects = files::inside(old, "objects")?.ok_or(UNSAFE)?;
    let kept = files::inside(new, "objects")?.ok_or(UNSAFE)?;
    stored(objects.as_fd(), kept.as_fd(), over)
}

/// Copies a file whose text `fits`, when there is one.
fn checked(
    old: BorrowedFd<'_>,
    new: BorrowedFd<'_>,
    name: &CStr,
    fits: fn(&[u8]) -> bool,
) -> Result<(), &'static str> {
    match files::read(old, name)? {
        Some(text) if fits(&text) => files::write(new, name, &text),
        Some(_) => Err(UNSAFE),
        None => Ok(()),
    }
}

/// Copies one file of a folder into another folder, unless the time for it is over.
type Each =
    fn(BorrowedFd<'_>, BorrowedFd<'_>, &CStr, &dyn Fn() -> bool) -> Result<(), &'static str>;

fn reference(
    from: BorrowedFd<'_>,
    to: BorrowedFd<'_>,
    name: &CStr,
    _: &dyn Fn() -> bool,
) -> Result<(), &'static str> {
    checked(from, to, name, is_ref)
}

/// Copies a content Git LFS keeps for a committed file, by the name its bytes give it.
fn large_file(
    from: BorrowedFd<'_>,
    to: BorrowedFd<'_>,
    name: &CStr,
    over: &dyn Fn() -> bool,
) -> Result<(), &'static str> {
    match id(name.to_bytes()) {
        true => files::copy(from, to, name, over),
        false => Ok(()),
    }
}

/// Copies every file below a folder with `each`, but the locks a stopped git left.
fn tree(
    from: BorrowedFd<'_>,
    to: BorrowedFd<'_>,
    depth: u32,
    each: Each,
    over: &dyn Fn() -> bool,
) -> Result<(), &'static str> {
    for (name, kind) in files::entries(from)? {
        super::land::steps::did("carry");
        in_time(over)?;
        match kind {
            Kind::File if name.to_bytes().ends_with(b".lock") => {}
            Kind::File => each(from, to, &name, over)?,
            Kind::Folder if depth > 0 => {
                let below = files::inside(from, name.as_c_str())?.ok_or(UNSAFE)?;
                let into = match files::inside(to, name.as_c_str())? {
                    Some(into) => into,
                    None => files::made(to, name.as_c_str())?,
                };
                tree(below.as_fd(), into.as_fd(), depth - 1, each, over)?;
            }
            _ => return Err(UNSAFE),
        }
    }
    Ok(())
}

/// Copies the objects and packs of a store, by the names git gives them.
fn stored(
    from: BorrowedFd<'_>,
    to: BorrowedFd<'_>,
    over: &dyn Fn() -> bool,
) -> Result<(), &'static str> {
    let named = |folder: &str, name: &[u8]| match folder {
        "pack" => [&b".pack"[..], b".idx"].iter().any(|end| {
            name.strip_prefix(b"pack-")
                .and_then(|name| name.strip_suffix(*end))
                .is_some_and(id)
        }),
        _ => matches!(name.len(), 38 | 62) && hex(name),
    };
    let folders = (0..=u8::MAX).map(|first| format!("{first:02x}"));
    for folder in folders.chain(["pack".to_owned()]) {
        let Some(at) = files::inside(from, folder.as_str())? else {
            continue;
        };
        let into = files::inside(to, folder.as_str())?.ok_or(UNSAFE)?;
        for (name, _) in files::entries(at.as_fd())? {
            super::land::steps::did("carry");
            in_time(over)?;
            if named(&folder, name.to_bytes()) {
                files::copy(at.as_fd(), into.as_fd(), &name, over)?;
            }
        }
    }
    Ok(())
}

fn hex(text: &[u8]) -> bool {
    text.iter().all(u8::is_ascii_hexdigit)
}

fn id(text: &[u8]) -> bool {
    matches!(text.len(), 40 | 64) && hex(text)
}

fn ids(text: &[u8]) -> bool {
    text.split(|byte| *byte == b'\n')
        .all(|line| line.is_empty() || id(line))
}

fn ref_name(name: &[u8]) -> bool {
    name.starts_with(b"refs/")
        && !name.windows(2).any(|pair| pair == b"..")
        && !name.iter().any(|byte| *byte <= b' ' || *byte == 0x7f)
}

/// Whether a ref's file names an object or another ref.
fn is_ref(text: &[u8]) -> bool {
    let text = text.trim_ascii_end();
    id(text) || text.strip_prefix(b"ref: ").is_some_and(ref_name)
}

fn packed(text: &[u8]) -> bool {
    text.split(|byte| *byte == b'\n').all(|line| {
        let peeled = || line.strip_prefix(b"^").is_some_and(id);
        let named = || {
            let at = line.iter().position(|byte| *byte == b' ');
            at.is_some_and(|at| id(&line[..at]) && ref_name(&line[at + 1..]))
        };
        line.is_empty() || line.starts_with(b"#") || peeled() || named()
    })
}

#[cfg(test)]
mod tests;
