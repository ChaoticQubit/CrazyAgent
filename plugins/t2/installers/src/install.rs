use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use sdk::Refusal;
use sdk::generated::installer::{Ended, InstallFromApp, Pending, QueueVerb, UpdateMode};
use sdk::generated::process::{InstallRecipe, InstallResult, InstallVerb, Installer};
use sdk::generated::programs::{Pin, Program};

use crate::{Keep, TARGETS, package, read};

/// The storage key of the waiting installs, two bytes each: the target and the verb.
pub const QUEUE_KEY: &str = "queue";

/// The storage key of the install a `take` started and no `finish` has ended.
pub const RUNNING_KEY: &str = "running";

/// The tools setup installs, after the harnesses in the queue's numbering.
pub const TOOLS: [&str; 6] = ["uv", "node", "graphify", "headroom", NPM_TOOL, POWERSHELL];

/// The tool setup installs with npm; its id is also its npm package.
const NPM_TOOL: &str = "context-mode";

/// PowerShell 7, which only a Windows computer finds or is offered; its id is also the name it
/// is removed by.
pub(crate) const POWERSHELL: &str = "powershell";

/// The tools setup installs with uv, by id, each with its Python package.
const UV_TOOLS: [(&str, &str); 2] = [("graphify", "graphifyy"), ("headroom", "headroom-ai")];

/// The program setup reports but never installs.
pub const MANUAL_TOOL: &str = "git";

/// An id this plugin does not install.
pub const UNKNOWN: &str = "installer_unknown";

/// An id that already waits or runs.
pub const ALREADY_QUEUED: &str = "installer_queued";

/// An update while the owner's settings do not allow updating.
pub const UPDATE_OFF: &str = "installer_update_off";

/// An install while the owner turned installing from the app off.
pub const INSTALL_OFF: &str = "installer_install_off";

/// A tool with no pinned release for this computer.
pub const UNAVAILABLE: &str = "installer_unavailable";

/// A removal of anything but a tool the app keeps in a folder of its own.
pub const NOT_REMOVABLE: &str = "installer_not_removable";

/// A `run` or `finish` with no matching started install.
pub const NOT_RUNNING: &str = "installer_not_running";

/// Stored queue or result bytes this plugin did not write.
pub const QUEUE_INVALID: &str = "installer_queue_invalid";

/// The most output bytes a finished run keeps, the end of it.
pub const OUTPUT_KEPT: usize = 16 * 1024;

/// The most bytes of a refusal or exit code a finished run keeps.
const CODE_KEPT: usize = 128;

const NO_CODE: u16 = u16::MAX;

const _: () = assert!(OUTPUT_KEPT + CODE_KEPT + 16 < 32 * 1024);
const _: () = assert!(TARGETS.len() + TOOLS.len() < u8::MAX as usize);

/// How many different installs can wait at once, one place each.
const PLACES: usize = TARGETS.len() + TOOLS.len();

fn name_of(target: usize) -> &'static str {
    TARGETS
        .get(target)
        .map_or_else(|| TOOLS[target - TARGETS.len()], |one| one.id)
}

fn index_of(id: &str) -> Option<usize> {
    (0..PLACES).find(|target| name_of(*target) == id)
}

/// The package of a tool the app keeps in a folder of its own and can remove, by its place in
/// the queue's numbering. Output: it, or none for a harness, uv or Node.
fn tool_package(target: usize) -> Option<&'static str> {
    let id = TOOLS.get(target.checked_sub(TARGETS.len())?)?;
    let with_uv = UV_TOOLS.iter().find(|(uv, _)| uv == id);
    with_uv
        .map(|(_, package)| *package)
        .or([NPM_TOOL, POWERSHELL].into_iter().find(|own| own == id))
}

/// What the queue needs from the host besides storage: its events, the programs found, the
/// pinned tool versions and the install itself.
pub(crate) trait Runs: Keep {
    fn queued_event(&mut self, id: &str) -> Result<(), Refusal>;
    fn setup_event(&mut self, id: &str) -> Result<(), Refusal>;
    fn ended_event(&mut self, verb: QueueVerb, ended: &Ended) -> Result<(), Refusal>;
    fn start(&mut self, recipe: InstallRecipe) -> Result<InstallResult, Refusal>;
    fn found(&mut self, program: &str) -> Result<Vec<Program>, Refusal>;

