use std::cell::{Cell, RefCell};

use bus_gateway::{AllOn, Gateway, Grants, Refusals};
use sdk::generated::message_rows;
use sdk::net;
use sdk::secrets::{self, Secret};
use sdk::settings::{self, LeftRunning, OnQuit, Provide, QuitSettings};
use sdk::{Capability, Refusal, TEXT_BYTES_MAX, Tier};

use super::*;

/// The settings provider fake: counts calls, keeps the last caller and settings, answers
/// as told.
struct CountingProvider {
    calls: Cell<u32>,
    caller: Cell<Option<&'static str>>,
    last: Cell<Option<QuitSettings>>,
    answer: Result<(), Refusal>,
}

impl CountingProvider {
    /// A provider that answers every call with one result. Input: the result.
    /// Output: the provider, no call seen.
    fn answering(answer: Result<(), Refusal>) -> Self {
        Self {
            calls: Cell::new(0),
            caller: Cell::new(None),
            last: Cell::new(None),
            answer,
        }
    }
}

impl Provide for CountingProvider {
    fn quit(&self, _: &'static str) -> Result<QuitSettings, Refusal> {
        Err(Refusal::Failed {
            code: "cap_provider_absent".to_owned(),
        })
    }

    fn save_quit(&self, caller: &'static str, settings: QuitSettings) -> Result<(), Refusal> {
        self.calls.set(self.calls.get() + 1);
        self.caller.set(Some(caller));
        self.last.set(Some(settings));
        self.answer.clone()
    }
}

/// The refusal sink fake: keeps every report in order.
#[derive(Default)]
struct RecordingRefusals {
    seen: RefCell<Vec<(&'static str, &'static str, Refusal)>>,
}

impl Refusals for RecordingRefusals {
    fn refused(&self, plugin: &'static str, capability: &Capability, refusal: &Refusal) {
        self.seen
            .borrow_mut()
            .push((plugin, capability.name, refusal.clone()));
    }
}

/// The context rows provider of rows that never reach it.
struct UnusedContextRows;

/// The one `UnusedContextRows` the rows pass.
const UNUSED_CONTEXT_ROWS: UnusedContextRows = UnusedContextRows;

impl sdk::generated::context_rows::Provide for UnusedContextRows {
    fn texts(
        &self,
        caller: &'static str,
        _: alloc::string::String,
        _: Option<u64>,
    ) -> Result<sdk::generated::context_rows::Texts, Refusal> {
        panic!("the context rows provider was reached by {caller}");
    }

    fn settings(
        &self,
        caller: &'static str,
        _: alloc::string::String,
    ) -> Result<sdk::generated::context_rows::StoredOrder, Refusal> {
        panic!("the context rows provider was reached by {caller}");
    }

    fn save_settings(
        &self,
        caller: &'static str,
        _: alloc::string::String,
        _: sdk::generated::context_rows::Order,
        _: Option<u64>,
    ) -> Result<(), Refusal> {
        panic!("the context rows provider was reached by {caller}");
    }
}

/// The editor provider of rows that never reach it.
struct UnusedEditor;

/// The one `UnusedEditor` the rows pass.
const UNUSED_EDITOR: UnusedEditor = UnusedEditor;

impl sdk::generated::editor::Provide for UnusedEditor {
    fn spawn(
        &self,
        caller: &'static str,
        _: sdk::generated::editor::EditorLaunch,
    ) -> Result<u32, Refusal> {
        panic!("the editor provider was reached by {caller}");
    }
}

/// The process provider of rows that never reach it.
struct UnusedProcess;

/// The one `UnusedProcess` the rows pass.
const UNUSED_PROCESS: UnusedProcess = UnusedProcess;

impl sdk::process::Provide for UnusedProcess {
    fn install(
        &self,
        caller: &'static str,
        _: sdk::process::InstallRecipe,
    ) -> Result<sdk::process::InstallResult, Refusal> {
        panic!("the process provider was reached by {caller}");
    }
}

/// The projects home watch provider of rows that never reach it.
struct UnusedFs;

/// The one `UnusedFs` the rows pass.
const UNUSED_FS: UnusedFs = UnusedFs;

impl sdk::generated::fs::Provide for UnusedFs {
    fn watch_home(
        &self,
        caller: &'static str,
        _: Option<String>,
        _: u16,
    ) -> Result<sdk::generated::fs::HomeFolders, Refusal> {
        panic!("the fs provider was reached by {caller}");
    }

    fn move_project(
        &self,
        caller: &'static str,
        _: String,
        _: String,
    ) -> Result<sdk::generated::fs::Moved, Refusal> {
        panic!("the fs provider was reached by {caller}");
    }

    fn move_home(
        &self,
        caller: &'static str,
        _: sdk::generated::fs::Pick,
    ) -> Result<sdk::generated::fs::HomeMoved, Refusal> {
        panic!("the fs provider was reached by {caller}");
    }
}

/// The model rows provider of rows that never reach it.
struct UnusedModelRows;

/// The one `UnusedModelRows` the rows pass.
const UNUSED_MODEL_ROWS: UnusedModelRows = UnusedModelRows;

impl sdk::generated::model_rows::Provide for UnusedModelRows {
    fn accounts(
        &self,
        caller: &'static str,
        _: Option<u64>,
        _: u16,
    ) -> Result<sdk::generated::model_rows::AccountRowPage, Refusal> {
        panic!("the model rows provider was reached by {caller}");
    }

    fn choice(
        &self,
        caller: &'static str,
        _: String,
        _: Option<String>,
    ) -> Result<sdk::generated::model_rows::ChoiceRows, Refusal> {
        panic!("the model rows provider was reached by {caller}");
    }

    fn usage(
        &self,
        caller: &'static str,
        _: u64,
        _: u64,
    ) -> Result<sdk::generated::model_rows::UsageSums, Refusal> {
        panic!("the model rows provider was reached by {caller}");
    }
}

/// The projects read provider of rows that never reach it.
struct UnusedProjectRows;

/// The one `UnusedProjectRows` the rows pass.
const UNUSED_PROJECT_ROWS: UnusedProjectRows = UnusedProjectRows;

impl sdk::generated::project_rows::Provide for UnusedProjectRows {
    fn page(
        &self,
        caller: &'static str,
        _: Option<String>,
        _: u16,
    ) -> Result<sdk::generated::project_rows::RowsPage, Refusal> {
        panic!("the projects read provider was reached by {caller}");
    }
}

/// The message store provider of every host row, none of which reaches it.
pub(crate) struct NoMessageRows;

impl message_rows::Provide for NoMessageRows {
    fn send(
        &self,
        caller: &'static str,
        _: message_rows::NewMessage,
        _: u64,
    ) -> Result<u64, Refusal> {
        panic!("the message store provider was reached by {caller}");
    }

