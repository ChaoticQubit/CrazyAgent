use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use sdk::Refusal;
use sdk::generated::mcp::{Draft, Server, ServerCheck, ServerKey, ServerState};
use sdk::json::{self, Json};

use crate::rules::{self, refused};

#[cfg(test)]
pub(crate) mod tests;

/// Where each server's record is stored, before its name.
const KEY: &str = "server.";
/// The most servers the owner can add, all projects together.
const SERVERS_MAX: usize = 50;
/// The most projects one server can be switched off in.
const OFF_MAX: usize = 256;
const PROJECT_BYTES_MAX: usize = 256;

/// The plugin's own store.
pub(crate) trait Store {
    fn get(&self, key: &str) -> Result<Option<Vec<u8>>, Refusal>;
    fn put(&mut self, key: &str, value: Vec<u8>) -> Result<(), Refusal>;
    fn remove(&mut self, key: &str) -> Result<(), Refusal>;
    /// Every stored key.
    fn keys(&self) -> Result<Vec<String>, Refusal>;
}

/// What a server runs, or where it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Form {
    pub(crate) runs: Option<Vec<String>>,
    pub(crate) url: Option<String>,
    /// The names of its keys, each a variable a command is run with or a header an address
    /// is sent.
    pub(crate) keys: Vec<String>,
}

/// A key the owner began to save: its name, the number its value is stored under and
/// whether that store ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Held {
    pub(crate) name: String,
    pub(crate) slot: u64,
    pub(crate) saved: bool,
    /// Whether the saved value is too short to be sent to an address.
    pub(crate) short: bool,
}

impl Held {
    /// The name the key's value is stored under, which no later key takes.
    pub(crate) fn kept(&self) -> String {
        format!("key-{}", self.slot)
    }
}

/// What the last check of a server found, or that one is running.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Checked {
    pub(crate) running: bool,
    /// The number this check alone has.
    pub(crate) number: u64,
    /// Whether the server has more tools than the ones kept.
    pub(crate) cut: bool,
    pub(crate) problem: Option<String>,
    pub(crate) tools: Vec<String>,
}

/// One server as stored.
#[derive(Debug, Clone)]
pub(crate) struct Record {
    /// The one project it is for, none for every project.
    pub(crate) project: Option<String>,
    pub(crate) form: Form,
    on: bool,
    off_in: Vec<String>,
    /// Exactly what the owner last approved.
    approved: Option<Form>,
    pub(crate) version: u64,
    pub(crate) held: Vec<Held>,
    /// The keys whose saved value was dropped because what runs changed.
    pub(crate) cleared: Vec<String>,
    /// The last check of the server as it is now.
    pub(crate) check: Option<Checked>,
}

impl Record {
    /// The name a key's value is stored under, when it is saved.
    pub(crate) fn kept(&self, key: &str) -> Option<String> {
        let held = self.held.iter().find(|held| held.saved && held.name == key);
        held.map(Held::kept)
    }

    /// Whether a project's screens show the server.
    pub(crate) fn project_is(&self, project: &str) -> bool {
        self.project.as_deref().is_none_or(|only| only == project)
    }

    /// Whether the server is on for a project.
    pub(crate) fn reaches(&self, project: &str) -> bool {
        self.on
            && self.project.as_deref().is_none_or(|only| only == project)
            && !self.off_in.iter().any(|off| off == project)
    }
}

/// Whether the owner approved the server exactly as it is now, and it is still a shape that
/// may run.
pub(crate) fn approved(record: &Record) -> bool {
    record.approved.as_ref() == Some(&record.form)
        && rules::form(record.form.runs.as_deref(), record.form.url.as_deref()).is_ok()
        && rules::keys(&record.form.keys, record.form.url.is_some()).is_ok()
}

fn optional(text: Option<&str>) -> Json {
    text.map_or_else(Json::null, Json::text)
}

fn number(value: u64) -> Json {
    Json::number(i64::try_from(value).unwrap_or(i64::MAX))
}

fn form_json(form: &Form) -> Json {
    let runs = form.runs.as_ref().map_or_else(Json::null, |words| {
        Json::list(words.iter().map(|word| Json::text(word)))
    });
    let keys = Json::list(form.keys.iter().map(|key| Json::text(key)));
    Json::object([
        ("runs", runs),
        ("url", optional(form.url.as_deref())),
        ("keys", keys),
    ])
}

fn check_json(check: &Checked) -> Json {
    Json::object([
        ("running", Json::bool(check.running)),
        ("number", number(check.number)),
        ("cut", Json::bool(check.cut)),
        ("problem", optional(check.problem.as_deref())),
        (
            "tools",
            Json::list(check.tools.iter().map(|tool| Json::text(tool))),
        ),
    ])
}