    /// Where the owner's own copy of a tool is, one the app does not use.
    fn elsewhere(&mut self, program: &str) -> Result<Option<String>, Refusal>;
    fn pin(&mut self, program: &str) -> Result<Option<Pin>, Refusal>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Entry {
    target: usize,
    verb: QueueVerb,
}

impl Entry {
    fn id(self) -> &'static str {
        name_of(self.target)
    }

    fn bytes(self) -> [u8; 2] {
        let target = u8::try_from(self.target).unwrap_or(u8::MAX);
        let verb = match self.verb {
            QueueVerb::Install => 0,
            QueueVerb::Update => 1,
            QueueVerb::Remove => 2,
        };
        [target, verb]
    }

    fn from_bytes(bytes: [u8; 2]) -> Result<Entry, Refusal> {
        let target = usize::from(bytes[0]);
        let verb = match bytes[1] {
            0 => QueueVerb::Install,
            1 => QueueVerb::Update,
            2 if tool_package(target).is_some() => QueueVerb::Remove,
            _ => return Err(failed(QUEUE_INVALID)),
        };
        if target >= PLACES {
            return Err(failed(QUEUE_INVALID));
        }
        Ok(Entry { target, verb })
    }
}

fn failed(code: &str) -> Refusal {
    Refusal::Failed {
        code: String::from(code),
    }
}

fn entry(id: &str, verb: QueueVerb, kind: Kind) -> Result<Entry, Refusal> {
    let target = index_of(id)
        .filter(|target| (*target < TARGETS.len()) == (kind == Kind::Harness))
        .ok_or_else(|| failed(UNKNOWN))?;
    Ok(Entry { target, verb })
}

fn entries(keep: &mut dyn Runs, key: &str) -> Result<Vec<Entry>, Refusal> {
    let Some(bytes) = keep.get(key)? else {
        return Ok(Vec::new());
    };
    if bytes.len() % 2 != 0 || bytes.len() > 2 * PLACES {
        return Err(failed(QUEUE_INVALID));
    }
    bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| Entry::from_bytes(*pair))
        .collect()
}

fn store(keep: &mut dyn Runs, key: &str, held: &[Entry]) -> Result<(), Refusal> {
    assert!(held.len() <= PLACES, "one place per install");
    let bytes = held.iter().flat_map(|entry| entry.bytes()).collect();
    keep.put(key, bytes)
}

fn running(keep: &mut dyn Runs) -> Result<Option<Entry>, Refusal> {
    Ok(entries(keep, RUNNING_KEY)?.first().copied())
}

/// Which verbs queue an entry: the harness verbs, gated by the owner's settings, or setup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Harness,
    Tool,
}

/// Appends installs or updates to the queue, all or none. Inputs: the host, the ids in run
/// order and the verb. Output: nothing, after one `HarnessQueued` per id, or the refusal:
/// the settings', `installer_unknown`, `installer_not_removable`, or `installer_queued` for
/// an id that waits, runs or is named twice.
pub(crate) fn enqueue(
    keep: &mut dyn Runs,
    ids: &[String],
    verb: QueueVerb,
    kind: Kind,
) -> Result<(), Refusal> {
    if kind == Kind::Harness {
        let settings = read(keep)?;
        match verb {
            QueueVerb::Install if settings.install == InstallFromApp::Off => {
                return Err(failed(INSTALL_OFF));
            }
            QueueVerb::Update if settings.mode != UpdateMode::CheckAndUpdate => {
                return Err(failed(UPDATE_OFF));
            }
            QueueVerb::Remove => return Err(failed(NOT_REMOVABLE)),
            QueueVerb::Install | QueueVerb::Update => {}
        }
    }
    let mut held = entries(keep, QUEUE_KEY)?;
    let started = running(keep)?;
    let mut added = Vec::new();
    for id in ids {
        let next = entry(id, verb, kind)?;
        if verb == QueueVerb::Remove && tool_package(next.target).is_none() {
            return Err(failed(NOT_REMOVABLE));
        }
        if started
            .iter()
            .chain(&held)
            .any(|one| one.target == next.target)
        {
            return Err(failed(ALREADY_QUEUED));
        }
        held.push(next);
        added.push(next);
    }
    if added.is_empty() {
        return Ok(());
    }
    store(keep, QUEUE_KEY, &held)?;
    added.iter().try_for_each(|one| match kind {
        Kind::Harness => keep.queued_event(one.id()),
        Kind::Tool => keep.setup_event(one.id()),
    })
}

