//! Pushing for the editor. The commit is packed in the sandbox and checked there, the owner
//! sees where it goes and what it replaces, and the git that signs in then sends exactly that.

use std::fs::File;
use std::io::{Read as _, Seek as _};
use std::os::fd::AsFd as _;
use std::path::Path;

use super::super::commit;
use super::super::confined::{Call, STORE, THEIRS, Work};
use super::super::files;
use super::super::{GitPublish, kept};
use super::address::{Address, address};
use super::mirror::{FAILED, FAR, Mirror, Signed, shown};
use super::plan::Push;
use super::reach::{Project, REFS, new_in};
use super::remote;
use crate::editor::git_shim::{Change, Question, Reach, Reached, Sending};
use crate::git_remote::push::commit_plain;

const NO_BRANCH: &str = "You are not currently on a branch.";
const UNPACKED: &str = "CrazyAgent could not read the commits of this push, or they are too \
     large for the editor. Use your own terminal.";
const UNFOLLOWED: &str = "The branch was pushed, but the project's git settings were busy, so it \
     does not follow the remote one yet.";
const DECLINED: &str = "The push was not confirmed in CrazyAgent, so nothing was sent.";
const UP_TO_DATE: &str = "Everything up-to-date";
const SETTINGS_KEPT: &str = "The project's git settings are as they were, so the branch does not \
     follow the remote one.";

/// The files of one push in the private folder.
const ASKED: &str = "asked";
const PACK: &str = "sent.pack";

const SUBJECT_CHARS_MAX: usize = 200;

/// Runs one push. Inputs: the provider, the project's id, the plan and what the editor asked
/// with. Output: what the editor's git prints and takes over, or the sentence that says why
/// nothing was sent.
pub(super) fn push(
    publish: &GitPublish<'_>,
    id: &str,
    wanted: &Push,
    asked: &Reach<'_>,
) -> Result<Reached, String> {
    let project = Project::open(publish, id)?;
    let name = wanted.remote.clone().unwrap_or_else(|| project.usual());
    let (from, to) = match &wanted.branches {
        Some(both) => both.clone(),
        None => {
            let from = project.branch.clone().ok_or(NO_BRANCH)?;
            let to = project.followed().filter(|(remote, _)| *remote == name);
            let to = to.ok_or_else(|| {
                format!("The current branch {from} has no upstream branch. Publish it first.")
            })?;
            (from, to.1)
        }
    };
    let git = project.git.as_fd();
    let tip = files::tip(git, &from).map_err(|_| UNPACKED)?;
    let tip = tip.ok_or_else(|| format!("This project has no branch named `{from}`."))?;
    let seen = files::reference(git, &["refs", "remotes"], &format!("{name}/{to}"));
    let seen = seen.map_err(|_| UNPACKED)?;
    let far = remote::remote(&project.settings, &name)?;

    let signed = Signed::new(publish, &project.path)?;
    let address = address(&signed.sign_in.leads(&far.to, true, far.to != far.from))?;
    let place = address.shown();
    let mut sending = Sending {
        branch: to.clone(),
        commit: tip.clone(),
        subject: subject(&project, &tip)?,
        change: None,
    };
    let path = project.path.clone();
    let mirror = Mirror::open(&signed, &path, &address)?;
    let ran = mirror.fetch(false)?;
    if ran.code != 0 {
        let (code, said) = (ran.code, ran.said);
        return Ok(Reached { code, said });
    }
    let known = mirror.refs(FAR, None)?;
    let was = known.iter().find(|(_, branch)| *branch == to);
    let was = was.map(|(id, _)| id.clone());
    let rejected = |why: &str| {
        let said = format!(
            " ! [rejected]        {from} -> {to} ({why})\nerror: failed to push some refs to '{place}'"
        );
        Ok(Reached { code: 1, said })
    };
    let follows = project.followed_by(&from) == Some((name.clone(), to.clone()));
    let mut left = Leaves {
        publish,
        project: id,
        asked,
        remote: &name,
        branches: (&from, &to),
        commit: &tip,
        follow: wanted.follow && !follows,
    };
    if was.as_ref() == Some(&tip) {
        if !left.follow {
            return left.done(UP_TO_DATE);
        }
        sending.change = Some(Change {
            commits: 0,
            new: false,
            lost: 0,
        });
        drop(project);
        left.follow = (asked.confirm)(question(&path, &address, Some(sending)));
        return match left.follow {
            true => left.done(UP_TO_DATE),
            false => left.done(&format!("{UP_TO_DATE}\n{SETTINGS_KEPT}")),
        };
    }
    if wanted.force && was != seen {
        return rejected("stale info");
    }
    hand_over(&project, &mirror, &tip, &known)?;
    let count = |of: &str, without: &[&str]| -> Result<u64, String> {
        let mut words = vec!["rev-list", "--count", of, "--not"];
        words.extend(without);
        mirror
            .told(&words, "")?
            .trim()
            .parse()
            .map_err(|_| FAILED.to_owned())
    };
    let others = format!("--glob={FAR}*");
    let (commits, lost) = match &was {
        Some(was) => (count(&tip, &[was])?, count(was, &[&tip])?),
        None => (count(&tip, &[&others])?, 0),
    };
    if lost > 0 && !wanted.force {
        return rejected("non-fast-forward");
    }
    drop(project);
    sending.change = Some(Change {
        commits,
        new: was.is_none(),
        lost,
    });
    if !(asked.confirm)(question(&path, &address, Some(sending))) {
        return Err(DECLINED.to_owned());
    }
    signed.asked();
    signed.goes_on()?;
    let ran = mirror.push(&tip, &to, was.as_deref())?;
    match ran.code {
        0 => left.done(&ran.said),
        code => Ok(Reached {
            code,
            said: ran.said,
        }),
    }
}

