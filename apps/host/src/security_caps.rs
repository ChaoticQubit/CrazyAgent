use kernel_security::error::StoreError;
use kernel_security::net as kernel_net;
use kernel_security::secrets::Secrets;
use sdk::generated::{
    agents, context_rows, editor, events, folders, fs, landing, message_rows, model_rows,
    project_policy, project_rows, questions, sandbox, service, update, workflow_graphs,
};
use sdk::secrets::Secret;
use sdk::settings::{NotifySettings, QuitSettings};
use sdk::{Refusal, net, process, secrets, settings};

/// The fewest characters of a key whose cover in a reply does not give it away to guesses.
pub(crate) const KEY_CHARS_MIN: usize = 16;

const _: () = assert!(
    kernel_security::net::REPLY_BYTES_MAX == sdk::BYTES_MAX
        && kernel_security::net::REPLY_TEXT_BYTES_MAX == sdk::TEXT_BYTES_MAX
        && kernel_security::net::REPLY_LIST_MAX == sdk::LIST_ITEMS_MAX
);

/// The store codes a plugin's input or handle caused; any other code is a store failure.
const REJECTED_CODES: [&str; 11] = [
    "credential_name_invalid",
    "secret_hosts_invalid",
    "secret_scope_missing",
    "secret_owner_entry_missing",
    "secret_handle_refused",
    "secret_handles_full",
    "credential_reference_invalid",
    "net_url_invalid",
    "net_header_name_invalid",
    "net_request_invalid",
    "net_host_refused",
];

/// The refusal a plugin sees for a store error, its code unchanged: `Rejected` for a
/// refused input or handle, `Failed` for everything else. Input: the error. Output: the
/// refusal.
fn refusal(error: StoreError) -> Refusal {
    if REJECTED_CODES.contains(&error.0.as_str()) {
        Refusal::Rejected { code: error.0 }
    } else {
        Refusal::Failed { code: error.0 }
    }
}

/// The secrets capabilities a plugin calls, backed by the kernel secrets module of one
/// owner request; ids cross as SDK handles and never as values.
pub struct SecretsCaps<'r>(pub Secrets<'r>);

impl secrets::Provide for SecretsCaps<'_> {
    fn put_from_owner(&self, caller: &'static str, name: String) -> Result<Secret, Refusal> {
        self.0
            .put_from_owner(caller, &name)
            .map(Secret::from_kernel)
            .map_err(refusal)
    }

    fn find(&self, caller: &'static str, name: String) -> Result<Option<Secret>, Refusal> {
        self.0
            .find(caller, &name)
            .map(|found| found.map(Secret::from_kernel))
            .map_err(refusal)
    }

    fn forget(&self, caller: &'static str, secret: Secret) -> Result<(), Refusal> {
        self.0.forget(caller, secret.kernel_id()).map_err(refusal)
    }
}

/// The `net.request` capability a plugin calls, backed by the kernel request path of one
/// owner request; handles cross as kernel ids both ways and never as values.
pub struct NetCaps<'r>(pub kernel_net::Requests<'r>);

/// The kernel method of an SDK one. Input: the method. Output: the kernel method.
fn method(method: net::Method) -> kernel_net::Method {
    match method {
        net::Method::Get => kernel_net::Method::Get,
        net::Method::Post => kernel_net::Method::Post,
        net::Method::Put => kernel_net::Method::Put,
        net::Method::Patch => kernel_net::Method::Patch,
        net::Method::Delete => kernel_net::Method::Delete,
    }
}

/// The kernel request of an SDK one. Input: the request. Output: the kernel request.
fn kernel_request(request: net::Request) -> kernel_net::Request {
    let field = |field: net::Field| kernel_net::Field {
        name: field.name,
        value: field.value,
    };
    kernel_net::Request {
        method: method(request.method),
        url: request.url,
        headers: request.headers.into_iter().map(field).collect(),
        bearer: request.bearer.map(Secret::kernel_id),
        form: request.form.into_iter().map(field).collect(),
        secret_form: request
            .secret_form
            .into_iter()
            .map(|found| kernel_net::SecretField {
                name: found.name,
                secret: found.secret.kernel_id(),
            })
            .collect(),
        secret_headers: request
            .secret_headers
            .into_iter()
            .map(|found| kernel_net::SecretHeaderField {
                name: match found.name {
                    net::SecretHeader::XApiKey => kernel_net::SecretHeader::XApiKey,
                    net::SecretHeader::XGoogApiKey => kernel_net::SecretHeader::XGoogApiKey,
                },
                secret: found.secret.kernel_id(),
            })
            .collect(),
        json: request.json,
        reply_headers: request.reply_headers,
        capture: request
            .capture
            .into_iter()
            .map(|capture| kernel_net::Capture {
                field: capture.field,
                keep_as: capture.keep_as,
            })
            .collect(),
    }
}