    fn reply(
        &self,
        caller: &'static str,
        _: message_rows::Party,
        _: u64,
        _: String,
        _: u64,
    ) -> Result<u64, Refusal> {
        panic!("the message store provider was reached by {caller}");
    }

    fn withdraw(&self, caller: &'static str, _: u64, _: u64) -> Result<bool, Refusal> {
        panic!("the message store provider was reached by {caller}");
    }

    fn pending(
        &self,
        caller: &'static str,
        _: u64,
        _: u16,
    ) -> Result<Vec<message_rows::Message>, Refusal> {
        panic!("the message store provider was reached by {caller}");
    }

    fn unread(
        &self,
        caller: &'static str,
        _: u64,
        _: u16,
    ) -> Result<Vec<message_rows::Message>, Refusal> {
        panic!("the message store provider was reached by {caller}");
    }

    fn unseen(
        &self,
        caller: &'static str,
        _: u64,
        _: u64,
        _: u16,
    ) -> Result<Vec<message_rows::Message>, Refusal> {
        panic!("the message store provider was reached by {caller}");
    }

    fn outbox(
        &self,
        caller: &'static str,
        _: u64,
        _: u16,
    ) -> Result<Vec<message_rows::Message>, Refusal> {
        panic!("the message store provider was reached by {caller}");
    }

    fn mark(
        &self,
        caller: &'static str,
        _: u64,
        _: message_rows::Receipt,
        _: u64,
    ) -> Result<(), Refusal> {
        panic!("the message store provider was reached by {caller}");
    }

    fn message(&self, caller: &'static str, _: u64) -> Result<message_rows::Message, Refusal> {
        panic!("the message store provider was reached by {caller}");
    }

    fn requeue_dead(&self, caller: &'static str, _: u64, _: u64) -> Result<u32, Refusal> {
        panic!("the message store provider was reached by {caller}");
    }

    fn delivered_into(&self, caller: &'static str, _: Vec<u64>, _: String) -> Result<(), Refusal> {
        panic!("the message store provider was reached by {caller}");
    }

    fn requeue_aborted(
        &self,
        caller: &'static str,
        _: u64,
        _: u64,
        _: String,
        _: u64,
    ) -> Result<(), Refusal> {
        panic!("the message store provider was reached by {caller}");
    }
}

/// The sandbox provider of rows that never reach it.
struct UnusedSandbox;

/// The one `UnusedSandbox` the rows pass.
const UNUSED_SANDBOX: UnusedSandbox = UnusedSandbox;

impl sdk::generated::sandbox::Provide for UnusedSandbox {
    fn save_settings(
        &self,
        caller: &'static str,
        _: sdk::generated::sandbox::SandboxSettings,
        _: u64,
    ) -> Result<(), Refusal> {
        panic!("the sandbox provider was reached by {caller}");
    }

    fn settings(
        &self,
        caller: &'static str,
    ) -> Result<sdk::generated::sandbox::StoredSandboxSettings, Refusal> {
        panic!("the sandbox provider was reached by {caller}");
    }
}

/// The secrets provider of rows that never reach it.
struct UnusedSecrets;

/// The one `UnusedSecrets` the rows pass.
const UNUSED_SECRETS: UnusedSecrets = UnusedSecrets;

impl secrets::Provide for UnusedSecrets {
    fn put_from_owner(&self, caller: &'static str, _: String) -> Result<Secret, Refusal> {
        panic!("the secrets provider was reached by {caller}");
    }

    fn find(&self, caller: &'static str, _: String) -> Result<Option<Secret>, Refusal> {
        panic!("the secrets provider was reached by {caller}");
    }

    fn forget(&self, caller: &'static str, _: Secret) -> Result<(), Refusal> {
        panic!("the secrets provider was reached by {caller}");
    }
}

/// The secrets provider fake: counts calls and keeps each caller, answering handle 7.
#[derive(Default)]
struct CountingSecrets {
    callers: RefCell<Vec<(&'static str, &'static str)>>,
}

impl secrets::Provide for CountingSecrets {
    fn put_from_owner(&self, caller: &'static str, _: String) -> Result<Secret, Refusal> {
        self.callers.borrow_mut().push(("put_from_owner", caller));
        Ok(Secret::from_kernel(7))
    }

    fn find(&self, caller: &'static str, _: String) -> Result<Option<Secret>, Refusal> {
        self.callers.borrow_mut().push(("find", caller));
        Ok(Some(Secret::from_kernel(7)))
    }

    fn forget(&self, caller: &'static str, _: Secret) -> Result<(), Refusal> {
        self.callers.borrow_mut().push(("forget", caller));
        Ok(())
    }
}

/// The settings every row saves.
fn quit() -> QuitSettings {
    QuitSettings {
        on_quit: OnQuit::Stop,
        left_running: LeftRunning::Never,
        hours: 12,
    }
}

/// The grant table of the rows: `agent-quit` (t2, settings.write), `reader` (t2, no
/// write), `low` (t1, test.use), `keeper` (t1, every secrets grant) and `finder` (t1,
/// secrets.find only).
fn grants() -> Grants {
    Grants::new(&[
        ("agent-quit", Tier::T2, &["settings.write"]),
        ("reader", Tier::T2, &["settings.read"]),
        ("low", Tier::T1, &["test.use"]),
        (
            "keeper",
            Tier::T1,
            &["secrets.put", "secrets.find", "secrets.forget"],
        ),
        ("finder", Tier::T1, &["secrets.find"]),
        ("fetcher", Tier::T1, &["net.request"]),
    ])
    .expect("the table builds")
}

/// The refusal of an input over its bound.
fn input_too_large() -> Refusal {
    Refusal::Rejected {
        code: "cap_input_too_large".to_owned(),
    }
}

/// The three secrets calls of one bound plugin, in order. Inputs: the gateway, the
/// providers and the plugin. Output: each call's result, as a refusal or `()`.
fn secrets_calls(
    gateway: &Gateway<'_>,
    providers: &Providers<'_>,
    plugin: &'static str,
) -> [Result<(), Refusal>; 3] {
    let host = Bound::new(gateway.bind(plugin), providers);
    [
        secrets::put_from_owner(&host, "token".to_owned()).map(drop),
        secrets::find(&host, "token".to_owned()).map(drop),
        secrets::forget(&host, Secret::from_kernel(7)),
    ]
}