/// The ids still waiting, in run order; the started one is not listed. Input: the host.
/// Output: the ids.
pub(crate) fn waiting(keep: &mut dyn Runs) -> Result<Vec<String>, Refusal> {
    Ok(entries(keep, QUEUE_KEY)?
        .into_iter()
        .map(|entry| entry.id().to_string())
        .collect())
}

/// Starts the head of the queue. A started install that never finished, as after a host
/// death, is answered again and nothing else moves. Input: the host. Output: the started
/// install, or none for an empty queue.
pub(crate) fn take(keep: &mut dyn Runs) -> Result<Option<Pending>, Refusal> {
    let started = match running(keep)? {
        Some(entry) => entry,
        None => {
            let mut held = entries(keep, QUEUE_KEY)?;
            if held.is_empty() {
                return Ok(None);
            }
            let head = held.remove(0);
            store(keep, QUEUE_KEY, &held)?;
            store(keep, RUNNING_KEY, &[head])?;
            head
        }
    };
    Ok(Some(Pending {
        id: started.id().to_string(),
        verb: started.verb,
    }))
}

fn recipe_of(keep: &mut dyn Runs, started: Entry) -> Result<Option<InstallRecipe>, Refusal> {
    let mut recipe = InstallRecipe {
        installer: Installer::NpmGlobal,
        name: String::new(),
        verb: None,
        version: None,
        target: None,
        python: None,
        lock: None,
        sha256: None,
        manager: None,
        args: Vec::new(),
        flags: Vec::new(),
    };
    if let Some(name) = package(started.id()) {
        recipe.name = String::from(name);
        recipe.verb = Some(match started.verb {
            QueueVerb::Install => InstallVerb::Install,
            QueueVerb::Update => InstallVerb::Update,
            QueueVerb::Remove => return Err(failed(NOT_REMOVABLE)),
        });
        return Ok(Some(recipe));
    }
    if started.verb == QueueVerb::Remove {
        let package = tool_package(started.target).ok_or_else(|| failed(NOT_REMOVABLE))?;
        recipe.installer = match package {
            NPM_TOOL => Installer::NpmGlobal,
            POWERSHELL => Installer::PowershellArchive,
            _ => Installer::UvTool,
        };
        recipe.name = String::from(package);
        recipe.verb = Some(InstallVerb::Remove);
        return Ok(Some(recipe));
    }
    let Some(pin) = keep.pin(started.id())? else {
        return Ok(None);
    };
    if let Some((_, package)) = UV_TOOLS.iter().find(|(id, _)| *id == started.id()) {
        recipe.installer = Installer::UvTool;
        recipe.name = String::from(*package);
        recipe.version = Some(pin.version);
        return Ok(Some(recipe));
    }
    if started.id() == NPM_TOOL {
        recipe.name = String::from(NPM_TOOL);
        recipe.verb = Some(InstallVerb::Install);
        recipe.version = Some(pin.version);
        return Ok(Some(recipe));
    }
    recipe.installer = match started.id() {
        "uv" => Installer::UvRelease,
        POWERSHELL => Installer::PowershellArchive,
        _ => Installer::NodeArchive,
    };
    recipe.version = Some(pin.version);
    recipe.target = Some(pin.target);
    recipe.sha256 = Some(pin.sha256);
    Ok(Some(recipe))
}