/// The SDK reply of a kernel one. Input: the reply. Output: the SDK reply.
fn sdk_reply(reply: kernel_net::Reply) -> net::Reply {
    net::Reply {
        status: reply.status,
        body: reply.body,
        headers: reply
            .headers
            .into_iter()
            .map(|field| net::Field {
                name: field.name,
                value: field.value,
            })
            .collect(),
        captured: reply
            .captured
            .into_iter()
            .map(|found| net::Captured {
                field: found.field,
                secret: Secret::from_kernel(found.secret),
            })
            .collect(),
    }
}

impl net::Provide for NetCaps<'_> {
    fn request(&self, caller: &'static str, request: net::Request) -> Result<net::Reply, Refusal> {
        self.0
            .request(caller, kernel_request(request))
            .map(sdk_reply)
            .map_err(refusal)
    }
}

/// The provider of a gateway built for one capability only: every other call fails with
/// `cap_provider_absent` and opens nothing, so the quit save never reaches the OS store.
pub struct Absent;

/// The failure every `Absent` call answers. Output: the refusal.
pub(crate) fn absent() -> Refusal {
    Refusal::Failed {
        code: "cap_provider_absent".to_owned(),
    }
}

impl secrets::Provide for Absent {
    fn put_from_owner(&self, _: &'static str, _: String) -> Result<Secret, Refusal> {
        Err(absent())
    }

    fn find(&self, _: &'static str, _: String) -> Result<Option<Secret>, Refusal> {
        Err(absent())
    }

    fn forget(&self, _: &'static str, _: Secret) -> Result<(), Refusal> {
        Err(absent())
    }
}

impl context_rows::Provide for Absent {
    fn texts(
        &self,
        _: &'static str,
        _: String,
        _: Option<u64>,
    ) -> Result<context_rows::Texts, Refusal> {
        Err(absent())
    }

    fn settings(&self, _: &'static str, _: String) -> Result<context_rows::StoredOrder, Refusal> {
        Err(absent())
    }

    fn save_settings(
        &self,
        _: &'static str,
        _: String,
        _: context_rows::Order,
        _: Option<u64>,
    ) -> Result<(), Refusal> {
        Err(absent())
    }
}

impl editor::Provide for Absent {
    fn spawn(&self, _: &'static str, _: editor::EditorLaunch) -> Result<u32, Refusal> {
        Err(absent())
    }

    fn extensions(&self, _: &'static str, _: String) -> Result<editor::Extensions, Refusal> {
        Err(absent())
    }

    fn approve_extension(
        &self,
        _: &'static str,
        _: String,
        _: String,
        _: String,
    ) -> Result<editor::Extension, Refusal> {
        Err(absent())
    }
}

impl net::Provide for Absent {
    fn request(&self, _: &'static str, _: net::Request) -> Result<net::Reply, Refusal> {
        Err(absent())
    }
}

impl process::Provide for Absent {
    fn install(
        &self,
        _: &'static str,
        _: process::InstallRecipe,
    ) -> Result<process::InstallResult, Refusal> {
        Err(absent())
    }
}

impl settings::Provide for Absent {
    fn save_quit(&self, _: &'static str, _: QuitSettings) -> Result<(), Refusal> {
        Err(absent())
    }

    fn quit(&self, _: &'static str) -> Result<QuitSettings, Refusal> {
        Err(absent())
    }

    fn save_notify(&self, _: &'static str, _: NotifySettings) -> Result<(), Refusal> {
        Err(absent())
    }

    fn notify(&self, _: &'static str) -> Result<NotifySettings, Refusal> {
        Err(absent())
    }

    fn profile(&self, _: &'static str) -> Result<settings::Profile, Refusal> {
        Err(absent())
    }

    fn save_profile(&self, _: &'static str, _: settings::Profile) -> Result<(), Refusal> {
        Err(absent())
    }

    fn guide(&self, _: &'static str) -> Result<settings::Guide, Refusal> {
        Err(absent())
    }