/// The refusal of a plugin missing one secrets grant. Input: the capability's short
/// name. Output: the refusal.
fn secrets_not_granted(name: &'static str) -> Refusal {
    let (capability, needs) = match name {
        "put_from_owner" => ("secrets.put_from_owner", "secrets.put"),
        "find" => ("secrets.find", "secrets.find"),
        _ => ("secrets.forget", "secrets.forget"),
    };
    Refusal::NotGranted { capability, needs }
}

mod agents_absent;
mod wire_call;

#[test]
fn a_granted_call_reaches_the_provider_once() {
    let (grants, provider, refusals) = (
        grants(),
        CountingProvider::answering(Ok(())),
        RecordingRefusals::default(),
    );
    let gateway = Gateway::new(&grants, &refusals, &AllOn);
    let providers = Providers {
        context_rows: &UNUSED_CONTEXT_ROWS,
        editor: &UNUSED_EDITOR,
        exec: &crate::generated::Unprovided,
        questions: &crate::generated::Unprovided,
        agents: &crate::generated::Unprovided,
        landing: &crate::generated::Unprovided,
        events: &UNUSED_EVENTS,
        fs: &UNUSED_FS,
        net: &UNUSED_NET,
        process: &UNUSED_PROCESS,
        programs: &crate::generated::Unprovided,
        message_rows: &crate::tests::NoMessageRows,
        model_rows: &UNUSED_MODEL_ROWS,
        model_store: &crate::generated::Unprovided,
        project_policy: &crate::generated::Unprovided,
        project_rows: &UNUSED_PROJECT_ROWS,
        sandbox: &UNUSED_SANDBOX,
        secrets: &UNUSED_SECRETS,
        settings: &provider,
        service: &UNUSED_SERVICE,
        storage: &UNUSED_STORAGE,
        update: &UNUSED_UPDATE,
        workflow_graphs: &UNUSED_STORAGE,
    };
    assert_eq!(
        settings::save_quit(&Bound::new(gateway.bind("agent-quit"), &providers), quit()),
        Ok(())
    );
    assert_eq!(provider.calls.get(), 1);
    assert_eq!(provider.last.get(), Some(quit()));
    assert!(refusals.seen.borrow().is_empty());
}

#[test]
fn an_ungranted_call_is_refused_logged_once_and_never_reaches_the_provider() {
    let (grants, provider, refusals) = (
        grants(),
        CountingProvider::answering(Ok(())),
        RecordingRefusals::default(),
    );
    let gateway = Gateway::new(&grants, &refusals, &AllOn);
    let providers = Providers {
        context_rows: &UNUSED_CONTEXT_ROWS,
        editor: &UNUSED_EDITOR,
        exec: &crate::generated::Unprovided,
        questions: &crate::generated::Unprovided,
        agents: &crate::generated::Unprovided,
        landing: &crate::generated::Unprovided,
        events: &UNUSED_EVENTS,
        fs: &UNUSED_FS,
        net: &UNUSED_NET,
        process: &UNUSED_PROCESS,
        programs: &crate::generated::Unprovided,
        message_rows: &crate::tests::NoMessageRows,
        model_rows: &UNUSED_MODEL_ROWS,
        model_store: &crate::generated::Unprovided,
        project_policy: &crate::generated::Unprovided,
        project_rows: &UNUSED_PROJECT_ROWS,
        sandbox: &UNUSED_SANDBOX,
        secrets: &UNUSED_SECRETS,
        settings: &provider,
        service: &UNUSED_SERVICE,
        storage: &UNUSED_STORAGE,
        update: &UNUSED_UPDATE,
        workflow_graphs: &UNUSED_STORAGE,
    };
    let refusal = Refusal::NotGranted {
        capability: "settings.save_quit",
        needs: "settings.write",
    };
    assert_eq!(
        settings::save_quit(&Bound::new(gateway.bind("reader"), &providers), quit()),
        Err(refusal.clone())
    );
    assert_eq!(provider.calls.get(), 0);
    assert_eq!(
        *refusals.seen.borrow(),
        vec![("reader", "settings.save_quit", refusal)]
    );
}

#[test]
fn an_unknown_plugin_is_refused() {
    let (grants, provider, refusals) = (
        grants(),
        CountingProvider::answering(Ok(())),
        RecordingRefusals::default(),
    );
    let gateway = Gateway::new(&grants, &refusals, &AllOn);
    let providers = Providers {
        context_rows: &UNUSED_CONTEXT_ROWS,
        editor: &UNUSED_EDITOR,
        exec: &crate::generated::Unprovided,
        questions: &crate::generated::Unprovided,
        agents: &crate::generated::Unprovided,
        landing: &crate::generated::Unprovided,
        events: &UNUSED_EVENTS,
        fs: &UNUSED_FS,
        net: &UNUSED_NET,
        process: &UNUSED_PROCESS,
        programs: &crate::generated::Unprovided,
        message_rows: &crate::tests::NoMessageRows,
        model_rows: &UNUSED_MODEL_ROWS,
        model_store: &crate::generated::Unprovided,
        project_policy: &crate::generated::Unprovided,
        project_rows: &UNUSED_PROJECT_ROWS,
        sandbox: &UNUSED_SANDBOX,
        secrets: &UNUSED_SECRETS,
        settings: &provider,
        service: &UNUSED_SERVICE,
        storage: &UNUSED_STORAGE,
        update: &UNUSED_UPDATE,
        workflow_graphs: &UNUSED_STORAGE,
    };
    let refusal = Refusal::NotGranted {
        capability: "settings.save_quit",
        needs: "settings.write",
    };
    assert_eq!(
        settings::save_quit(&Bound::new(gateway.bind("stranger"), &providers), quit()),
        Err(refusal.clone())
    );
    assert_eq!(provider.calls.get(), 0);
    assert_eq!(
        *refusals.seen.borrow(),
        vec![("stranger", "settings.save_quit", refusal)]
    );
}

#[test]
fn the_provider_rejection_comes_back_unchanged() {
    let rejection = Refusal::Rejected {
        code: "quit_settings_invalid".to_owned(),
    };
    let (grants, provider, refusals) = (
        grants(),
        CountingProvider::answering(Err(rejection.clone())),
        RecordingRefusals::default(),
    );
    let gateway = Gateway::new(&grants, &refusals, &AllOn);
    let providers = Providers {
        context_rows: &UNUSED_CONTEXT_ROWS,
        editor: &UNUSED_EDITOR,
        exec: &crate::generated::Unprovided,
        questions: &crate::generated::Unprovided,
        agents: &crate::generated::Unprovided,
        landing: &crate::generated::Unprovided,
        events: &UNUSED_EVENTS,
        fs: &UNUSED_FS,
        net: &UNUSED_NET,
        process: &UNUSED_PROCESS,
        programs: &crate::generated::Unprovided,
        message_rows: &crate::tests::NoMessageRows,
        model_rows: &UNUSED_MODEL_ROWS,
        model_store: &crate::generated::Unprovided,
        project_policy: &crate::generated::Unprovided,
        project_rows: &UNUSED_PROJECT_ROWS,
        sandbox: &UNUSED_SANDBOX,
        secrets: &UNUSED_SECRETS,
        settings: &provider,
        service: &UNUSED_SERVICE,
        storage: &UNUSED_STORAGE,
        update: &UNUSED_UPDATE,
        workflow_graphs: &UNUSED_STORAGE,
    };
    assert_eq!(
        settings::save_quit(&Bound::new(gateway.bind("agent-quit"), &providers), quit()),
        Err(rejection)
    );
    assert_eq!(provider.calls.get(), 1);
    assert!(refusals.seen.borrow().is_empty());
}

