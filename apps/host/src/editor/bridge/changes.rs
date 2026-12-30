use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::{Value, json};

use sdk::generated::agents::Provide;

use super::asks::{self, Asks};
use super::{Allowance, CALLER, Limit, Served, code, locked, titled};
use crate::agents::AgentCaps;
use crate::agents::reads::sets::{ChangeSet, FileKind, SetFile, SetFiles};

#[cfg(test)]
mod tests;

/// The most change sets listed that wait for the owner, and the most that are set aside.
const OPEN_MAX: usize = 40;
const ASIDE_MAX: usize = 10;
/// How long a list waits for the look at the copies that it starts.
const LOOK_WAIT: Duration = Duration::from_millis(1_500);
/// How often the copy of an agent that does not run is looked at, and one that could not be
/// read or cannot be told from itself after a write is read again.
const RESTING: Duration = Duration::from_secs(15);
/// Looks at the copies take at most one part in this many of the time.
const SHARE: u32 = 20;
/// The most bytes of files or text in one reply, as they are written in it.
const PAGE_BYTES: usize = 48 * 1024;
/// How many texts are kept between two pages of them: the two sides of a diff.
const TEXTS_KEPT: usize = 2;
/// How often one launch may ask for changes, their files and their text.
const ASKS: Limit = Limit {
    most: 400,
    back: Duration::from_millis(25),
};

/// The most bytes of one comment on a line.
const COMMENT_BYTES_MAX: usize = 2048;

/// How often one launch may ask for the Changes page, and how long it waits for the app.
const PAGES: Limit = Limit {
    most: 3,
    back: Duration::from_secs(5),
};
const PAGE_WAIT: Duration = Duration::from_secs(3);

/// The refusal of a change set that is not one of this project's.
const UNKNOWN: &str = "ide_changes_unknown";
/// How much of a commented line's start a comment carries and is matched by.
const QUOTED_CHARS: usize = 200;

/// The line, counted from 1, that still reads as commented: the same one, else the only one
/// that does. Inputs: the file's bytes, the line commented on and what it read.
fn found_again(bytes: &[u8], line: usize, quoted: &str) -> Option<usize> {
    let text = String::from_utf8_lossy(bytes);
    let same = text
        .split_terminator('\n')
        .enumerate()
        .filter(|(_, found)| {
            let found = found.strip_suffix('\r').unwrap_or(found);
            found.chars().take(QUOTED_CHARS).eq(quoted.chars())
        });
    let numbers: Vec<usize> = same.map(|(at, _)| at + 1).collect();
    match numbers[..] {
        _ if numbers.contains(&line) => Some(line),
        [only] => Some(only),
        _ => None,
    }
}

/// The refusal of a head that is not the one last listed.
const MOVED: &str = "ide_changes_moved";
/// The refusal of a file that is not one of the change set's, or has no text on that side.
const NO_FILE: &str = "ide_change_unknown";

/// The change sets of the host's agents, as far as the bridge reaches them.
pub trait Sets: Send + Sync {
    /// The agents of a project whose changes wait or are set aside, in the page's order.
    fn sets(&self, project: &str) -> Result<Vec<ChangeSet>, String>;
    /// A number that stays the same while a copy does, none when that cannot be told.
    fn stamp(&self, id: &str) -> Option<u64>;
    /// Reads the files of a set with git.
    fn files(&self, id: &str) -> Result<SetFiles, String>;
    /// What git keeps under the id of a file's content.
    fn content(&self, id: &str, content: &str) -> Result<Vec<u8>, String>;
    /// Puts a set on its branch as one commit, exactly as its head names it. Output: the commit.
    fn accept(&self, id: &str, head: &str, message: String) -> Result<String, String>;
    /// Sets the changes of a set aside, exactly as its head names them.
    fn discard(&self, id: &str, head: &str) -> Result<(), String>;
    /// Brings changes set aside back.
    fn restore(&self, id: &str) -> Result<(), String>;
}

impl Sets for AgentCaps {
    fn sets(&self, project: &str) -> Result<Vec<ChangeSet>, String> {
        self.change_sets(project).map_err(code)
    }

    fn stamp(&self, id: &str) -> Option<u64> {
        self.copy_stamp(id)
    }

    fn files(&self, id: &str) -> Result<SetFiles, String> {
        self.change_files(id).map_err(code)
    }