    fn hide_guide(&self, _: &'static str, _: bool) -> Result<(), Refusal> {
        Err(absent())
    }

    fn plugins(&self, _: &'static str, _: Option<String>) -> Result<settings::PluginPage, Refusal> {
        Err(absent())
    }

    fn switch_plugin(&self, _: &'static str, _: String, _: bool, _: bool) -> Result<(), Refusal> {
        Err(absent())
    }

    fn save_when_off(&self, _: &'static str, _: settings::TurnOff) -> Result<(), Refusal> {
        Err(absent())
    }

    fn plugin_review(&self, _: &'static str) -> Result<Option<settings::Review>, Refusal> {
        Err(absent())
    }

    fn trust_plugin(&self, _: &'static str, _: String, _: String) -> Result<(), Refusal> {
        Err(absent())
    }

    fn remove_plugin(&self, _: &'static str, _: String) -> Result<(), Refusal> {
        Err(absent())
    }

    fn lock_advanced(&self, _: &'static str) -> Result<(), Refusal> {
        Err(absent())
    }

    fn unlock_essential(&self, _: &'static str, _: bool) -> Result<(), Refusal> {
        Err(absent())
    }
}

impl sandbox::Provide for Absent {
    fn save_settings(
        &self,
        _: &'static str,
        _: sandbox::SandboxSettings,
        _: u64,
    ) -> Result<(), Refusal> {
        Err(absent())
    }

    fn settings(&self, _: &'static str) -> Result<sandbox::StoredSandboxSettings, Refusal> {
        Err(absent())
    }
}

impl service::Provide for Absent {
    fn status(&self, _: &'static str) -> Result<service::ServiceState, Refusal> {
        Err(absent())
    }

    fn repair(&self, _: &'static str) -> Result<(), Refusal> {
        Err(absent())
    }

    fn install(&self, _: &'static str) -> Result<(), Refusal> {
        Err(absent())
    }

    fn uninstall(&self, _: &'static str) -> Result<(), Refusal> {
        Err(absent())
    }
}

impl folders::Provide for Absent {
    fn files(&self, _: &'static str, _: String) -> Result<Vec<folders::FolderFile>, Refusal> {
        Err(absent())
    }

    fn read(
        &self,
        _: &'static str,
        _: String,
        _: String,
        _: u64,
    ) -> Result<folders::FilePart, Refusal> {
        Err(absent())
    }

    fn found(&self, _: &'static str, _: String, _: u32) -> Result<folders::FoundFolders, Refusal> {
        Err(absent())
    }

    fn drop(&self, _: &'static str, _: String) -> Result<bool, Refusal> {
        Err(absent())
    }

    fn shipped(&self, _: &'static str, _: String) -> Result<String, Refusal> {
        Err(absent())
    }

    fn look_found(
        &self,
        _: &'static str,
        _: String,
        _: String,
    ) -> Result<folders::LookedFolder, Refusal> {
        Err(absent())
    }

    fn keep_found(
        &self,
        _: &'static str,
        _: String,
        _: String,
    ) -> Result<folders::KeptFolder, Refusal> {
        Err(absent())
    }
}

impl fs::Provide for Absent {
    fn watch_home(
        &self,
        _: &'static str,
        _: Option<String>,
        _: u16,
    ) -> Result<fs::HomeFolders, Refusal> {
        Err(absent())
    }
    fn move_project(&self, _: &'static str, _: String, _: String) -> Result<fs::Moved, Refusal> {
        Err(absent())
    }

    fn move_home(&self, _: &'static str, _: fs::Pick) -> Result<fs::HomeMoved, Refusal> {
        Err(absent())
    }

    fn end_home_move(&self, _: &'static str, _: bool) -> Result<(), Refusal> {
        Err(absent())
    }
}

impl message_rows::Provide for Absent {
    fn send(&self, _: &'static str, _: message_rows::NewMessage, _: u64) -> Result<u64, Refusal> {
        Err(absent())
    }

    fn reply(
        &self,
        _: &'static str,
        _: message_rows::Party,
        _: u64,
        _: String,
        _: u64,
    ) -> Result<u64, Refusal> {
        Err(absent())
    }

    fn withdraw(&self, _: &'static str, _: u64, _: u64) -> Result<bool, Refusal> {
        Err(absent())
    }