#[test]
fn the_settings_provider_gets_the_bound_plugin_as_caller() {
    let (grants, provider, refusals) = (
        grants(),
        CountingProvider::answering(Ok(())),
        RecordingRefusals::default(),
    );
    let gateway = Gateway::new(&grants, &refusals, &AllOn);
    let providers = Providers {
        context_rows: &UNUSED_CONTEXT_ROWS,
        editor: &UNUSED_EDITOR,
        exec: &crate::generated::Unprovided,
        questions: &crate::generated::Unprovided,
        agents: &crate::generated::Unprovided,
        landing: &crate::generated::Unprovided,
        events: &UNUSED_EVENTS,
        fs: &UNUSED_FS,
        net: &UNUSED_NET,
        process: &UNUSED_PROCESS,
        programs: &crate::generated::Unprovided,
        message_rows: &crate::tests::NoMessageRows,
        model_rows: &UNUSED_MODEL_ROWS,
        model_store: &crate::generated::Unprovided,
        project_policy: &crate::generated::Unprovided,
        project_rows: &UNUSED_PROJECT_ROWS,
        sandbox: &UNUSED_SANDBOX,
        secrets: &UNUSED_SECRETS,
        settings: &provider,
        service: &UNUSED_SERVICE,
        storage: &UNUSED_STORAGE,
        update: &UNUSED_UPDATE,
        workflow_graphs: &UNUSED_STORAGE,
    };
    assert_eq!(
        settings::save_quit(&Bound::new(gateway.bind("agent-quit"), &providers), quit()),
        Ok(())
    );
    assert_eq!(provider.caller.get(), Some("agent-quit"));
}

#[test]
fn an_ungranted_secrets_call_never_reaches_the_provider() {
    let (grants, provider, secrets, refusals) = (
        grants(),
        CountingProvider::answering(Ok(())),
        CountingSecrets::default(),
        RecordingRefusals::default(),
    );
    let gateway = Gateway::new(&grants, &refusals, &AllOn);
    let providers = Providers {
        context_rows: &UNUSED_CONTEXT_ROWS,
        editor: &UNUSED_EDITOR,
        exec: &crate::generated::Unprovided,
        questions: &crate::generated::Unprovided,
        agents: &crate::generated::Unprovided,
        landing: &crate::generated::Unprovided,
        events: &UNUSED_EVENTS,
        fs: &UNUSED_FS,
        net: &UNUSED_NET,
        process: &UNUSED_PROCESS,
        programs: &crate::generated::Unprovided,
        message_rows: &crate::tests::NoMessageRows,
        model_rows: &UNUSED_MODEL_ROWS,
        model_store: &crate::generated::Unprovided,
        project_policy: &crate::generated::Unprovided,
        project_rows: &UNUSED_PROJECT_ROWS,
        sandbox: &UNUSED_SANDBOX,
        secrets: &secrets,
        settings: &provider,
        service: &UNUSED_SERVICE,
        storage: &UNUSED_STORAGE,
        update: &UNUSED_UPDATE,
        workflow_graphs: &UNUSED_STORAGE,
    };
    assert_eq!(
        secrets_calls(&gateway, &providers, "low"),
        [
            Err(secrets_not_granted("put_from_owner")),
            Err(secrets_not_granted("find")),
            Err(secrets_not_granted("forget")),
        ]
    );
    assert!(secrets.callers.borrow().is_empty());
    assert_eq!(refusals.seen.borrow().len(), 3);
}

#[test]
fn each_secrets_call_needs_its_own_grant() {
    let (grants, provider, secrets, refusals) = (
        grants(),
        CountingProvider::answering(Ok(())),
        CountingSecrets::default(),
        RecordingRefusals::default(),
    );
    let gateway = Gateway::new(&grants, &refusals, &AllOn);
    let providers = Providers {
        context_rows: &UNUSED_CONTEXT_ROWS,
        editor: &UNUSED_EDITOR,
        exec: &crate::generated::Unprovided,
        questions: &crate::generated::Unprovided,
        agents: &crate::generated::Unprovided,
        landing: &crate::generated::Unprovided,
        events: &UNUSED_EVENTS,
        fs: &UNUSED_FS,
        net: &UNUSED_NET,
        process: &UNUSED_PROCESS,
        programs: &crate::generated::Unprovided,
        message_rows: &crate::tests::NoMessageRows,
        model_rows: &UNUSED_MODEL_ROWS,
        model_store: &crate::generated::Unprovided,
        project_policy: &crate::generated::Unprovided,
        project_rows: &UNUSED_PROJECT_ROWS,
        sandbox: &UNUSED_SANDBOX,
        secrets: &secrets,
        settings: &provider,
        service: &UNUSED_SERVICE,
        storage: &UNUSED_STORAGE,
        update: &UNUSED_UPDATE,
        workflow_graphs: &UNUSED_STORAGE,
    };
    assert_eq!(
        secrets_calls(&gateway, &providers, "finder"),
        [
            Err(secrets_not_granted("put_from_owner")),
            Ok(()),
            Err(secrets_not_granted("forget")),
        ]
    );
    assert_eq!(*secrets.callers.borrow(), vec![("find", "finder")]);
    assert_eq!(refusals.seen.borrow().len(), 2);
}