    fn content(&self, id: &str, content: &str) -> Result<Vec<u8>, String> {
        self.change_content(id, content).map_err(code)
    }

    fn accept(&self, id: &str, head: &str, message: String) -> Result<String, String> {
        #[cfg(test)]
        let _scope = self.scoped();
        let accepted = Provide::accept(self, CALLER, id.to_owned(), head.to_owned(), message);
        accepted.map(|done| done.commit).map_err(code)
    }

    fn discard(&self, id: &str, head: &str) -> Result<(), String> {
        #[cfg(test)]
        let _scope = self.scoped();
        Provide::discard(self, CALLER, id.to_owned(), head.to_owned()).map_err(code)
    }

    fn restore(&self, id: &str) -> Result<(), String> {
        #[cfg(test)]
        let _scope = self.scoped();
        Provide::restore(self, CALLER, id.to_owned()).map_err(code)
    }
}

/// One page of the files of a set, at the head the list named.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Files {
    id: String,
    head: String,
    after: usize,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Side {
    Before,
    After,
}

/// One page of one side of a changed file.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Text {
    id: String,
    head: String,
    path: String,
    side: Side,
    page: usize,
}

/// An accept of a set at the head the owner was shown.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Accept {
    id: String,
    head: String,
    message: String,
}

/// A discard of a set at the head the owner was shown.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Discard {
    id: String,
    head: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Restore {
    id: String,
}

/// A comment of the owner on one line, counted from 1, of a changed file, with the head of
/// the set it was written on and the start of what that line read.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Comment {
    id: String,
    head: String,
    path: String,
    line: std::num::NonZeroU32,
    quoted: String,
    text: String,
}

/// The project's sets, with whether each copy is to be looked at again at once.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct List {
    #[serde(default)]
    anew: bool,
}

/// What was last read of one set. `stamp` is of the copy before it was read.
#[derive(Clone)]
struct Known {
    version: String,
    stamp: Option<u64>,
    looked: Instant,
    files: Result<Arc<SetFiles>, String>,
}

#[derive(Default)]
struct Held {
    known: HashMap<String, Known>,
    looking: bool,
    /// When the copies may be looked at again.
    free: Option<Instant>,
}

/// A file's text cut into pages, each by where it starts.
struct Paged {
    content: String,
    text: String,
    starts: Vec<usize>,
}

/// What one launch knows of its project's change sets.
pub(super) struct Changes {
    held: Mutex<Held>,
    looked: Condvar,
    texts: Mutex<VecDeque<Arc<Paged>>>,
    asks: Mutex<Allowance>,
    pages: Mutex<Allowance>,
    /// The asks for the project's Changes page, which the app takes.
    pub(super) page: Asks,
}

impl Changes {
    pub(super) fn new(now: Instant) -> Self {
        Self {
            held: Mutex::default(),
            looked: Condvar::new(),
            texts: Mutex::default(),
            asks: Mutex::new(Allowance::full(ASKS, now)),
            pages: Mutex::new(Allowance::full(PAGES, now)),
            page: Asks::default(),
        }
    }
}

/// Ends a look however its thread ends, so that the next list can start another.
struct Looking<'a>(&'a Changes);

impl Drop for Looking<'_> {
    fn drop(&mut self) {
        locked(&self.0.held).looking = false;
        self.0.looked.notify_all();
    }
}

/// How many bytes a character takes in a reply.
fn written(found: char) -> usize {
    match found {
        '"' | '\\' | '\n' | '\r' | '\t' | '\u{8}' | '\u{c}' => 2,
        '\0'..='\u{1f}' => 6,
        _ => found.len_utf8(),
    }
}

impl Paged {
    fn new(content: &str, bytes: &[u8]) -> Self {
        let text = String::from_utf8_lossy(bytes).into_owned();
        let mut starts = vec![0];
        let mut size = 0;
        for (at, found) in text.char_indices() {
            if size + written(found) > PAGE_BYTES {
                starts.push(at);
                size = 0;
            }
            size += written(found);
        }
        Self {
            content: content.to_owned(),
            text,
            starts,
        }
    }

    /// A page and the number of the next, none past the last.
    fn page(&self, page: usize) -> Option<Value> {
        let start = *self.starts.get(page)?;
        let next = self.starts.get(page + 1);
        let text = &self.text[start..next.copied().unwrap_or(self.text.len())];
        Some(json!({ "text": text, "next": next.map(|_| page + 1) }))
    }
}