    fn pending(
        &self,
        _: &'static str,
        _: u64,
        _: u16,
    ) -> Result<Vec<message_rows::Message>, Refusal> {
        Err(absent())
    }

    fn unread(
        &self,
        _: &'static str,
        _: u64,
        _: u16,
    ) -> Result<Vec<message_rows::Message>, Refusal> {
        Err(absent())
    }

    fn unseen(
        &self,
        _: &'static str,
        _: u64,
        _: u64,
        _: u16,
    ) -> Result<Vec<message_rows::Message>, Refusal> {
        Err(absent())
    }

    fn outbox(
        &self,
        _: &'static str,
        _: u64,
        _: u16,
    ) -> Result<Vec<message_rows::Message>, Refusal> {
        Err(absent())
    }

    fn mark(
        &self,
        _: &'static str,
        _: u64,
        _: message_rows::Receipt,
        _: u64,
    ) -> Result<(), Refusal> {
        Err(absent())
    }

    fn message(&self, _: &'static str, _: u64) -> Result<message_rows::Message, Refusal> {
        Err(absent())
    }

    fn requeue_dead(&self, _: &'static str, _: u64, _: u64) -> Result<u32, Refusal> {
        Err(absent())
    }

    fn delivered_into(&self, _: &'static str, _: Vec<u64>, _: String) -> Result<(), Refusal> {
        Err(absent())
    }

    fn requeue_aborted(
        &self,
        _: &'static str,
        _: u64,
        _: u64,
        _: String,
        _: u64,
    ) -> Result<(), Refusal> {
        Err(absent())
    }
}

impl project_policy::Provide for Absent {
    fn choices(
        &self,
        _: &'static str,
        _: String,
    ) -> Result<project_policy::PolicyChoices, Refusal> {
        Err(absent())
    }

    fn folder_history(
        &self,
        _: &'static str,
        _: String,
        _: String,
    ) -> Result<Option<bool>, Refusal> {
        Err(absent())
    }

    fn read_folders(
        &self,
        _: &'static str,
        _: String,
    ) -> Result<Vec<project_policy::ReadFolder>, Refusal> {
        Err(absent())
    }

    fn instruction_file(
        &self,
        _: &'static str,
        _: String,
        _: String,
    ) -> Result<project_policy::InstructionFile, Refusal> {
        Err(absent())
    }

    fn files(
        &self,
        _: &'static str,
        _: String,
        _: String,
    ) -> Result<project_policy::FileList, Refusal> {
        Err(absent())
    }

    fn readme(
        &self,
        _: &'static str,
        _: String,
    ) -> Result<Option<project_policy::Readme>, Refusal> {
        Err(absent())
    }

    fn placed_outside(&self, _: &'static str, _: String) -> Result<bool, Refusal> {
        Err(absent())
    }

    fn move_state(&self, _: &'static str, _: String) -> Result<Option<String>, Refusal> {
        Err(absent())
    }

    fn shell(&self, _: &'static str, _: String) -> Result<project_policy::ProjectShell, Refusal> {
        Err(absent())
    }

    fn get(&self, _: &'static str, _: String) -> Result<project_policy::StoredPolicy, Refusal> {
        Err(absent())
    }

    fn save_full_access(
        &self,
        _: &'static str,
        _: String,
        _: String,
        _: String,
        _: Vec<String>,
        _: Vec<String>,
        _: u64,
    ) -> Result<u64, Refusal> {
        Err(absent())
    }

    fn save(
        &self,
        _: &'static str,
        _: String,
        _: Option<String>,
        _: Vec<String>,
        _: Vec<String>,
        _: u64,
    ) -> Result<u64, Refusal> {
        Err(absent())
    }
}

impl project_rows::Provide for Absent {
    fn page(
        &self,
        _: &'static str,
        _: Option<String>,
        _: u16,
    ) -> Result<project_rows::RowsPage, Refusal> {
        Err(absent())
    }
}

impl model_rows::Provide for Absent {
    fn accounts(
        &self,
        _: &'static str,
        _: Option<u64>,
        _: u16,
    ) -> Result<model_rows::AccountRowPage, Refusal> {
        Err(absent())
    }

    fn choice(
        &self,
        _: &'static str,
        _: String,
        _: Option<String>,
    ) -> Result<model_rows::ChoiceRows, Refusal> {
        Err(absent())
    }

    fn usage(&self, _: &'static str, _: u64, _: u64) -> Result<model_rows::UsageSums, Refusal> {
        Err(absent())
    }
}

