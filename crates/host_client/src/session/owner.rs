mod parts;
mod skills;
mod words;

use super::{Phase, Session, Slot, Waiting, answer_of, code_of, failed, lock};
use crate::host_version;
use crate::picker::{Title, asked};
use kernel_plugin_host::generated::permissions::CONFIRMED;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use zeroize::Zeroizing;

/// The most calls waiting for the owner at once.
pub const ASKS_MAX: usize = 8;

/// The most bytes of a key the owner types, the kernel's own cap on a secret.
pub const KEY_BYTES_MAX: usize = 1_024;

/// The most bytes of a folder path the owner types.
const PATH_BYTES_MAX: usize = 4_096;

/// The capability whose sheet says the warning the call writes.
const FULL_ACCESS: &str = "project_policy.save_full_access";

/// The rows whose value is a text that may have lines of its own.
const TEXTS: [&str; 6] = [
    "Chosen answer",
    "Comment",
    "Commit message",
    "Description",
    "Ignore lines",
    "Question",
];

/// The rows as every sheet takes them, each a label and a value. A character that cannot be
/// seen or that reorders the text is written out as its code, and so is a line break or tab
/// in a value that is no text of several lines, such as a file's name.
fn shown_rows(rows: Value) -> Value {
    let Value::Array(rows) = rows else {
        return json!([]);
    };
    let shown = rows.iter().filter_map(|row| {
        let (label, value) = (row[0].as_str()?, ui::visible_text(row[1].as_str()?));
        let value = match TEXTS.contains(&label) {
            true => value,
            false => value.replace('\n', "\\u000a").replace('\t', "\\u0009"),
        };
        Some(json!([label, value]))
    });
    shown.collect()
}

/// The capability whose sheet counts the host's running work.
const RESTART_ENGINE: &str = "update.restart_engine";

/// The capability whose words name a request for a key.
const PUT_KEY: &str = "secrets.put_from_owner";

/// The call whose key sheet has words and rows of its own.
const SERVER_KEY: &str = "mcp.save_secret";

/// What the owner is asked for: a confirmation, a key for the plugin that asked, with the
/// hosts it may be sent to, or a folder, with the path once one was picked.
enum Want {
    Confirm,
    Key {
        asker: String,
        hosts: Vec<String>,
    },
    Folder {
        folder: Folder,
        chosen: Option<String>,
    },
}

/// A call only the shell answers, by what the owner does about folders.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Folder {
    SetHome,
    New,
    NewDemo,
    MoveHome,
    CopyIn,
    KeepPlace,
    Trash,
    KeepCopy,
    MoveProject,
    CopyProject,
    FindProject,
    UseProject,
}

/// The demo project's folder name, as the host makes it.
const DEMO_FOLDER: &str = "CrazyAgent demo";

/// The move capability, whose target only the owner's dialog fills in.
const MOVE_HOME: &str = "projects.move_home";

/// The call that asks the owner which folder a project is, when its move lost it.
const FIND_PROJECT: &str = "owner.choose_project_folder";

impl Folder {
    /// The folder call a capability name stands for, if any.
    pub(super) fn of(capability: &str) -> Option<Self> {
        match capability {
            "owner.set_projects_folder" => Some(Self::SetHome),
            "owner.new_project_folder" => Some(Self::New),
            "owner.new_demo_folder" => Some(Self::NewDemo),
            "owner.copy_folder_in" => Some(Self::CopyIn),
            "owner.add_folder_in_place" => Some(Self::KeepPlace),
            "owner.trash_project" => Some(Self::Trash),
            "owner.keep_folder" => Some(Self::KeepCopy),
            "owner.move_project" => Some(Self::MoveProject),
            "owner.copy_project" => Some(Self::CopyProject),
            FIND_PROJECT => Some(Self::FindProject),
            MOVE_HOME => Some(Self::MoveHome),
            _ => None,
        }
    }