fn row(file: &SetFile) -> Value {
    json!({
        "path": file.path,
        "named": file.named,
        "old_path": file.old_path,
        "status": file.status,
        "kind": match file.kind {
            FileKind::Text => "text",
            FileKind::Binary => "binary",
            FileKind::Link => "link",
            FileKind::Submodule => "submodule",
        },
        "marks": file.marks,
        "content": file.after,
        "same": file.before == file.after,
    })
}

impl Served {
    /// Whether the owner pressed the editor's button for the project's Changes page since the
    /// app last asked. It names no more than the page, so nothing the editor says reaches it.
    pub(crate) fn page_wanted(&self) -> bool {
        let page = &self.changes.page;
        let ask = page.take(Duration::ZERO)["ask"].as_u64();
        ask.is_some_and(|ask| page.answer(ask, true).is_ok())
    }

    /// Asks the app for the project's Changes page and waits until the app takes that.
    pub(super) fn open_changes(&self) -> Result<Value, String> {
        if !locked(&self.changes.pages).take(Instant::now()) {
            return Err("ide_changes_too_many".to_owned());
        }
        let put = self.changes.page.put(json!({}), PAGE_WAIT);
        put.map_err(|code| match code {
            asks::FULL => "ide_changes_too_many",
            _ => "ide_changes_page_closed",
        })?;
        Ok(json!({}))
    }

    fn sets(&self) -> Result<&dyn Sets, String> {
        self.agents
            .sets()
            .ok_or_else(|| "ide_agents_unavailable".to_owned())
    }

    fn may_ask(&self) -> Result<(), String> {
        let may = locked(&self.changes.asks).take(Instant::now());
        may.then_some(())
            .ok_or_else(|| "ide_changes_too_many".to_owned())
    }

    /// The sets that are listed, and whether the project has more.
    fn listed_sets(&self) -> Result<(Vec<ChangeSet>, bool), String> {
        let all = self.sets()?.sets(&self.project)?;
        let count = all.len();
        let (open, aside): (Vec<_>, Vec<_>) = all.into_iter().partition(|set| set.open);
        let open = open.into_iter().take(OPEN_MAX);
        let sets: Vec<_> = open.chain(aside.into_iter().take(ASIDE_MAX)).collect();
        let more = sets.len() < count;
        Ok((sets, more))
    }

    /// Reads again what changed since it was last read. A set whose record and copy are as they
    /// were starts no git. Inputs: the sets and whether every copy is to be looked at now.
    fn look(&self, sets: &[ChangeSet], anew: bool) {
        let Ok(agents) = self.sets() else {
            return;
        };
        let began = Instant::now();
        let free = locked(&self.changes.held).free;
        let may_look = anew || free.is_none_or(|free| free <= began);
        let mut spent = Duration::ZERO;
        for set in sets {
            if self.grant().ended {
                return;
            }
            let known = locked(&self.changes.held).known.get(&set.id).cloned();
            let known = known.filter(|known| known.version == set.version);
            if let Some(known) = &known {
                let unsure = known.files.is_err() || (set.open && known.stamp.is_none());
                let rests = (!set.running || unsure) && known.looked.elapsed() < RESTING;
                let done = !set.open && known.files.is_ok();
                if done || !may_look || (rests && !anew) {
                    continue;
                }
            }
            let looked = Instant::now();
            let stamp = set.open.then(|| agents.stamp(&set.id)).flatten();
            spent += looked.elapsed();
            let files = match known {
                Some(known) if stamp.is_some() && known.stamp == stamp && known.files.is_ok() => {
                    known.files
                }
                _ => match agents.files(&set.id) {
                    Err(code) if code == crate::agents::reads::READING => continue,
                    read => read.map(Arc::new),
                },
            };
            let now = Known {
                version: set.version.clone(),
                stamp,
                looked,
                files,
            };
            let mut held = locked(&self.changes.held);
            held.known.insert(set.id.clone(), now);
        }
        let ids: HashSet<&str> = sets.iter().map(|set| set.id.as_str()).collect();
        let mut held = locked(&self.changes.held);
        held.known.retain(|id, _| ids.contains(id.as_str()));
        if may_look {
            held.free = Some(Instant::now() + spent * SHARE);
        }
    }