fn written(record: &Record) -> Vec<u8> {
    Json::object([
        ("project", optional(record.project.as_deref())),
        ("form", form_json(&record.form)),
        ("on", Json::bool(record.on)),
        (
            "off_in",
            Json::list(record.off_in.iter().map(|project| Json::text(project))),
        ),
        (
            "approved",
            record.approved.as_ref().map_or_else(Json::null, form_json),
        ),
        ("version", number(record.version)),
        (
            "check",
            record.check.as_ref().map_or_else(Json::null, check_json),
        ),
        (
            "cleared",
            Json::list(record.cleared.iter().map(|name| Json::text(name))),
        ),
        (
            "held",
            Json::list(record.held.iter().map(|held| {
                Json::object([
                    ("name", Json::text(&held.name)),
                    ("slot", number(held.slot)),
                    ("saved", Json::bool(held.saved)),
                    ("short", Json::bool(held.short)),
                ])
            })),
        ),
    ])
    .write()
}

fn texts(value: &Json) -> Option<Vec<String>> {
    value
        .items()?
        .map(|item| item.as_text().map(String::from))
        .collect()
}

fn text_or_none(value: &Json) -> Option<Option<String>> {
    match value.is_null() {
        true => Some(None),
        false => value.as_text().map(|text| Some(String::from(text))),
    }
}

fn form_of(value: &Json) -> Option<Form> {
    let runs = value.field("runs")?;
    Some(Form {
        runs: match runs.is_null() {
            true => None,
            false => Some(texts(runs)?),
        },
        url: text_or_none(value.field("url")?)?,
        keys: value.field("keys").map_or(Some(Vec::new()), texts)?,
    })
}

fn held_of(value: &Json) -> Option<Held> {
    Some(Held {
        name: value.field("name")?.as_text()?.into(),
        slot: value.field("slot")?.as_unsigned()?,
        saved: value.field("saved")?.as_bool()?,
        short: value.field("short").map_or(Some(false), Json::as_bool)?,
    })
}

fn check_of(value: &Json) -> Option<Checked> {
    Some(Checked {
        running: value.field("running")?.as_bool()?,
        number: value.field("number").map_or(Some(0), Json::as_unsigned)?,
        cut: value.field("cut").map_or(Some(false), Json::as_bool)?,
        problem: text_or_none(value.field("problem")?)?,
        tools: texts(value.field("tools")?)?,
    })
}

fn read(bytes: &[u8]) -> Option<Record> {
    let value = json::read(bytes).ok()?;
    let approved = value.field("approved")?;
    Some(Record {
        project: text_or_none(value.field("project")?)?,
        form: form_of(value.field("form")?)?,
        on: value.field("on")?.as_bool()?,
        off_in: texts(value.field("off_in")?)?,
        approved: match approved.is_null() {
            true => None,
            false => Some(form_of(approved)?),
        },
        version: value.field("version")?.as_unsigned()?,
        held: value.field("held").map_or(Some(Vec::new()), |held| {
            held.items()?.map(held_of).collect()
        })?,
        cleared: value.field("cleared").map_or(Some(Vec::new()), texts)?,
        check: value.field("check").and_then(check_of),
    })
}

/// Every server that reads back under a name that may still be used, in name order.
pub(crate) fn records(store: &dyn Store) -> Result<Vec<(String, Record)>, Refusal> {
    let mut found = Vec::new();
    for key in store.keys()? {
        let Some(id) = key.strip_prefix(KEY) else {
            continue;
        };
        if rules::name(id).is_err() {
            continue;
        }
        if let Some(record) = store.get(&key)?.and_then(|bytes| read(&bytes)) {
            found.push((String::from(id), record));
        }
    }
    found.sort_by(|a, b| a.0.cmp(&b.0));
    found.truncate(SERVERS_MAX);
    Ok(found)
}

pub(crate) fn record(store: &dyn Store, id: &str) -> Result<Record, Refusal> {
    rules::name(id)?;
    store
        .get(&format!("{KEY}{id}"))?
        .and_then(|bytes| read(&bytes))
        .ok_or_else(|| refused("mcp_server_missing"))
}

pub(crate) fn save(store: &mut dyn Store, id: &str, record: &Record) -> Result<(), Refusal> {
    store.put(&format!("{KEY}{id}"), written(record))
}

fn project_id(project: &str) -> Result<(), Refusal> {
    if project.is_empty() || project.len() > PROJECT_BYTES_MAX {
        return Err(refused("mcp_project_invalid"));
    }
    Ok(())
}

/// The servers a screen shows. Input: the project looked at, none for the app's settings.
/// Output: for a project its own and every project's, else all of them.
pub(crate) fn list(store: &dyn Store, project: Option<&str>) -> Result<Vec<Server>, Refusal> {
    let shown = records(store)?.into_iter().filter(|(_, record)| {
        project.is_none_or(|here| record.project.as_deref().is_none_or(|only| only == here))
    });
    Ok(shown
        .map(|(id, record)| Server {
            state: match approved(&record) {
                true => ServerState::Approved,
                false => ServerState::NeedsApproval,
            },
            on_here: project.is_none_or(|here| !record.off_in.iter().any(|off| off == here)),
            on: record.on && !own_off(&record),
            id,
            project: record.project,
            runs: record.form.runs,
            url: record.form.url,
            version: record.version,
            check: record.check.map(|check| ServerCheck {
                running: check.running,
                problem: check.problem,
                tools: check.tools,
                cut: check.cut,
            }),
            keys: record
                .form
                .keys
                .into_iter()
                .map(|name| {
                    let held = record
                        .held
                        .iter()
                        .find(|held| held.saved && held.name == name);
                    let (saved, short) = (held.is_some(), held.is_some_and(|held| held.short));
                    ServerKey {
                        short,
                        cleared: !saved && record.cleared.contains(&name),
                        saved,
                        name,
                    }
                })
                .collect(),
        })
        .collect())
}