#[test]
fn the_caller_passed_to_the_secrets_provider_is_the_bound_plugin() {
    let (grants, provider, secrets, refusals) = (
        grants(),
        CountingProvider::answering(Ok(())),
        CountingSecrets::default(),
        RecordingRefusals::default(),
    );
    let gateway = Gateway::new(&grants, &refusals, &AllOn);
    let providers = Providers {
        context_rows: &UNUSED_CONTEXT_ROWS,
        editor: &UNUSED_EDITOR,
        exec: &crate::generated::Unprovided,
        questions: &crate::generated::Unprovided,
        agents: &crate::generated::Unprovided,
        landing: &crate::generated::Unprovided,
        events: &UNUSED_EVENTS,
        fs: &UNUSED_FS,
        net: &UNUSED_NET,
        process: &UNUSED_PROCESS,
        programs: &crate::generated::Unprovided,
        message_rows: &crate::tests::NoMessageRows,
        model_rows: &UNUSED_MODEL_ROWS,
        model_store: &crate::generated::Unprovided,
        project_policy: &crate::generated::Unprovided,
        project_rows: &UNUSED_PROJECT_ROWS,
        sandbox: &UNUSED_SANDBOX,
        secrets: &secrets,
        settings: &provider,
        service: &UNUSED_SERVICE,
        storage: &UNUSED_STORAGE,
        update: &UNUSED_UPDATE,
        workflow_graphs: &UNUSED_STORAGE,
    };
    assert_eq!(
        secrets_calls(&gateway, &providers, "keeper"),
        [Ok(()), Ok(()), Ok(())]
    );
    assert_eq!(
        *secrets.callers.borrow(),
        vec![
            ("put_from_owner", "keeper"),
            ("find", "keeper"),
            ("forget", "keeper"),
        ]
    );
    assert!(refusals.seen.borrow().is_empty());
}

#[test]
fn a_secrets_input_over_its_bound_never_reaches_the_provider() {
    let (grants, provider, secrets, refusals) = (
        grants(),
        CountingProvider::answering(Ok(())),
        CountingSecrets::default(),
        RecordingRefusals::default(),
    );
    let gateway = Gateway::new(&grants, &refusals, &AllOn);
    let providers = Providers {
        context_rows: &UNUSED_CONTEXT_ROWS,
        editor: &UNUSED_EDITOR,
        exec: &crate::generated::Unprovided,
        questions: &crate::generated::Unprovided,
        agents: &crate::generated::Unprovided,
        landing: &crate::generated::Unprovided,
        events: &UNUSED_EVENTS,
        fs: &UNUSED_FS,
        net: &UNUSED_NET,
        process: &UNUSED_PROCESS,
        programs: &crate::generated::Unprovided,
        message_rows: &crate::tests::NoMessageRows,
        model_rows: &UNUSED_MODEL_ROWS,
        model_store: &crate::generated::Unprovided,
        project_policy: &crate::generated::Unprovided,
        project_rows: &UNUSED_PROJECT_ROWS,
        sandbox: &UNUSED_SANDBOX,
        secrets: &secrets,
        settings: &provider,
        service: &UNUSED_SERVICE,
        storage: &UNUSED_STORAGE,
        update: &UNUSED_UPDATE,
        workflow_graphs: &UNUSED_STORAGE,
    };
    let host = Bound::new(gateway.bind("keeper"), &providers);
    let over = "n".repeat(TEXT_BYTES_MAX + 1);
    assert_eq!(
        secrets::put_from_owner(&host, over.clone()).map(drop),
        Err(input_too_large())
    );
    assert_eq!(secrets::find(&host, over).map(drop), Err(input_too_large()));
    assert!(secrets.callers.borrow().is_empty());
    let at = "n".repeat(TEXT_BYTES_MAX);
    assert!(secrets::find(&host, at).is_ok());
    assert_eq!(*secrets.callers.borrow(), vec![("find", "keeper")]);
    assert!(refusals.seen.borrow().is_empty());
}

/// The net provider the rows that never reach it pass: any call panics.
struct UnusedNet;

/// The one `UnusedNet` the rows pass.
const UNUSED_NET: UnusedNet = UnusedNet;

/// The service provider of rows that never reach it.
struct UnusedService;

/// The one `UnusedService` the rows pass.
const UNUSED_SERVICE: UnusedService = UnusedService;

impl sdk::generated::service::Provide for UnusedService {
    fn status(
        &self,
        caller: &'static str,
    ) -> Result<sdk::generated::service::ServiceState, Refusal> {
        panic!("the service provider was reached by {caller}");
    }

    fn repair(&self, caller: &'static str) -> Result<(), Refusal> {
        panic!("the service provider was reached by {caller}");
    }

    fn install(&self, caller: &'static str) -> Result<(), Refusal> {
        panic!("the service provider was reached by {caller}");
    }

    fn uninstall(&self, caller: &'static str) -> Result<(), Refusal> {
        panic!("the service provider was reached by {caller}");
    }
}

/// The update provider of rows that never reach it.
struct UnusedUpdate;

/// The one `UnusedUpdate` the rows pass.
const UNUSED_UPDATE: UnusedUpdate = UnusedUpdate;

impl sdk::generated::update::Provide for UnusedUpdate {
    fn settings(
        &self,
        caller: &'static str,
    ) -> Result<sdk::generated::update::UpdateSettings, Refusal> {
        panic!("the update provider was reached by {caller}");
    }

    fn check(
        &self,
        caller: &'static str,
    ) -> Result<Option<sdk::generated::update::AvailableUpdate>, Refusal> {
        panic!("the update provider was reached by {caller}");
    }

    fn set_channel(
        &self,
        caller: &'static str,
        _: sdk::generated::update::UpdateChannel,
    ) -> Result<(), Refusal> {
        panic!("the update provider was reached by {caller}");
    }
}

impl net::Provide for UnusedNet {
    fn request(&self, _: &'static str, _: net::Request) -> Result<net::Reply, Refusal> {
        panic!("this row never reaches the net provider")
    }
}

/// The net provider fake: records each caller and answers an empty 200 reply.
#[derive(Default)]
struct CountingNet {
    callers: RefCell<Vec<&'static str>>,
}

impl net::Provide for CountingNet {
    fn request(&self, caller: &'static str, _: net::Request) -> Result<net::Reply, Refusal> {
        self.callers.borrow_mut().push(caller);
        Ok(net::Reply {
            status: 200,
            body: Vec::new(),
            headers: Vec::new(),
            captured: Vec::new(),
        })
    }
}

/// A GET request of one URL. Input: the URL. Output: the request.
fn net_get(url: String) -> net::Request {
    net::Request {
        method: net::Method::Get,
        url,
        headers: Vec::new(),
        bearer: None,
        form: Vec::new(),
        secret_form: Vec::new(),
        secret_headers: Vec::new(),
        json: None,
        reply_headers: Vec::new(),
        capture: Vec::new(),
    }
}