    /// The project's change sets as last read, without their files. It starts a look at the
    /// copies when none is under way and waits a moment for it. `reading` says that
    /// the look goes on or that a set is left out because it was never read.
    pub(super) fn change_list(self: &Arc<Self>, List { anew }: List) -> Result<Value, String> {
        self.may_ask()?;
        let (sets, more) = self.listed_sets()?;
        let anew = anew && locked(&self.lists).take(Instant::now());
        let starts = !std::mem::replace(&mut locked(&self.changes.held).looking, true);
        if starts {
            let (served, sets) = (Arc::clone(self), sets.clone());
            let look = move || {
                let _looking = Looking(&served.changes);
                served.look(&sets, anew);
            };
            let thread = std::thread::Builder::new().name("editor-changes".to_owned());
            if thread.spawn(look).is_err() {
                drop(Looking(&self.changes));
            }
        }
        let (held, _) = self
            .changes
            .looked
            .wait_timeout_while(locked(&self.changes.held), LOOK_WAIT, |held| held.looking)
            .unwrap_or_else(PoisonError::into_inner);
        let mut reading = held.looking;
        let mut rows = Vec::new();
        for set in &sets {
            let known = held.known.get(&set.id);
            let Some(known) = known.filter(|known| known.version == set.version) else {
                reading = true;
                continue;
            };
            let (head, total, problem) = match &known.files {
                Ok(files) if files.whole => (Some(&files.head), files.files.len(), None),
                Ok(files) => (Some(&files.head), 0, Some("too_large")),
                Err(_) => (None, 0, Some("unread")),
            };
            if total == 0 && problem.is_none() {
                continue;
            }
            rows.push(json!({
                "id": set.id,
                "name": titled(&set.task, &set.id),
                "open": set.open,
                "running": set.running,
                "message": set.message,
                "target": set.target,
                "head": head,
                "total": total,
                "problem": problem,
            }));
        }
        let worktrees = self
            .root
            .join(kernel_common::names::CRAZYAGENT_DIRECTORY)
            .join("worktrees");
        Ok(json!({ "sets": rows, "worktrees": worktrees, "reading": reading, "more": more }))
    }

    /// One set of this project with its files, at the head the editor was given.
    fn shown(&self, id: &str, head: &str) -> Result<(ChangeSet, Arc<SetFiles>), String> {
        let sets = self.sets()?.sets(&self.project)?;
        let set = sets.into_iter().find(|set| set.id == id).ok_or(UNKNOWN)?;
        let known = locked(&self.changes.held).known.get(id).cloned();
        let files = known
            .filter(|known| known.version == set.version)
            .and_then(|known| known.files.ok())
            .filter(|files| files.head == head)
            .ok_or(MOVED)?;
        Ok((set, files))
    }

    /// One page of a set's files.
    pub(super) fn change_files(&self, asked: &Files) -> Result<Value, String> {
        self.may_ask()?;
        let (_, files) = self.shown(&asked.id, &asked.head)?;
        let rest = files.files.get(asked.after..).ok_or(NO_FILE)?;
        let mut size = 0;
        let mut rows = Vec::new();
        for file in rest {
            let row = row(file);
            size += row.to_string().len() + 1;
            if size > PAGE_BYTES && !rows.is_empty() {
                break;
            }
            rows.push(row);
        }
        let next = asked.after + rows.len();
        let next = (next < files.files.len()).then_some(next);
        Ok(json!({ "files": rows, "next": next }))
    }

    /// One page of a file's text before or after the change, as git keeps it: the copy on the
    /// disk is not read.
    pub(super) fn change_text(&self, asked: &Text) -> Result<Value, String> {
        self.may_ask()?;
        let (set, files) = self.shown(&asked.id, &asked.head)?;
        let file = files.files.iter().find(|file| file.path == asked.path);
        let file = file.filter(|file| file.named).ok_or(NO_FILE)?;
        if !matches!(file.kind, FileKind::Text | FileKind::Link) {
            return Err("ide_change_not_text".to_owned());
        }
        let content = match asked.side {
            Side::Before => &file.before,
            Side::After => &file.after,
        };
        let content = content.as_ref().ok_or(NO_FILE)?;
        let page = self.paged(&set.id, content)?.page(asked.page);
        page.ok_or_else(|| NO_FILE.to_owned())
    }