/// Saves a new server, which waits for the owner's approval.
pub(crate) fn add(
    store: &mut dyn Store,
    id: &str,
    project: Option<String>,
    draft: Draft,
) -> Result<(), Refusal> {
    rules::name(id)?;
    if let Some(project) = &project {
        project_id(project)?;
    }
    rules::form(draft.runs.as_deref(), draft.url.as_deref())?;
    rules::keys(&draft.keys, draft.url.is_some())?;
    if let Some(url) = draft.url.as_deref().filter(|_| !draft.keys.is_empty()) {
        rules::keyed(url)?;
    }
    let key = format!("{KEY}{id}");
    if store.get(&key)?.is_some() {
        return Err(refused("mcp_name_taken"));
    }
    if records(store)?.len() >= SERVERS_MAX {
        return Err(refused("mcp_server_limit"));
    }
    let record = Record {
        project,
        form: Form {
            runs: draft.runs,
            url: draft.url,
            keys: draft.keys,
        },
        held: Vec::new(),
        cleared: Vec::new(),
        check: None,
        on: true,
        off_in: Vec::new(),
        approved: None,
        version: 1,
    };
    save(store, id, &record)
}

/// Changes what a server runs; a different form drops the approval, and a different command
/// or address also drops every saved key value.
pub(crate) fn change(
    store: &mut dyn Store,
    id: &str,
    draft: Draft,
    version: u64,
) -> Result<(), Refusal> {
    let mut record = record(store, id)?;
    if record.version != version {
        return Err(refused("mcp_server_changed"));
    }
    rules::form(draft.runs.as_deref(), draft.url.as_deref())?;
    rules::keys(&draft.keys, draft.url.is_some())?;
    if let Some(url) = draft.url.as_deref().filter(|_| !draft.keys.is_empty()) {
        rules::keyed(url)?;
    }
    let form = Form {
        runs: draft.runs,
        url: draft.url,
        keys: draft.keys,
    };
    if form == record.form {
        return Ok(());
    }
    if form.runs != record.form.runs || form.url != record.form.url {
        let saved = record.held.drain(..).filter(|held| held.saved);
        record.cleared.extend(saved.map(|held| held.name));
    }
    record.held.retain(|held| form.keys.contains(&held.name));
    record.cleared.retain(|name| form.keys.contains(name));
    record.form = form;
    record.approved = None;
    record.check = None;
    record.version = record.version.saturating_add(1);
    save(store, id, &record)
}

pub(crate) fn remove(store: &mut dyn Store, id: &str) -> Result<(), Refusal> {
    rules::name(id)?;
    store.remove(&format!("{KEY}{id}"))
}

/// Whether a project's own server is listed as off in that project, which reads as off.
fn own_off(record: &Record) -> bool {
    record
        .project
        .as_ref()
        .is_some_and(|own| record.off_in.contains(own))
}

/// Turns a server on or off, for one project or everywhere. For a project's own server both
/// places set its one switch. The approval stays.
pub(crate) fn set_on(
    store: &mut dyn Store,
    id: &str,
    project: Option<&str>,
    on: bool,
) -> Result<(), Refusal> {
    let mut record = record(store, id)?;
    if let Some(project) = project {
        project_id(project)?;
    }
    match project {
        Some(project) if record.project.as_deref() != Some(project) => {
            record.off_in.retain(|off| off != project);
            if !on {
                if record.off_in.len() >= OFF_MAX {
                    return Err(refused("mcp_project_limit"));
                }
                record.off_in.push(project.into());
            }
        }
        _ => {
            record.on = on;
            let own = record.project.as_deref();
            record.off_in.retain(|off| Some(off.as_str()) != own);
        }
    }
    save(store, id, &record)
}

/// Records the owner's approval. Inputs: the server and everything the owner's sheet showed.
/// Output: Ok only when that is exactly the server as stored, or the refusal.
pub(crate) fn approve(
    store: &mut dyn Store,
    id: &str,
    shown: Form,
    project: Option<&str>,
    version: u64,
) -> Result<(), Refusal> {
    let mut record = record(store, id)?;
    if record.version != version || record.form != shown || record.project.as_deref() != project {
        return Err(refused("mcp_server_changed"));
    }
    rules::form(shown.runs.as_deref(), shown.url.as_deref())?;
    rules::keys(&shown.keys, shown.url.is_some())?;
    record.approved = Some(shown);
    save(store, id, &record)
}