#[test]
fn an_ungranted_net_request_never_reaches_egress_allows() {
    let (grants, provider, refusals) = (
        grants(),
        CountingProvider::answering(Ok(())),
        RecordingRefusals::default(),
    );
    let fetch = CountingNet::default();
    let gateway = Gateway::new(&grants, &refusals, &AllOn);
    let providers = Providers {
        context_rows: &UNUSED_CONTEXT_ROWS,
        editor: &UNUSED_EDITOR,
        exec: &crate::generated::Unprovided,
        questions: &crate::generated::Unprovided,
        agents: &crate::generated::Unprovided,
        landing: &crate::generated::Unprovided,
        events: &UNUSED_EVENTS,
        fs: &UNUSED_FS,
        net: &fetch,
        process: &UNUSED_PROCESS,
        programs: &crate::generated::Unprovided,
        message_rows: &crate::tests::NoMessageRows,
        model_rows: &UNUSED_MODEL_ROWS,
        model_store: &crate::generated::Unprovided,
        project_policy: &crate::generated::Unprovided,
        project_rows: &UNUSED_PROJECT_ROWS,
        sandbox: &UNUSED_SANDBOX,
        secrets: &UNUSED_SECRETS,
        settings: &provider,
        service: &UNUSED_SERVICE,
        storage: &UNUSED_STORAGE,
        update: &UNUSED_UPDATE,
        workflow_graphs: &UNUSED_STORAGE,
    };
    for plugin in ["keeper", "low", "agent-quit", "unknown"] {
        let refused = net::request(
            &Bound::new(gateway.bind(plugin), &providers),
            net_get("https://api.github.com/user".to_owned()),
        );
        assert!(
            matches!(refused, Err(Refusal::NotGranted { .. })),
            "{plugin}"
        );
    }
    assert!(fetch.callers.borrow().is_empty());
    let reply = net::request(
        &Bound::new(gateway.bind("fetcher"), &providers),
        net_get("https://api.github.com/user".to_owned()),
    )
    .unwrap();
    assert_eq!(reply.status, 200);
    assert_eq!(*fetch.callers.borrow(), vec!["fetcher"]);
}

#[test]
fn net_inputs_over_their_bounds_are_refused() {
    let (grants, provider, refusals) = (
        grants(),
        CountingProvider::answering(Ok(())),
        RecordingRefusals::default(),
    );
    let fetch = CountingNet::default();
    let gateway = Gateway::new(&grants, &refusals, &AllOn);
    let providers = Providers {
        context_rows: &UNUSED_CONTEXT_ROWS,
        editor: &UNUSED_EDITOR,
        exec: &crate::generated::Unprovided,
        questions: &crate::generated::Unprovided,
        agents: &crate::generated::Unprovided,
        landing: &crate::generated::Unprovided,
        events: &UNUSED_EVENTS,
        fs: &UNUSED_FS,
        net: &fetch,
        process: &UNUSED_PROCESS,
        programs: &crate::generated::Unprovided,
        message_rows: &crate::tests::NoMessageRows,
        model_rows: &UNUSED_MODEL_ROWS,
        model_store: &crate::generated::Unprovided,
        project_policy: &crate::generated::Unprovided,
        project_rows: &UNUSED_PROJECT_ROWS,
        sandbox: &UNUSED_SANDBOX,
        secrets: &UNUSED_SECRETS,
        settings: &provider,
        service: &UNUSED_SERVICE,
        storage: &UNUSED_STORAGE,
        update: &UNUSED_UPDATE,
        workflow_graphs: &UNUSED_STORAGE,
    };
    let host = Bound::new(gateway.bind("fetcher"), &providers);
    let long = format!("https://api.github.com/{}", "a".repeat(TEXT_BYTES_MAX));
    assert!(matches!(
        net::request(&host, net_get(long)),
        Err(Refusal::Rejected { .. })
    ));
    let mut headers = net_get("https://api.github.com/user".to_owned());
    headers.headers = vec![
        net::Field {
            name: "a".to_owned(),
            value: "b".to_owned(),
        };
        sdk::LIST_ITEMS_MAX + 1
    ];
    assert!(matches!(
        net::request(&host, headers),
        Err(Refusal::Rejected { .. })
    ));
    let mut json = net_get("https://api.github.com/user".to_owned());
    json.json = Some(vec![b'a'; sdk::BYTES_MAX + 1]);
    assert!(matches!(
        net::request(&host, json),
        Err(Refusal::Rejected { .. })
    ));
    assert!(fetch.callers.borrow().is_empty());
}

/// The storage provider of rows that never reach it.
struct UnusedStorage;

/// The one `UnusedStorage` the rows pass.
const UNUSED_STORAGE: UnusedStorage = UnusedStorage;

impl sdk::generated::workflow_graphs::Provide for UnusedStorage {
    fn load(
        &self,
        caller: &'static str,
        _: String,
    ) -> Result<Option<sdk::generated::workflow_graphs::LoadedGraph>, Refusal> {
        panic!("the graphs provider was reached by {caller}");
    }
}

impl sdk::generated::storage::Provide for UnusedStorage {
    fn get(&self, caller: &'static str, _: String) -> Result<Option<Vec<u8>>, Refusal> {
        panic!("the storage provider was reached by {caller}");
    }

    fn put(&self, caller: &'static str, _: String, _: Vec<u8>) -> Result<(), Refusal> {
        panic!("the storage provider was reached by {caller}");
    }

    fn remove(&self, caller: &'static str, _: String) -> Result<bool, Refusal> {
        panic!("the storage provider was reached by {caller}");
    }

    fn keys(
        &self,
        caller: &'static str,
        _: Option<String>,
    ) -> Result<sdk::generated::storage::KeyPage, Refusal> {
        panic!("the storage provider was reached by {caller}");
    }
}

/// The events provider of rows that never reach it.
struct UnusedEvents;

/// The one `UnusedEvents` the rows pass.
const UNUSED_EVENTS: UnusedEvents = UnusedEvents;

impl sdk::generated::events::Provide for UnusedEvents {
    fn read(
        &self,
        caller: &'static str,
        _: u64,
        _: Vec<String>,
    ) -> Result<sdk::generated::events::EventPage, Refusal> {
        panic!("the events provider was reached by {caller}");
    }
}