impl update::Provide for Absent {
    fn settings(&self, _: &'static str) -> Result<update::UpdateSettings, Refusal> {
        Err(absent())
    }

    fn check(&self, _: &'static str) -> Result<Option<update::AvailableUpdate>, Refusal> {
        Err(absent())
    }

    fn set_channel(&self, _: &'static str, _: update::UpdateChannel) -> Result<(), Refusal> {
        Err(absent())
    }

    fn progress(&self, _: &'static str) -> Result<update::UpdateProgress, Refusal> {
        Err(absent())
    }

    fn install(&self, _: &'static str, _: String) -> Result<(), Refusal> {
        Err(absent())
    }

    fn restart(&self, _: &'static str) -> Result<(), Refusal> {
        Err(absent())
    }

    fn link_cli(&self, _: &'static str) -> Result<String, Refusal> {
        Err(absent())
    }

    fn restart_engine(&self, _: &'static str) -> Result<(), Refusal> {
        Err(absent())
    }
}

#[cfg(test)]
mod github_tests;
#[cfg(test)]
mod tests;

impl events::Provide for Absent {
    fn read(&self, _: &'static str, _: u64, _: Vec<String>) -> Result<events::EventPage, Refusal> {
        Err(absent())
    }
}

impl workflow_graphs::Provide for Absent {
    fn load(
        &self,
        _: &'static str,
        _: String,
    ) -> Result<Option<workflow_graphs::LoadedGraph>, Refusal> {
        Err(absent())
    }
}

impl landing::Provide for Absent {
    fn diff(
        &self,
        _: &'static str,
        _: String,
        _: String,
        _: String,
        _: u32,
    ) -> Result<landing::Diff, Refusal> {
        Err(absent())
    }
}

impl questions::Provide for Absent {
    fn ask(&self, _: &'static str, _: questions::NewQuestion) -> Result<u64, Refusal> {
        Err(absent())
    }

    fn withdraw(&self, _: &'static str, _: u64, _: u64) -> Result<questions::Settlement, Refusal> {
        Err(absent())
    }

    fn list(
        &self,
        _: &'static str,
        _: String,
        _: Option<u64>,
    ) -> Result<questions::QuestionPage, Refusal> {
        Err(absent())
    }

    fn counts(&self, _: &'static str, _: Option<String>) -> Result<questions::CountPage, Refusal> {
        Err(absent())
    }

    fn answer(
        &self,
        _: &'static str,
        _: u64,
        _: u64,
        _: Vec<u16>,
        _: Option<String>,
    ) -> Result<questions::Settlement, Refusal> {
        Err(absent())
    }

    fn dismiss(&self, _: &'static str, _: u64, _: u64) -> Result<questions::Settlement, Refusal> {
        Err(absent())
    }

    fn dismiss_many(
        &self,
        _: &'static str,
        _: Vec<questions::Read>,
    ) -> Result<questions::Dismissed, Refusal> {
        Err(absent())
    }
}

impl agents::Provide for Absent {
    fn open(
        &self,
        _: &'static str,
        _: String,
        _: String,
        _: String,
    ) -> Result<agents::Agent, Refusal> {
        Err(absent())
    }

    fn counts(&self, _: &'static str) -> Result<agents::AgentCounts, Refusal> {
        Err(absent())
    }

    fn repository(&self, _: &'static str, _: String) -> Result<agents::Repository, Refusal> {
        Err(absent())
    }
    fn create_repository(
        &self,
        _: &'static str,
        _: String,
        _: Vec<String>,
        _: Vec<String>,
        _: String,
    ) -> Result<agents::Accepted, Refusal> {
        Err(absent())
    }
    fn start(
        &self,
        _: &'static str,
        _: String,
        _: String,
        _: String,
    ) -> Result<agents::Agent, Refusal> {
        Err(absent())
    }

    fn list(&self, _: &'static str, _: String, _: u32) -> Result<agents::AgentList, Refusal> {
        Err(absent())
    }

    fn given(&self, _: &'static str, _: String) -> Result<agents::GivenText, Refusal> {
        Err(absent())
    }

    fn output(&self, _: &'static str, _: String, _: u64) -> Result<agents::AgentOutput, Refusal> {
        Err(absent())
    }

    fn send(&self, _: &'static str, _: String, _: String) -> Result<(), Refusal> {
        Err(absent())
    }