    /// Accepts a set as the owner was shown it. The agents check the head against the files as
    /// they are now, so a set the editor could not show whole is refused here.
    pub(super) fn change_accept(&self, asked: Accept) -> Result<Value, String> {
        self.may_ask()?;
        let (set, files) = self.shown(&asked.id, &asked.head)?;
        if !files.whole {
            return Err("agents_changes_too_large".to_owned());
        }
        let commit = self.sets()?.accept(&set.id, &asked.head, asked.message)?;
        Ok(json!({ "commit": commit, "branch": set.target }))
    }

    /// Sets a set aside as the owner was shown it.
    pub(super) fn change_discard(&self, asked: &Discard) -> Result<Value, String> {
        self.may_ask()?;
        let (set, _) = self.shown(&asked.id, &asked.head)?;
        self.sets()?.discard(&set.id, &asked.head)?;
        Ok(json!({}))
    }

    /// Brings a set of this project back that was set aside.
    pub(super) fn change_restore(&self, asked: &Restore) -> Result<Value, String> {
        self.may_ask()?;
        let agents = self.sets()?;
        let sets = agents.sets(&self.project)?;
        let set = sets.iter().find(|set| set.id == asked.id).ok_or(UNKNOWN)?;
        agents.restore(&set.id)?;
        Ok(json!({}))
    }

    /// Sends an agent a comment on a line of its changes, as a message of the editor's that
    /// begins with the file and the line. A file is one the host listed, and still there.
    pub(super) fn change_comment(&self, asked: &Comment) -> Result<Value, String> {
        self.may_ask()?;
        let text = &asked.text;
        if text.trim().is_empty()
            || text.len() > COMMENT_BYTES_MAX
            || asked.quoted.chars().count() > QUOTED_CHARS
        {
            return Err("ide_message_invalid".to_owned());
        }
        let sets = self.sets()?.sets(&self.project)?;
        let set = sets.iter().find(|set| set.id == asked.id && set.open);
        let set = set.ok_or(UNKNOWN)?;
        let known = locked(&self.changes.held).known.get(&set.id).cloned();
        let files = known.and_then(|known| known.files.ok()).ok_or(NO_FILE)?;
        let file = files.files.iter().find(|file| file.path == asked.path);
        let file = file.filter(|file| file.named && file.after.is_some());
        if file.ok_or(NO_FILE)?.kind != FileKind::Text {
            return Err("ide_change_not_text".to_owned());
        }
        let place = self.commented(&set.id, asked)?;
        self.send(&set.id, &format!("{place}\n{text}"))
    }

    /// Where a comment's line is in the files as they are now. Inputs: the set and the
    /// comment. Output: the words naming the line, or saying that it moved.
    fn commented(&self, id: &str, asked: &Comment) -> Result<String, String> {
        let now = self.sets()?.files(id)?;
        let (path, line, quoted) = (&asked.path, asked.line.get() as usize, &asked.quoted);
        if now.head == asked.head {
            return Ok(format!("On {path:?}, line {line} of your changes:"));
        }
        let file = now.files.iter().find(|file| file.path == *path);
        let bytes = file
            .and_then(|file| file.after.as_deref())
            .and_then(|content| self.sets().ok()?.content(id, content).ok())
            .unwrap_or_default();
        Ok(match found_again(&bytes, line, quoted) {
            Some(at) => format!("On {path:?}, line {at} of your changes, which reads {quoted:?}:"),
            None => format!(
                "On {path:?}, about the line {quoted:?}, which was line {line}. Your files have \
                 changed since and that line has moved or changed:"
            ),
        })
    }

    /// A content's text in pages, read once for as long as its pages are asked for.
    fn paged(&self, id: &str, content: &str) -> Result<Arc<Paged>, String> {
        let kept = locked(&self.changes.texts)
            .iter()
            .find(|text| text.content == content)
            .cloned();
        if let Some(kept) = kept {
            return Ok(kept);
        }
        let bytes = self.sets()?.content(id, content)?;
        let text = Arc::new(Paged::new(content, &bytes));
        let mut texts = locked(&self.changes.texts);
        texts.push_back(Arc::clone(&text));
        if texts.len() > TEXTS_KEPT {
            texts.pop_front();
        }
        Ok(text)
    }
}