/// Runs the started install through `process.install` and writes nothing. Input: the host.
/// Output: how it ended, with `ended_ms` zero for the caller to set; a refused or failed
/// install is an ended run with its code, so the queue moves on.
pub(crate) fn run(keep: &mut dyn Runs) -> Result<Ended, Refusal> {
    let started = running(keep)?.ok_or_else(|| failed(NOT_RUNNING))?;
    let answer = recipe_of(keep, started).and_then(|recipe| match recipe {
        Some(recipe) => keep.start(recipe),
        None => Err(failed(UNAVAILABLE)),
    });
    let (ok, code, output) = match answer {
        Ok(ran) if ran.code == 0 => (true, None, ran.output),
        Ok(ran) => (
            false,
            Some(format!("installer_exit_{}", ran.code)),
            ran.output,
        ),
        Err(Refusal::Failed { code } | Refusal::Rejected { code }) => {
            (false, Some(code), Vec::new())
        }
        Err(_) => (false, Some(String::from("installer_refused")), Vec::new()),
    };
    Ok(Ended {
        id: started.id().to_string(),
        ok,
        code,
        output,
        ended_ms: 0,
    })
}

/// Records how the started install ended and clears it. Inputs: the host and the result,
/// whose code and output are cut to their bounds. Output: nothing, after the matching
/// ended event, or `installer_not_running` for an id that is not the started one.
pub(crate) fn finish(keep: &mut dyn Runs, ended: Ended) -> Result<(), Refusal> {
    let started = running(keep)?
        .filter(|entry| entry.id() == ended.id)
        .ok_or_else(|| failed(NOT_RUNNING))?;
    let kept = bounded(ended);
    keep.put(&result_key(started.id()), encode(&kept))?;
    store(keep, RUNNING_KEY, &[])?;
    keep.ended_event(started.verb, &kept)
}

/// How the last run of a harness ended. Inputs: the host and the id. Output: the result,
/// none before the first run, or `installer_unknown`.
pub(crate) fn last(keep: &mut dyn Runs, id: &str) -> Result<Option<Ended>, Refusal> {
    if index_of(id).is_none() {
        return Err(failed(UNKNOWN));
    }
    keep.get(&result_key(id))?
        .map(|bytes| decode(id, &bytes))
        .transpose()
}

fn result_key(id: &str) -> String {
    format!("last/{id}")
}

fn bounded(mut ended: Ended) -> Ended {
    let cut = ended.output.len().saturating_sub(OUTPUT_KEPT);
    ended.output.drain(..cut);
    if let Some(code) = ended.code.as_mut() {
        let mut end = code.len().min(CODE_KEPT);
        while !code.is_char_boundary(end) {
            end -= 1;
        }
        code.truncate(end);
    }
    ended
}

fn encode(ended: &Ended) -> Vec<u8> {
    let mut bytes = Vec::from([u8::from(ended.ok)]);
    bytes.extend_from_slice(&ended.ended_ms.to_le_bytes());
    let code = ended.code.as_deref().map(str::as_bytes);
    let width = code.map_or(NO_CODE, |code| {
        u16::try_from(code.len()).unwrap_or(NO_CODE - 1)
    });
    bytes.extend_from_slice(&width.to_le_bytes());
    bytes.extend_from_slice(code.unwrap_or_default());
    bytes.extend_from_slice(&ended.output);
    bytes
}

fn decode(id: &str, bytes: &[u8]) -> Result<Ended, Refusal> {
    let invalid = || failed(QUEUE_INVALID);
    let (&ok, rest) = bytes.split_first().ok_or_else(invalid)?;
    let (ended_ms, rest) = rest.split_first_chunk::<8>().ok_or_else(invalid)?;
    let (width, rest) = rest.split_first_chunk::<2>().ok_or_else(invalid)?;
    let width = u16::from_le_bytes(*width);
    let (code, output) = if width == NO_CODE {
        (None, rest)
    } else {
        let (code, output) = rest
            .split_at_checked(usize::from(width))
            .ok_or_else(invalid)?;
        let code = core::str::from_utf8(code).map_err(|_| invalid())?;
        (Some(String::from(code)), output)
    };
    if ok > 1 {
        return Err(invalid());
    }
    Ok(Ended {
        id: String::from(id),
        ok: ok == 1,
        code,
        output: output.to_vec(),
        ended_ms: u64::from_le_bytes(*ended_ms),
    })
}

#[cfg(test)]
pub(crate) mod tests;