/// What the owner is asked. Inputs: the project's folder, the address and the push that waits.
fn question(project: &Path, address: &Address, push: Option<Sending>) -> Question {
    let name = project.file_name().unwrap_or(project.as_os_str());
    Question {
        project: name.to_string_lossy().into_owned(),
        server: address.server().to_owned(),
        address: address.shown(),
        push,
    }
}

/// What a push that went well leaves for the project.
struct Leaves<'l> {
    publish: &'l GitPublish<'l>,
    project: &'l str,
    asked: &'l Reach<'l>,
    remote: &'l str,
    /// The local branch and the remote one.
    branches: (&'l str, &'l str),
    commit: &'l str,
    /// Whether the local branch is to follow the remote one from now on.
    follow: bool,
}

impl Leaves<'_> {
    /// Leaves the remote branch as the project knows it from now on, and that the local one
    /// follows it. Input: what git said. Output: what the editor's git prints.
    fn done(&self, said: &str) -> Result<Reached, String> {
        let (from, to) = self.branches;
        let line = format!("{} refs/remotes/{}/{to}\n", self.commit, self.remote);
        new_in(self.asked.folder, REFS).and_then(|mut file| {
            std::io::Write::write_all(&mut file, line.as_bytes()).map_err(|_| FAILED.to_owned())
        })?;
        let mut said = said.to_owned();
        if self.follow {
            let settings = [
                (format!("branch.{from}.remote"), self.remote.to_owned()),
                (format!("branch.{from}.merge"), format!("refs/heads/{to}")),
            ];
            if follow(self.publish, self.project, from, &settings).is_err() {
                said = format!("{said}\n{UNFOLLOWED}");
            }
        }
        Ok(Reached { code: 0, said })
    }
}

/// The first line of a commit's message, read from bytes that are the commit of this id.
fn subject(project: &Project<'_>, commit: &str) -> Result<String, String> {
    let work = &project.work;
    commit::borrow(work, &project.path).map_err(|_| UNPACKED)?;
    let bytes = work
        .read(Call::new(THEIRS, &["cat-file", "commit", commit]))
        .map_err(|_| UNPACKED)?;
    work.write(ASKED, &bytes).map_err(|_| UNPACKED)?;
    let hashing = ["hash-object", "-t", "commit", "--stdin"];
    let id = work.read(Call::new(THEIRS, &hashing).reading(ASKED));
    if String::from_utf8_lossy(&id.map_err(|_| UNPACKED)?).trim() != commit {
        return Err(UNPACKED.to_owned());
    }
    let text = String::from_utf8_lossy(&bytes);
    let message = text.split_once("\n\n").map_or("", |(_, message)| message);
    let first = message.trim_start_matches('\n').split("\n\n").next();
    let first = shown(&first.unwrap_or_default().trim_end().replace('\n', " "));
    Ok(first.chars().take(SUBJECT_CHARS_MAX).collect())
}