/// The shared none base answers every kernel capability with the provider-absent refusal:
/// each method of each `Providers::NONE` field, one call per kernel-tier capability.
#[test]
fn each_none_provider_answers_provider_absent() {
    let none = crate::generated::Providers::NONE;
    let absent = Refusal::Failed {
        code: "cap_provider_absent".to_owned(),
    };
    let calls = Cell::new(0_usize);
    let seen = |answer: Result<(), Refusal>| {
        assert_eq!(answer, Err(absent.clone()));
        calls.set(calls.get() + 1);
    };
    let questions = none.questions;
    let question = sdk::generated::questions::NewQuestion {
        project: String::new(),
        key: String::new(),
        run: 1,
        workflow: String::new(),
        question: String::new(),
        kind: sdk::generated::questions::QuestionKind::Single,
        options: Vec::new(),
        recommended: None,
        context: None,
    };
    seen(sdk::generated::questions::Provide::ask(questions, "plugin", question).map(drop));
    seen(sdk::generated::questions::Provide::withdraw(questions, "plugin", 1, 1).map(drop));
    seen(
        sdk::generated::questions::Provide::list(questions, "plugin", String::new(), None)
            .map(drop),
    );
    seen(sdk::generated::questions::Provide::counts(questions, "plugin", None).map(drop));
    seen(
        sdk::generated::questions::Provide::answer(questions, "plugin", 1, 1, Vec::new(), None)
            .map(drop),
    );
    seen(sdk::generated::questions::Provide::dismiss(questions, "plugin", 1, 1).map(drop));
    seen(
        sdk::generated::questions::Provide::dismiss_many(questions, "plugin", Vec::new()).map(drop),
    );
    seen(
        sdk::generated::agents::Provide::changes(none.agents, "plugin", String::new(), 0).map(drop),
    );
    agents_absent::calls(&none, &seen);
    seen(
        sdk::generated::context_rows::Provide::texts(
            none.context_rows,
            "plugin",
            String::new(),
            None,
        )
        .map(drop),
    );
    seen(
        sdk::generated::context_rows::Provide::settings(none.context_rows, "plugin", String::new())
            .map(drop),
    );
    seen(
        sdk::generated::context_rows::Provide::save_settings(
            none.context_rows,
            "plugin",
            String::new(),
            sdk::generated::context_rows::Order {
                mode: sdk::generated::context_rows::Mode::ProjectOnly,
                repeated: sdk::generated::context_rows::Repeated::LeaveOut,
                edits: sdk::generated::context_rows::Edits::NextMessage,
                budget: 0,
            },
            None,
        )
        .map(drop),
    );
    seen(
        sdk::generated::editor::Provide::spawn(
            none.editor,
            "plugin",
            sdk::generated::editor::EditorLaunch {
                project: String::new(),
            },
        )
        .map(drop),
    );
    seen(
        sdk::generated::project_policy::Provide::get(none.project_policy, "plugin", String::new())
            .map(drop),
    );
    seen(
        sdk::generated::project_policy::Provide::save(
            none.project_policy,
            "plugin",
            String::new(),
            None,
            Vec::new(),
            Vec::new(),
            0,
        )
        .map(drop),
    );
    seen(sdk::generated::events::Provide::read(none.events, "plugin", 0, Vec::new()).map(drop));
    seen(sdk::generated::programs::Provide::find(none.programs, "plugin", String::new()).map(drop));
    seen(sdk::generated::programs::Provide::pin(none.programs, "plugin", String::new()).map(drop));
    seen(
        sdk::generated::exec::Provide::start(
            none.exec,
            "plugin",
            sdk::generated::exec::Launch {
                kind: sdk::generated::exec::LaunchKind::Pipe,
                program: String::new(),
                args: Vec::new(),
                folder: String::new(),
                env: Vec::new(),
                terminal: false,
                rows: 0,
                cols: 0,
            },
        )
        .map(drop),
    );
    let run = sdk::generated::exec::Run::from_kernel(1);
    seen(sdk::generated::exec::Provide::read(none.exec, "plugin", run, 0).map(drop));
    seen(sdk::generated::exec::Provide::write(none.exec, "plugin", run, Vec::new()).map(drop));
    seen(sdk::generated::exec::Provide::resize(none.exec, "plugin", run, 0, 0).map(drop));
    seen(sdk::generated::exec::Provide::stop(none.exec, "plugin", run).map(drop));
    seen(sdk::generated::fs::Provide::watch_home(none.fs, "plugin", None, 0).map(drop));
    seen(
        sdk::generated::fs::Provide::move_project(none.fs, "plugin", String::new(), String::new())
            .map(drop),
    );
    seen(
        sdk::generated::fs::Provide::move_home(
            none.fs,
            "plugin",
            sdk::generated::fs::Pick::from_kernel(1),
        )
        .map(drop),
    );
    seen(
        sdk::generated::landing::Provide::diff(
            none.landing,
            "plugin",
            String::new(),
            String::new(),
            String::new(),
            0,
        )
        .map(drop),
    );
    seen(
        sdk::generated::message_rows::Provide::send(
            none.message_rows,
            "plugin",
            sdk::generated::message_rows::NewMessage {
                project: String::new(),
                from: sdk::generated::message_rows::Party {
                    kind: sdk::generated::message_rows::PartyKind::Owner,
                    agent: None,
                },
                to: sdk::generated::message_rows::Party {
                    kind: sdk::generated::message_rows::PartyKind::Owner,
                    agent: None,
                },
                kind: sdk::generated::message_rows::MessageKind::Prompt,
                question_for: None,
                severity: None,
                work: None,
                reply_to: None,
                body: String::new(),
                idempotency_key: None,
            },
            0,
        )
        .map(drop),
    );
    seen(
        sdk::generated::message_rows::Provide::reply(
            none.message_rows,
            "plugin",
            sdk::generated::message_rows::Party {
                kind: sdk::generated::message_rows::PartyKind::Owner,
                agent: None,
            },
            0,
            String::new(),
            0,
        )
        .map(drop),
    );
    seen(
        sdk::generated::message_rows::Provide::withdraw(none.message_rows, "plugin", 0, 0)
            .map(drop),
    );
    seen(
        sdk::generated::message_rows::Provide::pending(none.message_rows, "plugin", 0, 0).map(drop),
    );
    seen(
        sdk::generated::message_rows::Provide::unread(none.message_rows, "plugin", 0, 0).map(drop),
    );
    seen(
        sdk::generated::message_rows::Provide::unseen(none.message_rows, "plugin", 0, 0, 0)
            .map(drop),
    );
    seen(
        sdk::generated::message_rows::Provide::outbox(none.message_rows, "plugin", 0, 0).map(drop),
    );
    seen(
        sdk::generated::message_rows::Provide::mark(
            none.message_rows,
            "plugin",
            0,
            sdk::generated::message_rows::Receipt::Sent,
            0,
        )
        .map(drop),
    );
    seen(sdk::generated::message_rows::Provide::message(none.message_rows, "plugin", 0).map(drop));
    seen(
        sdk::generated::message_rows::Provide::requeue_dead(none.message_rows, "plugin", 0, 0)
            .map(drop),
    );
    seen(
        sdk::generated::message_rows::Provide::delivered_into(
            none.message_rows,
            "plugin",
            Vec::new(),
            String::new(),
        )
        .map(drop),
    );
    seen(
        sdk::generated::message_rows::Provide::requeue_aborted(
            none.message_rows,
            "plugin",
            0,
            0,
            String::new(),
            0,
        )
        .map(drop),
    );
    seen(
        sdk::generated::model_rows::Provide::accounts(none.model_rows, "plugin", None, 0).map(drop),
    );
    seen(
        sdk::generated::model_rows::Provide::choice(none.model_rows, "plugin", String::new(), None)
            .map(drop),
    );
    seen(sdk::generated::model_rows::Provide::usage(none.model_rows, "plugin", 0, 0).map(drop));
    seen(sdk::generated::model_store::Provide::account(none.model_store, "plugin", 0).map(drop));
    seen(
        sdk::generated::model_store::Provide::insert(
            none.model_store,
            "plugin",
            sdk::generated::model_store::NewAccount {
                provider: String::new(),
                method: String::new(),
                name: String::new(),
                url: None,
                model: String::new(),
                keyed: false,
                signed_in: false,
            },
        )
        .map(drop),
    );
    seen(
        sdk::generated::model_store::Provide::rename(none.model_store, "plugin", 0, String::new())
            .map(drop),
    );
    seen(sdk::generated::model_store::Provide::discard(none.model_store, "plugin", 0).map(drop));
    seen(sdk::generated::model_store::Provide::pools(none.model_store, "plugin").map(drop));
    seen(
        sdk::generated::model_store::Provide::discard_pool(
            none.model_store,
            "plugin",
            String::new(),
        )
        .map(drop),
    );
    seen(sdk::generated::model_store::Provide::settings(none.model_store, "plugin").map(drop));
    seen(
        sdk::generated::model_store::Provide::set_setting(
            none.model_store,
            "plugin",
            String::new(),
            None,
        )
        .map(drop),
    );
    seen(sdk::generated::model_store::Provide::plans(none.model_store, "plugin").map(drop));
    seen(
        sdk::generated::model_store::Provide::save_pool(
            none.model_store,
            "plugin",
            sdk::generated::model_store::PoolRow {
                id: String::new(),
                name: String::new(),
                members: Vec::new(),
                projects: Vec::new(),
                strategy: None,
                fallback_allowed: false,
            },
        )
        .map(drop),
    );
    seen(
        sdk::generated::model_store::Provide::usage_table(none.model_store, "plugin", 0).map(drop),
    );
    seen(
        sdk::generated::model_store::Provide::set_reset(
            none.model_store,
            "plugin",
            0,
            String::new(),
            None,
        )
        .map(drop),
    );
    seen(
        sdk::generated::model_store::Provide::set_plan(
            none.model_store,
            "plugin",
            sdk::generated::model_store::PlanRow {
                account: 0,
                rank: None,
                reserve_percent: 0,
                pin: None,
            },
        )
        .map(drop),
    );
    seen(
        sdk::generated::model_store::Provide::probe_local(
            none.model_store,
            "plugin",
            String::new(),
        )
        .map(drop),
    );
    seen(
        sdk::generated::net::Provide::request(
            none.net,
            "plugin",
            sdk::generated::net::Request {
                method: sdk::generated::net::Method::Get,
                url: String::new(),
                headers: Vec::new(),
                bearer: None,
                form: Vec::new(),
                secret_form: Vec::new(),
                secret_headers: Vec::new(),
                json: None,
                reply_headers: Vec::new(),
                capture: Vec::new(),
            },
        )
        .map(drop),
    );
    seen(
        sdk::generated::process::Provide::install(
            none.process,
            "plugin",
            sdk::generated::process::InstallRecipe {
                installer: sdk::generated::process::Installer::UvRelease,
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
            },
        )
        .map(drop),
    );
    seen(
        sdk::generated::project_rows::Provide::page(none.project_rows, "plugin", None, 0).map(drop),
    );
    seen(
        sdk::generated::sandbox::Provide::save_settings(
            none.sandbox,
            "plugin",
            sdk::generated::sandbox::SandboxSettings {
                linux_sockets: sdk::generated::sandbox::LinuxSockets::TcpOnly,
                linux_supervisor: sdk::generated::sandbox::LinuxSupervisor::On,
                linux_strict: sdk::generated::sandbox::LinuxStrict::Off,
            },
            0,
        )
        .map(drop),
    );
    seen(sdk::generated::sandbox::Provide::settings(none.sandbox, "plugin").map(drop));
    seen(
        sdk::generated::secrets::Provide::put_from_owner(none.secrets, "plugin", String::new())
            .map(drop),
    );
    seen(sdk::generated::secrets::Provide::find(none.secrets, "plugin", String::new()).map(drop));
    seen(
        sdk::generated::secrets::Provide::forget(
            none.secrets,
            "plugin",
            sdk::generated::secrets::Secret::from_kernel(1),
        )
        .map(drop),
    );
    seen(sdk::generated::service::Provide::status(none.service, "plugin").map(drop));
    seen(sdk::generated::service::Provide::repair(none.service, "plugin").map(drop));
    seen(sdk::generated::service::Provide::install(none.service, "plugin").map(drop));
    seen(sdk::generated::service::Provide::uninstall(none.service, "plugin").map(drop));
    seen(sdk::generated::settings::Provide::quit(none.settings, "plugin").map(drop));
    seen(
        sdk::generated::settings::Provide::save_quit(
            none.settings,
            "plugin",
            sdk::generated::settings::QuitSettings {
                on_quit: sdk::generated::settings::OnQuit::KeepRunning,
                left_running: sdk::generated::settings::LeftRunning::AfterHours,
                hours: 0,
            },
        )
        .map(drop),
    );
    seen(sdk::generated::storage::Provide::get(none.storage, "plugin", String::new()).map(drop));
    seen(
        sdk::generated::storage::Provide::put(none.storage, "plugin", String::new(), Vec::new())
            .map(drop),
    );
    seen(sdk::generated::storage::Provide::remove(none.storage, "plugin", String::new()).map(drop));
    seen(sdk::generated::storage::Provide::keys(none.storage, "plugin", None).map(drop));
    seen(sdk::generated::update::Provide::settings(none.update, "plugin").map(drop));
    seen(sdk::generated::update::Provide::check(none.update, "plugin").map(drop));
    seen(
        sdk::generated::update::Provide::set_channel(
            none.update,
            "plugin",
            sdk::generated::update::UpdateChannel::Stable,
        )
        .map(drop),
    );
    seen(
        sdk::generated::workflow_graphs::Provide::load(
            none.workflow_graphs,
            "plugin",
            String::new(),
        )
        .map(drop),
    );
    let kernel = sdk::generated::CAPABILITIES
        .iter()
        .filter(|capability| capability.tier == Tier::Kernel)
        .count();
    assert_eq!(calls.get(), kernel);
    assert_eq!(kernel, 97);
}