    fn title(self) -> Option<Title> {
        match self {
            Self::SetHome => Some(Title::SetHome),
            Self::MoveHome => Some(Title::MoveHome),
            Self::CopyIn => Some(Title::CopyIn),
            Self::KeepPlace => Some(Title::KeepPlace),
            Self::KeepCopy => Some(Title::KeepCopy),
            Self::FindProject => Some(Title::FindProject),
            Self::New
            | Self::NewDemo
            | Self::Trash
            | Self::MoveProject
            | Self::CopyProject
            | Self::UseProject => None,
        }
    }
}

/// What the host's reply asks of the owner for one capability, if anything. Inputs: the
/// capability and the reply. Output: the want.
fn want(capability: &str, reply: &Value) -> Option<Want> {
    match reply["refusal"]["code"].as_str()? {
        "capability_needs_owner" => CONFIRMED.contains(&capability).then_some(Want::Confirm),
        "secret_owner_entry_missing" => {
            let asker = reply["ask"]["plugin"].as_str()?;
            let hosts = reply["ask"]["hosts"]
                .as_array()?
                .iter()
                .map(|host| host.as_str().map(str::to_owned))
                .collect::<Option<Vec<_>>>()?;
            super::is_plugin_name(asker).then(|| Want::Key {
                asker: asker.to_owned(),
                hosts,
            })
        }
        _ => None,
    }
}

/// One call held until the owner answers: the plugin, its slot and release count, the session
/// that made it, and the capability and input exactly as the wire will carry them.
struct Held {
    plugin: String,
    slot: Arc<Slot>,
    generation: u64,
    session: Zeroizing<String>,
    capability: String,
    input: String,
    want: Want,
}

/// The calls waiting for the owner, by ticket. A ticket names one held call, is used once and
/// only the frame ever learns it.
#[derive(Default)]
pub(super) struct Asks {
    last: u64,
    held: BTreeMap<u64, Held>,
}

impl Asks {
    /// Drops every call of one plugin.
    pub(super) fn forget(&mut self, plugin: &str) {
        self.held.retain(|_, held| held.plugin != plugin);
    }
}

/// What one sent call was: the plugin, its slot and release count and the session it used.
pub(super) struct Sent {
    pub(super) plugin: String,
    pub(super) slot: Arc<Slot>,
    pub(super) generation: u64,
    pub(super) session: Zeroizing<String>,
}