/// Puts a commit of the project and what the remote does not have of it into the copy. The
/// sandboxed git packs it and checks every object. Inputs: the project, the copy, the commit and
/// the remote's branches as the copy knows them.
fn hand_over(
    project: &Project<'_>,
    mirror: &Mirror<'_, '_>,
    commit: &str,
    known: &[(String, String)],
) -> Result<(), String> {
    let work = &project.work;
    commit::borrow(work, &project.path).map_err(|_| UNPACKED)?;
    let mut ids = format!("{commit}\n");
    let listed: String = known.iter().map(|(id, _)| format!("{id}\n")).collect();
    let told = asked_of(work, &listed)?;
    for (id, _) in told.lines().filter_map(|line| line.split_once(" commit")) {
        ids.push_str(&format!("^{id}\n"));
    }
    if !asked_of(work, &ids[..=commit.len()])?.contains(" commit") {
        return Err(UNPACKED.to_owned());
    }
    work.write(ASKED, ids.as_bytes()).map_err(|_| UNPACKED)?;
    let packing = ["pack-objects", "--revs", "--stdout", "-q"];
    work.open(&Call::new(THEIRS, &packing).reading(ASKED).into(PACK))
        .map_err(|_| UNPACKED)?;
    let mut pack = File::open(work.path(PACK)).map_err(|_| UNPACKED)?;
    let mut head = [0_u8; 12];
    pack.read_exact(&mut head)
        .and_then(|()| pack.rewind())
        .map_err(|_| UNPACKED)?;
    if head[8..] == [0; 4] {
        return Ok(());
    }
    let checking = ["index-pack", "--stdin", "--fsck-objects"];
    let out = work
        .read(Call::new(STORE, &checking).reading(PACK))
        .map_err(|_| UNPACKED)?;
    let name = String::from_utf8_lossy(&out);
    let name = name.trim().rsplit('\t').next().unwrap_or_default();
    if !commit_plain(name) {
        return Err(UNPACKED.to_owned());
    }
    let name = format!("pack-{name}");
    let open = |end: &str| {
        let place = work.path(STORE).join(format!("objects/pack/{name}.{end}"));
        files::plain_file(&place).ok_or(UNPACKED)
    };
    let (mut pack, mut index) = (open("pack")?, open("idx")?);
    let copy = files::folder(&mirror.place).map_err(|_| FAILED)?;
    let kept = files::keep_pack(copy.as_fd(), &name, &mut pack, &mut index);
    kept.map_err(|_| FAILED.to_owned())
}

/// What the project's objects of these ids are, a line for each: its id and its kind, or that it
/// is missing.
fn asked_of(work: &Work<'_>, ids: &str) -> Result<String, String> {
    work.write(ASKED, ids.as_bytes()).map_err(|_| UNPACKED)?;
    let asking = ["cat-file", "--batch-check=%(objectname) %(objecttype)"];
    let out = work.read(Call::new(THEIRS, &asking).reading(ASKED));
    let out = out.map_err(|_| UNPACKED)?;
    Ok(String::from_utf8_lossy(&out).into_owned())
}

/// Has a branch follow a remote one. Inputs: the provider, the project, the branch and its two
/// settings. Output: done, or the refusal, with the config as it was.
fn follow(
    publish: &GitPublish<'_>,
    project: &str,
    branch: &str,
    wanted: &[(String, String)],
) -> Result<(), &'static str> {
    let project = commit::Project::open(publish, project)?;
    let repository = project.repository()?.ok_or(files::NOT_PLAIN)?;
    let git = repository.git.as_fd();
    let work = Work::new(publish, &project.path)?;
    let config = kept::read(git)?.unwrap_or_default();
    kept::changed(&work, (&project.path, git), branch, &config, wanted)
}