    fn stop(&self, _: &'static str, _: String) -> Result<(), Refusal> {
        Err(absent())
    }

    fn interrupt(&self, _: &'static str, _: String) -> Result<(), Refusal> {
        Err(absent())
    }

    fn restart(&self, _: &'static str, _: String) -> Result<(), Refusal> {
        Err(absent())
    }

    fn changes(&self, _: &'static str, _: String, _: u32) -> Result<agents::ChangeList, Refusal> {
        Err(absent())
    }

    fn diff(&self, _: &'static str, _: String, _: u32) -> Result<agents::Diff, Refusal> {
        Err(absent())
    }

    fn accept(
        &self,
        _: &'static str,
        _: String,
        _: String,
        _: String,
    ) -> Result<agents::Accepted, Refusal> {
        Err(absent())
    }

    fn accept_unshown(
        &self,
        _: &'static str,
        _: String,
        _: String,
        _: String,
    ) -> Result<agents::Accepted, Refusal> {
        Err(absent())
    }

    fn discard(&self, _: &'static str, _: String, _: String) -> Result<(), Refusal> {
        Err(absent())
    }

    fn unkept(&self, _: &'static str, _: String) -> Result<agents::Unkept, Refusal> {
        Err(absent())
    }

    fn discard_without(
        &self,
        _: &'static str,
        _: String,
        _: String,
        _: Vec<String>,
    ) -> Result<(), Refusal> {
        Err(absent())
    }

    fn restore(&self, _: &'static str, _: String) -> Result<(), Refusal> {
        Err(absent())
    }

    fn undo(&self, _: &'static str, _: String) -> Result<(), Refusal> {
        Err(absent())
    }

    fn update(&self, _: &'static str, _: String) -> Result<(), Refusal> {
        Err(absent())
    }

    fn branches(&self, _: &'static str, _: String) -> Result<agents::BranchList, Refusal> {
        Err(absent())
    }

    fn commit_owner_files(
        &self,
        _: &'static str,
        _: String,
        _: String,
    ) -> Result<agents::Accepted, Refusal> {
        Err(absent())
    }

    fn finished(&self, _: &'static str, _: String, _: u32) -> Result<agents::AgentList, Refusal> {
        Err(absent())
    }

    fn activity(
        &self,
        _: &'static str,
        _: String,
        _: u32,
    ) -> Result<agents::ActivityList, Refusal> {
        Err(absent())
    }

    fn remove(&self, _: &'static str, _: String) -> Result<(), Refusal> {
        Err(absent())
    }

    fn landing(&self, _: &'static str, _: String) -> Result<agents::Landing, Refusal> {
        Err(absent())
    }

    fn save_landing(&self, _: &'static str, _: String, _: agents::Landing) -> Result<(), Refusal> {
        Err(absent())
    }

    fn graph(&self, _: &'static str, _: String) -> Result<agents::Graph, Refusal> {
        Err(absent())
    }

    fn save_graph(&self, _: &'static str, _: String, _: bool) -> Result<(), Refusal> {
        Err(absent())
    }

    fn cleanup(&self, _: &'static str) -> Result<agents::CleanupSettings, Refusal> {
        Err(absent())
    }

    fn save_cleanup(&self, _: &'static str, _: agents::CleanupSettings) -> Result<(), Refusal> {
        Err(absent())
    }

    fn leftovers(
        &self,
        _: &'static str,
        _: String,
        _: u32,
    ) -> Result<agents::LeftoverList, Refusal> {
        Err(absent())
    }

    fn remove_leftover(&self, _: &'static str, _: String, _: String) -> Result<(), Refusal> {
        Err(absent())
    }

    fn sign_in(
        &self,
        _: &'static str,
        _: String,
        _: u64,
        _: bool,
    ) -> Result<agents::SignIn, Refusal> {
        Err(absent())
    }

    fn sign_in_status(
        &self,
        _: &'static str,
        _: String,
        _: u64,
    ) -> Result<agents::SignIn, Refusal> {
        Err(absent())
    }

    fn sign_in_code(&self, _: &'static str, _: String, _: u64, _: String) -> Result<(), Refusal> {
        Err(absent())
    }

    fn sign_in_cancel(&self, _: &'static str, _: String, _: u64) -> Result<(), Refusal> {
        Err(absent())
    }

    fn sign_out(&self, _: &'static str, _: String, _: u64) -> Result<(), Refusal> {
        Err(absent())
    }
}