/// The paste request: the head, then the key in hex, built in one buffer sized up front so no
/// copy of the key is left behind by a growth. Inputs: the head and the key. Output: the body.
fn paste_body(head: String, key: &str) -> Zeroizing<String> {
    let size = head.len() + key.len() * 2 + 2;
    let mut body = Zeroizing::new(String::with_capacity(size));
    body.push_str(&head);
    for byte in key.bytes() {
        for nibble in [byte >> 4, byte & 15] {
            body.push(char::from_digit(u32::from(nibble), 16).expect("a nibble is a digit"));
        }
    }
    body.push_str(r#""}"#);
    assert_eq!(body.len(), size);
    body
}

fn answered(reply: Value) -> Value {
    json!({ "reply": reply, "uncertain": false })
}

impl Session {
    /// Holds a call the host refused until the owner confirms it or types its key. An import of
    /// skills is held with the digests of the files the host sees now. Inputs: the call as sent,
    /// its capability and input text and the host's reply. Output: the ask for the frame, or
    /// none when the reply asks nothing of the owner or too many calls already wait.
    pub(super) async fn ask_of(
        &self,
        sent: Sent,
        capability: &str,
        input: &str,
        reply: &Value,
    ) -> Option<Value> {
        let want = want(capability, reply)?;
        let named = match want {
            Want::Confirm => capability,
            Want::Key { .. } if capability == SERVER_KEY => SERVER_KEY,
            Want::Key { .. } => PUT_KEY,
            Want::Folder { .. } => return None,
        };
        let action = words::action_of(named)?;
        let mut sent_input = serde_json::from_str::<Value>(input).ok()?;
        if lock(&self.asks).held.len() >= ASKS_MAX {
            return None;
        }
        let drawn = match capability {
            skills::IMPORT => self.look_at_skills(&sent.plugin, &mut sent_input).await,
            _ => sent_input.clone(),
        };
        let bound = match capability {
            skills::IMPORT => sent_input.to_string(),
            _ => input.to_owned(),
        };
        let detail = serde_json::to_string_pretty(&sent_input).ok()?;
        let sheet = match &want {
            Want::Key { asker, .. } => {
                let label = if words::bundled(asker) {
                    "Built-in plugin"
                } else {
                    "Outside plugin"
                };
                let mut sheet = match named == SERVER_KEY {
                    true => self.rows(action, &sent_input).await,
                    false => parts::Sheet {
                        unnamed: sent_input.as_object().is_some_and(|sent| !sent.is_empty()),
                        ..parts::Sheet::default()
                    },
                };
                sheet.rows.insert(0, (label, asker.clone()));
                sheet
            }
            Want::Confirm | Want::Folder { .. } => self.rows(action, &drawn).await,
        };
        let mut sheet = sheet;
        if capability == RESTART_ENGINE
            && let Some(endpoint) = self.endpoint()
        {
            let running = host_version::running_work(&endpoint).await;
            sheet.say("Running work that ends", running);
        }
        let mut shows_all = !sheet.unnamed;
        let mut change = action.change;
        if capability == FULL_ACCESS {
            match sent_input["access_warning"].as_str() {
                Some(warning) if !warning.is_empty() => change = warning,
                _ => shows_all = false,
            }
        }
        let mut asks = lock(&self.asks);
        if asks.held.len() >= ASKS_MAX {
            return None;
        }
        asks.last += 1;
        let ticket = asks.last;
        let mut ask = json!({
            "ticket": ticket,
            "kind": "confirm",
            "plugin": sent.plugin,
            "capability": capability,
            "action": action.action,
            "words": change,
            "rows": shown_rows(json!(sheet.rows)),
            "detail": ui::visible_text(&detail),
            "open": !shows_all,
        });
        if let Want::Key { asker, hosts } = &want {
            ask["kind"] = Value::from("secret");
            ask["asker"] = Value::from(asker.as_str());
            ask["hosts"] = Value::from(hosts.clone());
        }
        let held = Held {
            plugin: sent.plugin,
            slot: sent.slot,
            generation: sent.generation,
            session: sent.session,
            capability: capability.to_owned(),
            input: bound,
            want,
        };
        asks.held.insert(ticket, held);
        assert!(asks.held.len() <= ASKS_MAX);
        Some(ask)
    }

    /// Holds a folder call until the owner answers, sending nothing yet. Inputs: the plugin,
    /// the call, the capability and its input. Output: the page's answer with its ask.
    pub(super) fn ask_folder(
        &self,
        plugin: &str,
        folder: Folder,
        capability: &str,
        input: &Value,
    ) -> Value {
        let Ok(slot) = self.slot(plugin) else {
            return answered(failed("sdk_input_invalid"));
        };
        let Some(action) = words::action_of(capability) else {
            return answered(failed("sdk_input_invalid"));
        };
        let detail = match folder {
            Folder::New => match input["name"].as_str() {
                Some(name) => name.to_owned(),
                None => return answered(failed("sdk_input_invalid")),
            },
            Folder::NewDemo
            | Folder::SetHome
            | Folder::MoveHome
            | Folder::CopyIn
            | Folder::KeepPlace => String::new(),
            Folder::KeepCopy => match (input["for"].as_str(), input.as_object()) {
                (Some(purpose), Some(fields)) if fields.len() == 1 => purpose.to_owned(),
                _ => return answered(failed("sdk_input_invalid")),
            },
            Folder::FindProject => match (input["project"].as_str(), input.as_object()) {
                (Some(project), Some(fields)) if fields.len() == 1 => project.to_owned(),
                _ => return answered(failed("sdk_input_invalid")),
            },
            Folder::Trash | Folder::MoveProject | Folder::CopyProject | Folder::UseProject => {
                return answered(failed("sdk_input_invalid"));
            }
        };
        let mut asks = lock(&self.asks);
        if asks.held.len() >= ASKS_MAX {
            return answered(failed("owner_asks_full"));
        }
        asks.last += 1;
        let ticket = asks.last;
        let rows = match folder {
            Folder::New => json!([["Folder name", detail]]),
            Folder::NewDemo => json!([["Folder name", DEMO_FOLDER]]),
            _ => json!([]),
        };
        let kind = match folder.title() {
            Some(_) => "folder",
            None => "confirm",
        };
        let ask = json!({
            "ticket": ticket,
            "kind": kind,
            "plugin": plugin,
            "capability": capability,
            "action": action.action,
            "words": action.change,
            "rows": shown_rows(rows),
            "detail": match folder {
                Folder::FindProject | Folder::KeepCopy => String::new(),
                _ => ui::visible_text(&detail),
            },
            "review": folder == Folder::MoveHome,
        });
        let held = Held {
            plugin: plugin.to_owned(),
            generation: slot.generation.load(Ordering::SeqCst),
            slot,
            session: Zeroizing::default(),
            capability: capability.to_owned(),
            input: detail,
            want: Want::Folder {
                folder,
                chosen: None,
            },
        };
        asks.held.insert(ticket, held);
        let mut answer = answered(failed("capability_needs_owner"));
        answer["ask"] = ask;
        answer
    }

    /// Asks the host for the folder a project would put in the Trash and holds the call
    /// until the owner confirms that exact path. Inputs: the plugin and the call's input.
    /// Output: the page's answer with its ask, or the host's refusal.
    pub(super) async fn ask_trash(&self, plugin: &str, input: &Value) -> Value {
        let Some(project) = input["project"].as_str() else {
            return answered(failed("sdk_input_invalid"));
        };
        let Ok(slot) = self.slot(plugin) else {
            return answered(failed("sdk_input_invalid"));
        };
        let generation = slot.generation.load(Ordering::SeqCst);
        let named = Value::from(project).to_string();
        let planned = self
            .on_session(plugin, Phase::Act, |id| {
                Zeroizing::new(format!(
                    r#"{{"op":"pick","session":"{id}","picking":"plan_trash","value":{named}}}"#
                ))
            })
            .await;
        let planned = match planned {
            Ok(planned) => planned,
            Err(lost) => return answered(failed(lost.code())),
        };
        let Some(path) = planned["path"].as_str() else {
            return answered(failed(code_of(&planned["refused"]).code()));
        };
        self.hold_planned(
            plugin,
            generation,
            slot,
            (Folder::Trash, "owner.trash_project"),
            json!([["Folder", path]]),
            (path, json!([project, path]).to_string()),
        )
    }

    /// Asks the owner to move or copy a project the host planned, with both folders as the
    /// host names them. Inputs: the plugin, which of the two calls, and the page's input,
    /// which names the project and nothing else. Output: the page's answer.
    pub(super) async fn ask_move(&self, plugin: &str, folder: Folder, input: &Value) -> Value {
        let only_project = input.as_object().is_some_and(|fields| fields.len() == 1);
        let (Some(project), true) = (input["project"].as_str(), only_project) else {
            return answered(failed("sdk_input_invalid"));
        };
        let Ok(slot) = self.slot(plugin) else {
            return answered(failed("sdk_input_invalid"));
        };
        let generation = slot.generation.load(Ordering::SeqCst);
        let named = Value::from(project).to_string();
        let planned = self
            .on_session(plugin, Phase::Act, |id| {
                Zeroizing::new(format!(
                    r#"{{"op":"pick","session":"{id}","picking":"plan_project_move","value":{named}}}"#
                ))
            })
            .await;
        let planned = match planned {
            Ok(planned) => planned,
            Err(lost) => return answered(failed(lost.code())),
        };
        let (Some(source), Some(target)) = (planned["source"].as_str(), planned["target"].as_str())
        else {
            return answered(failed(code_of(&planned["refused"]).code()));
        };
        let moving = folder == Folder::MoveProject;
        let (capability, way, allowed, refusal) = if moving {
            (
                "owner.move_project",
                "move",
                "can_move",
                "projects_move_cross_volume",
            )
        } else {
            (
                "owner.copy_project",
                "copy",
                "can_copy",
                "home_copy_linked_checkout",
            )
        };
        if planned[allowed] != true {
            return answered(failed(refusal));
        }
        let mut rows = vec![json!(["From", source]), json!(["To", target])];
        rows.push(if moving {
            json!(["Old place", "Anything that points at the old place (terminals, editors, scripts, shortcuts) stops working."])
        } else {
            json!(["Old folder", "The copy becomes the project. The old folder stays where it is."])
        });
        if moving && planned["linked"] == true {
            rows.push(json!(["Linked worktree", "This folder is a git worktree of another repository. After the move, run git worktree repair there with the new path."]));
        }
        if moving && planned["submodule"] == true {
            rows.push(json!(["Git submodule", "This folder is a submodule of another repository. After the move, git stops working in it and that repository no longer finds it."]));
        }
        if let Some(count @ 1..) = planned["worktrees"].as_u64() {
            let (noun, verb, its) = match count {
                1 => (
                    "worktree",
                    "stops working until you run git worktree repair in it",
                    "stays",
                ),
                _ => (
                    "worktrees",
                    "stop working until you run git worktree repair in each",
                    "stay",
                ),
            };
            let after = if moving {
                format!("{verb}.")
            } else {
                format!("{its} linked to the old folder.")
            };
            rows.push(json!([
                "Worktrees",
                format!("{count} git {noun} of this project outside its folder {after}")
            ]));
        }
        let chosen = json!([project, source, target, way]).to_string();
        self.hold_planned(
            plugin,
            generation,
            slot,
            (folder, capability),
            Value::from(rows),
            (source, chosen),
        )
    }

    /// Asks the owner to confirm the folder picked for a project whose move lost its own, with
    /// the other places the host names. Inputs: the plugin, its release count and slot, the
    /// project and the picked path. Output: the page's answer.
    async fn ask_found(
        &self,
        plugin: &str,
        (generation, slot): (u64, Arc<Slot>),
        project: &str,
        picked: &str,
    ) -> Value {
        let named = Value::from(json!([project, picked]).to_string()).to_string();
        let planned = self
            .on_session(plugin, Phase::Act, |id| {
                Zeroizing::new(format!(
                    r#"{{"op":"pick","session":"{id}","picking":"plan_project_folder","value":{named}}}"#
                ))
            })
            .await;
        let planned = match planned {
            Ok(planned) => planned,
            Err(lost) => return answered(failed(lost.code())),
        };
        let (Some(folder), Some(others)) =
            (planned["folder"].as_str(), planned["others"].as_array())
        else {
            return answered(failed(code_of(&planned["refused"]).code()));
        };
        let mut rows = vec![json!(["This project", folder])];
        for other in others {
            let Some(path) = other["path"].as_str() else {
                return answered(failed("host_reply_malformed"));
            };
            let left = match other["there"] == true {
                true => "The folder there stays as it is.",
                false => "No folder is there now.",
            };
            rows.push(json!(["Not used", format!("{path}. {left}")]));
        }
        self.hold_planned(
            plugin,
            generation,
            slot,
            (Folder::UseProject, FIND_PROJECT),
            Value::from(rows),
            (folder, planned.to_string()),
        )
    }

    /// Holds a folder call the host planned until the owner answers. Inputs: the plugin, its
    /// release count and slot, the call, the sheet's rows, and the path the sheet names with
    /// what an approval sends to the host. Output: the page's answer with the sheet.
    fn hold_planned(
        &self,
        plugin: &str,
        generation: u64,
        slot: Arc<Slot>,
        (folder, capability): (Folder, &str),
        rows: Value,
        (detail, chosen): (&str, String),
    ) -> Value {
        let Some(action) = words::action_of(capability) else {
            return answered(failed("sdk_input_invalid"));
        };
        let mut asks = lock(&self.asks);
        if asks.held.len() >= ASKS_MAX {
            return answered(failed("owner_asks_full"));
        }
        asks.last += 1;
        let ticket = asks.last;
        let ask = json!({
            "ticket": ticket,
            "kind": "confirm",
            "plugin": plugin,
            "capability": capability,
            "action": action.action,
            "words": action.change,
            "rows": shown_rows(rows),
            "detail": ui::visible_text(detail),
        });
        let held = Held {
            plugin: plugin.to_owned(),
            generation,
            slot,
            session: Zeroizing::default(),
            capability: capability.to_owned(),
            input: String::new(),
            want: Want::Folder {
                folder,
                chosen: Some(chosen),
            },
        };
        asks.held.insert(ticket, held);
        let mut answer = answered(failed("capability_needs_owner"));
        answer["ask"] = ask;
        answer
    }

    /// Shows the OS folder dialog for a held folder call and keeps what the owner picked with
    /// it. Input: the ticket. Output: `{"path":..}`, `{"cancelled":true}` or `{"failed":..}`.
    pub async fn choose(&self, ticket: u64) -> Value {
        let cancelled = json!({ "cancelled": true });
        let title = match lock(&self.asks).held.get(&ticket).map(|held| &held.want) {
            Some(Want::Folder { folder, .. }) => folder.title(),
            _ => None,
        };
        let Some(title) = title else {
            return cancelled;
        };
        let picker = Arc::clone(&self.picker);
        let picked = tokio::task::spawn_blocking(move || asked(&*picker, title)).await;
        let path = match picked {
            Ok(Ok(Some(path))) => path,
            Ok(Ok(None)) => return cancelled,
            Ok(Err(code)) => return json!({ "failed": code }),
            Err(_) => return json!({ "failed": "folder_dialog_failed" }),
        };
        match lock(&self.asks)
            .held
            .get_mut(&ticket)
            .map(|held| &mut held.want)
        {
            Some(Want::Folder { chosen, .. }) => {
                *chosen = Some(path.clone());
                json!({ "path": path })
            }
            _ => cancelled,
        }
    }

    /// Keeps a path the owner typed for a held folder call, where a shell would have kept the
    /// dialog's pick. The host checks it as it checks a picked one.
    ///
    /// Inputs: the ticket and the path. Output: `{"path":..}`, or `{"failed":..}` for a
    /// ticket that takes no folder or a text that is no full path of one line.
    pub fn type_folder(&self, ticket: u64, typed: &str) -> Value {
        let failed = |code: &str| json!({ "failed": code });
        let full = std::path::Path::new(typed).is_absolute();
        if !full || typed.chars().any(char::is_control) || typed.len() > PATH_BYTES_MAX {
            return failed("folder_path_invalid");
        }
        match lock(&self.asks)
            .held
            .get_mut(&ticket)
            .map(|held| &mut held.want)
        {
            Some(Want::Folder { folder, chosen }) if folder.title().is_some() => {
                *chosen = Some(typed.to_owned());
                json!({ "path": typed })
            }
            _ => failed("owner_ask_gone"),
        }
    }

    /// Whether the call of a ticket still waits for the owner's answer. Input: the ticket.
    pub fn awaits(&self, ticket: u64) -> bool {
        lock(&self.asks).held.contains_key(&ticket)
    }

    /// Answers a held call with the owner's choice. A refused one sends nothing. An approved
    /// confirmation mints the host's token for exactly the held capability and input and spends
    /// it on that call at once, so the token never leaves this function. A typed key goes to
    /// the host on a request of its own, for the plugin and hosts the owner was shown.
    ///
    /// Inputs: the ticket, whether the owner approved and the typed key, wiped before this
    /// returns. Output: as [`Session::call`].
    pub async fn settle(
        &self,
        ticket: u64,
        approve: bool,
        key: Option<Zeroizing<String>>,
    ) -> Value {
        let Some(held) = lock(&self.asks).held.remove(&ticket) else {
            return answered(failed("owner_ask_gone"));
        };
        if !approve {
            return answered(failed("owner_declined"));
        }
        let waiting = Waiting {
            slot: Arc::clone(&held.slot),
            generation: held.generation,
        };
        if held.slot.generation.load(Ordering::SeqCst) != held.generation {
            return answered(failed("sdk_call_ended"));
        }
        match held.want {
            Want::Confirm => {
                let input: Value = serde_json::from_str(&held.input).unwrap_or_default();
                self.confirmed_call(&held.plugin, &held.capability, &input)
                    .await
            }
            Want::Key { asker, hosts } => {
                let Some(key) = key.filter(|key| (1..=KEY_BYTES_MAX).contains(&key.len())) else {
                    return answered(failed("owner_key_invalid"));
                };
                let head = format!(
                    r#"{{"op":"paste","session":"{}","capability":{},"input":{},"plugin":{},"hosts":{},"secret":""#,
                    *held.session,
                    Value::from(held.capability),
                    Value::from(held.input),
                    Value::from(asker),
                    Value::from(hosts)
                );
                let body = paste_body(head, &key);
                answer_of(self.act_once(&body, &waiting).await)
            }
            Want::Folder {
                folder: Folder::FindProject,
                chosen,
            } => match chosen {
                Some(picked) => {
                    let seat = (held.generation, held.slot);
                    self.ask_found(&held.plugin, seat, &held.input, &picked)
                        .await
                }
                None => answered(failed("owner_declined")),
            },
            Want::Folder { folder, chosen } => {
                let value = match folder {
                    Folder::New => Some(held.input),
                    Folder::NewDemo => Some(String::new()),
                    Folder::KeepCopy => chosen.map(|path| json!([held.input, path]).to_string()),
                    Folder::SetHome
                    | Folder::MoveHome
                    | Folder::CopyIn
                    | Folder::KeepPlace
                    | Folder::Trash
                    | Folder::MoveProject
                    | Folder::CopyProject
                    | Folder::FindProject
                    | Folder::UseProject => chosen,
                };
                match value {
                    Some(value) => {
                        self.act_on_folder(&held.plugin, &waiting, folder, &value)
                            .await
                    }
                    None => answered(failed("owner_declined")),
                }
            }
        }
    }

    /// Sends the owner's pick and, for a move, confirms and runs the move to it, dropping the
    /// planned move when that fails. Inputs: the plugin, the wait, the folder call and the
    /// picked path or name. Output: the page's answer.
    async fn act_on_folder(
        &self,
        plugin: &str,
        waiting: &Waiting,
        folder: Folder,
        value: &str,
    ) -> Value {
        let picking = match folder {
            Folder::SetHome => "set_home",
            Folder::New => "new_folder",
            Folder::NewDemo => "new_demo_folder",
            Folder::MoveHome => "move_home",
            Folder::CopyIn => "copy_in",
            Folder::KeepPlace => "keep_place",
            Folder::Trash => "trash",
            Folder::KeepCopy => "keep_folder",
            Folder::MoveProject | Folder::CopyProject => "move_project",
            Folder::FindProject => "plan_project_folder",
            Folder::UseProject => "use_project_folder",
        };
        let value = Value::from(value).to_string();
        let used = Mutex::new(Zeroizing::new(String::new()));
        let picked = self
            .on_session(plugin, Phase::Act, |id| {
                *lock(&used) = Zeroizing::new(id.to_owned());
                Zeroizing::new(format!(
                    r#"{{"op":"pick","session":"{id}","picking":"{picking}","value":{value}}}"#
                ))
            })
            .await;
        let picked = match picked {
            Ok(picked) => picked,
            Err(lost) => return answered(failed(lost.code())),
        };
        if picked["done"] == true {
            let mut added = serde_json::Map::new();
            for key in ["folder", "copying", "left_out", "left_out_count"] {
                if let Some(value) = picked.get(key) {
                    added.insert(key.to_owned(), value.clone());
                }
            }
            return answered(json!({ "ok": added }));
        }
        let Some(pick) = picked["pick"].as_str() else {
            return answered(failed(code_of(&picked["refused"]).code()));
        };
        let id = std::mem::take(&mut *lock(&used));
        let input = json!({ "target": pick });
        let answer = match waiting.check(self.state()) {
            Ok(()) => self.confirmed_call(plugin, MOVE_HOME, &input).await,
            Err(lost) => answered(failed(lost.code())),
        };
        if answer["reply"]["ok"].is_null() && answer["uncertain"] == false {
            let body = Zeroizing::new(format!(
                r#"{{"op":"pick","session":"{}","picking":"drop_move","value":""}}"#,
                *id
            ));
            let _ = self.send(body.as_bytes(), None).await;
        }
        answer
    }
}

#[cfg(all(test, unix))]
#[path = "owner_tests.rs"]
mod tests;
